//! FFmpeg encoder adapter for the conversion cache with lossless PCM verification.
use super::{
    coordinator::{AcquireOutcome, AudioCacheCoordinator, ConversionPriority, ProducerContext},
    progressive::InterestTracker,
    store::AudioCacheStore,
};
use crate::live_audio::LiveEncoder;
use collector_app::{CacheCodec, CacheKey, MediaResource, StreamCodec, StreamInput};
use collector_core::{Error, Result};
use std::{fs::File, io, path::PathBuf, sync::Arc, time::Duration};

const ENCODE_CHUNK_BYTES: usize = 32 * 1024;
const ENCODER_READ_TIMEOUT: Duration = Duration::from_secs(30);
const ENCODER_FINISH_TIMEOUT: Duration = Duration::from_secs(10);

/// Bounded integer PCM window (e.g. a CD track or WAV file) used for both
/// encoding and post-encode lossless verification.
pub struct PcmSource {
    pub reader: Box<dyn junk_libs_pcm::IntegerPcmReader>,
    pub start_frame: u64,
    pub frame_count: u64,
}

/// Cooperative cancellation checkpoint passed into source openers.
pub type OpenCheckpoint<'a> = &'a dyn Fn() -> Result<()>;

/// Opener for lossless PCM sources (called once for encode, once for FLAC verification).
pub type OpenPcmFn = Box<dyn FnMut(OpenCheckpoint<'_>) -> Result<PcmSource> + Send>;

/// Opener for compressed/container file sources fed to FFmpeg with a demuxer name.
pub type OpenFileFn =
    Box<dyn FnOnce(OpenCheckpoint<'_>) -> Result<(MediaResource, &'static str)> + Send>;

/// Optional post-encode source verifier (e.g. SHA-256 verification of a
/// single-file WAV before promoting its conversion into the persistent cache).
pub type VerifySourceFn = Box<dyn FnOnce(OpenCheckpoint<'_>) -> Result<()> + Send>;

/// Lazy opener invoked only on a cache miss (never on cache hits or
/// single-flight attaches).
pub enum CacheSourceOpener {
    /// Lossless PCM source (CD track or WAV). Opened once for encoding and,
    /// when encoding to FLAC, a second time to verify every decoded sample
    /// against the original PCM via `junk_libs_pcm::validate_flac`.
    Pcm(OpenPcmFn),
    /// Lossless PCM source paired with a post-encode source integrity check
    /// (used for single-file WAV originals so corrupt source files are never
    /// promoted into the persistent cache without delaying playback start).
    PcmWithVerify(OpenPcmFn, VerifySourceFn),
    /// Compressed/container file fed directly to FFmpeg with its demuxer name.
    File(OpenFileFn),
}

/// Acquire a converted track from the cache, starting a single-flight FFmpeg
/// conversion on miss.
pub async fn acquire_converted(
    coordinator: &AudioCacheCoordinator,
    ffmpeg_program: PathBuf,
    key: CacheKey,
    codec: CacheCodec,
    priority: ConversionPriority,
    source: CacheSourceOpener,
) -> Result<AcquireOutcome> {
    acquire_converted_with_clear_gen(
        coordinator,
        ffmpeg_program,
        key,
        codec,
        priority,
        None,
        source,
    )
    .await
}

/// Acquire a converted track with an optional expected `clear_generation` guard
/// (used by background prefetch so a concurrent `clear()` aborts admission
/// atomically under the flight table lock).
pub async fn acquire_converted_with_clear_gen(
    coordinator: &AudioCacheCoordinator,
    ffmpeg_program: PathBuf,
    key: CacheKey,
    codec: CacheCodec,
    priority: ConversionPriority,
    expected_clear_gen: Option<u64>,
    source: CacheSourceOpener,
) -> Result<AcquireOutcome> {
    codec.validate()?;
    let media_type = codec.media_type().to_owned();
    coordinator
        .acquire_with_clear_gen(
            key,
            media_type,
            priority,
            expected_clear_gen,
            move |ctx, store, key, media_type, ephemeral| {
                Box::pin(run_encode(
                    ffmpeg_program,
                    ctx,
                    store,
                    key,
                    codec,
                    media_type,
                    ephemeral,
                    source,
                ))
            },
        )
        .await
}

fn stream_codec_for(codec: CacheCodec) -> StreamCodec {
    match codec {
        CacheCodec::Flac => StreamCodec::Flac,
        CacheCodec::Opus { bitrate_kbps } => StreamCodec::Opus(bitrate_kbps),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_encode(
    ffmpeg_program: PathBuf,
    mut ctx: ProducerContext,
    store: AudioCacheStore,
    key: CacheKey,
    codec: CacheCodec,
    media_type: String,
    ephemeral: bool,
    mut source: CacheSourceOpener,
) {
    if ctx.interest.is_cancelled() {
        ctx.writer.fail("conversion cancelled");
        return;
    }

    // Open source lazily off the async worker thread with cooperative cancellation.
    let (stream_input, verifier_source) =
        match open_source_for_encode(source, codec, ctx.interest.clone()).await {
            Ok(pair) => pair,
            Err(err) => {
                ctx.writer.fail(err.to_string());
                return;
            }
        };
    source = verifier_source;

    if ctx.interest.is_cancelled() {
        ctx.writer.fail("conversion cancelled");
        return;
    }

    let mut encoder =
        match LiveEncoder::start(&ffmpeg_program, stream_input, stream_codec_for(codec), 0) {
            Ok(enc) => enc,
            Err(err) => {
                ctx.writer.fail(err.to_string());
                return;
            }
        };

    // Stream FFmpeg output chunks progressively into the temp `.part` file.
    let mut buf = vec![0u8; ENCODE_CHUNK_BYTES];
    loop {
        let read_result = tokio::select! {
            biased;
            _ = ctx.interest.cancelled() => {
                encoder.stop().await;
                ctx.writer.fail("conversion cancelled");
                return;
            }
            res = tokio::time::timeout(ENCODER_READ_TIMEOUT, encoder.read(&mut buf)) => res,
        };
        match read_result {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                if let Err(err) = ctx.writer.write_chunk(buf[..n].to_vec()).await {
                    encoder.stop().await;
                    ctx.writer
                        .fail(format!("conversion cache write failed: {err}"));
                    return;
                }
            }
            Ok(Err(err)) => {
                encoder.stop().await;
                ctx.writer.fail(format!("audio conversion failed: {err}"));
                return;
            }
            Err(_) => {
                encoder.stop().await;
                ctx.writer.fail("audio conversion timed out");
                return;
            }
        }
    }

    // Wait for FFmpeg to exit cleanly.
    let finish_result = tokio::select! {
        biased;
        _ = ctx.interest.cancelled() => {
            encoder.stop().await;
            ctx.writer.fail("conversion cancelled");
            return;
        }
        res = tokio::time::timeout(ENCODER_FINISH_TIMEOUT, encoder.finish()) => res,
    };
    match finish_result {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            encoder.stop().await;
            ctx.writer.fail(format!("audio conversion failed: {err}"));
            return;
        }
        Err(_) => {
            encoder.stop().await;
            ctx.writer.fail("audio conversion finish timed out");
            return;
        }
    }

    if ctx.interest.is_cancelled() {
        ctx.writer.fail("conversion cancelled");
        return;
    }

    if let Err(err) = ctx.writer.flush_for_verification().await {
        ctx.writer.fail(format!("conversion flush failed: {err}"));
        return;
    }

    let Some(temp_path) = ctx.writer.temp_path().map(PathBuf::from) else {
        ctx.writer.fail("conversion temp file missing");
        return;
    };

    // Verify output before promotion (lossless FLAC checks decoded PCM against
    // the original audio; Opus checks complete Ogg Opus framing & audio pages).
    let interest = ctx.interest.clone();
    let verify_result = tokio::task::spawn_blocking(move || {
        verify_encoded_output(&temp_path, codec, source, &interest)
    })
    .await;

    match verify_result {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            eprintln!("WARNING: audio cache verification failed for {key}: {err}");
            ctx.writer.fail(err.to_string());
            return;
        }
        Err(err) => {
            eprintln!("WARNING: audio cache verification task failed for {key}: {err}");
            ctx.writer
                .fail(format!("audio verification task failed: {err}"));
            return;
        }
    }

    if ctx.interest.is_cancelled() {
        ctx.writer.fail("conversion cancelled");
        return;
    }

    if let Err(err) = ctx
        .writer
        .finish_and_promote(store, key.clone(), media_type, ephemeral)
        .await
    {
        eprintln!("WARNING: audio cache promotion failed for {key}: {err}");
    }
}

async fn open_source_for_encode(
    source: CacheSourceOpener,
    codec: CacheCodec,
    interest: Arc<InterestTracker>,
) -> Result<(StreamInput, CacheSourceOpener)> {
    tokio::task::spawn_blocking(move || {
        let checkpoint = || {
            if interest.is_cancelled() {
                Err(Error::JobCancelled)
            } else {
                Ok(())
            }
        };
        checkpoint()?;
        match source {
            CacheSourceOpener::Pcm(mut open) => {
                let mut pcm = open(&checkpoint)?;
                if pcm.frame_count == 0 {
                    return Err(Error::Invalid("audio track has zero PCM frames".into()));
                }
                pcm.reader
                    .seek_frame(pcm.start_frame)
                    .map_err(|e| Error::Unavailable(format!("seek original PCM failed: {e}")))?;
                let input = StreamInput::Pcm(pcm.reader, pcm.frame_count);
                let remaining = if codec.is_lossless() {
                    CacheSourceOpener::Pcm(open)
                } else {
                    CacheSourceOpener::File(Box::new(|_| {
                        Err(Error::Invalid("opener not needed for lossy verify".into()))
                    }))
                };
                Ok((input, remaining))
            }
            CacheSourceOpener::PcmWithVerify(mut open, verify_source) => {
                let mut pcm = open(&checkpoint)?;
                if pcm.frame_count == 0 {
                    return Err(Error::Invalid("audio track has zero PCM frames".into()));
                }
                pcm.reader
                    .seek_frame(pcm.start_frame)
                    .map_err(|e| Error::Unavailable(format!("seek original PCM failed: {e}")))?;
                let input = StreamInput::Pcm(pcm.reader, pcm.frame_count);
                let remaining = if codec.is_lossless() {
                    CacheSourceOpener::PcmWithVerify(open, verify_source)
                } else {
                    CacheSourceOpener::PcmWithVerify(
                        Box::new(|_| {
                            Err(Error::Invalid("opener not needed for lossy verify".into()))
                        }),
                        verify_source,
                    )
                };
                Ok((input, remaining))
            }
            CacheSourceOpener::File(open) => {
                let (media, demuxer) = open(&checkpoint)?;
                let input = StreamInput::File(media, demuxer);
                let consumed = CacheSourceOpener::File(Box::new(|_| {
                    Err(Error::Invalid("file opener already consumed".into()))
                }));
                Ok((input, consumed))
            }
        }
    })
    .await
    .map_err(|e| Error::Unavailable(format!("open audio source task failed: {e}")))?
}

fn verify_encoded_output(
    path: &std::path::Path,
    codec: CacheCodec,
    source: CacheSourceOpener,
    interest: &InterestTracker,
) -> Result<()> {
    let checkpoint = || {
        if interest.is_cancelled() {
            Err(Error::JobCancelled)
        } else {
            Ok(())
        }
    };
    let mut io_checkpoint = || {
        if interest.is_cancelled() {
            Err(io::Error::other("conversion cancelled"))
        } else {
            Ok(())
        }
    };
    let mut file =
        File::open(path).map_err(|e| Error::Storage(format!("open output for verify: {e}")))?;

    let source = match source {
        CacheSourceOpener::PcmWithVerify(open, verify_source) => {
            verify_source(&checkpoint)?;
            CacheSourceOpener::Pcm(open)
        }
        other => other,
    };

    match codec {
        CacheCodec::Flac => match source {
            CacheSourceOpener::Pcm(mut open) => {
                let mut pcm = open(&checkpoint)?;
                junk_libs_pcm::validate_flac(
                    &[(pcm.start_frame, pcm.frame_count)],
                    pcm.reader.as_mut(),
                    &mut file,
                    pcm.frame_count,
                    &mut io_checkpoint,
                )
                .map_err(|e| Error::Storage(format!("lossless FLAC PCM check failed: {e}")))?;
                Ok(())
            }
            CacheSourceOpener::PcmWithVerify(..) => unreachable!(),
            CacheSourceOpener::File(_) => {
                junk_libs_pcm::verify_flac_decodable(&mut file, &mut io_checkpoint)
                    .map_err(|e| Error::Storage(format!("FLAC verification failed: {e}")))?;
                Ok(())
            }
        },
        CacheCodec::Opus { .. } => {
            junk_libs_pcm::opus_tags::verify_ogg_opus(&mut file, &mut io_checkpoint)
                .map_err(|e| Error::Storage(format!("Opus output verification failed: {e}")))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_cache::coordinator::CoordinatorLimits;
    use junk_libs_pcm::{Format, IntegerPcmReader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SyntheticPcm {
        samples: Vec<[i16; 2]>,
        pos: usize,
    }

    impl SyntheticPcm {
        fn tone(frames: usize, flip_last: bool) -> Self {
            let mut samples = Vec::with_capacity(frames);
            for i in 0..frames {
                let v = ((i as f32 * 0.05).sin() * 12000.0) as i16;
                samples.push([v, v.wrapping_neg()]);
            }
            if flip_last && let Some(last) = samples.last_mut() {
                last[0] = last[0].wrapping_add(1);
            }
            Self { samples, pos: 0 }
        }
    }

    impl IntegerPcmReader for SyntheticPcm {
        fn format(&self) -> Format {
            Format {
                sample_rate: 44_100,
                channels: 2,
                bits: 16,
            }
        }

        fn total_frames(&self) -> u64 {
            self.samples.len() as u64
        }

        fn seek_frame(&mut self, frame: u64) -> io::Result<()> {
            self.pos = usize::try_from(frame).map_err(io::Error::other)?;
            Ok(())
        }

        fn read_pcm(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let max_frames = output.len() / 4;
            let avail = self.samples.len().saturating_sub(self.pos);
            let count = max_frames.min(avail);
            for (i, frame) in self.samples[self.pos..self.pos + count].iter().enumerate() {
                let off = i * 4;
                output[off..off + 2].copy_from_slice(&frame[0].to_le_bytes());
                output[off + 2..off + 4].copy_from_slice(&frame[1].to_le_bytes());
            }
            self.pos += count;
            Ok(count)
        }
    }

    fn key(byte: u8) -> CacheKey {
        CacheKey::from_hex(&format!("{byte:02x}").repeat(32)).unwrap()
    }

    #[tokio::test]
    async fn flac_encode_patches_streaminfo_total_samples_and_caches_after_pcm_check() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 10 * 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k = key(0x10);
        let frames = 4410u64;

        let AcquireOutcome::InProgress(mut reader) = acquire_converted(
            &coord,
            PathBuf::from("ffmpeg"),
            k.clone(),
            CacheCodec::Flac,
            ConversionPriority::Foreground,
            CacheSourceOpener::Pcm(Box::new(move |_| {
                Ok(PcmSource {
                    reader: Box::new(SyntheticPcm::tone(frames as usize, false)),
                    start_frame: 0,
                    frame_count: frames,
                })
            })),
        )
        .await
        .unwrap() else {
            panic!("expected InProgress");
        };

        let pinned = reader.wait_until_ready().await.unwrap();
        assert_eq!(pinned.media_type, "audio/flac");
        assert!(store.contains(&k).unwrap());

        let mut flac_bytes = Vec::new();
        loop {
            let chunk = reader.read_chunk(4096).await.unwrap();
            if chunk.is_empty() {
                break;
            }
            flac_bytes.extend_from_slice(&chunk);
        }
        assert_eq!(&flac_bytes[..4], b"fLaC");
        assert_eq!(flac_bytes.len() as u64, pinned.bytes);
        let total_samples = (u64::from(flac_bytes[21] & 0x0f) << 32)
            | (u64::from(flac_bytes[22]) << 24)
            | (u64::from(flac_bytes[23]) << 16)
            | (u64::from(flac_bytes[24]) << 8)
            | u64::from(flac_bytes[25]);
        assert_eq!(total_samples, frames);
    }

    #[tokio::test]
    async fn flac_verification_mismatch_rejects_and_never_caches() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 10 * 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k = key(0x11);
        let calls = Arc::new(AtomicUsize::new(0));
        let frames = 4410u64;

        let calls_open = calls.clone();
        let AcquireOutcome::InProgress(mut reader) = acquire_converted(
            &coord,
            PathBuf::from("ffmpeg"),
            k.clone(),
            CacheCodec::Flac,
            ConversionPriority::Foreground,
            CacheSourceOpener::Pcm(Box::new(move |_| {
                let n = calls_open.fetch_add(1, Ordering::SeqCst);
                Ok(PcmSource {
                    reader: Box::new(SyntheticPcm::tone(frames as usize, n > 0)),
                    start_frame: 0,
                    frame_count: frames,
                })
            })),
        )
        .await
        .unwrap() else {
            panic!("expected InProgress");
        };

        let err = reader.wait_until_ready().await.unwrap_err();
        assert!(err.to_string().contains("lossless FLAC PCM check failed"));
        assert!(!store.contains(&k).unwrap());
        assert_eq!(store.stats(0).unwrap().file_count, 0);
        for _ in 0..50 {
            if std::fs::read_dir(dir.path().join("tmp")).unwrap().count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            std::fs::read_dir(dir.path().join("tmp")).unwrap().count(),
            0
        );
    }

    #[tokio::test]
    async fn opus_encode_and_ogg_to_flac_encode_both_verify_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 10 * 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k_opus = key(0x12);
        let frames = 8820u64;

        let AcquireOutcome::InProgress(mut reader) = acquire_converted(
            &coord,
            PathBuf::from("ffmpeg"),
            k_opus.clone(),
            CacheCodec::Opus { bitrate_kbps: 128 },
            ConversionPriority::Foreground,
            CacheSourceOpener::Pcm(Box::new(move |_| {
                Ok(PcmSource {
                    reader: Box::new(SyntheticPcm::tone(frames as usize, false)),
                    start_frame: 0,
                    frame_count: frames,
                })
            })),
        )
        .await
        .unwrap() else {
            panic!("expected InProgress");
        };

        let mut opus_bytes = Vec::new();
        loop {
            let chunk = reader.read_chunk(4096).await.unwrap();
            if chunk.is_empty() {
                break;
            }
            opus_bytes.extend_from_slice(&chunk);
        }
        assert_eq!(&opus_bytes[..4], b"OggS");
        assert!(store.contains(&k_opus).unwrap());

        // Feed the Ogg Opus file back through File -> FLAC (verifies 16-bit FLAC output
        // decodes cleanly via claxon even on FFmpeg 9+).
        let k_flac = key(0x13);
        let len = opus_bytes.len() as u64;
        let digest = collector_core::Digest::sha256(&opus_bytes);
        let AcquireOutcome::InProgress(mut flac_reader) = acquire_converted(
            &coord,
            PathBuf::from("ffmpeg"),
            k_flac.clone(),
            CacheCodec::Flac,
            ConversionPriority::Foreground,
            CacheSourceOpener::File(Box::new(move |_| {
                Ok((
                    MediaResource {
                        visibility: collector_core::Visibility::Shared,
                        length: len,
                        reader: Box::new(io::Cursor::new(opus_bytes)),
                        media_type: "audio/ogg".into(),
                        digest,
                        download_name: "track.ogg".into(),
                    },
                    "ogg",
                ))
            })),
        )
        .await
        .unwrap() else {
            panic!("expected InProgress");
        };

        let pinned_flac = flac_reader.wait_until_ready().await.unwrap();
        assert!(pinned_flac.bytes > 42);
        assert!(store.contains(&k_flac).unwrap());
    }
}
