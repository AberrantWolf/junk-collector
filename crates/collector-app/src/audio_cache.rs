//! Policy, settings, and deterministic cache keys for the conversion cache.
use crate::*;
use sha2::{Digest as _, Sha256};

/// Default directory name inside `state/` for the conversion cache.
/// Backups explicitly exclude `state/{DEFAULT_AUDIO_CACHE_DIR}`.
pub const DEFAULT_AUDIO_CACHE_DIR: &str = "audio-cache";

/// Default maximum size of the conversion cache (5 GiB).
pub const DEFAULT_AUDIO_CACHE_MAX_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Maximum configurable cache limit (fits in signed 64-bit SQLite integers).
pub const MAX_AUDIO_CACHE_MAX_BYTES: u64 = i64::MAX as u64;

/// Default number of upcoming tracks to pre-convert behind foreground work.
pub const DEFAULT_TRACKS_AHEAD: u8 = 2;

/// Upper bound for tracks-ahead pre-conversion.
pub const MAX_TRACKS_AHEAD: u8 = 20;

/// Configured cache defaults (from `collector.toml`) or effective policy values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AudioCachePolicy {
    /// Maximum bytes allowed in the conversion cache. `0` disables the cache.
    pub max_bytes: u64,
    /// Number of upcoming tracks to pre-convert in the background. `0` disables
    /// pre-conversion; also has no effect when `max_bytes == 0`.
    pub tracks_ahead: u8,
}

impl Default for AudioCachePolicy {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_AUDIO_CACHE_MAX_BYTES,
            tracks_ahead: DEFAULT_TRACKS_AHEAD,
        }
    }
}

impl AudioCachePolicy {
    pub fn validate(self) -> Result<()> {
        if self.max_bytes > MAX_AUDIO_CACHE_MAX_BYTES {
            return Err(Error::Invalid(
                "Conversion cache size limit is too large".into(),
            ));
        }
        if self.tracks_ahead > MAX_TRACKS_AHEAD {
            return Err(Error::Invalid(format!(
                "Tracks ahead must be between 0 and {MAX_TRACKS_AHEAD}"
            )));
        }
        Ok(())
    }

    pub fn is_enabled(self) -> bool {
        self.max_bytes > 0
    }

    /// Effective tracks-ahead count; always `0` when the cache is disabled.
    pub fn effective_tracks_ahead(self) -> u8 {
        if self.is_enabled() {
            self.tracks_ahead
        } else {
            0
        }
    }
}

/// Versioned runtime conversion cache settings persisted in `private.settings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioCacheSettings {
    pub revision: Revision,
    pub max_bytes: u64,
    pub tracks_ahead: u8,
}

impl AudioCacheSettings {
    pub fn policy(self) -> AudioCachePolicy {
        AudioCachePolicy {
            max_bytes: self.max_bytes,
            tracks_ahead: self.tracks_ahead,
        }
    }
}

/// Command to update conversion cache settings in `Settings → Server`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAudioCacheSettings {
    pub expected_revision: Revision,
    pub max_bytes: u64,
    pub tracks_ahead: u8,
}

impl UpdateAudioCacheSettings {
    pub fn policy(self) -> AudioCachePolicy {
        AudioCachePolicy {
            max_bytes: self.max_bytes,
            tracks_ahead: self.tracks_ahead,
        }
    }
}

/// Runtime snapshot of conversion cache occupancy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AudioCacheStats {
    pub used_bytes: u64,
    pub file_count: u64,
    pub active_conversions: u64,
}

/// Codec + quality recipe stored in the conversion cache (always untagged).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "codec", rename_all = "snake_case", deny_unknown_fields)]
pub enum CacheCodec {
    Flac,
    Opus { bitrate_kbps: u16 },
}

impl CacheCodec {
    pub fn validate(self) -> Result<Self> {
        match self {
            Self::Flac => Ok(self),
            Self::Opus { bitrate_kbps } if (6..=256).contains(&bitrate_kbps) => Ok(self),
            Self::Opus { .. } => Err(Error::Invalid("Opus bitrate must be 6–256 kbps".into())),
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Self::Flac => "audio/flac",
            Self::Opus { .. } => "audio/ogg; codecs=opus",
        }
    }

    pub fn is_lossless(self) -> bool {
        matches!(self, Self::Flac)
    }

