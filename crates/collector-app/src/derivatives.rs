//! Music track availability, disc coverage, and conversion scratch/validation
//! types. Saved archive extra formats are replaced by the conversion cache;
//! `ConversionValidation` remains so historical `evidence/` archive records
//! continue to validate during reindex and recovery.
use std::io::{Read, Seek, Write};

use crate::CollectionService;
use collector_core::{
    ByteLength, CaptureId, CollectionBinding, CollectionId, ConversionRecipe, ConversionSettings,
    ConversionTrack, Digest, Error, JobId, PackageScope, PcmFrame, PcmSampleFormat,
    RepresentationId, Result, SourceFingerprint,
};
use serde::{Deserialize, Serialize};

pub use collector_api_types::{
    MusicAlbumSelection, MusicTrackAvailability, MusicTrackAvailabilityState,
};

/// Opaque scratch handle; adapters never see archive paths.
pub trait ConversionScratch: Read + Write + Seek + Send {
    fn discard_partial(&mut self) -> std::io::Result<()>;
}

impl ConversionScratch for std::io::Cursor<Vec<u8>> {
    fn discard_partial(&mut self) -> std::io::Result<()> {
        self.get_mut().clear();
        self.set_position(0);
        Ok(())
    }
}

/// Validation envelope stored in historical derivative `evidence/` records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversionValidation {
    pub media_type: String,
    pub bytes: ByteLength,
    pub digest: Digest,
    pub decoded_format: PcmSampleFormat,
    pub decoded_frames: u64,
    pub lossless_pcm_equal: bool,
    /// Opus pre-skip in its fixed 48-kHz decoded-frame coordinate space.
    pub encoder_delay_frames: u32,
    /// End padding derived from the final Ogg granule position.
    pub end_padding_frames: u32,
}

