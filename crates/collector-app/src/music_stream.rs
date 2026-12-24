//! Source selection and authorization for temporary, source-bound playback.
use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamCodec {
    Original,
    Flac,
    Opus(u16),
}
impl StreamCodec {
    pub fn validate(self) -> Result<Self> {
        match self {
            Self::Opus(rate) if !(6..=256).contains(&rate) => {
                Err(Error::Invalid("Opus bitrate must be 6–256 kbps".into()))
            }
            _ => Ok(self),
        }
    }

    pub fn media_type(self) -> Option<&'static str> {
        match self {
            Self::Original => None,
            Self::Flac => Some("audio/flac"),
            Self::Opus(_) => Some("audio/ogg; codecs=opus"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StreamCoordinate {
    Track(u16),
    File(usize),
}

#[derive(Clone, Copy)]
pub struct MusicStreamRequest {
    pub coordinate: StreamCoordinate,
    pub codec: StreamCodec,
    pub start_ms: u32,
}

pub enum StreamInput {
    Saved(MediaResource),
    File(MediaResource, &'static str),
    Pcm(Box<dyn junk_libs_pcm::IntegerPcmReader>, u64),
}

/// Bounded PCM track window for cache-backed lossless/lossy encoding and
/// lossless FLAC PCM verification.
pub struct StreamPcmWindow {
    pub reader: Box<dyn junk_libs_pcm::IntegerPcmReader>,
    pub start_frame: u64,
    pub frame_count: u64,
}

/// Cooperative cancellation checkpoint passed into lazy stream source openers.
pub type StreamCheckpoint<'a> = &'a dyn Fn() -> Result<()>;

/// Lazy PCM opener (called on cache miss for encoding and again for FLAC verification).
pub type LazyPcmOpener = Box<dyn FnMut(StreamCheckpoint<'_>) -> Result<StreamPcmWindow> + Send>;

/// Lazy compressed/container file opener (called only on cache miss).
pub type LazyFileOpener =
    Box<dyn FnOnce(StreamCheckpoint<'_>) -> Result<(MediaResource, &'static str)> + Send>;

/// Optional post-encode source integrity check for single-file PCM sources
/// (e.g. WAV) so corrupt originals are never promoted into the cache.
pub type LazySourceVerifier = Box<dyn FnOnce(StreamCheckpoint<'_>) -> Result<()> + Send>;

/// Lazy source opener for cache-backed conversions so cache hits never open or
/// read original archive payloads.
pub enum MusicStreamSource {
    Pcm(LazyPcmOpener),
    PcmWithVerify(LazyPcmOpener, LazySourceVerifier),
    File(LazyFileOpener),
}

/// Wraps a sequential `MediaReader` and verifies its exact byte count and
/// recorded SHA-256 digest on the fly so same-length storage corruption on a
/// single-file original fails encoding before promotion into the cache.
struct VerifiedMediaReader {
    inner: Box<dyn MediaReader>,
    hasher: sha2::Sha256,
    expected_bytes: u64,
    expected_hex: String,
    read_bytes: u64,
    verified: bool,
}

impl VerifiedMediaReader {
    fn new(inner: Box<dyn MediaReader>, expected_bytes: u64, expected_hex: String) -> Self {
        Self {
            inner,
            hasher: <sha2::Sha256 as sha2::Digest>::new(),
            expected_bytes,
            expected_hex,
            read_bytes: 0,
            verified: false,
        }
    }

    fn verify_complete(&mut self) -> std::io::Result<()> {
        if self.verified {
            return Ok(());
        }
        let actual = hex::encode(<sha2::Sha256 as sha2::Digest>::finalize(
            self.hasher.clone(),
        ));
        if actual != self.expected_hex {
            return Err(std::io::Error::other(
                "archived audio file failed SHA-256 verification",
            ));
        }
        self.verified = true;
        Ok(())
    }
}

impl std::io::Read for VerifiedMediaReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            if self.read_bytes != self.expected_bytes {
                return Err(std::io::Error::other(
                    "archived audio file ended before recorded length",
                ));
            }
            self.verify_complete()?;
            return Ok(0);
        }
        <sha2::Sha256 as sha2::Digest>::update(&mut self.hasher, &buf[..n]);
        self.read_bytes = self.read_bytes.saturating_add(n as u64);
        if self.read_bytes > self.expected_bytes {
            return Err(std::io::Error::other(
                "archived audio file exceeded recorded length",
            ));
        }
        if self.read_bytes == self.expected_bytes {
            self.verify_complete()?;
        }
        Ok(n)
    }
}

impl std::io::Seek for VerifiedMediaReader {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn verify_single_file_digest(
    mut media: MediaResource,
    expected_bytes: u64,
    expected_hex: &str,
    cp: StreamCheckpoint<'_>,
) -> Result<()> {
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        cp()?;
        let n = media
            .reader
            .read(&mut buf)
            .map_err(|e| Error::Storage(format!("read original audio for verification: {e}")))?;
        if n == 0 {
            break;
        }
        <sha2::Sha256 as sha2::Digest>::update(&mut hasher, &buf[..n]);
        total = total.saturating_add(n as u64);
    }
    if total != expected_bytes {
        return Err(Error::Storage(
            "archived audio file size does not match recorded length".into(),
        ));
    }
    let actual = hex::encode(<sha2::Sha256 as sha2::Digest>::finalize(hasher));
    if actual != expected_hex {
        return Err(Error::Storage(
            "archived audio file failed SHA-256 verification".into(),
        ));
    }
    Ok(())
}

/// Result of authorizing and planning a music stream request.
pub enum MusicStreamPlan {
    /// Original or native-format file served directly with byte ranges.
    Direct(MediaResource),
    /// Converted track eligible for the conversion cache.
    Convert {
        key: CacheKey,
        codec: CacheCodec,
        source: MusicStreamSource,
    },
}

// A package lease checks every member because the CD reader can traverse
// several files. Single-file leases check only the consumed member.
#[derive(Clone, Copy)]
pub struct StreamAccess {
    item: ItemId,
    representation: RepresentationId,
    index: Option<usize>,
    generation: u64,
}
impl StreamAccess {
    pub fn is_disc(self) -> bool {
        self.index.is_none()
    }

    /// Select an authenticated coordinate for checking buffered playback.
    pub fn playback_check_path(self, track: Option<u16>) -> String {
        if let (None, Some(track)) = (self.index, track) {
            return format!(
                "/api/v1/items/{}/music-stream/{}?mode=original&track={track}",
                self.item, self.representation,
            );
        }
        format!(
            "/api/v1/items/{}/representations/{}/{}",
            self.item,
            self.representation,
            self.index.unwrap_or(0)
        )
    }
}

impl CollectionService {
    pub(crate) fn playback_capture(
        &self,
        item: &Item,
        source: RepresentationId,
    ) -> Result<Capture> {
        if let Some(capture) = item.captures.iter().find(|capture| {
            capture.association.item_id == Some(item.id)
                && capture.representations.iter().any(|rep| rep.id == source)
        }) {
            return Ok(capture.clone());
        }
        for id in &item.lifecycle.historical_captures {
            match self.reader.capture(*id) {
                Ok(capture)
                    if capture.collection_id == item.collection_id
                        && capture.association.item_id == Some(item.id)
                        && capture.representations.iter().any(|rep| rep.id == source) =>
                {
                    return Ok(capture);
                }
                Ok(_) | Err(Error::NotFound) => (),
                Err(error) => return Err(error),
            }
        }
        Err(Error::NotFound)
    }

    pub fn recheck_stream(&self, actor: &Principal, access: StreamAccess) -> Result<()> {
        let item = self.reader.item(access.item)?;
        let role = self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted || item.lifecycle.generation != access.generation {
            return Err(Error::NotFound);
        }
        let capture = self.playback_capture(&item, access.representation)?;
        let rep = capture
            .representations
            .iter()
            .find(|rep| rep.id == access.representation)
            .ok_or(Error::NotFound)?;
        let private = match access.index {
            Some(index) => {
                rep.files.get(index).ok_or(Error::NotFound)?.visibility == Visibility::Curators
            }
            None => rep
                .files
                .iter()
                .any(|f| f.visibility == Visibility::Curators),
        };
        if private && role == Role::Viewer {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    pub fn music_stream(
        &self,
        actor: &Principal,
        id: ItemId,
        source_id: RepresentationId,
        request: MusicStreamRequest,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<(StreamInput, StreamAccess)> {
        checkpoint()?;
        let MusicStreamRequest {
            coordinate,
            codec,
            start_ms,
        } = request;
        codec.validate()?;
        let item = self.reader.item(id)?;
        let _ = self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let capture = match self.playback_capture(&item, source_id) {
            Ok(capture) => capture,
            Err(Error::NotFound) if coordinate == StreamCoordinate::File(0) => {
                let recipe = self.processing.recipe(RecipeId(source_id.0))?;
                if let (PackageScope::Representation(original), [track]) =
                    (recipe.source_fingerprint.source, recipe.tracks.as_slice())
                    && original != source_id
                    && self.playback_capture(&item, original).is_ok()
                {
                    return self.music_stream(
                        actor,
                        id,
                        original,
                        MusicStreamRequest {
                            coordinate: StreamCoordinate::Track(track.position),
                            codec,
                            start_ms,
                        },
                        checkpoint,
                    );
                }
                return Err(Error::NotFound);
            }
            Err(error) => return Err(error),
        };
        let source = capture
            .representations
            .iter()
            .find(|rep| rep.id == source_id)
            .ok_or(Error::NotFound)?;
        let access = |representation, index| StreamAccess {
            item: id,
            representation,
            index,
            generation: item.lifecycle.generation,
        };
        if source.role != RepresentationRole::PreservationMaster {
            // Older browser queues stored the prepared representation rather
            // than the source track. Resolve its recipe under the same grant.
            if let (StreamCoordinate::File(0), Some(original)) = (coordinate, source.source) {
                self.recheck_stream(actor, access(source_id, Some(0)))?;
                let recipe = self.processing.recipe(RecipeId(source_id.0))?;
                if recipe.source_fingerprint.source == PackageScope::Representation(original)
                    && let [track] = recipe.tracks.as_slice()
                {
                    return self.music_stream(
                        actor,
                        id,
                        original,
                        MusicStreamRequest {
                            coordinate: StreamCoordinate::Track(track.position),
                            ..request
                        },
                        checkpoint,
                    );
                }
            }
            return Err(Error::NotFound);
        }
        let open_file = |rep, index, exact_opus| -> Result<_> {
            let mut media = self.representation(actor, id, rep, index)?;
            let input = match media.media_type.as_str() {
                "audio/flac" | "audio/mpeg" if codec == StreamCodec::Flac => {
                    StreamInput::Saved(media)
                }
                "audio/flac" | "audio/mpeg" | "audio/wav" | "audio/ogg"
                    if codec == StreamCodec::Original =>
                {
                    StreamInput::Saved(media)
                }
                "audio/ogg" if exact_opus => {
                    media.media_type = "audio/ogg; codecs=opus".into();
                    StreamInput::Saved(media)
                }
                "audio/flac" => StreamInput::File(media, "flac"),
                "audio/mpeg" => StreamInput::File(media, "mp3"),
                "audio/ogg" => StreamInput::File(media, "ogg"),
                "audio/wav" => {
                    let mut pcm = junk_libs_pcm::WavReader::open(media.reader, &mut || {
                        checkpoint().map_err(std::io::Error::other)
                    })
                    .map_err(|e| Error::Invalid(e.to_string()))?;
                    use junk_libs_pcm::IntegerPcmReader;
                    let start = pcm_offset(start_ms, pcm.format().sample_rate);
                    let frames = pcm
                        .total_frames()
                        .checked_sub(start)
                        .filter(|n| *n > 0)
                        .ok_or(Error::Invalid(
                            "Playback position is beyond the track".into(),
                        ))?;
                    pcm.seek_frame(start)
                        .map_err(|e| Error::Unavailable(e.to_string()))?;
                    StreamInput::Pcm(Box::new(pcm), frames)
                }
                _ => {
                    return Err(Error::Invalid(
                        "This file is not supported for live audio".into(),
                    ));
                }
            };
            Ok((input, access(rep, Some(index))))
        };
        let StreamCoordinate::Track(position) = coordinate else {
            let StreamCoordinate::File(index) = coordinate else {
                unreachable!()
            };
            if let Some(track) = self
                .recorded_file_tracks(item.collection_id, source_id)?
                .and_then(|m| m.tracks.into_iter().find(|t| t.file_index == index))
            {
                return self.music_stream(
                    actor,
                    id,
                    source_id,
                    MusicStreamRequest {
                        coordinate: StreamCoordinate::Track(track.position),
                        ..request
                    },
                    checkpoint,
                );
            }
            return open_file(source_id, index, false);
        };
        if position == 0 {
            return Err(Error::Invalid("Track numbers start at one".into()));
        }
        let scope = PackageScope::Representation(source_id);
        let fingerprint = self.processing.recorded_source(item.collection_id, scope)?;
        let original =
            if let Some(manifest) = self.recorded_file_tracks(item.collection_id, source_id)? {
                let track = manifest
                    .tracks
                    .iter()
                    .find(|t| t.position == position)
                    .ok_or(Error::NotFound)?;
                open_file(source_id, track.file_index, false)
            } else {
                let lease = access(source_id, None);
                (|| {
                    self.recheck_stream(actor, lease)?;
                    if !self.modules.supports_listening(&item.domain.module)
                        || self.modules.inspect(&item.domain).is_err()
                    {
                        return Err(Error::Unavailable(
                            "The original disc audio layout is unsupported".into(),
                        ));
                    }
                    let selection = self.detect_music_selection(item.collection_id, source_id)?;
                    let package = collector_modules::PackageAccess {
                        collection_id: item.collection_id,
                        scope,
                    };
                    let host = crate::derivatives::ConversionHost::for_read(
                        self.processing.as_ref(),
                        package,
                        checkpoint,
                    );
                    let pcm = collector_modules::music::open_conversion_pcm_selection(
                        &host, package, &selection,
                    )?;
                    let track = pcm
                        .tracks
                        .iter()
                        .find(|t| t.position == position)
                        .ok_or(Error::NotFound)?;
                    // Use the same track-local window as durable preparation, including
                    // the first track's captured pregap where the source provides it.
                    let mut reader = junk_libs_pcm::CdReader(pcm.reader);
                    if codec == StreamCodec::Original {
                        let wave = junk_libs_pcm::wav_output::PcmWave::new(
                            Box::new(reader),
                            track.start_frame,
                            track.frame_count,
                        )
                        .map_err(|error| Error::Invalid(error.to_string()))?;
                        let identity = serde_json::to_vec(&(
                            "cd-track-wave-v1",
                            &fingerprint,
                            track.start_frame,
                            track.frame_count,
                        ))
                        .map_err(|error| Error::Storage(error.to_string()))?;
                        return Ok((
                            StreamInput::Saved(MediaResource {
                                visibility: Visibility::Curators,
                                length: wave.byte_length(),
                                reader: Box::new(wave),
                                media_type: "audio/wav".into(),
                                digest: Digest::sha256(&identity),
                                download_name: format!("Track {position:02}.wav"),
                            }),
                            lease,
                        ));
                    }
                    let start = pcm_offset(start_ms, 44_100);
                    let frames = track
                        .frame_count
                        .checked_sub(start)
                        .filter(|n| *n > 0)
                        .ok_or(Error::Invalid(
                            "Playback position is beyond the track".into(),
                        ))?;
                    use junk_libs_pcm::IntegerPcmReader;
                    reader
                        .seek_frame(track.start_frame + start)
                        .map_err(|e| Error::Unavailable(e.to_string()))?;
                    Ok((StreamInput::Pcm(Box::new(reader), frames), lease))
                })()
            };
        checkpoint()?;
        original
    }

    /// Authorize and plan a music stream request for the conversion cache.
    /// Cache-eligible conversions return a lazy opener so cache hits and
    /// single-flight attaches never open or read archive audio payloads.
    pub fn music_stream_plan(
        &self,
        actor: &Principal,
        id: ItemId,
        source_id: RepresentationId,
        coordinate: StreamCoordinate,
        codec: StreamCodec,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<(MusicStreamPlan, StreamAccess)> {
        checkpoint()?;
        codec.validate()?;
        let item = self.reader.item(id)?;
        let role = self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let capture = match self.playback_capture(&item, source_id) {
            Ok(capture) => capture,
            Err(Error::NotFound) if coordinate == StreamCoordinate::File(0) => {
                // Legacy playback queues/URLs may reference a saved derivative
                // representation ID that startup migration already removed from
                // the capture while retaining its ConversionRecipe.
                let recipe = self.processing.recipe(RecipeId(source_id.0))?;
                if let (PackageScope::Representation(original), [track]) =
                    (recipe.source_fingerprint.source, recipe.tracks.as_slice())
                    && original != source_id
                    && self.playback_capture(&item, original).is_ok()
                {
                    return self.music_stream_plan(
                        actor,
                        id,
                        original,
                        StreamCoordinate::Track(track.position),
                        codec,
                        checkpoint,
                    );
                }
                return Err(Error::NotFound);
            }
            Err(error) => return Err(error),
        };
        let source = capture
            .representations
            .iter()
            .find(|rep| rep.id == source_id)
            .ok_or(Error::NotFound)?;
        let access = |representation, index| StreamAccess {
            item: id,
            representation,
            index,
            generation: item.lifecycle.generation,
        };
        if source.role != RepresentationRole::PreservationMaster {
            if let (StreamCoordinate::File(0), Some(original)) = (coordinate, source.source) {
                self.recheck_stream(actor, access(source_id, Some(0)))?;
                let recipe = self.processing.recipe(RecipeId(source_id.0))?;
                if recipe.source_fingerprint.source == PackageScope::Representation(original)
                    && let [track] = recipe.tracks.as_slice()
                {
                    return self.music_stream_plan(
                        actor,
                        id,
                        original,
                        StreamCoordinate::Track(track.position),
                        codec,
                        checkpoint,
                    );
                }
            }
            return Err(Error::NotFound);
        }

        // Normalize File(index) -> Track(position) when a recorded track manifest
        // maps that file index so file and track URLs share one cache key.
        let coordinate = match coordinate {
            StreamCoordinate::File(index) => {
                if let Some(track) = self
                    .recorded_file_tracks(item.collection_id, source_id)?
                    .and_then(|m| m.tracks.into_iter().find(|t| t.file_index == index))
                {
                    StreamCoordinate::Track(track.position)
                } else {
                    StreamCoordinate::File(index)
                }
            }
            StreamCoordinate::Track(0) => {
                return Err(Error::Invalid("Track numbers start at one".into()));
            }
            StreamCoordinate::Track(pos) => StreamCoordinate::Track(pos),
        };

        // Original mode never converts or caches; delegate directly to `music_stream`.
        if codec == StreamCodec::Original {
            let (input, access) = self.music_stream(
                actor,
                id,
                source_id,
                MusicStreamRequest {
                    coordinate,
                    codec: StreamCodec::Original,
                    start_ms: 0,
                },
                checkpoint,
            )?;
            let StreamInput::Saved(media) = input else {
                return Err(Error::Invalid("Original audio could not be opened".into()));
            };
            return Ok((MusicStreamPlan::Direct(media), access));
        }

        let cache_codec = match codec {
            StreamCodec::Flac => CacheCodec::Flac,
            StreamCodec::Opus(bitrate_kbps) => CacheCodec::Opus { bitrate_kbps },
            StreamCodec::Original => unreachable!(),
        };
        let scope = PackageScope::Representation(source_id);
        let fingerprint = self.processing.recorded_source(item.collection_id, scope)?;

        // File-based tracks (digital audio files).
        let file_index = match coordinate {
            StreamCoordinate::File(index) => Some(index),
            StreamCoordinate::Track(position) => self
                .recorded_file_tracks(item.collection_id, source_id)?
                .map(|manifest| {
                    manifest
                        .tracks
                        .into_iter()
                        .find(|t| t.position == position)
                        .map(|t| t.file_index)
                        .ok_or(Error::NotFound)
                })
                .transpose()?,
        };
        if let Some(index) = file_index {
            let file_meta = source.files.get(index).ok_or(Error::NotFound)?;
            if file_meta.visibility == Visibility::Curators && role == Role::Viewer {
                return Err(Error::Forbidden);
            }
            let lease = access(source_id, Some(index));
            let media_type = match std::path::Path::new(&file_meta.name)
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("flac") => "audio/flac",
                Some("mp3") => "audio/mpeg",
                Some("wav") => "audio/wav",
                Some("ogg" | "opus") => "audio/ogg",
                _ => {
                    return Err(Error::Invalid(
                        "This file is not supported for live audio".into(),
                    ));
                }
            };
            // Native FLAC or MP3 originals in High Bandwidth (Flac) mode serve directly.
            if matches!(media_type, "audio/flac" | "audio/mpeg") && cache_codec == CacheCodec::Flac
            {
                let media = self.representation(actor, id, source_id, index)?;
                return Ok((MusicStreamPlan::Direct(media), lease));
            }
            let cache_coord = match coordinate {
                StreamCoordinate::Track(pos) => CacheCoordinate::Track(pos),
                StreamCoordinate::File(idx) => CacheCoordinate::File(idx),
            };
            let key = CacheKey::new(&fingerprint, cache_coord, cache_codec)?;
            let expected_bytes = file_meta.bytes.0;
            let expected_sha256 = (file_meta.digest.algorithm == HashAlgorithm::Sha256)
                .then(|| file_meta.digest.hex.clone());
            let service = self.clone();
            let actor = actor.clone();
            let source_opener = match media_type {
                "audio/wav" => {
                    let open: LazyPcmOpener = Box::new({
                        let service = service.clone();
                        let actor = actor.clone();
                        move |cp| {
                            cp()?;
                            let media = service.representation(&actor, id, source_id, index)?;
                            let pcm = junk_libs_pcm::WavReader::open(media.reader, &mut || {
                                cp().map_err(std::io::Error::other)
                            })
                            .map_err(|e| Error::Invalid(e.to_string()))?;
                            use junk_libs_pcm::IntegerPcmReader;
                            let total_frames = pcm.total_frames();
                            Ok(StreamPcmWindow {
                                reader: Box::new(pcm),
                                start_frame: 0,
                                frame_count: total_frames,
                            })
                        }
                    });
                    if let Some(expected_hex) = expected_sha256 {
                        MusicStreamSource::PcmWithVerify(
                            open,
                            Box::new(move |cp| {
                                cp()?;
                                let media = service.representation(&actor, id, source_id, index)?;
                                verify_single_file_digest(media, expected_bytes, &expected_hex, cp)
                            }),
                        )
                    } else {
                        MusicStreamSource::Pcm(open)
                    }
                }
                "audio/flac" | "audio/mpeg" | "audio/ogg" => {
                    let demuxer = match media_type {
                        "audio/flac" => "flac",
                        "audio/mpeg" => "mp3",
                        "audio/ogg" => "ogg",
                        _ => unreachable!(),
                    };
                    MusicStreamSource::File(Box::new(move |cp| {
                        cp()?;
                        let mut media = service.representation(&actor, id, source_id, index)?;
                        if let Some(expected_hex) = expected_sha256 {
                            media.reader = Box::new(VerifiedMediaReader::new(
                                media.reader,
                                expected_bytes,
                                expected_hex,
                            ));
                        }
                        Ok((media, demuxer))
                    }))
                }
                _ => {
                    return Err(Error::Invalid(
                        "This file is not supported for live audio".into(),
                    ));
                }
            };
            return Ok((
                MusicStreamPlan::Convert {
                    key,
                    codec: cache_codec,
                    source: source_opener,
                },
                lease,
            ));
        }

        // Disc-based tracks (CD audio or game-disc CD audio).
        let StreamCoordinate::Track(position) = coordinate else {
            return Err(Error::NotFound);
        };
        let lease = access(source_id, None);
        self.recheck_stream(actor, lease)?;
        if !self.modules.supports_listening(&item.domain.module)
            || self.modules.inspect(&item.domain).is_err()
        {
            return Err(Error::Unavailable(
                "The original disc audio layout is unsupported".into(),
            ));
        }
        let selection = self.detect_music_selection(item.collection_id, source_id)?;
        // Validate track position against recorded layout observations (zero payload I/O)
        // so nonexistent tracks fail with 404 on both HEAD and GET.
        if item.domain.module.0 == "org.junk.games" {
            let audio = self
                .recorded_game_audio(item.collection_id, source_id)?
                .ok_or(Error::NotFound)?;
            if !audio.tracks.iter().any(|t| t.position == position) {
                return Err(Error::NotFound);
            }
        } else if let Some(collector_modules::music::CdProcessingResult::Layout {
            tracks, ..
        }) = self.recorded_music_layout(item.collection_id, source_id)?
        {
            if !tracks
                .iter()
                .any(|t| t.kind == CdTrackKind::Audio && u16::from(t.position) == position)
            {
                return Err(Error::NotFound);
            }
        } else {
            // Preserve-only ("Save originals only") discs have no recorded layout yet;
            // inspect only the tiny CUE/TOC header to verify the track exists.
            let package = collector_modules::PackageAccess {
                collection_id: item.collection_id,
                scope,
            };
            let host = crate::derivatives::ConversionHost::for_read(
                self.processing.as_ref(),
                package,
                checkpoint,
            );
            let pcm = collector_modules::music::open_conversion_pcm_selection(
                &host, package, &selection,
            )?;
            if !pcm.tracks.iter().any(|t| t.position == position) {
                return Err(Error::NotFound);
            }
        }
        let key = CacheKey::new(
            &fingerprint,
            CacheCoordinate::DiscTrack {
                position,
                anchor_file_index: selection.anchor_file_index,
            },
            cache_codec,
        )?;
        let service = self.clone();
        let actor = actor.clone();
        let collection_id = item.collection_id;
        let source_opener = MusicStreamSource::Pcm(Box::new(move |cp| {
            cp()?;
            service.recheck_stream(&actor, lease)?;
            let package = collector_modules::PackageAccess {
                collection_id,
                scope,
            };
            let host = crate::derivatives::ConversionHost::for_read(
                service.processing.as_ref(),
                package,
                cp,
            );
            let pcm = collector_modules::music::open_conversion_pcm_selection(
                &host, package, &selection,
            )?;
            let track = pcm
                .tracks
                .iter()
                .find(|t| t.position == position)
                .ok_or(Error::NotFound)?;
            let reader = junk_libs_pcm::CdReader(pcm.reader);
            Ok(StreamPcmWindow {
                reader: Box::new(reader),
                start_frame: track.start_frame,
                frame_count: track.frame_count,
            })
        }));
        Ok((
            MusicStreamPlan::Convert {
                key,
                codec: cache_codec,
                source: source_opener,
            },
            lease,
        ))
    }
}

fn pcm_offset(ms: u32, rate: u32) -> u64 {
    u64::from(ms) * u64::from(rate) / 1000
}