    /// Stable recipe identifier encoding format, target bitrate, and FFmpeg
    /// encoding settings version so recipe changes naturally miss stale entries.
    pub fn recipe_tag(self) -> String {
        match self {
            Self::Flac => "ffmpeg-flac-c2-v1".into(),
            Self::Opus { bitrate_kbps } => format!("ffmpeg-opus-vbr-{bitrate_kbps}k-v1"),
        }
    }
}

/// Track or file selector within an original representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum CacheCoordinate {
    Track(u16),
    DiscTrack {
        position: u16,
        anchor_file_index: usize,
    },
    File(usize),
}

/// Safe, fixed-length lowercase SHA-256 hex key identifying one untagged
/// converted track in the cache.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CacheKey(String);

impl TryFrom<String> for CacheKey {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::from_hex(&value)
    }
}

impl From<CacheKey> for String {
    fn from(value: CacheKey) -> Self {
        value.0
    }
}

impl CacheKey {
    /// Compute the deterministic cache key for converting one track/file of a
    /// recorded original with a given untagged recipe.
    pub fn new(
        source_fingerprint: &SourceFingerprint,
        coordinate: CacheCoordinate,
        codec: CacheCodec,
    ) -> Result<Self> {
        codec.validate()?;
        if matches!(
            coordinate,
            CacheCoordinate::Track(0) | CacheCoordinate::DiscTrack { position: 0, .. }
        ) {
            return Err(Error::Invalid("Track numbers start at one".into()));
        }
        let payload = serde_json::to_vec(&(
            "audio-cache-v1",
            source_fingerprint,
            coordinate,
            codec.recipe_tag(),
        ))
        .map_err(|e| Error::Storage(e.to_string()))?;
        let digest = Sha256::digest(&payload);
        Ok(Self(hex::encode(digest)))
    }

    /// Parse a previously generated 64-character lowercase hex cache key.
    pub fn from_hex(value: &str) -> Result<Self> {
        if value.len() == 64
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(Self(value.to_owned()))
        } else {
            Err(Error::Invalid("Invalid conversion cache key".into()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CacheKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Maximum tracks accepted in one stateless `POST /api/v1/music/prepare` call.
pub const MAX_PREPARE_TRACK_TARGETS: usize = 50;

/// Playback quality mode accepted by the stateless prepare-tracks API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreparePlaybackMode {
    HighBandwidth,
    LowBandwidth,
}

/// One track target in a stateless `POST /api/v1/music/prepare` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareTrackTarget {
    pub item_id: ItemId,
    pub source_id: RepresentationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<usize>,
}

/// Stateless one-off request asking the server to pre-convert upcoming tracks
/// into the conversion cache at low priority behind foreground work.
#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareTracksRequest {
    pub mode: PreparePlaybackMode,
    /// Low Bandwidth Opus target in kbps, 6–256. Defaults to 128.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 6, maximum = 256)]
    pub bitrate: Option<u16>,
    /// Ordered upcoming tracks; the server processes at most the configured
    /// `tracks_ahead` count and keeps no per-player state.
    pub tracks: Vec<PrepareTrackTarget>,
}

impl PrepareTracksRequest {
    pub fn resolve_codec(&self) -> Result<StreamCodec> {
        if self.tracks.len() > MAX_PREPARE_TRACK_TARGETS {
            return Err(Error::Invalid(format!(
                "At most {MAX_PREPARE_TRACK_TARGETS} tracks may be requested at once"
            )));
        }
        match (self.mode, self.bitrate) {
            (PreparePlaybackMode::HighBandwidth, None) => Ok(StreamCodec::Flac),
            (PreparePlaybackMode::LowBandwidth, bitrate) => {
                StreamCodec::Opus(bitrate.unwrap_or(128)).validate()
            }
            (PreparePlaybackMode::HighBandwidth, Some(_)) => Err(Error::Invalid(
                "Bitrate is only valid for low-bandwidth playback".into(),
            )),
        }
    }
}

/// Summary returned by `POST /api/v1/music/prepare`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
pub struct PrepareTracksResponse {
    pub accepted: usize,
    pub skipped: usize,
}

impl CollectionService {
    pub fn audio_cache_settings(
        &self,
        actor: &Principal,
        defaults: AudioCachePolicy,
    ) -> Result<AudioCacheSettings> {
        self.require_administrator(actor)?;
        self.audio_cache_policy(defaults)
    }

    pub fn audio_cache_policy(&self, defaults: AudioCachePolicy) -> Result<AudioCacheSettings> {
        defaults.validate()?;
        self.administration.audio_cache_settings(defaults)
    }

