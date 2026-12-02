//! Durable, explicit digital album discovery. Provider policy lives here; shared
//! crates own decoding, protocol interpretation and one-to-one comparison.
use crate::*;
use collector_modules::music::*;
use junk_libs_music::{matching::AlbumMatch, provider};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FindDigitalAlbums {
    pub expected_revision: Revision,
    #[serde(default)]
    pub extended: bool,
    #[serde(default)]
    pub refresh: bool,
}
/// Explicit user-reviewed assignment; it makes no fingerprint recognition claim.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DigitalTrackAssignment {
    pub key: String,
    pub medium: u16,
    pub position: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrozenMatchTrack {
    pub name: String,
    pub source: RepresentationId,
    pub file: PackageFileId,
    pub source_position: u16,
    pub frames: u64,
    pub sample_rate: u32,
    pub disc: Option<u16>,
    pub position: Option<u16>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrozenDigitalMatching {
    pub item_id: ItemId,
    pub inventory_revision: Revision,
    pub generation: u64,
    pub metadata_revision: Revision,
    #[serde(default = "default_release_limit")]
    pub release_limit: usize,
    #[serde(default)]
    pub refresh: bool,
    pub sources: Vec<FrozenProcessingJob>,
    pub tracks: Vec<FrozenMatchTrack>,
}
fn default_release_limit() -> usize {
    32
}
impl FrozenDigitalMatching {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.release_limit, 8 | 32)
            || self.sources.is_empty()
            || self.sources.len() > junk_libs_music::MAX_TRACKS
            || self.tracks.is_empty()
            || self.tracks.len() > junk_libs_music::MAX_TRACKS
        {
            return Err(Error::Invalid(
                "choose an album with 1..=256 shared supported digital tracks".into(),
            ));
        }
        for source in &self.sources {
            source.validate()?;
            if source.operation.as_str() != DIGITAL_FINGERPRINT_OPERATION {
                return Err(Error::Conflict);
            }
        }
        let mut keys = BTreeSet::new();
        for t in &self.tracks {
            if !keys.insert((t.source, t.file))
                || t.source_position == 0
                || !self.sources.iter().any(|s| {
                    if s.source != PackageScope::Representation(t.source) {
                        return false;
                    }
                    if let Ok(sel) = s.selection.parse::<DigitalFingerprintSelection>()
                        && sel.cd_package.is_some()
                    {
                        return sel.cd_tracks.iter().any(|target| {
                            target.file_id == t.file && target.track_position == t.source_position
                        });
                    }
                    s.source_fingerprint.files.iter().any(|f| f.id == t.file)
                })
            {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DigitalMatchingResult {
    #[serde(default)]
    pub edition_error: Option<String>,
    #[serde(default)]
    pub can_expand: bool,
    #[serde(default)]
    pub artwork: Vec<MetadataArtworkOption>,
    #[serde(default)]
    pub artwork_error: Option<String>,
    pub matches: Vec<AlbumMatch>,
    pub truncated: bool,
    pub snapshots: BTreeMap<String, SnapshotId>,
    pub tracks: Vec<FrozenMatchTrack>,
    pub fingerprints: Vec<ObservationId>,
    pub inventory_revision: Revision,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct DigitalMatchingView {
    pub stale: bool,
    pub progress: Option<DigitalMatchingProgress>,
    pub result_revision: Option<String>,
    pub job: JobView,
    #[schema(value_type=Object)]
    pub result: Option<serde_json::Value>,
    pub submission_files: Vec<String>,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct DigitalMatchingStatus {
    pub available: bool,
    pub jobs: Vec<DigitalMatchingView>,
}
impl CollectionService {
    pub fn digital_album_matches(
        &self,
        actor: &Principal,
        id: ItemId,
        known_result: Option<&str>,
    ) -> Result<DigitalMatchingStatus> {
        let item = self.reader.item(id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let mut sent_result = false;
        let jobs = self
            .care
            .digital_matching_jobs(actor.user_id, id)?
            .into_iter()
            .map(|j| {
                let stale = match self.jobs.frozen_job_input(j.id, actor.user_id)? {
                    Some(FrozenJobInput::DigitalMatching(f)) => {
                        !self.digital_matching_inputs_current(&item, &f)?
                    }
                    _ => true,
                };
                let checkpoint = self.jobs.digital_checkpoint(j.id, actor.user_id)?;
                let progress = checkpoint
                    .as_ref()
                    .and_then(|v| v.get("progress"))
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| Error::Storage(e.to_string()))?;
                let result = j
                    .result
                    .as_ref()
                    .map(|v| v.get("completion").unwrap_or(v))
                    .filter(|v| v.get("matches").is_some())
                    .or_else(|| {
                        checkpoint
                            .as_ref()
                            .and_then(|v| v.get("result"))
                            .filter(|v| !v.is_null())
                    })
                    .map(present_digital_matching_result);
                let result = if sent_result { None } else { result };
                sent_result |= result.is_some();
                let includes_result = result.is_some();
                let result_revision = result
                    .as_ref()
                    .map(|v| serde_json::to_vec(v).map(|bytes| Digest::sha256(&bytes).hex))
                    .transpose()
                    .map_err(|e| Error::Storage(e.to_string()))?;
                let result = if result_revision
                    .as_deref()
                    .is_some_and(|r| Some(r) == known_result)
                {
                    None
                } else {
                    result
                };
                let submission_files = if includes_result
                    && !stale
                    && j.state == JobState::Completed
                    && self.acoustid_submitter.is_some()
                    && let Some(checkpoint) = &checkpoint
                {
                    crate::digital_pipeline::acoustid_submission_audio(checkpoint)?
                        .into_keys()
                        .collect()
                } else {
                    Vec::new()
                };
                Ok(DigitalMatchingView {
                    stale,
                    progress,
                    result_revision,
                    result,
                    job: j.into(),
                    submission_files,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(DigitalMatchingStatus {
            available: self.streaming_providers.contains_key(ACOUSTID_PROVIDER_ID)
                && self
                    .streaming_providers
                    .contains_key(MUSICBRAINZ_PROVIDER_ID),
            jobs,
        })
    }
    pub(crate) fn digital_matching_inputs_current(
        &self,
        item: &Item,
        frozen: &FrozenDigitalMatching,
    ) -> Result<bool> {
        frozen.validate()?;
        if item.id != frozen.item_id
            || item.deleted
            || item.revision != frozen.inventory_revision
            || item.lifecycle.generation != frozen.generation
        {
            return Ok(false);
        }
        if self
            .processing
            .metadata_authority(item.collection_id, item.id)?
            .map_or(Revision(0), |record| record.revision)
            != frozen.metadata_revision
        {
            return Ok(false);
        }
        let mut seen = std::collections::BTreeSet::new();
        for source in &frozen.sources {
            if !seen.insert(
                serde_json::to_string(&source.source).map_err(|e| Error::Storage(e.to_string()))?,
            ) {
                continue;
            }
            if self
                .processing
                .recorded_source(item.collection_id, source.source)?
                != source.source_fingerprint
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn find_digital_albums(
        &self,
        actor: &Principal,
        id: ItemId,
        command: FindDigitalAlbums,
        context: &CommandContext,
    ) -> Result<JobId> {
        let item = self.reader.item(id)?;
        self.content_write_eligibility(actor, item.collection_id)?;
        self.execute_command(
            actor,
            context,
            "music.match-digital",
            &(id, &command),
            |effects| {
                let item = self.reader.item(id)?;
                self.content_write_eligibility(actor, item.collection_id)?;
                if item.deleted
                    || item.domain.module.0 != "org.junk.music"
                    || item.revision != command.expected_revision
                {
                    return Err(Error::Conflict);
                }
                let job_id =
                    deterministic_job_id(actor.user_id, "music.match-digital", context.key());
                let frozen =
                    self.freeze_digital_matching(actor, &item, command.extended, command.refresh)?;
                effects.enqueue_job(JobSpec {
                    id: job_id,
                    user_id: actor.user_id,
                    collection_id: Some(item.collection_id),
                    item_id: Some(item.id),
                    kind: "digital_album_matching".into(),
                    phase: "queued".into(),
                    total_units: 0,
                    request: serde_json::json!({"item_id":item.id}),
                    frozen_input: Some(FrozenJobInput::DigitalMatching(frozen)),
                })
            },
        )
    }
    fn freeze_digital_matching(
        &self,
        actor: &Principal,
        item: &Item,
        extended: bool,
        refresh: bool,
    ) -> Result<FrozenDigitalMatching> {
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if !self.streaming_providers.contains_key(ACOUSTID_PROVIDER_ID)
            || !self
                .streaming_providers
                .contains_key(MUSICBRAINZ_PROVIDER_ID)
        {
            return Err(Error::Unavailable("Configure providers.acoustid_api_key and providers.musicbrainz_user_agent to identify digital albums".into()));
        }
        let mut sources = Vec::new();
        let mut tracks = Vec::new();
        let mut skipped_rip_error: Option<String> = None;
        for capture in item
            .captures
            .iter()
            .filter(|c| c.association.item_id == Some(item.id))
        {
            for source in capture
                .representations
                .iter()
                .filter(|r| r.role == RepresentationRole::PreservationMaster)
            {
                let Some(manifest) = self.recorded_file_tracks(item.collection_id, source.id)?
                else {
                    let Some(collector_modules::music::CdProcessingResult::Layout {
                        tracks: layout_tracks,
                        limitations,
                        ..
                    }) = self.recorded_music_layout(item.collection_id, source.id)?
                    else {
                        continue;
                    };
                    if let Some(error) =
                        collector_modules::music::redumper_rip_error_limitation(&limitations)
                    {
                        skipped_rip_error.get_or_insert_with(|| error.to_string());
                        continue;
                    }
                    let cd_package = self.detect_music_selection(item.collection_id, source.id)?;
                    if !matches!(
                        cd_package.package_kind,
                        collector_modules::music::AudioPackageKind::Cue
                            | collector_modules::music::AudioPackageKind::Redumper
                    ) {
                        continue;
                    }
                    if source
                        .files
                        .iter()
                        .any(|file| file.visibility != Visibility::Shared)
                    {
                        return Err(Error::Unavailable(
                            "Private audio files can't be sent for identification".into(),
                        ));
                    }
                    let mut cd_targets = Vec::new();
                    for track in layout_tracks
                        .into_iter()
                        .filter(|t| t.kind == collector_core::CdTrackKind::Audio)
                    {
                        let Some(length) = track.pcm_length.filter(|l| l.0 > 0) else {
                            continue;
                        };
                        let pos = u16::from(track.position);
                        let file_id = PackageFileId(deterministic_inventory_uuid(
                            UserId(source.id.0),
                            "cd.track.fingerprint",
                            &pos.to_string(),
                        ));
                        cd_targets.push((pos, file_id));
                        tracks.push(FrozenMatchTrack {
                            name: format!("Track {pos:02}"),
                            source: source.id,
                            file: file_id,
                            source_position: pos,
                            frames: length.0,
                            sample_rate: 44_100,
                            disc: None,
                            position: Some(pos),
                        });
                    }
                    if cd_targets.is_empty() {
                        continue;
                    }
                    let fingerprint = self.processing.recorded_source(
                        item.collection_id,
                        PackageScope::Representation(source.id),
                    )?;
                    let op_version = self
                        .modules
                        .capability_owner(&OperationId::new(DIGITAL_FINGERPRINT_OPERATION)?)?
                        .1;
                    for (pos, file_id) in cd_targets {
                        let selection = RawJson::from_value(serde_json::json!({
                            "cd_package": &cd_package,
                            "cd_tracks": [{"track_position": pos, "file_id": file_id}],
                        }));
                        let computation = Digest::sha256(
                            &serde_json::to_vec(&(
                                &fingerprint,
                                &selection,
                                op_version,
                                crate::digital_pipeline::FINGERPRINT_IDENTITY,
                            ))
                            .map_err(|e| Error::Storage(e.to_string()))?,
                        );
                        let observation_id = ObservationId(deterministic_inventory_uuid(
                            actor.user_id,
                            "digital.fingerprint",
                            &computation.hex,
                        ));
                        sources.push(FrozenProcessingJob {
                            collection_id: item.collection_id,
                            collection_binding: eligibility.binding.clone(),
                            operation: OperationId::new(DIGITAL_FINGERPRINT_OPERATION)?,
                            operation_version: op_version,
                            source: PackageScope::Representation(source.id),
                            source_fingerprint: fingerprint.clone(),
                            snapshot_id: None,
                            observation_id,
                            selection,
                            created_at: self.authentication.now(),
                        });
                    }
                    continue;
                };
                // Ordinals for playback are not source metadata for matching.
                let rows = self.file_track_rows(
                    item,
                    capture,
                    source,
                    manifest.clone(),
                    actor.user_id,
                    false,
                )?;
                let mut files = Vec::new();
                for row in rows
                    .into_iter()
                    .filter(MusicTrackAvailability::primary_playback)
                {
                    use collector_api_types::MusicAlbumSelection;
                    if row.album_selection == MusicAlbumSelection::NeedsReview {
                        return Err(Error::Unavailable("Choose which alternate audio files belong to the album before matching".into()));
                    }
                    if row.album_selection == MusicAlbumSelection::Excluded {
                        continue;
                    }
                    let t = manifest
                        .tracks
                        .iter()
                        .find(|t| t.position == row.track_position)
                        .ok_or(Error::Conflict)?;
                    if source.files[t.file_index].visibility != Visibility::Shared {
                        return Err(Error::Unavailable(
                            "Private audio files can't be sent for identification".into(),
                        ));
                    }
                    files.push(t.file_id);
                    tracks.push(FrozenMatchTrack {
                        name: source.files[t.file_index].name.clone(),
                        source: source.id,
                        file: t.file_id,
                        source_position: t.position,
                        frames: t.audio.decoded_frames.ok_or(Error::Conflict)?,
                        sample_rate: t.audio.sample_rate,
                        disc: row.disc_position,
                        position: row.display_position,
                    });
                }
                if files.is_empty() {
                    continue;
                }
                let fingerprint = self
                    .processing
                    .recorded_source(item.collection_id, PackageScope::Representation(source.id))?;
                for file in files {
                    let track = tracks
                        .iter()
                        .find(|t| t.file == file && t.source == source.id)
                        .ok_or(Error::Conflict)?;
                    let selection = RawJson::from_value(
                        serde_json::json!({"files":[file],"frames":{file.to_string():track.frames}}),
                    );
                    let computation = Digest::sha256(
                        &serde_json::to_vec(&(
                            &fingerprint,
                            &selection,
                            self.modules
                                .capability_owner(&OperationId::new(
                                    DIGITAL_FINGERPRINT_OPERATION,
                                )?)?
                                .1,
                            crate::digital_pipeline::FINGERPRINT_IDENTITY,
                        ))
                        .map_err(|e| Error::Storage(e.to_string()))?,
                    );
                    let observation_id = ObservationId(deterministic_inventory_uuid(
                        actor.user_id,
                        "digital.fingerprint",
                        &computation.hex,
                    ));
                    sources.push(FrozenProcessingJob {
                        collection_id: item.collection_id,
                        collection_binding: eligibility.binding.clone(),
                        operation: OperationId::new(DIGITAL_FINGERPRINT_OPERATION)?,
                        operation_version: self
                            .modules
                            .capability_owner(&OperationId::new(DIGITAL_FINGERPRINT_OPERATION)?)?
                            .1,
                        source: PackageScope::Representation(source.id),
                        source_fingerprint: fingerprint.clone(),
                        snapshot_id: None,
                        observation_id,
                        selection,
                        created_at: self.authentication.now(),
                    });
                }
            }
        }
        if tracks.is_empty()
            && let Some(error) = skipped_rip_error
        {
            return Err(Error::Unavailable(error));
        }
        let metadata_revision = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
            .map_or(Revision(0), |r| r.revision);
        let frozen = FrozenDigitalMatching {
            item_id: item.id,
            inventory_revision: item.revision,
            generation: item.lifecycle.generation,
            metadata_revision,
            release_limit: if extended { 32 } else { 8 },
            refresh,
            sources,
            tracks,
        };
        frozen.validate()?;
        Ok(frozen)
    }
    fn validate_digital_metadata_revision(
        &self,
        item: &Item,
        f: &FrozenDigitalMatching,
    ) -> Result<()> {
        let current = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
            .map_or(Revision(0), |r| r.revision);
        if current != f.metadata_revision {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub(crate) fn validate_reviewed_digital_selection(
        &self,
        item: &Item,
        user: UserId,
        reviewed: &ReviewedDigitalMatch,
    ) -> Result<()> {
        let expected: BTreeSet<_> = reviewed
            .tracks
            .iter()
            .map(|track| (track.source_representation_id, track.track_position))
            .collect();
        let mut current = BTreeSet::new();
        for capture in item
            .captures
            .iter()
            .filter(|capture| capture.association.item_id == Some(item.id))
        {
            for source in capture
                .representations
                .iter()
                .filter(|source| source.role == RepresentationRole::PreservationMaster)
            {
                if let Some(manifest) = self.recorded_file_tracks(item.collection_id, source.id)? {
                    for row in self
                        .file_track_rows(item, capture, source, manifest, user, false)?
                        .into_iter()
                        .filter(MusicTrackAvailability::primary_playback)
                    {
                        match row.album_selection {
                            collector_api_types::MusicAlbumSelection::Excluded => {}
                            collector_api_types::MusicAlbumSelection::NeedsReview => {
                                return Err(Error::Conflict);
                            }
                            _ => {
                                current.insert((source.id, row.track_position));
                            }
                        }
                    }
                } else if let Some(collector_modules::music::CdProcessingResult::Layout {
                    tracks,
                    ..
                }) = self.recorded_music_layout(item.collection_id, source.id)?
                {
                    for track in tracks.into_iter().filter(|t| {
                        t.kind == collector_core::CdTrackKind::Audio
                            && t.pcm_length.is_some_and(|l| l.0 > 0)
                    }) {
                        current.insert((source.id, u16::from(track.position)));
                    }
                }
            }
        }
        if current != expected {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub(crate) fn current_digital_matching(
        &self,
        claim: &JobClaim,
        f: &FrozenDigitalMatching,
    ) -> Result<Item> {
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let item = self.reader.item(f.item_id)?;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        if item.deleted
            || item.revision != f.inventory_revision
            || item.lifecycle.generation != f.generation
        {
            return Err(Error::Conflict);
        }
        self.validate_digital_metadata_revision(&item, f)?;
        let mut seen = BTreeMap::new();
        for source in &f.sources {
            self.validate_frozen_binding(&eligibility, &source.collection_binding)?;
            let key =
                serde_json::to_string(&source.source).map_err(|e| Error::Storage(e.to_string()))?;
            if let Some(previous) = seen.insert(key, &source.source_fingerprint) {
                if previous != &source.source_fingerprint {
                    return Err(Error::Conflict);
                }
                continue;
            }
            if self
                .processing
                .recorded_source(item.collection_id, source.source)?
                != source.source_fingerprint
            {
                return Err(Error::Conflict);
            }
        }
        Ok(item)
    }
    pub(crate) fn matching_bytes(
        &self,
        claim: &JobClaim,
        record: &SnapshotRecord,
        maximum: u64,
    ) -> Result<Vec<u8>> {
        crate::metadata::read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            record,
            maximum,
            &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            },
        )
    }
}

// Preserve historical payload fields while revalidating the selectable completeness
// claim through the same shared model used at application time.
fn present_digital_matching_result(value: &serde_json::Value) -> serde_json::Value {
    let mut presented = value.clone();
    if let Some(matches) = presented
        .get_mut("matches")
        .and_then(serde_json::Value::as_array_mut)
    {
        for candidate in matches {
            let complete = serde_json::from_value::<AlbumMatch>(candidate.clone())
                .is_ok_and(|parsed| parsed.complete_tracklist);
            if let Some(fields) = candidate.as_object_mut() {
                fields.insert(
                    "complete_tracklist".into(),
                    serde_json::Value::Bool(complete),
                );
            }
        }
    }
    presented
}

// Include source labels, mappings and optional artwork in the completion budget.
// Leave room for the Job's completion wrapper within its existing 1-MiB bound.
pub(crate) fn bounded_digital_result(
    mut result: DigitalMatchingResult,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<serde_json::Value> {
    checkpoint()?;
    let candidates = std::mem::take(&mut result.matches);
    let mut bytes = serde_json::to_vec(&result)
        .map_err(|error| Error::Storage(error.to_string()))?
        .len();
    if bytes > 900_000 {
        return Err(Error::Invalid(
            "Digital matching source labels exceed the completion budget".into(),
        ));
    }
    for candidate in candidates {
        checkpoint()?;
        let candidate_bytes = serde_json::to_vec(&candidate)
            .map_err(|error| Error::Storage(error.to_string()))?
            .len()
            + 1;
        if bytes + candidate_bytes > 900_000 {
            result.truncated = true;
            continue;
        }
        bytes += candidate_bytes;
        result.matches.push(candidate);
    }
    let ids: BTreeSet<_> = result
        .matches
        .iter()
        .map(|candidate| candidate.release.id.as_str())
        .collect();
    result.snapshots.retain(|id, _| ids.contains(id.as_str()));
    result
        .artwork
        .retain(|cover| ids.contains(cover.release_id.as_str()));
    checkpoint()?;
    serde_json::to_value(result).map_err(|error| Error::Storage(error.to_string()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewedDigitalMatch {
    pub snapshot_id: SnapshotId,
    pub release_id: String,
    pub tracks: Vec<collector_modules::disc_audio::TrackMetadataOverride>,
}
impl CollectionService {
    pub(crate) fn review_digital_match(
        &self,
        user: UserId,
        item: &Item,
        job_id: JobId,
        release_id: &str,
        assignments: Option<&[DigitalTrackAssignment]>,
    ) -> Result<ReviewedDigitalMatch> {
        self.resolve_digital_assignments(user, item, job_id, release_id, assignments)
            .map(|(review, _)| review)
    }

    pub(crate) fn resolve_digital_assignments(
        &self,
        user: UserId,
        item: &Item,
        job_id: JobId,
        release_id: &str,
        assignments: Option<&[DigitalTrackAssignment]>,
    ) -> Result<(ReviewedDigitalMatch, BTreeMap<String, String>)> {
        let job = self.jobs.job_record(job_id, user)?;
        if job.kind != "digital_album_matching"
            || job.item_id != Some(item.id)
            || !matches!(
                job.state,
                JobState::Completed | JobState::Running | JobState::Queued
            )
        {
            return Err(Error::Conflict);
        }
        let Some(FrozenJobInput::DigitalMatching(f)) = self.jobs.frozen_job_input(job_id, user)?
        else {
            return Err(Error::Conflict);
        };
        f.validate()?;
        if item.deleted
            || item.revision != f.inventory_revision
            || item.lifecycle.generation != f.generation
        {
            return Err(Error::Conflict);
        }
        self.validate_digital_metadata_revision(item, &f)?;
        for source in &f.sources {
            if self
                .processing
                .recorded_source(item.collection_id, source.source)?
                != source.source_fingerprint
            {
                return Err(Error::Conflict);
            }
        }
        let checkpoint = self.jobs.digital_checkpoint(job_id, user)?;
        let result: DigitalMatchingResult = serde_json::from_value(
            job.result
                .as_ref()
                .map(|v| v.get("completion").unwrap_or(v))
                .filter(|v| v.get("matches").is_some())
                .or_else(|| {
                    checkpoint
                        .as_ref()
                        .and_then(|v| v.get("result"))
                        .filter(|v| !v.is_null())
                })
                .ok_or(Error::Conflict)?
                .clone(),
        )
        .map_err(|e| Error::Storage(e.to_string()))?;
        let choice = result
            .matches
            .iter()
            .find(|m| m.release.id == release_id)
            .ok_or(Error::Conflict)?;
        if !choice.complete_tracklist
            || choice.release_tracks != f.tracks.len()
            || assignments.is_none()
                && (choice.ambiguous_mapping
                    || choice.mappings.len() != f.tracks.len()
                    || choice.duration_conflicts > 0)
        {
            return Err(Error::Invalid(
                "Assign every file to a track before applying this release".into(),
            ));
        }
        let snapshot_id = *result.snapshots.get(release_id).ok_or(Error::Conflict)?;
        let record = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let bytes = crate::metadata::read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            &record,
            8 * 1024 * 1024,
            &mut || Ok(false),
        )?;
        let page =
            provider::parse_releases(&bytes, true).map_err(|e| Error::Invalid(e.to_string()))?;
        if page.releases.first() != Some(&choice.release) {
            return Err(Error::Conflict);
        }
        if assignments.is_none()
            && choice.mappings.iter().any(|map| {
                choice
                    .release
                    .media
                    .iter()
                    .find(|m| m.position == Some(map.medium))
                    .and_then(|m| m.tracks.iter().find(|t| t.position == map.position))
                    .and_then(|t| t.recording_id.as_deref())
                    != Some(map.recording_id.as_str())
            })
        {
            return Err(Error::Conflict);
        }
        let automatic: Vec<_> = choice
            .mappings
            .iter()
            .map(|m| DigitalTrackAssignment {
                key: m.key.clone(),
                medium: m.medium,
                position: m.position,
            })
            .collect();
        let assignments = assignments.unwrap_or(&automatic);
        if assignments.len() != f.tracks.len() {
            return Err(Error::Invalid(
                "Assign every file to a distinct release track before applying this album".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        let mut slots = BTreeSet::new();
        let mut tracks = Vec::new();
        let mut recordings = BTreeMap::new();
        for map in assignments {
            let local = f
                .tracks
                .iter()
                .find(|t| map.key == format!("{}:{}", t.source, t.file))
                .ok_or(Error::Conflict)?;
            if !seen.insert((local.source, local.file)) || !slots.insert((map.medium, map.position))
            {
                return Err(Error::Conflict);
            }
            let track = choice
                .release
                .media
                .iter()
                .find(|m| m.position == Some(map.medium))
                .and_then(|m| m.tracks.iter().find(|t| t.position == map.position))
                .ok_or(Error::Conflict)?;
            if let Some(recording) = &track.recording_id {
                recordings.insert(map.key.clone(), recording.clone());
            }
            tracks.push(collector_modules::disc_audio::TrackMetadataOverride {
                source_representation_id: local.source,
                track_position: local.source_position,
                title: Some(track.title.clone()),
                disc_position: Some(map.medium),
                display_position: Some(map.position),
                album_selected: Some(true),
            });
        }
        Ok((
            ReviewedDigitalMatch {
                snapshot_id,
                release_id: release_id.into(),
                tracks,
            },
            recordings,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_presentation_disables_stale_completeness_without_discarding_payload_fields() {
        let stored = serde_json::json!({"future":{"keep":true},"matches":[{"release":{"id":"00000000-0000-4000-8000-000000000001","title":"Album","artist":"Artist","artist_ids":[],"media":[{"position":1,"format":"Digital Media","track_count":2,"disc_ids":[],"tracks":[{"position":1,"title":"One","artist":""},{"position":3,"title":"Three","artist":""}]}]},"mappings":[],"local_tracks":2,"release_tracks":2,"complete_tracklist":true,"ambiguous_mapping":false,"duration_conflicts":0,"unmatched":[],"future_match":"retained"}]});
        let shown = present_digital_matching_result(&stored);
        assert_eq!(shown["matches"][0]["complete_tracklist"], false);
        assert_eq!(stored["matches"][0]["complete_tracklist"], true);
        assert_eq!(shown["future"], stored["future"]);
        assert_eq!(shown["matches"][0]["future_match"], "retained");
        assert_eq!(
            shown["matches"][0]["release"],
            stored["matches"][0]["release"]
        );
    }
    #[test]
    fn completion_budget_counts_source_names_as_well_as_release_tracks() {
        let release_id = "00000000-0000-4000-8000-000000000001";
        let track = junk_libs_music::Track {
            position: 1,
            title: "x".repeat(2000),
            artist: "y".repeat(750),
            recording_id: None,
            duration_ms: Some(12000),
        };
        let release = junk_libs_music::Release {
            id: release_id.into(),
            title: "Release".into(),
            artist: "Artist".into(),
            artist_ids: vec![],
            release_group_id: None,
            disambiguation: None,
            language: None,
            script: None,
            date: None,
            country: None,
            barcode: None,
            media: vec![junk_libs_music::Medium {
                position: Some(1),
                format: None,
                disc_ids: vec![],
                track_count: 256,
                tracks: (1..=256)
                    .map(|position| junk_libs_music::Track {
                        position,
                        ..track.clone()
                    })
                    .collect(),
            }],
        };
        let candidate = AlbumMatch {
            release,
            mappings: vec![],
            local_tracks: 256,
            release_tracks: 256,
            complete_tracklist: true,
            ambiguous_mapping: false,
            duration_conflicts: 0,
            unmatched: vec![],
        };
        let result = DigitalMatchingResult {
            edition_error: None,
            can_expand: false,
            artwork: vec![],
            artwork_error: None,
            matches: vec![candidate],
            truncated: false,
            snapshots: BTreeMap::from([(release_id.into(), SnapshotId::new())]),
            tracks: (0..256)
                .map(|_| FrozenMatchTrack {
                    name: vec!["\"".repeat(128); 7].join("/"),
                    source: RepresentationId::new(),
                    file: PackageFileId::new(),
                    source_position: 1,
                    frames: 529200,
                    sample_rate: 44100,
                    disc: None,
                    position: None,
                })
                .collect(),
            fingerprints: vec![],
            inventory_revision: Revision(1),
        };
        assert!(
            serde_json::to_vec(&result).unwrap().len() > 1024 * 1024,
            "the fixture must exceed the real Job limit"
        );
        let value = bounded_digital_result(result, &mut || Ok(())).unwrap();
        assert!(serde_json::to_vec(&value).unwrap().len() < 1024 * 1024);
        assert_eq!(value["truncated"], true);
        assert!(value["matches"].as_array().unwrap().is_empty());
        assert!(value["snapshots"].as_object().unwrap().is_empty());
    }
}