impl ConversionValidation {
    pub fn validate_recipe(&self, recipe: &ConversionRecipe) -> Result<()> {
        recipe.validate()?;
        let frames: u64 = recipe
            .tracks
            .iter()
            .try_fold(0_u64, |acc, track| acc.checked_add(track.length.0))
            .ok_or_else(|| Error::Invalid("conversion frame total overflow".into()))?;
        let valid = match recipe.settings {
            ConversionSettings::Flac { .. } => {
                self.media_type == "audio/flac"
                    && self.lossless_pcm_equal
                    && self.decoded_frames == frames
                    && self.encoder_delay_frames == 0
                    && self.end_padding_frames == 0
            }
            ConversionSettings::Opus { .. } => {
                self.media_type == "audio/ogg; codecs=opus"
                    && !self.lossless_pcm_equal
                    && self.decoded_frames
                        == frames
                            .checked_mul(160)
                            .and_then(|v| v.checked_add(146))
                            .map(|v| v / 147)
                            .unwrap_or(0)
            }
        };
        if !valid
            || self.bytes.0 == 0
            || self.bytes.0 > 8 * 1024 * 1024 * 1024
            || self.digest.algorithm != collector_core::HashAlgorithm::Sha256
            || self.decoded_format != recipe.output_format
        {
            return Err(Error::Invalid(
                "conversion validation disagrees with frozen recipe".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MusicAlbumCoverage {
    pub release_id: Option<String>,
    pub release_title: Option<String>,
    pub media: Vec<MusicMediumCoverage>,
    pub sources: Vec<MusicDiscSourceCoverage>,
    /// Whether the default whole-album ZIP download (FLAC for raw/lossless
    /// sources, tagged originals for lossy sources) is ready for this actor.
    #[serde(default)]
    pub album_zip_available: bool,
    /// True when every track in the default album ZIP exports as lossless FLAC.
    #[serde(default)]
    pub album_zip_all_lossless: bool,
    /// True when every track in the album can be exported on demand as tagged Opus.
    #[serde(default)]
    pub album_opus_available: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MusicMediumCoverage {
    pub position: u16,
    pub track_count: usize,
    pub registered_disc_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MusicDiscSourceCoverage {
    pub capture_id: CaptureId,
    pub captured_at: chrono::DateTime<chrono::Utc>,
    pub source_representation_id: RepresentationId,
    pub file_label: String,
    pub file_count: usize,
    pub recorded_disc_id: Option<String>,
    /// MusicBrainz TOC argument, present only for a current complete layout whose
    /// ID is absent from the effective release. Opening a link does not submit an edit.
    pub musicbrainz_submission_toc: Option<String>,
    pub track_count: Option<usize>,
    pub assigned_medium_position: Option<u16>,
    pub medium_position: Option<u16>,
    pub match_state: MusicDiscMatchState,
    pub audio_verification: Option<collector_modules::music::AudioVerificationStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MusicDiscMatchState {
    NoRelease,
    NoLayout,
    DiscIdMatched,
    CuratorAssigned,
    SingleMedium,
    NeedsAssignment,
    DiscIdNotListed,
    AmbiguousDiscId,
    AssignmentConflictsWithDiscId,
    TrackLayoutMismatch,
}

pub(super) struct ConversionHost<'a> {
    port: &'a dyn crate::ProcessingPort,
    access: collector_modules::PackageAccess,
    read_checkpoint: Option<&'a dyn Fn() -> Result<()>>,
}

impl<'a> ConversionHost<'a> {
    pub(super) fn for_read(
        port: &'a dyn crate::ProcessingPort,
        access: collector_modules::PackageAccess,
        checkpoint: &'a dyn Fn() -> Result<()>,
    ) -> Self {
        Self {
            port,
            access,
            read_checkpoint: Some(checkpoint),
        }
    }
}

impl collector_modules::ModuleHost for ConversionHost<'_> {
    fn checkpoint(&self) -> collector_modules::ModuleResult<()> {
        if let Some(checkpoint) = self.read_checkpoint {
            checkpoint().map_err(crate::processing_module_error)?;
        }
        Ok(())
    }
    fn package_inventory(
        &self,
        access: collector_modules::PackageAccess,
    ) -> collector_modules::ModuleResult<collector_core::PackageInventory> {
        if access != self.access {
            return Err(collector_modules::ModuleError::AccessDenied);
        }
        self.port
            .package_inventory(access.collection_id, access.scope)
            .map_err(crate::processing_module_error)
    }
    fn package_file(
        &self,
        access: collector_modules::PackageAccess,
        id: collector_core::PackageFileId,
    ) -> collector_modules::ModuleResult<Box<dyn collector_modules::RepresentationReader>> {
        self.checkpoint()?;
        if access != self.access {
            return Err(collector_modules::ModuleError::AccessDenied);
        }
        Ok(Box::new(
            self.port
                .package_file(access.collection_id, access.scope, id)
                .map_err(crate::processing_module_error)?,
        ))
    }
    fn representation_access(
        &self,
        id: RepresentationId,
    ) -> collector_modules::ModuleResult<collector_modules::PackageAccess> {
        if self.access.scope != PackageScope::Representation(id) {
            return Err(collector_modules::ModuleError::AccessDenied);
        }
        Ok(self.access)
    }
    fn submit_job(
        &self,
        _: collector_modules::JobSubmission,
    ) -> collector_modules::ModuleResult<JobId> {
        Err(collector_modules::ModuleError::AccessDenied)
    }
}

impl CollectionService {
    /// Viewer-safe track availability, in track order.
    pub fn music_track_availability(
        &self,
        actor: &crate::Principal,
        item_id: collector_core::ItemId,
    ) -> Result<Vec<MusicTrackAvailability>> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, crate::Action::Browse)?;
        self.music_track_availability_for_item(actor.user_id, &item)
    }

    /// Native browsing resolves only committed observations without opening payloads.
    pub fn recorded_music_track_availability(
        &self,
        actor: &crate::Principal,
        item_id: collector_core::ItemId,
    ) -> Result<Vec<MusicTrackAvailability>> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, crate::Action::Browse)?;
        self.music_track_availability_recorded(actor.user_id, &item)
    }

    pub fn music_album_coverage(
        &self,
        actor: &crate::Principal,
        item_id: collector_core::ItemId,
    ) -> Result<MusicAlbumCoverage> {
        let mut coverage = self.music_album_coverage_without_exports(actor, item_id)?;
        let item = self.reader.item(item_id)?;
        let readiness = self.album_export_readiness(actor, &item, &coverage)?;
        coverage.album_zip_available = readiness.default_zip_available;
        coverage.album_zip_all_lossless = readiness.all_lossless;
        coverage.album_opus_available = readiness.opus_available;
        Ok(coverage)
    }

    pub(crate) fn music_album_coverage_without_exports(
        &self,
        actor: &crate::Principal,
        item_id: collector_core::ItemId,
    ) -> Result<MusicAlbumCoverage> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, crate::Action::Browse)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let release = if item.domain.module.0 == "org.junk.music"
            && self.modules.has_module(&item.domain.module)
            && self.modules.inspect(&item.domain).is_ok()
        {
            self.effective_music_release(&item)?
        } else {
            None
        };
        let submission_release = release
            .as_ref()
            .map(|release| self.music_release_submission_observation(&item, release))
            .transpose()?;
        let assignments = self.music_disc_assignments(&item)?;
        let mut sources = Vec::new();
        for capture in item
            .captures
            .iter()
            .filter(|capture| capture.association.item_id == Some(item.id))
        {
            for source in capture.representations.iter().filter(|representation| {
                representation.role == collector_core::RepresentationRole::PreservationMaster
            }) {
                let layout = self.recorded_music_layout(item.collection_id, source.id)?;
                let submission_toc =
                    musicbrainz_submission_toc(layout.as_ref(), submission_release.as_ref());
                let game_audio = if item.domain.module.0 == "org.junk.games" {
                    self.recorded_game_audio(item.collection_id, source.id)?
                } else {
                    None
                };
                let (disc_id, positions) = if let Some(audio) = game_audio {
                    (
                        None,
                        Some(
                            audio
                                .tracks
                                .into_iter()
                                .map(|t| t.position)
                                .collect::<Vec<_>>(),
                        ),
                    )
                } else {
                    match layout {
                        Some(collector_modules::music::CdProcessingResult::Layout {
                            tracks,
                            disc_ids,
                            ..
                        }) => (
                            disc_ids.map(|ids| ids.musicbrainz),
                            Some(
                                tracks
                                    .iter()
                                    .map(|track| u16::from(track.position))
                                    .collect::<Vec<_>>(),
                            ),
                        ),
                        _ => (None, None),
                    }
                };
                let assignment = assignments.iter().find(|value| {
                    value.source_representation_id == source.id
                        && release
                            .as_ref()
                            .is_some_and(|release| value.release_id == release.release_id)
                });
                let (medium, match_state) = resolve_music_medium(
                    release.as_ref(),
                    disc_id.as_deref(),
                    assignment,
                    positions.as_deref(),
                );
                let audio_verification = match self.latest_music_result(
                    item.collection_id,
                    source.id,
                    collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                )? {
                    Some((
                        _,
                        collector_modules::music::CdProcessingResult::AudioVerification {
                            verification,
                        },
                    )) => Some(verification.status),
                    _ => None,
                };
                sources.push(MusicDiscSourceCoverage {
                    capture_id: capture.id,
                    captured_at: capture.created_at,
                    source_representation_id: source.id,
                    file_label: if item.domain.module.0 == "org.junk.games" {
                        "Game disc original".into()
                    } else {
                        source
                            .files
                            .first()
                            .map(|file| file.name.clone())
                            .unwrap_or_else(|| "Original files".into())
                    },
                    file_count: source.files.len(),
                    recorded_disc_id: disc_id,
                    musicbrainz_submission_toc: submission_toc,
                    track_count: positions.as_ref().map(Vec::len),
                    assigned_medium_position: assignment.map(|value| value.medium_position),
                    medium_position: medium.map(|value| value.position),
                    match_state,
                    audio_verification,
                });
            }
        }
        Ok(MusicAlbumCoverage {
            release_id: release.as_ref().map(|value| value.release_id.clone()),
            release_title: release.as_ref().map(|value| value.title.clone()),
            media: release
                .as_ref()
                .map(|value| {
                    value
                        .media
                        .iter()
                        .map(|medium| MusicMediumCoverage {
                            position: medium.position,
                            track_count: medium.tracks.len(),
                            registered_disc_ids: medium.disc_ids.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            sources,
            album_zip_available: false,
            album_zip_all_lossless: false,
            album_opus_available: false,
        })
    }

    pub(super) fn latest_music_result(
        &self,
        collection_id: CollectionId,
        source: RepresentationId,
        operation: &str,
    ) -> Result<
        Option<(
            collector_core::ObservationId,
            collector_modules::music::CdProcessingResult,
        )>,
    > {
        let scope = PackageScope::Representation(source);
        let fingerprint = match self.processing.recorded_source(collection_id, scope) {
            Ok(value) => value,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        newest_music_result(operation, &fingerprint, |after| {
            self.processing.observations(&crate::ProcessingQuery {
                collection_id,
                source: scope,
                source_fingerprint: fingerprint.clone(),
                operation: Some(collector_core::OperationId::new(operation)?),
                after,
                limit: 200,
            })
        })
    }

    pub(super) fn recorded_music_layout(
        &self,
        collection_id: CollectionId,
        source: RepresentationId,
    ) -> Result<Option<collector_modules::music::CdProcessingResult>> {
        for operation in [
            collector_modules::music::CD_STRUCTURE_OPERATION,
            "org.junk.music.import-analysis",
        ] {
            if let Some((_, layout @ collector_modules::music::CdProcessingResult::Layout { .. })) =
                self.latest_music_result(collection_id, source, operation)?
            {
                return Ok(Some(layout));
            }
        }
        Ok(None)
    }

    pub(super) fn music_track_availability_for_item(
        &self,
        user_id: collector_core::UserId,
        item: &collector_core::Item,
    ) -> Result<Vec<MusicTrackAvailability>> {
        self.music_track_rows(user_id, item, false)
    }

    pub(super) fn music_track_availability_recorded(
        &self,
        user_id: collector_core::UserId,
        item: &collector_core::Item,
    ) -> Result<Vec<MusicTrackAvailability>> {
        self.music_track_rows(user_id, item, true)
    }

    fn music_track_rows(
        &self,
        user_id: collector_core::UserId,
        item: &collector_core::Item,
        recorded_only: bool,
    ) -> Result<Vec<MusicTrackAvailability>> {
        let item_id = item.id;
        let role = self.visible_role(user_id, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let music_owner = item.domain.module.0 == "org.junk.music";
        let game_owner = item.domain.module.0 == "org.junk.games";
        let readable_music_schema = music_owner
            && self.modules.has_module(&item.domain.module)
            && self.modules.inspect(&item.domain).is_ok();
        let titles = item
            .domain
            .payload
            .parse::<collector_modules::music::MusicItemData>()
            .ok()
            .filter(|_| readable_music_schema)
            .map(|music| music.tracks)
            .unwrap_or_default();
        let manual_title_for = |position: u16| crate::manual_music_track_title(&titles, position);
        let release = if readable_music_schema {
            self.effective_music_release(item)?
        } else {
            None
        };
        let assignments = self.music_disc_assignments(item)?;
        let unscoped_manual_titles = item.captures.len() == 1;
        let mut rows = Vec::new();
        for capture in item
            .captures
            .iter()
            .filter(|capture| capture.association.item_id == Some(item_id))
        {
            for source in capture.representations.iter().filter(|representation| {
                matches!(
                    representation.role,
                    collector_core::RepresentationRole::PreservationMaster
                )
            }) {
                if let Some(manifest) = self.recorded_file_tracks(item.collection_id, source.id)? {
                    rows.extend(
                        self.file_track_rows(item, capture, source, manifest, user_id, true)?,
                    );
                    continue;
                }
                let mut tracks = Vec::<ConversionTrack>::new();
                let mut source_readable = false;
                if game_owner
                    && let Some(manifest) =
                        self.recorded_game_audio(item.collection_id, source.id)?
                {
                    tracks.extend(manifest.tracks.into_iter().map(|track| ConversionTrack {
                        position: track.position,
                        start: PcmFrame(track.start_frame),
                        length: PcmFrame(track.frame_count),
                    }));
                    source_readable = self.modules.supports_listening(&item.domain.module)
                        && self.modules.inspect(&item.domain).is_ok();
                }
                if !recorded_only
                    && readable_music_schema
                    && let Ok(selection) =
                        self.detect_music_selection(capture.collection_id, source.id)
                {
                    let host = ConversionHost {
                        port: self.processing.as_ref(),
                        access: collector_modules::PackageAccess {
                            collection_id: capture.collection_id,
                            scope: PackageScope::Representation(source.id),
                        },
                        read_checkpoint: None,
                    };
                    if let Ok(pcm) = collector_modules::music::open_conversion_pcm_selection(
                        &host,
                        host.access,
                        &selection,
                    ) {
                        source_readable = true;
                        tracks.extend(pcm.tracks.into_iter().map(|track| ConversionTrack {
                            position: track.position,
                            start: PcmFrame(track.start_frame),
                            length: PcmFrame(track.frame_count),
                        }));
                    }
                }
                if recorded_only
                    && let Some(collector_modules::music::CdProcessingResult::Layout {
                        tracks: layout,
                        limitations,
                        ..
                    }) = self.recorded_music_layout(item.collection_id, source.id)?
                {
                    source_readable = readable_music_schema
                        && collector_modules::music::redumper_rip_error_limitation(&limitations)
                            .is_none()
                        && self
                            .detect_music_selection(item.collection_id, source.id)
                            .is_ok();
                    for track in layout
                        .into_iter()
                        .filter(|t| t.kind == collector_core::CdTrackKind::Audio)
                    {
                        if let (Some(start), Some(length)) = (track.pcm_start, track.pcm_length) {
                            tracks.push(ConversionTrack {
                                position: u16::from(track.position),
                                start,
                                length,
                            });
                        }
                    }
                }
                tracks.sort_by_key(|track| track.position);
                tracks.dedup_by_key(|track| track.position);
                let disc_id = if release.is_some() {
                    match self.recorded_music_layout(capture.collection_id, source.id)? {
                        Some(collector_modules::music::CdProcessingResult::Layout {
                            disc_ids: Some(ids),
                            ..
                        }) => Some(ids.musicbrainz),
                        _ => None,
                    }
                } else {
                    None
                };
                let assignment = assignments.iter().find(|value| {
                    value.source_representation_id == source.id
                        && release
                            .as_ref()
                            .is_some_and(|release| value.release_id == release.release_id)
                });
                let positions = tracks
                    .iter()
                    .map(|track| track.position)
                    .collect::<Vec<_>>();
                let medium = resolve_music_medium(
                    release.as_ref(),
                    disc_id.as_deref(),
                    assignment,
                    Some(&positions),
                )
                .0;
                let can_stream = source_readable
                    && (role != collector_core::Role::Viewer
                        || source
                            .files
                            .iter()
                            .all(|f| f.visibility == collector_core::Visibility::Shared));
                for track in tracks {
                    let named_track = medium.and_then(|medium| {
                        medium
                            .tracks
                            .iter()
                            .find(|named| named.position == track.position)
                    });
                    let credits = named_track
                        .map(|named| crate::service_items::music_credits_to_api(&named.credits))
                        .unwrap_or_default();
                    let reason = if can_stream {
                        "Converts on demand via the conversion cache."
                    } else if !source_readable {
                        "These files' layout or their collection type is unavailable."
                    } else {
                        "Original disc files are restricted to curators."
                    };
                    rows.push(MusicTrackAvailability {
                        can_stream_original: can_stream,
                        is_disc_track: true,
                        can_export_flac: can_stream,
                        album_selection: collector_api_types::MusicAlbumSelection::Included,
                        display_position: None,
                        audio_format: None,
                        capture_id: capture.id,
                        source_label: if game_owner {
                            "Game disc original".into()
                        } else {
                            source
                                .files
                                .first()
                                .map(|f| f.name.clone())
                                .unwrap_or_else(|| "Original".into())
                        },
                        disc_position: medium.map(|m| m.position),
                        source_representation_id: source.id,
                        track_position: track.position,
                        start_frame: track.start,
                        frame_count: track.length,
                        title: unscoped_manual_titles
                            .then(|| manual_title_for(track.position))
                            .flatten()
                            .or_else(|| named_track.map(|named| named.title.clone()))
                            .unwrap_or_else(|| format!("Track {:02}", track.position)),
                        artist: named_track.and_then(|named| named.artist_credit.clone()),
                        credits,
                        state: MusicTrackAvailabilityState::Unavailable {
                            reason: reason.into(),
                        },
                    });
                }
            }
        }
        let edits = self.listening_track_overrides(item)?;
        for row in &mut rows {
            if let Some(edit) = edits.iter().find(|e| {
                e.source_representation_id == row.source_representation_id
                    && e.track_position == row.track_position
            }) {
                if let Some(title) = &edit.title {
                    row.title = title.clone();
                }
                if edit.disc_position.is_some() {
                    row.disc_position = edit.disc_position;
                }
                if edit.display_position.is_some() {
                    row.display_position = edit.display_position;
                }
                if edit.album_selected == Some(false) {
                    row.album_selection = collector_api_types::MusicAlbumSelection::Excluded;
                }
            }
        }
        rows.sort_by_key(|row| {
            (
                row.capture_id,
                row.source_representation_id,
                row.track_position,
            )
        });
        if music_owner {
            self.merge_discogs_track_credits(item, &mut rows)?;
        }
        Ok(rows)
    }

    fn merge_discogs_track_credits(
        &self,
        item: &collector_core::Item,
        rows: &mut [MusicTrackAvailability],
    ) -> Result<()> {
        let ctx = self.adopted_music_context(item, None)?;
        let Some(discogs) = ctx.discogs else {
            return Ok(());
        };
        if discogs.tracks.is_empty() {
            return Ok(());
        }
        let mut slots = std::collections::BTreeSet::<(u16, u16)>::new();
        for row in rows.iter() {
            if row.album_selection == collector_api_types::MusicAlbumSelection::Included {
                slots.insert((
                    row.disc_position.unwrap_or(1),
                    row.display_position.unwrap_or(row.track_position),
                ));
            }
        }
        if slots.len() != discogs.tracks.len() {
            return Ok(());
        }
        let slot_index: std::collections::BTreeMap<(u16, u16), usize> = slots
            .into_iter()
            .enumerate()
            .map(|(idx, slot)| (slot, idx))
            .collect();
        for row in rows.iter_mut() {
            if row.album_selection != collector_api_types::MusicAlbumSelection::Included {
                continue;
            }
            let slot = (
                row.disc_position.unwrap_or(1),
                row.display_position.unwrap_or(row.track_position),
            );
            let Some(&idx) = slot_index.get(&slot) else {
                continue;
            };
            let dtrack = &discogs.tracks[idx];
            if dtrack.credits.is_empty() {
                continue;
            }
            let mut seen: std::collections::BTreeSet<(String, String, String)> = row
                .credits
                .iter()
                .map(|c| {
                    (
                        c.role.clone(),
                        crate::normalized_music_search(&c.name),
                        c.detail.as_deref().unwrap_or("").to_ascii_lowercase(),
                    )
                })
                .collect();
            for credit in crate::service_items::music_credits_to_api(&dtrack.credits) {
                if seen.insert((
                    credit.role.clone(),
                    crate::normalized_music_search(&credit.name),
                    credit.detail.as_deref().unwrap_or("").to_ascii_lowercase(),
                )) {
                    row.credits.push(credit);
                }
            }
        }
        Ok(())
    }

    pub(super) fn detect_music_selection(
        &self,
        collection_id: CollectionId,
        source: RepresentationId,
    ) -> Result<collector_modules::music::AudioPackageSelection> {
        let collection = self.reader.collection(collection_id)?;
        if matches!(collection.binding,CollectionBinding::Assigned{ref module} if module.0=="org.junk.games")
        {
            let audio = self
                .recorded_game_audio(collection_id, source)?
                .ok_or_else(|| {
                    Error::Invalid("Check this import's CD audio before playing.".into())
                })?;
            return Ok(collector_modules::music::AudioPackageSelection {
                package_kind: collector_modules::music::AudioPackageKind::CueAudio,
                anchor_file_index: audio.anchor_file_index,
            });
        }
        if self.recorded_file_tracks(collection_id, source)?.is_some() {
            return Ok(collector_modules::music::AudioPackageSelection {
                package_kind: collector_modules::music::AudioPackageKind::FileAudio,
                anchor_file_index: 0,
            });
        }
        let inventory = self
            .processing
            .package_inventory(collection_id, PackageScope::Representation(source))?;
        let source_fingerprint = self
            .processing
            .recorded_source(collection_id, PackageScope::Representation(source))?;
        let observations = self.processing.observations(&crate::ProcessingQuery {
            collection_id,
            source: PackageScope::Representation(source),
            source_fingerprint,
            operation: Some(collector_core::OperationId::new(
                "org.junk.music.import-analysis",
            )?),
            after: None,
            limit: 1,
        })?;
        if let Some(selection) = observations
            .items
            .first()
            .and_then(|observation| {
                observation
                    .typed_result
                    .payload
                    .parse::<collector_modules::music::MusicImportAnalysisOutput>()
                    .ok()
            })
            .and_then(|output| output.selection)
        {
            return Ok(selection);
        }
        collector_modules::music::detect_package(&inventory).map_err(Into::into)
    }
}

pub(crate) fn newest_music_result(
    operation: &str,
    fingerprint: &SourceFingerprint,
    mut page: impl FnMut(
        Option<collector_core::ObservationId>,
    ) -> Result<collector_core::Page<collector_core::ProcessingObservation>>,
) -> Result<
    Option<(
        collector_core::ObservationId,
        collector_modules::music::CdProcessingResult,
    )>,
> {
    use collector_modules::music::CdProcessingResult;
    let mut newest = None;
    let mut after = None;
    loop {
        let observations = page(after)?;
        for observation in &observations.items {
            if observation.source_fingerprint != *fingerprint {
                continue;
            }
            let result = if operation == "org.junk.music.import-analysis" {
                observation
                    .typed_result
                    .payload
                    .parse::<collector_modules::music::MusicImportAnalysisOutput>()
                    .ok()
                    .and_then(|output| {
                        output
                            .observations
                            .iter()
                            .find_map(|value| value.parse::<CdProcessingResult>().ok())
                    })
            } else {
                observation
                    .typed_result
                    .payload
                    .parse::<CdProcessingResult>()
                    .ok()
            };
            if let Some(result) = result {
                let key = (observation.created_at, observation.id);
                if newest.as_ref().is_none_or(|(current, _)| key > *current) {
                    newest = Some((key, result));
                }
            }
        }
        if observations.next_cursor.is_none() {
            return Ok(newest.map(|((_, id), result)| (id, result)));
        }
        after = observations.items.last().map(|value| value.id);
    }
}

fn musicbrainz_submission_toc(
    layout: Option<&collector_modules::music::CdProcessingResult>,
    release: Option<&collector_modules::music::MusicBrainzReleaseObservation>,
) -> Option<String> {
    let release = release?;
    if release.status.as_deref() == Some("Pseudo-Release") {
        return None;
    }
    let collector_modules::music::CdProcessingResult::Layout {
        tracks,
        disc_ids: Some(ids),
        ..
    } = layout?
    else {
        return None;
    };
    if release.disc_ids.contains(&ids.musicbrainz)
        || release
            .media
            .iter()
            .any(|medium| medium.disc_ids.contains(&ids.musicbrainz))
    {
        return None;
    }
    if collector_modules::music::calculate_cd_ids(tracks)
        .ok()?
        .musicbrainz
        != ids.musicbrainz
    {
        return None;
    }
    let toc = collector_modules::music::recorded_cd_toc(tracks).ok()?;
    Some(
        [
            u32::from(toc.first_track),
            u32::from(toc.last_track),
            toc.leadout_sector,
        ]
        .into_iter()
        .chain(toc.track_offsets)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(" "),
    )
}

pub(crate) fn resolve_music_medium<'a>(
    release: Option<&'a collector_modules::music::MusicBrainzReleaseObservation>,
    disc_id: Option<&str>,
    assignment: Option<&collector_modules::music::MusicDiscAssignment>,
    positions: Option<&[u16]>,
) -> (
    Option<&'a collector_modules::music::MusicBrainzMediumObservation>,
    MusicDiscMatchState,
) {
    let Some(release) = release else {
        return (None, MusicDiscMatchState::NoRelease);
    };
    let Some(positions) = positions.filter(|positions| !positions.is_empty()) else {
        return (None, MusicDiscMatchState::NoLayout);
    };
    let (medium, state) = if let Some(assignment) = assignment {
        let Some(medium) = release
            .media
            .iter()
            .find(|medium| medium.position == assignment.medium_position)
        else {
            return (None, MusicDiscMatchState::NeedsAssignment);
        };
        if disc_id.is_some_and(|id| {
            !medium.disc_ids.iter().any(|value| value == id)
                && release
                    .media
                    .iter()
                    .any(|other| other.disc_ids.iter().any(|value| value == id))
        }) {
            return (None, MusicDiscMatchState::AssignmentConflictsWithDiscId);
        }
        (medium, MusicDiscMatchState::CuratorAssigned)
    } else if let Some(id) = disc_id {
        let mut matches = release
            .media
            .iter()
            .filter(|medium| medium.disc_ids.iter().any(|value| value == id));
        if let Some(medium) = matches.next() {
            if matches.next().is_some() {
                return (None, MusicDiscMatchState::AmbiguousDiscId);
            }
            (medium, MusicDiscMatchState::DiscIdMatched)
        } else if release.media.len() == 1 {
            (&release.media[0], MusicDiscMatchState::SingleMedium)
        } else {
            return (None, MusicDiscMatchState::DiscIdNotListed);
        }
    } else if release.media.len() == 1 {
        (&release.media[0], MusicDiscMatchState::SingleMedium)
    } else {
        return (None, MusicDiscMatchState::NeedsAssignment);
    };
    if medium.tracks.len() != positions.len()
        || positions.iter().any(|position| {
            !medium
                .tracks
                .iter()
                .any(|track| track.position == *position)
        })
    {
        return (None, MusicDiscMatchState::TrackLayoutMismatch);
    }
    (Some(medium), state)
}
