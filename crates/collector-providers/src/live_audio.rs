//! Isolated, bounded FFmpeg pipes for live playback; no archive or Job access.
use collector_app::{StreamCodec, StreamInput};
use collector_core::{Error, Result};
use junk_libs_pcm::flac::{STREAM_HEADER_BYTES, set_stream_total_samples};
use std::{io, io::Read, path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdout, Command},
    sync::mpsc,
    task::JoinHandle,
};

pub struct LiveEncoder {
    child: Child,
    output: ChildStdout,
    input: Option<JoinHandle<io::Result<()>>>,
    /// Exact FLAC sample count still to be written into the stream header.
    flac_total: Option<u64>,
    /// Patched header bytes not yet handed to the reader.
    header: Vec<u8>,
}
impl LiveEncoder {
    pub fn start(
        program: &Path,
        source: StreamInput,
        codec: StreamCodec,
        start_ms: u32,
    ) -> Result<Self> {
        // FFmpeg can't record the length of FLAC it writes to a pipe, and
        // browsers then drop the stream's final, shorter block. PCM input has
        // an exact frame count, and the encoder keeps the sample rate, so the
        // header can carry it.
        let flac_total = match (&source, codec) {
            (StreamInput::Pcm(_, frames), StreamCodec::Flac) => Some(*frames),
            _ => None,
        };
        let mut command = Command::new(program);
        #[cfg(unix)]
        command.process_group(0);
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-xerror",
            "-max_alloc",
            "67108864",
            "-filter_threads",
            "1",
            "-threads",
            "1",
            "-protocol_whitelist",
            "pipe",
        ]);
        match &source {
            StreamInput::Saved(_) => {
                return Err(Error::Invalid("Saved audio needs no encoder".into()));
            }
            StreamInput::File(_, demuxer) => {
                command.args(["-f", demuxer]);
            }
            StreamInput::Pcm(reader, _) => {
                let format = reader.format();
                let raw = match format.bits {
                    16 => "s16le",
                    24 => "s24le",
                    _ => {
                        return Err(Error::Invalid(
                            "Unsupported PCM width for live audio".into(),
                        ));
                    }
                };
                command.args([
                    "-f",
                    raw,
                    "-ar",
                    &format.sample_rate.to_string(),
                    "-ac",
                    &format.channels.to_string(),
                ]);
            }
        }
        command.args(["-i", "pipe:0"]);
        if start_ms > 0 && matches!(source, StreamInput::File(..)) {
            command.args([
                "-ss",
                &format!("{}.{:03}", start_ms / 1000, start_ms % 1000),
            ]);
        }
        command.args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
            "1",
        ]);
        match codec {
            StreamCodec::Original => {
                return Err(Error::Invalid("Original audio needs no encoder".into()));
            }
            StreamCodec::Flac => {
                // Experimental mode is needed for >24 bit FLAC in newer FFmpeg.
                // 16/24 bit sources retain their native sample depth.
                command.args([
                    "-c:a",
                    "flac",
                    "-compression_level",
                    "2",
                    "-strict",
                    "experimental",
                    "-f",
                    "flac",
                ]);
            }
            StreamCodec::Opus(rate) => {
                command.args([
                    "-c:a",
                    "libopus",
                    "-b:a",
                    &format!("{rate}k"),
                    "-vbr",
                    "on",
                    "-page_duration",
                    "100000",
                    "-f",
                    "ogg",
                ]);
            }
        }
        let mut child = command
            .args(["-flush_packets", "1", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| {
                Error::Unavailable("Live audio requires FFmpeg on the Collector server".into())
            })?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (send, mut receive) = mpsc::channel(2);
        std::thread::Builder::new()
            .name("live-audio-source".into())
            .spawn(move || {
                if let Err(error) = feed(source, &send) {
                    let _ = send.blocking_send(Err(error));
                }
            })
            .map_err(|_| Error::Unavailable("Could not start the live audio reader".into()))?;
        let input = tokio::spawn(async move {
            while let Some(chunk) = receive.recv().await {
                stdin.write_all(&chunk?).await?;
            }
            stdin.shutdown().await
        });
        Ok(Self {
            child,
            output,
            input: Some(input),
            flac_total,
            header: Vec::new(),
        })
    }

    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(total) = self.flac_total.take() {
            let mut header = [0; STREAM_HEADER_BYTES];
            let mut filled = 0;
            while filled < header.len() {
                let read = self.read_encoded(&mut header[filled..]).await?;
                if read == 0 {
                    return Err(io::Error::other("live FLAC ended inside its header"));
                }
                filled += read;
            }
            set_stream_total_samples(&mut header, total)?;
            self.header = header.to_vec();
        }
        if !self.header.is_empty() {
            let count = buf.len().min(self.header.len());
            buf[..count].copy_from_slice(&self.header[..count]);
            self.header.drain(..count);
            return Ok(count);
        }
        self.read_encoded(buf).await
    }

    async fn read_encoded(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(input) = &mut self.input {
            tokio::select! {
                biased;
                result = input => {
                    self.input = None;
                    result.map_err(io::Error::other)??;
                }
                result = self.output.read(buf) => return result,
            }
        }
        self.output.read(buf).await
    }

    pub async fn stop(&mut self) {
        if let Some(input) = self.input.take() {
            input.abort();
        }
        self.kill_group();
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            super::conversion::kill_process_group(pid);
        }
    }

    pub async fn finish(&mut self) -> io::Result<()> {
        let status = self.child.wait().await?;
        if let Some(input) = &mut self.input {
            let result = input.await.map_err(io::Error::other)?;
            self.input = None;
            result?;
        }
        if !status.success() {
            return Err(io::Error::other("live audio encoding failed"));
        }
        Ok(())
    }
}

