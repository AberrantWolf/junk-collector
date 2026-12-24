//! One durable resolution computation for import, repair and explicit lookups.
//! Provider I/O and archive publication use the existing bounded processing ports.
use crate::*;

const MAX_ARCHIVED_COVER_RESTORES: usize = 4096;
/// The chosen release plus up to three other releases of the same album.
const MAX_ARTWORK_RELEASES: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveMetadataCommand {
    pub lookup: AcquireMetadataCommand,
    #[serde(default)]
    pub acquire_artwork: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenMetadataResolution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_digital_match: Option<crate::ReviewedDigitalMatch>,
    pub acquisition: FrozenAcquisitionJob,
    pub item_id: ItemId,
    pub inventory_revision: Revision,
    pub generation: u64,
    pub language: LanguageTag,
    pub sources: Vec<SourceFingerprint>,
    pub acquire_artwork: bool,
    #[serde(default)]
    pub adopt_fetched: bool,
    pub artwork_candidate: Option<MetadataCandidateIdentity>,
    pub authority_revision: Revision,
    /// Only revisions already archived when this explicit image request was
    /// admitted may be restored. Missing historical inputs grant no restoration.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub archived_cover_restores: std::collections::BTreeMap<AssetId, Revision>,
}
impl FrozenMetadataResolution {
    pub fn validate(&self) -> Result<()> {
        FrozenJobInput::Acquisition(self.acquisition.clone()).validate()?;
        LanguageTag::new(self.language.as_str())?;
        if self.acquisition.item_id != Some(self.item_id)
            || self.sources.len() > 1024
            || self.archived_cover_restores.len() > MAX_ARCHIVED_COVER_RESTORES
            || self
                .archived_cover_restores
                .values()
                .any(|revision| revision.0 == 0)
        {
            return Err(Error::Invalid("invalid metadata resolution inputs".into()));
        }
        for source in &self.sources {
            source.validate()?;
        }
        if let Some(candidate) = &self.artwork_candidate {
            MetadataAuthority {
                selected_candidate: Some(candidate.clone()),
                ..Default::default()
            }
            .validate()?;
        }
        if !self.archived_cover_restores.is_empty()
            && (self.acquisition.request.provider.0
                != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID
                || !matches!(
                    self.acquisition
                        .request
                        .query
                        .parse::<collector_modules::music::CoverArtArchiveQuery>()?,
                    collector_modules::music::CoverArtArchiveQuery::Image { .. }
                ))
        {
            return Err(Error::Invalid(
                "only explicit image selection can restore archived covers".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MetadataResolutionResult {
    #[serde(default)]
    pub response_status: Option<crate::ProviderResponseStatus>,
    pub item_id: ItemId,
    pub snapshot_id: SnapshotId,
    pub outcome: Option<MetadataRefreshOutcome>,
    pub artwork_options: Vec<MetadataArtworkOption>,
    pub artwork_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataResolutionStage {
    Metadata,
    ArtworkListing,
    ArtworkImage,
}

/// Compact frozen lookup projection used to recover a resolution without decoding its sources.
pub struct MetadataResolutionRecord {
    pub job: JobRecord,
    pub provider: ModuleId,
    pub query: RawJson,
    pub dismissed: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataResolutionView {
    pub stage: MetadataResolutionStage,
    pub job: JobView,
    pub result: Option<MetadataResolutionResult>,
    pub dismissed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenExistingMetadata {
    pub job_id: JobId,
    pub item_id: ItemId,
    pub collection_id: CollectionId,
    pub inventory_revision: Revision,
    pub generation: u64,
    pub snapshot_id: SnapshotId,
    pub source_observation_id: ObservationId,
    pub source: SourceFingerprint,
    pub binding: CollectionBinding,
    pub language: LanguageTag,
}
impl FrozenExistingMetadata {
    pub fn validate(&self) -> Result<()> {
        self.source.validate()?;
        self.binding.validate()?;
        LanguageTag::new(self.language.as_str())?;
        Ok(())
    }
}

impl CollectionService {
    pub fn metadata_resolutions(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<Vec<MetadataResolutionView>> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        self.care
            .metadata_resolution_jobs(actor.user_id, item_id)?
            .into_iter()
            .map(|record| {
                let job = record.job;
                let stage = if record.provider.0
                    == collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID
                {
                    match record
                        .query
                        .parse::<collector_modules::music::CoverArtArchiveQuery>()?
                    {
                        collector_modules::music::CoverArtArchiveQuery::Listing { .. } => {
                            MetadataResolutionStage::ArtworkListing
                        }
                        collector_modules::music::CoverArtArchiveQuery::Image { .. } => {
                            MetadataResolutionStage::ArtworkImage
                        }
                    }
                } else {
                    MetadataResolutionStage::Metadata
                };
                let result = job
                    .result
                    .as_ref()
                    .map(|value| value.get("completion").unwrap_or(value))
                    .filter(|value| value.get("snapshot_id").is_some())
                    .map(|value| {
                        serde_json::from_value(value.clone())
                            .map_err(|error| Error::Storage(error.to_string()))
                    })
                    .transpose()?;
                Ok(MetadataResolutionView {
                    stage,
                    job: job.into(),
                    result,
                    dismissed: record.dismissed,
                })
            })
            .collect()
    }

    pub fn resolve_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: ResolveMetadataCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        // Receipt inputs are the submitted command. Mutable configuration and
        // preferences are resolved only inside the effect on its first execution.
        self.execute_command(
            actor,
            context,
            "metadata.resolve",
            &(item_id, &command),
            |effects| {
                let item = self.reader.item(item_id)?;
                let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
                self.validate_owned_domain(&eligibility, &item.domain)?;
                if item.deleted {
                    return Err(Error::NotFound);
                }
                let job = deterministic_job_id(actor.user_id, "metadata.resolve", context.key());
                let frozen = self.freeze_metadata_resolution(
                    actor.user_id,
                    &item,
                    command.clone(),
                    SnapshotId(job.0),
                )?;
                effects.enqueue_job(JobSpec {
                    id: job,
                    user_id: actor.user_id,
                    collection_id: Some(item.collection_id),
                    item_id: Some(item_id),
                    kind: "metadata_resolution".into(),
                    phase: "queued".into(),
                    total_units: 36 * 1024 * 1024,
                    request: serde_json::json!({"item_id":item_id,"metadata_resolution":true}),
                    frozen_input: Some(FrozenJobInput::MetadataResolution(Box::new(frozen))),
                })
            },
        )
    }

    pub(crate) fn freeze_metadata_resolution(
        &self,
        user: UserId,
        item: &Item,
        command: ResolveMetadataCommand,
        snapshot_id: SnapshotId,
    ) -> Result<FrozenMetadataResolution> {
        use collector_modules::music::*;
        let eligibility = self.content_write_eligibility_for_user(user, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        if eligibility.owner.0 != "org.junk.music" {
            return Err(Error::Invalid(
                "this lookup requires a music collection".into(),
            ));
        }
        let (command, reviewed_digital_match) = match command.lookup.clone() {
            AcquireMetadataCommand::DigitalAlbumChoice {
                job_id,
                release_id,
                assignments,
            } => {
                let reviewed = self.review_digital_match(
                    user,
                    item,
                    job_id,
                    &release_id,
                    assignments.as_deref(),
                )?;
                (
                    ResolveMetadataCommand {
                        lookup: AcquireMetadataCommand::MusicBrainzRelease {
                            release_id,
                            refresh: false,
                            adopt: false,
                        },
                        acquire_artwork: command.acquire_artwork,
                    },
                    Some(reviewed),
                )
            }
            _ => (command, None),
        };
        let explicit_image = matches!(
            &command.lookup,
            AcquireMetadataCommand::CoverArtImage { .. }
                | AcquireMetadataCommand::CoverArtRelease {
                    image_id: Some(_),
                    ..
                }
        );
        let archived_cover_restores = if explicit_image {
            let revisions = self
                .content
                .archived_item_cover_revisions(item.id, (MAX_ARCHIVED_COVER_RESTORES + 1) as u16)?;
            if revisions.len() > MAX_ARCHIVED_COVER_RESTORES {
                return Err(Error::Invalid(
                    "This entry has more than 4,096 hidden covers. Upload an image instead.".into(),
                ));
            }
            revisions.into_iter().collect()
        } else {
            Default::default()
        };
        let mut adopt_fetched = false;
        let (provider, operation, query, bound, artwork_candidate) = match command.lookup {
            AcquireMetadataCommand::DigitalAlbumChoice { .. } => return Err(Error::Conflict),
            AcquireMetadataCommand::MusicBrainzRelease {
                release_id,
                refresh,
                adopt,
            } => {
                adopt_fetched = adopt;
                let release_id =
                    collector_modules::music::parse_musicbrainz_release_id(&release_id)
                        .ok_or_else(|| {
                            Error::Invalid("Enter a valid MusicBrainz release ID or URL.".into())
                        })?;
                (
                    MUSICBRAINZ_PROVIDER_ID,
                    MUSICBRAINZ_ACQUIRE_OPERATION,
                    serde_json::to_value(MusicBrainzQuery::ReleaseId {
                        release_id,
                        refresh,
                    }),
                    8 * 1024 * 1024,
                    None,
                )
            }
            AcquireMetadataCommand::MusicBrainzDisc { disc_id, refresh } => (
                MUSICBRAINZ_PROVIDER_ID,
                MUSICBRAINZ_ACQUIRE_OPERATION,
                serde_json::to_value(MusicBrainzQuery::DiscId { disc_id, refresh }),
                8 * 1024 * 1024,
                None,
            ),
            AcquireMetadataCommand::MusicBrainzSearch { query, refresh } => (
                MUSICBRAINZ_PROVIDER_ID,
                MUSICBRAINZ_ACQUIRE_OPERATION,
                serde_json::to_value(MusicBrainzQuery::Search { query, refresh }),
                8 * 1024 * 1024,
                None,
            ),
            AcquireMetadataCommand::DiscogsRelease {
                release_id,
                refresh,
                explicit_link,
            } => {
                if !self
                    .streaming_providers
                    .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
                    || !self
                        .catalog_parsers
                        .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
                {
                    return Err(Error::Unavailable(
                        "Discogs requires an API token. Set providers.discogs_token in the server configuration and restart the server."
                            .into(),
                    ));
                }
                let release_id = collector_modules::music::parse_discogs_release_id(&release_id)
                    .ok_or_else(|| {
                        Error::Invalid("Enter a valid Discogs release ID or URL.".into())
                    })?;
                (
                    collector_modules::music::DISCOGS_PROVIDER_ID,
                    collector_modules::music::DISCOGS_ACQUIRE_OPERATION,
                    serde_json::to_value(collector_modules::music::DiscogsQuery::ReleaseId {
                        release_id,
                        refresh,
                        explicit_link,
                    }),
                    4 * 1024 * 1024,
                    None,
                )
            }
            AcquireMetadataCommand::CoverArtRelease {
                release_id,
                image_id,
            } => {
                let maximum = if image_id.is_some() {
                    MAX_PROVIDER_ARTWORK_BYTES as u64
                } else {
                    8 * 1024 * 1024
                };
                (
                    COVER_ART_ARCHIVE_PROVIDER_ID,
                    COVER_ART_ARCHIVE_ACQUIRE_OPERATION,
                    serde_json::to_value(match image_id {
                        Some(image_id) => CoverArtArchiveQuery::Image {
                            release_id,
                            image_id,
                        },
                        None => CoverArtArchiveQuery::Listing { release_id },
                    }),
                    maximum,
                    None,
                )
            }
            AcquireMetadataCommand::CoverArtListing { candidate } => {
                self.ensure_resolution_candidate(item, &candidate)?;
                (
                    COVER_ART_ARCHIVE_PROVIDER_ID,
                    COVER_ART_ARCHIVE_ACQUIRE_OPERATION,
                    serde_json::to_value(CoverArtArchiveQuery::Listing {
                        release_id: candidate.provider_record_id.clone(),
                    }),
                    8 * 1024 * 1024,
                    Some(candidate),
                )
            }
            AcquireMetadataCommand::CoverArtImage {
                candidate,
                image_id,
            } => {
                self.ensure_resolution_candidate(item, &candidate)?;
                (
                    COVER_ART_ARCHIVE_PROVIDER_ID,
                    COVER_ART_ARCHIVE_ACQUIRE_OPERATION,
                    serde_json::to_value(CoverArtArchiveQuery::Image {
                        release_id: candidate.provider_record_id.clone(),
                        image_id,
                    }),
                    MAX_PROVIDER_ARTWORK_BYTES as u64,
                    Some(candidate),
                )
            }
        };
        if !self.streaming_providers.contains_key(provider)
            || !self.catalog_parsers.contains_key(provider)
        {
            return Err(Error::Unavailable(
                "metadata provider is not configured".into(),
            ));
        }
        let mut sources = Vec::new();
        for capture in &item.captures {
            for representation in &capture.representations {
                sources.push(self.processing.recorded_source(
                    item.collection_id,
                    PackageScope::Representation(representation.id),
                )?);
            }
        }
        let frozen = FrozenMetadataResolution {
            reviewed_digital_match,
            acquisition: FrozenAcquisitionJob {
                request: ProviderRequest {
                    collection_id: item.collection_id,
                    provider: ModuleId(provider.into()),
                    operation: OperationId::new(operation)?,
                    source_fingerprint: None,
                    query: RawJson::from_value(
                        query.map_err(|error| Error::Invalid(error.to_string()))?,
                    ),
                    maximum_response_bytes: bound,
                },
                collection_binding: eligibility.binding,
                item_id: Some(item.id),
                snapshot_id,
                created_at: self.authentication.now(),
            },
            item_id: item.id,
            inventory_revision: item.revision,
            generation: item.lifecycle.generation,
            language: LanguageTag::new(self.metadata_language(user)?)?,
            sources,
            acquire_artwork: command.acquire_artwork
                && provider != collector_modules::music::DISCOGS_PROVIDER_ID,
            adopt_fetched,
            artwork_candidate,
            archived_cover_restores,
            authority_revision: self
                .processing
                .metadata_authority(item.collection_id, item.id)?
                .map_or(Revision(0), |record| record.revision),
        };
        if provider == MUSICBRAINZ_PROVIDER_ID {
            frozen
                .acquisition
                .request
                .query
                .parse::<MusicBrainzQuery>()?
                .validate()?;
        } else if provider == collector_modules::music::DISCOGS_PROVIDER_ID {
            frozen
                .acquisition
                .request
                .query
                .parse::<collector_modules::music::DiscogsQuery>()?
                .validate()?;
        } else {
            frozen
                .acquisition
                .request
                .query
                .parse::<CoverArtArchiveQuery>()?
                .validate()?;
        }
        frozen.validate()?;
        Ok(frozen)
    }

    fn ensure_resolution_candidate(
        &self,
        item: &Item,
        candidate: &MetadataCandidateIdentity,
    ) -> Result<()> {
        if candidate.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID
            || !self
                .processing
                .metadata_candidates(item.collection_id, item.id)?
                .iter()
                .any(|value| &value.identity == candidate)
        {
            return Err(Error::Invalid(
                "artwork must identify an observed album release".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn resolution_item(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
    ) -> Result<Item> {
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let item = self.reader.item(frozen.item_id)?;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.acquisition.collection_binding)?;
        if item.deleted
            || item.revision != frozen.inventory_revision
            || item.lifecycle.generation != frozen.generation
        {
            return Err(Error::Conflict);
        }
        for source in &frozen.sources {
            if self
                .processing
                .recorded_source(item.collection_id, source.source)?
                != *source
            {
                return Err(Error::Conflict);
            }
        }
        if let Some(reviewed) = &frozen.reviewed_digital_match {
            self.validate_reviewed_digital_selection(&item, claim.user_id, reviewed)?;
        }
        Ok(item)
    }

    pub(crate) fn run_metadata_resolution(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        use collector_modules::music::*;
        let Some(FrozenJobInput::MetadataResolution(frozen)) = &claim.frozen_input else {
            return Err(Error::Storage(
                "metadata resolution has no frozen input".into(),
            ));
        };
        frozen.validate()?;
        let item = self.resolution_item(claim, frozen)?;
        let snapshot_id = if let Some(reviewed) = &frozen.reviewed_digital_match {
            reviewed.snapshot_id
        } else {
            self.acquire_snapshot_for_job(claim, &frozen.acquisition)?
        };
        let mut result = MetadataResolutionResult {
            response_status: self.jobs.acquisition_response_status(claim)?,
            item_id: item.id,
            snapshot_id,
            outcome: None,
            artwork_options: vec![],
            artwork_error: None,
        };
        if frozen.acquisition.request.provider.0 == MUSICBRAINZ_PROVIDER_ID {
            let (mut record, outcome) =
                self.refresh_resolution_metadata(claim, frozen, snapshot_id, vec![], "text")?;
            result.outcome = Some(outcome);
            if let Some(reviewed) = &frozen.reviewed_digital_match {
                record = self.apply_reviewed_digital_metadata(claim, frozen, reviewed)?;
            } else if frozen.adopt_fetched
                && outcome == MetadataRefreshOutcome::Candidates
                && let Ok(MusicBrainzQuery::ReleaseId { release_id, .. }) =
                    frozen.acquisition.request.query.parse::<MusicBrainzQuery>()
            {
                let candidates = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?;
                if let Some(candidate) = candidates.iter().rev().find(|c| {
                    c.identity.provider.0 == MUSICBRAINZ_PROVIDER_ID
                        && c.identity.provider_record_id == release_id
                }) {
                    let actor = Principal {
                        user_id: claim.user_id,
                        administrator: false,
                        device_id: None,
                    };
                    let key = format!("adopt:{}:{}", claim.id, release_id);
                    if let Ok(ctx) = CommandContext::new(&key)
                        && let Ok(updated) = self.update_metadata_authority(
                            &actor,
                            item.id,
                            UpdateMetadataAuthorityCommand {
                                expected_revision: record.revision,
                                change: MetadataAuthorityChange::SelectCandidate {
                                    candidate: candidate.identity.clone(),
                                },
                            },
                            &ctx,
                        )
                    {
                        record = updated;
                    }
                }
            }
            let mut active_snapshot_id = snapshot_id;
            // Disc-ID and search lookups use the short MusicBrainz `inc=` list without
            // labels or credit relationships. When one adopts a release, follow up with
            // one ReleaseId fetch so newly adopted albums get credits, dates and labels.
            let was_release_id_query = matches!(
                frozen.acquisition.request.query.parse::<MusicBrainzQuery>(),
                Ok(MusicBrainzQuery::ReleaseId { .. })
            );
            if !was_release_id_query
                && result.outcome == Some(MetadataRefreshOutcome::Candidates)
                && let Some(adopted) = record
                    .display
                    .as_ref()
                    .and_then(|value| value.candidate.as_ref())
                    .filter(|id| id.provider.0 == MUSICBRAINZ_PROVIDER_ID)
            {
                let needs_details = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?
                    .into_iter()
                    .find(|c| &c.identity == adopted)
                    .and_then(|c| {
                        c.observation
                            .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                            .ok()
                    })
                    .is_some_and(|obs| !obs.details_fetched);
                if needs_details {
                    let mut details_acq = frozen.acquisition.clone();
                    details_acq.request.query = RawJson::from_value(
                        serde_json::to_value(MusicBrainzQuery::ReleaseId {
                            release_id: adopted.provider_record_id.clone(),
                            refresh: false,
                        })
                        .map_err(|error| Error::Invalid(error.to_string()))?,
                    );
                    details_acq.snapshot_id = SnapshotId(deterministic_inventory_uuid(
                        claim.user_id,
                        "details",
                        &claim.id.to_string(),
                    ));
                    match self.acquire_snapshot_for_job(claim, &details_acq) {
                        Ok(details_snapshot_id) => {
                            let details_has_candidates = self
                                .processing
                                .snapshot(SnapshotQuery {
                                    collection_id: item.collection_id,
                                    snapshot_id: details_snapshot_id,
                                })
                                .ok()
                                .and_then(|snapshot| {
                                    snapshot
                                        .parsed_observation
                                        .parse::<collector_modules::music::MusicBrainzSnapshotObservation>()
                                        .ok()
                                })
                                .is_some_and(|obs| {
                                    obs.outcome
                                        == collector_modules::music::MetadataProviderOutcome::Candidates
                                        && obs.release_count > 0
                                });
                            if details_has_candidates {
                                match self.refresh_resolution_metadata(
                                    claim,
                                    frozen,
                                    details_snapshot_id,
                                    vec![],
                                    "details",
                                ) {
                                    Ok((updated, details_outcome)) => {
                                        let still_same_release = details_outcome
                                            == MetadataRefreshOutcome::Candidates
                                            && updated
                                                .display
                                                .as_ref()
                                                .and_then(|value| value.candidate.as_ref())
                                                .is_some_and(|id| {
                                                    id.provider_record_id
                                                        == adopted.provider_record_id
                                                });
                                        record = updated;
                                        if still_same_release {
                                            active_snapshot_id = details_snapshot_id;
                                            result.snapshot_id = details_snapshot_id;
                                        }
                                    }
                                    Err(
                                        error @ (Error::JobCancelled | Error::CommandInProgress),
                                    ) => {
                                        return Err(error);
                                    }
                                    Err(_) => {
                                        // Keep the adopted match if the optional details follow-up fails.
                                    }
                                }
                            }
                        }
                        Err(error @ (Error::JobCancelled | Error::CommandInProgress)) => {
                            return Err(error);
                        }
                        Err(_) => {
                            // Keep the adopted match even if the optional details follow-up fails.
                        }
                    }
                }
            }
            if frozen.acquire_artwork
                && result.outcome == Some(MetadataRefreshOutcome::Candidates)
                && record.authority.artwork_choice.is_none()
                && let Some(candidate) = record.display.and_then(|value| value.candidate)
            {
                // Text is committed before optional artwork. An artwork failure
                // is a partial outcome, never a failed text resolution.
                match self.resolve_automatic_artwork(claim, frozen, active_snapshot_id, candidate) {
                    Ok(()) => {}
                    Err(error @ (Error::JobCancelled | Error::CommandInProgress)) => {
                        return Err(error);
                    }
                    Err(error) => result.artwork_error = Some(error.to_string()),
                }
            }
        } else if frozen.acquisition.request.provider.0 == DISCOGS_PROVIDER_ID {
            let (_, outcome) =
                self.refresh_resolution_metadata(claim, frozen, snapshot_id, vec![], "discogs")?;
            result.outcome = Some(outcome);
        } else {
            let query: CoverArtArchiveQuery = frozen.acquisition.request.query.parse()?;
            match query {
                CoverArtArchiveQuery::Listing { .. } => {
                    result.artwork_options =
                        self.resolution_artwork_options(claim, frozen, snapshot_id)?
                }
                CoverArtArchiveQuery::Image { .. } => {
                    let asset = self.publish_resolution_artwork(claim, frozen, snapshot_id)?;
                    self.select_resolution_artwork(claim, frozen, asset)?;
                }
            }
        }
        serde_json::to_value(result).map_err(|error| Error::Storage(error.to_string()))
    }

    fn resolution_artwork_options(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
    ) -> Result<Vec<MetadataArtworkOption>> {
        self.resolution_item(claim, frozen)?;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: frozen.acquisition.request.collection_id,
            snapshot_id,
        })?;
        let parser = self
            .catalog_parsers
            .get(&snapshot.provider.0)
            .ok_or_else(|| Error::Unavailable("artwork parser is unavailable".into()))?;
        let bytes = crate::metadata::read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            &snapshot,
            8 * 1024 * 1024,
            &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            },
        )?;
        let parsed =
            parser.parse_snapshot(&snapshot, &mut std::io::Cursor::new(bytes), &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            })?;
        parsed
            .entries
            .into_iter()
            .map(|raw| {
                let option: collector_modules::music::CoverArtObservation = raw.parse()?;
                option.validate()?;
                Ok(MetadataArtworkOption {
                    snapshot_id,
                    release_id: option.release_id,
                    image_id: option.image_id,
                    front: option.front,
                    back: option.back,
                    approved: option.approved,
                    types: option.types,
                })
            })
            .collect()
    }

    fn artwork_acquisition(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        query: collector_modules::music::CoverArtArchiveQuery,
        stage: &str,
    ) -> Result<SnapshotId> {
        self.resolution_item(claim, frozen)?;
        let mut acquisition = frozen.acquisition.clone();
        acquisition.request.provider =
            ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into());
        acquisition.request.operation =
            OperationId::new(collector_modules::music::COVER_ART_ARCHIVE_ACQUIRE_OPERATION)?;
        acquisition.request.query = RawJson::from_value(
            serde_json::to_value(&query).map_err(|error| Error::Invalid(error.to_string()))?,
        );
        acquisition.request.maximum_response_bytes = if stage == "image" {
            MAX_PROVIDER_ARTWORK_BYTES as u64
        } else {
            8 * 1024 * 1024
        };
        acquisition.snapshot_id = SnapshotId(deterministic_inventory_uuid(
            claim.user_id,
            stage,
            &claim.id.to_string(),
        ));
        self.acquire_snapshot_for_job(claim, &acquisition)
    }

    fn resolve_automatic_artwork(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        text_snapshot: SnapshotId,
        candidate: MetadataCandidateIdentity,
    ) -> Result<()> {
        use collector_modules::music::CoverArtArchiveQuery;
        // Many pressings have no scan of their own. Other releases of the same
        // album are tried next, and the cover is linked to the release it came
        // from, never relabelled as the chosen one.
        let item = self.resolution_item(claim, frozen)?;
        let mut releases = crate::metadata::artwork_releases(
            &candidate,
            &self
                .processing
                .metadata_candidates(item.collection_id, item.id)?,
            frozen.language.as_str(),
            MAX_ARTWORK_RELEASES,
        );
        // A retried job reuses the cover it already chose.
        let retained = self
            .jobs
            .metadata_artwork_selection(claim, None)?
            .map(|query| query.parse::<CoverArtArchiveQuery>())
            .transpose()?;
        // The candidates may have changed since the cover was chosen; its
        // release is still tried rather than ending without a cover.
        if let Some(CoverArtArchiveQuery::Image { release_id, .. }) = &retained
            && !releases.contains(release_id)
        {
            releases.push(release_id.clone());
        }
        for (index, release) in releases.iter().enumerate() {
            if let Some(CoverArtArchiveQuery::Image { release_id, .. }) = &retained
                && release_id != release
            {
                continue;
            }
            // The first listing keeps its original stage name, so jobs admitted
            // by an earlier release resume with the same stored response.
            let stage = if index == 0 {
                "listing".to_string()
            } else {
                format!("listing:{release}")
            };
            let listing = self.artwork_acquisition(
                claim,
                frozen,
                CoverArtArchiveQuery::Listing {
                    release_id: release.clone(),
                },
                &stage,
            )?;
            let options = self.resolution_artwork_options(claim, frozen, listing)?;
            let query = match &retained {
                Some(query) => query.clone(),
                None => match self.choose_front_cover(claim, frozen, release, &options)? {
                    Some(query) => query,
                    None => continue,
                },
            };
            let CoverArtArchiveQuery::Image {
                ref release_id,
                ref image_id,
            } = query
            else {
                return Err(Error::Invalid(
                    "automatic artwork selection is not an image".into(),
                ));
            };
            if release_id != release
                || !options.iter().any(|option| {
                    option.release_id == *release_id
                        && option.image_id == *image_id
                        && option.front
                        && option.types.iter().all(|kind| kind == "Front")
                })
            {
                return Err(Error::Invalid(
                    "automatic artwork selection disagrees with its listing".into(),
                ));
            }
            let image = self.artwork_acquisition(claim, frozen, query, "image")?;
            let asset = self.publish_resolution_artwork(claim, frozen, image)?;
            self.refresh_resolution_metadata(
                claim,
                frozen,
                text_snapshot,
                vec![ProviderArtworkLink {
                    provider_record_id: release.clone(),
                    asset_id: asset,
                }],
                "artwork",
            )?;
            return Ok(());
        }
        Ok(())
    }

    /// Picks one standalone front cover of `release` and records the choice on
    /// the job, or returns `None` when the release has no usable front cover.
    fn choose_front_cover(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        release: &str,
        options: &[MetadataArtworkOption],
    ) -> Result<Option<collector_modules::music::CoverArtArchiveQuery>> {
        use collector_modules::music::CoverArtArchiveQuery;
        // Only standalone front covers are interchangeable. A booklet spread,
        // rear scan or medium must never win just because it is smaller.
        let mut fronts: Vec<_> = options
            .iter()
            .filter(|option| option.front && option.types.iter().all(|kind| kind == "Front"))
            .collect();
        fronts.sort_by_key(|value| (!value.approved, value.image_id.clone()));
        fronts.truncate(16);
        let compare_sizes = fronts.len() > 1;
        let mut choices = Vec::new();
        for option in fronts {
            self.resolution_item(claim, frozen)?;
            if option.release_id != release {
                return Err(Error::Invalid(
                    "artwork belongs to a different album release".into(),
                ));
            }
            let size = if compare_sizes && let Some(source) = &self.artwork_source {
                self.report_processing_phase(claim, "inspecting_artwork")?;
                match source.original_size(&option.release_id, &option.image_id, &|| {
                    self.jobs
                        .renew_job_lease(claim.id, &claim.claim_token, 30)?;
                    self.jobs
                        .cancellation_requested(claim.id, &claim.claim_token)
                }) {
                    Ok(size) => size,
                    Err(Error::NotFound) => continue,
                    Err(error) => return Err(error),
                }
            } else {
                None
            };
            choices.push((option, size));
        }
        // Prefer approved originals within the acquisition bound, then the
        // smallest advertised original; unknown sizes are tried after known
        // usable sizes. The transfer independently enforces actual bytes.
        choices.sort_by_key(|(option, size)| {
            (
                size.is_some_and(|n| n > MAX_PROVIDER_ARTWORK_BYTES as u64),
                !option.approved,
                size.is_none(),
                size.unwrap_or(u64::MAX),
                option.image_id.clone(),
            )
        });
        let Some((option, _)) = choices.into_iter().next() else {
            return Ok(None);
        };
        let proposed = RawJson::from_value(
            serde_json::to_value(CoverArtArchiveQuery::Image {
                release_id: option.release_id.clone(),
                image_id: option.image_id.clone(),
            })
            .map_err(|error| Error::Storage(error.to_string()))?,
        );
        Ok(Some(
            self.jobs
                .metadata_artwork_selection(claim, Some(&proposed))?
                .ok_or_else(|| Error::Storage("artwork selection was not retained".into()))?
                .parse::<CoverArtArchiveQuery>()?,
        ))
    }

    fn publish_resolution_artwork(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
    ) -> Result<AssetId> {
        let item = self.resolution_item(claim, frozen)?;
        let asset = AssetId(deterministic_inventory_uuid(
            // A response is shared across items and requesters. Its materialized
            // cover belongs to one item, independently of who requested it.
            item.id,
            "resolution-cover-item",
            &snapshot_id.to_string(),
        ));
        let restore_archived = match self.content.asset_state(asset) {
            Ok(state) if !state.deleted => None,
            Ok(state) if frozen.archived_cover_restores.get(&asset) == Some(&state.revision) => {
                Some(state.revision)
            }
            Ok(_) => {
                return Err(Error::Unavailable(
                    "This cover was hidden. Choose it again under Find cover art to use it.".into(),
                ));
            }
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
            snapshot.parsed_observation.parse()?;
        let collector_modules::music::CoverArtArchiveQuery::Image {
            release_id,
            image_id,
        } = observation.query
        else {
            return Err(Error::Invalid("artwork snapshot is not an image".into()));
        };
        let bytes = crate::metadata::read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            &snapshot,
            MAX_PROVIDER_ARTWORK_BYTES as u64,
            &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            },
        )?;
        self.resolution_item(claim, frozen)?;
        self.content.materialize_provider_artwork(
            asset,
            CreateAssetCommand {
                collection_id: item.collection_id,
                subject: AssetSubject::Item { item_id: item.id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: format!(
                    "Cover Art Archive image {image_id} for MusicBrainz release {release_id}"
                ),
            },
            &bytes,
            ItemEffectContext {
                item_id: item.id,
                generation: frozen.generation,
                source: ItemEffectSource::Job {
                    id: claim.id,
                    claim: claim.claim_token.parse().map_err(|_| {
                        Error::Storage("Metadata resolution claim token is malformed".into())
                    })?,
                },
            },
            restore_archived,
        )?;
        Ok(asset)
    }
}