    pub fn update_audio_cache_settings(
        &self,
        actor: &Principal,
        defaults: AudioCachePolicy,
        command: UpdateAudioCacheSettings,
        context: &CommandContext,
    ) -> Result<AudioCacheSettings> {
        self.require_administrator(actor)?;
        defaults.validate()?;
        command.policy().validate()?;
        self.execute_command(actor, context, "admin.audio_cache", &command, |effects| {
            effects.save_audio_cache_settings(defaults, &command)
        })
    }

    /// Record an idempotent conversion-cache clear so retrying a lost HTTP
    /// response with the same `Idempotency-Key` never clears newly cached files.
    pub fn clear_audio_cache(
        &self,
        actor: &Principal,
        context: &CommandContext,
        clear_fn: impl FnOnce() -> Result<AudioCacheStats>,
    ) -> Result<AudioCacheStats> {
        self.require_administrator(actor)?;
        self.execute_command(actor, context, "admin.audio_cache.clear", &(), |_| {
            clear_fn()
        })
    }

    /// Compute the deterministic conversion-cache key and media type for a
    /// server-made saved extra format being migrated out of an archive capture
    /// during startup upgrade. Returns `Ok(None)` when the recipe is multi-track,
    /// its source fingerprint no longer matches the current original, or its
    /// track coordinates no longer match the currently selected disc/file layout
    /// (for example after re-analyzing a game disc with a different CUE sheet).
    pub fn migrated_derivative_cache_key(
        &self,
        collection_id: CollectionId,
        source_id: RepresentationId,
        recipe: &ConversionRecipe,
        profile: &ConversionProfile,
    ) -> Result<Option<(CacheKey, &'static str)>> {
        let [track] = recipe.tracks.as_slice() else {
            return Ok(None);
        };
        let current_fp = self
            .processing
            .recorded_source(collection_id, PackageScope::Representation(source_id))?;
        if recipe.source_fingerprint != current_fp {
            return Ok(None);
        }
        let codec = match *profile {
            ConversionProfile::Flac => CacheCodec::Flac,
            ConversionProfile::Opus { bitrate_kbps } => {
                CacheCodec::Opus { bitrate_kbps }.validate()?
            }
        };
        let collection = self.reader.collection(collection_id)?;
        let coordinate =
            if let Some(manifest) = self.recorded_file_tracks(collection_id, source_id)? {
                if !manifest.tracks.iter().any(|t| t.position == track.position) {
                    return Ok(None);
                }
                CacheCoordinate::Track(track.position)
            } else if matches!(
                &collection.binding,
                CollectionBinding::Assigned { module } if module.0 == "org.junk.games"
            ) {
                // If a game capture contains multiple CUE sheets, legacy recipes do
                // not record which CUE anchor produced the saved format; treat as
                // stale so the current CUE layout is encoded fresh on demand.
                let inventory = self
                    .processing
                    .package_inventory(collection_id, PackageScope::Representation(source_id))?;
                let cue_count = inventory
                    .files
                    .iter()
                    .filter(|f| {
                        f.display_name
                            .as_str()
                            .to_ascii_lowercase()
                            .ends_with(".cue")
                    })
                    .count();
                if cue_count > 1 {
                    return Ok(None);
                }
                let Some(audio) = self.recorded_game_audio(collection_id, source_id)? else {
                    return Ok(None);
                };
                let matches_layout = audio.tracks.iter().any(|recorded| {
                    recorded.position == track.position
                        && recorded.start_frame == track.start.0
                        && recorded.frame_count == track.length.0
                });
                if !matches_layout {
                    return Ok(None);
                }
                CacheCoordinate::DiscTrack {
                    position: track.position,
                    anchor_file_index: audio.anchor_file_index,
                }
            } else {
                let selection = self.detect_music_selection(collection_id, source_id)?;
                let package = collector_modules::PackageAccess {
                    collection_id,
                    scope: PackageScope::Representation(source_id),
                };
                let checkpoint = || Ok(());
                let host = crate::derivatives::ConversionHost::for_read(
                    self.processing.as_ref(),
                    package,
                    &checkpoint,
                );
                let pcm = match collector_modules::music::open_conversion_pcm_selection(
                    &host, package, &selection,
                ) {
                    Ok(pcm) => pcm,
                    Err(
                        collector_modules::ModuleError::UnavailableCapability(_)
                        | collector_modules::ModuleError::Invalid(_),
                    ) => return Ok(None),
                    Err(err) => return Err(err.into()),
                };
                let matches_layout = pcm.tracks.iter().any(|recorded| {
                    recorded.position == track.position
                        && recorded.start_frame == track.start.0
                        && recorded.frame_count == track.length.0
                });
                if !matches_layout {
                    return Ok(None);
                }
                CacheCoordinate::DiscTrack {
                    position: track.position,
                    anchor_file_index: selection.anchor_file_index,
                }
            };
        let key = CacheKey::new(&current_fp, coordinate, codec)?;
        Ok(Some((key, codec.media_type())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fingerprint(hex: &str) -> SourceFingerprint {
        let digest = Digest::sha256(hex.as_bytes());
        SourceFingerprint::calculate(
            PackageScope::Representation(RepresentationId(uuid::Uuid::nil())),
            vec![PackageFileFingerprint {
                id: PackageFileId(uuid::Uuid::nil()),
                bytes: ByteLength(1024),
                sha256: digest,
            }],
            None,
            std::collections::BTreeMap::new(),
        )
        .unwrap()
    }

    #[test]
    fn policy_defaults_and_validation() {
        let default = AudioCachePolicy::default();
        assert_eq!(default.max_bytes, 5 * 1024 * 1024 * 1024);
        assert_eq!(default.tracks_ahead, 2);
        assert!(default.is_enabled());
        assert_eq!(default.effective_tracks_ahead(), 2);
        assert!(default.validate().is_ok());

        let disabled = AudioCachePolicy {
            max_bytes: 0,
            tracks_ahead: 5,
        };
        assert!(disabled.validate().is_ok());
        assert!(!disabled.is_enabled());
        assert_eq!(disabled.effective_tracks_ahead(), 0);

        assert!(
            AudioCachePolicy {
                max_bytes: MAX_AUDIO_CACHE_MAX_BYTES + 1,
                tracks_ahead: 0,
            }
            .validate()
            .is_err()
        );
        assert!(
            AudioCachePolicy {
                max_bytes: 1024,
                tracks_ahead: MAX_TRACKS_AHEAD + 1,
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn cache_key_is_deterministic_and_sensitive_to_inputs() {
        let fp1 = sample_fingerprint("aa");
        let fp2 = sample_fingerprint("bb");

        let k1 = CacheKey::new(&fp1, CacheCoordinate::Track(1), CacheCodec::Flac).unwrap();
        let k1_again = CacheKey::new(&fp1, CacheCoordinate::Track(1), CacheCodec::Flac).unwrap();
        assert_eq!(k1, k1_again);
        assert_eq!(k1.as_str().len(), 64);
        assert_eq!(CacheKey::from_hex(k1.as_str()).unwrap(), k1);

        let k_other_fp = CacheKey::new(&fp2, CacheCoordinate::Track(1), CacheCodec::Flac).unwrap();
        let k_other_track =
            CacheKey::new(&fp1, CacheCoordinate::Track(2), CacheCodec::Flac).unwrap();
        let k_file_coord = CacheKey::new(&fp1, CacheCoordinate::File(1), CacheCodec::Flac).unwrap();
        let k_opus_128 = CacheKey::new(
            &fp1,
            CacheCoordinate::Track(1),
            CacheCodec::Opus { bitrate_kbps: 128 },
        )
        .unwrap();
        let k_opus_192 = CacheKey::new(
            &fp1,
            CacheCoordinate::Track(1),
            CacheCodec::Opus { bitrate_kbps: 192 },
        )
        .unwrap();

        for other in [
            &k_other_fp,
            &k_other_track,
            &k_file_coord,
            &k_opus_128,
            &k_opus_192,
        ] {
            assert_ne!(&k1, other);
        }
        assert_ne!(k_opus_128, k_opus_192);

        assert!(CacheKey::new(&fp1, CacheCoordinate::Track(0), CacheCodec::Flac).is_err());
        assert!(
            CacheKey::new(
                &fp1,
                CacheCoordinate::Track(1),
                CacheCodec::Opus { bitrate_kbps: 5 }
            )
            .is_err()
        );
        assert!(
            CacheKey::new(
                &fp1,
                CacheCoordinate::Track(1),
                CacheCodec::Opus { bitrate_kbps: 257 }
            )
            .is_err()
        );
        assert!(CacheKey::from_hex("../escape").is_err());
        assert!(CacheKey::from_hex(&"A".repeat(64)).is_err());
        assert!(serde_json::from_str::<CacheKey>("\"../escape\"").is_err());
    }
}