impl Drop for LiveEncoder {
    fn drop(&mut self) {
        if let Some(input) = &self.input {
            input.abort();
        }
        self.kill_group();
        // kill_on_drop reaps the leader if the supervising task itself is dropped.
    }
}

fn feed(source: StreamInput, send: &mpsc::Sender<io::Result<Vec<u8>>>) -> io::Result<()> {
    match source {
        StreamInput::Saved(_) => unreachable!(),
        StreamInput::File(mut media, _) => {
            let mut remaining = media.length;
            while remaining > 0 && !send.is_closed() {
                let mut chunk = vec![0; remaining.min(32768) as usize];
                media.reader.read_exact(&mut chunk)?;
                remaining -= chunk.len() as u64;
                if send.blocking_send(Ok(chunk)).is_err() {
                    break;
                }
            }
        }
        StreamInput::Pcm(mut reader, mut remaining) => {
            let frame_bytes = reader.format().frame_bytes();
            while remaining > 0 && !send.is_closed() {
                let wanted = remaining.min((32768 / frame_bytes) as u64) as usize;
                let mut chunk = vec![0; wanted * frame_bytes];
                let frames = reader.read_pcm(&mut chunk)?;
                if frames == 0 || frames > wanted {
                    return Err(io::Error::other("unexpected live PCM length"));
                }
                remaining -= frames as u64;
                chunk.truncate(frames * frame_bytes);
                if send.blocking_send(Ok(chunk)).is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Synchronously encode a bounded PCM track to a native FLAC stream with exact
/// `STREAMINFO` total_samples, Vorbis tags, and optional embedded cover art,
/// streaming directly to `output` with zero temporary files on disk.
pub fn encode_pcm_to_tagged_flac(
    program: &Path,
    mut source: Box<dyn junk_libs_pcm::IntegerPcmReader>,
    total_frames: u64,
    metadata: &junk_libs_pcm::flac::ExportMetadata,
    output: &mut dyn io::Write,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    checkpoint()?;
    let format = source.format();
    let raw = match format.bits {
        16 => "s16le",
        24 => "s24le",
        _ => {
            return Err(Error::Invalid(
                "Unsupported PCM width for on-the-fly FLAC export".into(),
            ));
        }
    };
    let mut command = std::process::Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-xerror",
            "-max_alloc",
            "67108864",
            "-filter_threads",
            "1",
            "-threads",
            "1",
            "-protocol_whitelist",
            "pipe",
            "-f",
            raw,
            "-ar",
            &format.sample_rate.to_string(),
            "-ac",
            &format.channels.to_string(),
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
            "1",
            "-c:a",
            "flac",
            "-compression_level",
            "5",
            "-strict",
            "experimental",
            "-f",
            "flac",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            Error::Unavailable(
                "FFmpeg is unavailable for on-the-fly FLAC export. Configure encoders.ffmpeg and restart."
                    .into(),
            )
        })?;

    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            #[cfg(unix)]
            crate::conversion::kill_process_group(self.0.id());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut guard = KillOnDrop(child);

    struct PatchedFlacReader<R> {
        inner: R,
        total_frames: u64,
        header: [u8; STREAM_HEADER_BYTES],
        header_pos: usize,
        header_ready: bool,
    }
    impl<R: Read> Read for PatchedFlacReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if !self.header_ready {
                self.inner.read_exact(&mut self.header)?;
                set_stream_total_samples(&mut self.header, self.total_frames)?;
                self.header_ready = true;
            }
            if self.header_pos < self.header.len() {
                let n = (self.header.len() - self.header_pos).min(buf.len());
                buf[..n].copy_from_slice(&self.header[self.header_pos..self.header_pos + n]);
                self.header_pos += n;
                return Ok(n);
            }
            self.inner.read(buf)
        }
    }

    let stopped = AtomicBool::new(false);
    let (feed_result, repack_result) = std::thread::scope(|scope| {
        let feeder = scope.spawn(|| -> io::Result<()> {
            use std::io::Write as _;
            let frame_bytes = format.frame_bytes();
            let mut remaining = total_frames;
            let mut chunk = vec![0u8; 32768];
            while remaining > 0 && !stopped.load(Ordering::SeqCst) {
                let wanted = remaining.min((chunk.len() / frame_bytes) as u64) as usize;
                let frames = source.read_pcm(&mut chunk[..wanted * frame_bytes])?;
                if frames == 0 || frames > wanted {
                    return Err(io::Error::other("unexpected PCM length during FLAC export"));
                }
                stdin.write_all(&chunk[..frames * frame_bytes])?;
                remaining -= frames as u64;
            }
            drop(stdin);
            Ok(())
        });

        let mut patched = PatchedFlacReader {
            inner: stdout,
            total_frames,
            header: [0u8; STREAM_HEADER_BYTES],
            header_pos: 0,
            header_ready: false,
        };
        let repack_res = junk_libs_pcm::flac::repack(&mut patched, output, metadata, &mut || {
            checkpoint().map_err(io::Error::other)
        });
        stopped.store(true, Ordering::SeqCst);
        let feed_res = feeder.join().expect("PCM feeder did not panic");
        (feed_res, repack_res)
    });

    repack_result.map_err(|e| Error::Unavailable(e.to_string()))?;
    feed_result.map_err(|e| Error::Unavailable(e.to_string()))?;
    let status = guard
        .0
        .wait()
        .map_err(|e| Error::Unavailable(e.to_string()))?;
    if !status.success() {
        return Err(Error::Unavailable("on-the-fly FLAC encoding failed".into()));
    }
    Ok(())
}
