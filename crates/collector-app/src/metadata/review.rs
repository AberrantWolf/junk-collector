use super::*;

impl CollectionService {
    pub(crate) fn effective_metadata_for_user(
        &self,
        item: &Item,
        user: UserId,
    ) -> Result<ResolvedMetadataDisplay> {
        self.effective_metadata_for_language(item, &self.metadata_language(user)?)
    }

    pub(crate) fn effective_metadata_for_language(
        &self,
        item: &Item,
        language: &str,
    ) -> Result<ResolvedMetadataDisplay> {
        Ok(self.metadata_view_for_language(item, language)?.display)
    }

    pub fn enqueue_musicbrainz_metadata_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        query: collector_modules::music::MusicBrainzQuery,
        context: &CommandContext,
    ) -> Result<JobId> {
        query.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let job = crate::deterministic_job_id(
            actor.user_id,
            "metadata.musicbrainz.acquire",
            context.key(),
        );
        self.execute_command(
            actor,
            context,
            "metadata.musicbrainz.acquire",
            &(item_id, &query),
            |effects| {
        if !self
            .streaming_providers
            .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            || !self
                .catalog_parsers
                .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
        {
            return Err(Error::Unavailable(
                "MusicBrainz is not configured. Add providers.musicbrainz_user_agent to the server configuration and restart the server."
                    .into(),
            ));
        }

                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: item.collection_id,
                        provider: ModuleId(
                            collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into(),
                        ),
                        operation: OperationId::new(
                            collector_modules::music::MUSICBRAINZ_ACQUIRE_OPERATION,
                        )?,
                        source_fingerprint: None,
                        query: RawJson::from_value(
                            serde_json::to_value(&query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes: 8 * 1024 * 1024,
                    },
                    collection_binding: eligibility.binding,
                    item_id: Some(item_id),
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                let spec = self.catalog_acquisition_spec(actor, &frozen, job)?;
                effects.enqueue_job(spec)
            },
        )
    }

    pub fn enqueue_discogs_metadata_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        raw_release_id: &str,
        refresh: bool,
        explicit_link: bool,
        context: &CommandContext,
    ) -> Result<JobId> {
        let release_id = collector_modules::music::parse_discogs_release_id(raw_release_id)
            .ok_or_else(|| Error::Invalid("Enter a valid Discogs release ID or URL.".into()))?;
        let query = collector_modules::music::DiscogsQuery::ReleaseId {
            release_id,
            refresh,
            explicit_link,
        };
        query.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let job =
            crate::deterministic_job_id(actor.user_id, "metadata.discogs.acquire", context.key());
        self.execute_command(
            actor,
            context,
            "metadata.discogs.acquire",
            &(item_id, &query),
            |effects| {
                if !self
                    .streaming_providers
                    .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
                    || !self
                        .catalog_parsers
                        .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
                {
                    return Err(Error::Unavailable(
                        "Discogs is not configured. Add providers.musicbrainz_user_agent or providers.discogs_token to the server configuration and restart the server."
                            .into(),
                    ));
                }
                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: item.collection_id,
                        provider: ModuleId(collector_modules::music::DISCOGS_PROVIDER_ID.into()),
                        operation: OperationId::new(
                            collector_modules::music::DISCOGS_ACQUIRE_OPERATION,
                        )?,
                        source_fingerprint: None,
                        query: RawJson::from_value(
                            serde_json::to_value(&query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes: 4 * 1024 * 1024,
                    },
                    collection_binding: eligibility.binding,
                    item_id: Some(item_id),
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                let spec = self.catalog_acquisition_spec(actor, &frozen, job)?;
                effects.enqueue_job(spec)
            },
        )
    }

    pub fn enqueue_cover_art_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        query: collector_modules::music::CoverArtArchiveQuery,
        context: &CommandContext,
    ) -> Result<JobId> {
        query.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let maximum_response_bytes = if matches!(
            query,
            collector_modules::music::CoverArtArchiveQuery::Listing { .. }
        ) {
            8 * 1024 * 1024
        } else {
            crate::MAX_PROVIDER_ARTWORK_BYTES as u64
        };
        let job =
            crate::deterministic_job_id(actor.user_id, "metadata.cover-art.acquire", context.key());
        self.execute_command(
            actor,
            context,
            "metadata.cover-art.acquire",
            &(item_id, &query),
            |effects| {
        if !self
            .streaming_providers
            .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID)
            || !self
                .catalog_parsers
                .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID)
        {
            return Err(Error::Unavailable(
                "Cover Art Archive is not configured. Configure MusicBrainz provider identification and restart the server."
                    .into(),
            ));
        }

                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: item.collection_id,
                        provider: ModuleId(
                            collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into(),
                        ),
                        operation: OperationId::new(
                            collector_modules::music::COVER_ART_ARCHIVE_ACQUIRE_OPERATION,
                        )?,
                        source_fingerprint: None,
                        query: RawJson::from_value(
                            serde_json::to_value(&query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes,
                    },
                    collection_binding: eligibility.binding,
                    item_id: Some(item_id),
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                let spec = self.catalog_acquisition_spec(actor, &frozen, job)?;
                effects.enqueue_job(spec)
            },
        )
    }

    /// Preview sibling MusicBrainz editions in the adopted release's release group
    /// without polluting the entry's stored candidate history.
    pub fn musicbrainz_editions(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<MusicBrainzEditionsPage> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        let lookup = self.musicbrainz_edition_lookup.as_ref().ok_or_else(|| {
            Error::Unavailable(
                "MusicBrainz is not configured. Add providers.musicbrainz_user_agent to the server configuration and restart the server."
                    .into(),
            )
        })?;
        let display = self.effective_metadata_for_user(&item, actor.user_id)?;
        let ctx = self.adopted_music_context(&item, Some(&display))?;
        let Some(adopted) = ctx.musicbrainz else {
            return Ok(MusicBrainzEditionsPage {
                editions: Vec::new(),
                total_count: 0,
                truncated: false,
            });
        };
        let Some(release_group_id) = adopted.release_group_id.as_deref() else {
            return Ok(MusicBrainzEditionsPage {
                editions: Vec::new(),
                total_count: 0,
                truncated: false,
            });
        };
        let computed_disc_ids: BTreeSet<String> = item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
            .filter_map(|rep| {
                self.recorded_music_layout(item.collection_id, rep.id)
                    .ok()
                    .flatten()
            })
            .filter_map(|layout| match layout {
                collector_modules::music::CdProcessingResult::Layout {
                    disc_ids: Some(ids),
                    ..
                } => Some(ids.musicbrainz),
                _ => None,
            })
            .collect();
        let result = lookup.release_group_editions(release_group_id)?;
        let mut editions = Vec::with_capacity(result.editions.len());
        for release in result.editions {
            let matches_disc_id = release
                .disc_ids
                .iter()
                .any(|disc_id| computed_disc_ids.contains(disc_id));
            let is_current = release.release_id == adopted.release_id;
            editions.push(MusicBrainzEditionSummary {
                release_id: release.release_id,
                title: release.title,
                disambiguation: release.disambiguation,
                date: release.date,
                country: release.country,
                barcode: release.barcode,
                format: release.format,
                disc_count: release.disc_count,
                track_count: release.track_count,
                labels: release.labels,
                matches_disc_id,
                is_current,
            });
        }
        editions.sort_by(|a, b| {
            b.is_current
                .cmp(&a.is_current)
                .then_with(|| b.matches_disc_id.cmp(&a.matches_disc_id))
                .then_with(|| {
                    a.date
                        .as_deref()
                        .unwrap_or("9999")
                        .cmp(b.date.as_deref().unwrap_or("9999"))
                })
                .then_with(|| a.release_id.cmp(&b.release_id))
        });
        Ok(MusicBrainzEditionsPage {
            editions,
            total_count: result.total_count,
            truncated: result.truncated,
        })
    }

    /// Publish a previously acquired Cover Art Archive image as an item Asset.
    pub fn publish_provider_artwork(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: PublishProviderArtworkCommand,
        context: &CommandContext,
    ) -> Result<AssetState> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let asset_id = crate::deterministic_new_asset_id(actor.user_id, context.key());
        let request = (item_id, &command);
        self.execute_command(
            actor,
            context,
            "metadata.artwork.publish",
            &request,
            |effects| {
                self.processing.ensure_snapshot_current(item_id, command.snapshot_id)?;
                let snapshot = self.processing.snapshot(SnapshotQuery {
                    collection_id: item.collection_id,
                    snapshot_id: command.snapshot_id,
                })?;
                if snapshot.provider.0
                    != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID
                    || snapshot.bytes.0 > crate::MAX_PROVIDER_ARTWORK_BYTES as u64
                {
                    return Err(Error::Invalid(
                        "metadata artwork requires a bounded Cover Art Archive image snapshot"
                            .into(),
                    ));
                }
                let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
                    snapshot.parsed_observation.parse()?;
                observation.validate()?;
                let (release_id, image_id) = match &observation.query {
                    collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id,
                        image_id,
                    } if matches!(
                        observation.outcome,
                        collector_modules::music::MetadataProviderOutcome::Candidates
                    ) => (release_id, image_id),
                    _ => {
                        return Err(Error::Invalid(
                            "Cover Art Archive snapshot contains no acquired image".into(),
                        ));
                    }
                };
                if observation.media_type.as_deref() != Some(snapshot.media_type.as_str()) {
                    return Err(Error::Invalid(
                        "Cover Art Archive image type disagrees with its observation".into(),
                    ));
                }
                let bytes = read_exact_snapshot_bytes(
                    self.processing.as_ref(),
                    &snapshot,
                    crate::MAX_PROVIDER_ARTWORK_BYTES as u64,
                )?;
                effects.create_asset(
                    asset_id,
                    CreateAssetCommand {
                        collection_id: item.collection_id,
                        subject: AssetSubject::Item { item_id },
                        kind: AssetKind::Cover,
                        visibility: Visibility::Shared,
                        alt_text: format!(
                            "Cover Art Archive image {image_id} for MusicBrainz release {release_id}"
                        ),
                    },
                    &bytes,
                    crate::AssetWriteContext::Item(crate::ItemEffectContext { item_id, generation: item.lifecycle.generation, source: crate::ItemEffectSource::Snapshot(command.snapshot_id) }),
                )
            },
        )
    }

    /// Resolve an immutable acquired snapshot into a fresh item-bound observation,
    /// then share the existing revisioned metadata refresh publication effect.
    pub fn refresh_provider_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: RefreshProviderMetadataCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
        if command.artwork.len() > 128 {
            return Err(Error::Invalid("too many provider artwork links".into()));
        }
        let mut linked = BTreeSet::new();
        if command.artwork.iter().any(|value| {
            value.provider_record_id.is_empty()
                || value.provider_record_id.len() > 1024
                || value.provider_record_id.chars().any(char::is_control)
                || !linked.insert(value.provider_record_id.clone())
        }) {
            return Err(Error::Invalid("invalid provider artwork links".into()));
        }
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, &command);
        self.execute_command(
            actor,
            context,
            "metadata.refresh.provider",
            &request,
            |effects| {
                self.processing
                    .ensure_snapshot_current(item_id, command.snapshot_id)?;
                let snapshot = self.processing.snapshot(SnapshotQuery {
                    collection_id: item.collection_id,
                    snapshot_id: command.snapshot_id,
                })?;
                let observation = self.provider_metadata_observation(
                    &item,
                    &eligibility.owner,
                    &command,
                    provider_observation_id(
                        actor.user_id,
                        item_id,
                        &snapshot.provider,
                        context.key(),
                    ),
                )?;
                let refresh = RefreshMetadataCommand {
                    source_import: None,
                    expected_revision: command.expected_revision,
                    observation,
                };
                self.refresh_metadata_effect(
                    &item,
                    &eligibility.owner,
                    &refresh,
                    &self.metadata_language(actor.user_id)?,
                    None,
                    effects,
                )
            },
        )
    }

    pub(super) fn provider_metadata_observation(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshProviderMetadataCommand,
        observation_id: ObservationId,
    ) -> Result<MetadataRefreshObservation> {
        self.provider_metadata_observation_controlled(
            item,
            owner,
            command,
            observation_id,
            &mut || Ok(false),
        )
    }

    pub(super) fn provider_metadata_observation_controlled(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshProviderMetadataCommand,
        observation_id: ObservationId,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<MetadataRefreshObservation> {
        let snapshot_id = command.snapshot_id;
        let source_observation_id = command.source_observation_id;
        let artwork_links = &command.artwork;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let parser = self
            .catalog_parsers
            .get(&snapshot.provider.0)
            .ok_or_else(|| Error::Unavailable("metadata provider parser is unavailable".into()))?;
        let bytes = read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            &snapshot,
            if owner.0 == "org.junk.games" {
                512 * 1024 * 1024
            } else {
                8 * 1024 * 1024
            },
            cancelled,
        )?;
        let parsed =
            parser.parse_snapshot(&snapshot, &mut std::io::Cursor::new(&bytes), cancelled)?;
        let mut artwork = artwork_links
            .iter()
            .map(|value| (value.provider_record_id.clone(), value.asset_id))
            .collect::<BTreeMap<_, _>>();
        let explicit_artwork = artwork.clone();
        if owner.0 == "org.junk.music"
            && snapshot.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
        {
            // Preserve existing active cover links when refreshing metadata without re-fetching artwork.
            let active_assets: BTreeSet<_> = self
                .content
                .asset_states_for_item(item.id)?
                .into_iter()
                .filter(|state| !state.deleted)
                .map(|state| state.asset.id)
                .collect();
            for existing in self
                .processing
                .metadata_candidates(item.collection_id, item.id)?
            {
                if existing.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                    && let Some(asset_id) = existing.artwork
                    && active_assets.contains(&asset_id)
                {
                    artwork
                        .entry(existing.identity.provider_record_id)
                        .or_insert(asset_id);
                }
            }
        }
        let (candidates, raw_observation) = if owner.0 == "org.junk.music"
            && snapshot.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
        {
            if source_observation_id.is_some() {
                return Err(Error::Invalid(
                    "MusicBrainz metadata does not accept a DAT source observation".into(),
                ));
            }
            let observation: collector_modules::music::MusicBrainzSnapshotObservation =
                parsed.observation.parse()?;
            let mut candidates = collector_modules::music::musicbrainz_metadata_candidates(
                &snapshot.digest,
                &observation,
                &parsed.entries,
                &artwork,
            )?;
            if let collector_modules::music::MusicBrainzQuery::DiscId { disc_id, .. } =
                &observation.query
                && !self.has_computed_disc_id(item, disc_id)?
            {
                for candidate in &mut candidates {
                    candidate.complete_identity = false;
                    candidate.strength = MatchStrength::Name;
                    candidate.identity.provider_record_version = Some(format!(
                        "sha256:{}",
                        Digest::sha256(
                            &serde_json::to_vec(candidate)
                                .map_err(|e| Error::Storage(e.to_string()))?
                        )
                        .hex
                    ));
                }
            } else if matches!(
                observation.query,
                collector_modules::music::MusicBrainzQuery::ReleaseId { .. }
            ) {
                // Preserve DiscLayout strength when a ReleaseId fetch lists a disc ID
                // computed from this item's own CD captures (so refreshing a CD release
                // never weakens its disc-layout claim).
                for candidate in &mut candidates {
                    if let Ok(release) = candidate
                        .observation
                        .parse::<collector_modules::music::MusicBrainzReleaseObservation>(
                    ) {
                        let mut matches_disc = false;
                        for disc_id in &release.disc_ids {
                            if self.has_computed_disc_id(item, disc_id)? {
                                matches_disc = true;
                                break;
                            }
                        }
                        if matches_disc {
                            candidate.strength = MatchStrength::DiscLayout;
                            candidate.identity.provider_record_version = Some(format!(
                                "sha256:{}",
                                Digest::sha256(
                                    &serde_json::to_vec(candidate)
                                        .map_err(|e| Error::Storage(e.to_string()))?
                                )
                                .hex
                            ));
                        }
                    }
                }
            }
            let raw = json_or_snapshot_reference(&snapshot, bytes);
            (candidates, raw)
        } else if owner.0 == "org.junk.music"
            && snapshot.provider.0 == collector_modules::music::DISCOGS_PROVIDER_ID
        {
            if source_observation_id.is_some() {
                return Err(Error::Invalid(
                    "Discogs metadata does not accept a DAT source observation".into(),
                ));
            }
            if !artwork.is_empty() {
                return Err(Error::Invalid(
                    "Discogs does not supply cover artwork".into(),
                ));
            }
            let mut candidates = Vec::new();
            for entry in &parsed.entries {
                let release: collector_modules::music::DiscogsReleaseObservation = entry.parse()?;
                candidates.push(collector_modules::music::discogs_metadata_candidate(
                    &snapshot.digest,
                    snapshot.created_at.timestamp_millis(),
                    &release,
                )?);
            }
            let explicit_link = parsed
                .observation
                .parse::<serde_json::Value>()
                .ok()
                .and_then(|v| {
                    v.get("query")
                        .and_then(|q| q.get("explicit_link"))
                        .and_then(|b| b.as_bool())
                })
                .unwrap_or(false);
            let raw = RawJson::from_value(serde_json::json!({
                "provider": collector_modules::music::DISCOGS_PROVIDER_ID,
                "snapshot_id": snapshot.id,
                "explicit_link": explicit_link,
            }));
            (candidates, raw)
        } else if owner.0 == "org.junk.games"
            && snapshot.provider.0 == "org.junk.providers.local-dat"
        {
            if !artwork.is_empty() {
                return Err(Error::Invalid(
                    "the configured DAT provider does not supply artwork".into(),
                ));
            }
            let source_id = source_observation_id
                .ok_or_else(|| Error::Invalid("DAT metadata requires its catalog match".into()))?;
            let source = self.processing.processing_record(source_id)?.observation;
            if source.collection_id != item.collection_id
                || source.snapshot_id != Some(snapshot.id)
                || source.typed_result.module != *owner
            {
                return Err(Error::Invalid(
                    "DAT metadata source does not match this item and snapshot".into(),
                ));
            }
            let representation = match source.source_fingerprint.source {
                PackageScope::Representation(id) => id,
                _ => {
                    return Err(Error::Invalid(
                        "DAT metadata requires committed Representation evidence".into(),
                    ));
                }
            };
            if !item.captures.iter().any(|capture| {
                capture
                    .representations
                    .iter()
                    .any(|value| value.id == representation)
            }) {
                return Err(Error::Invalid(
                    "DAT metadata evidence is not associated with this item".into(),
                ));
            }
            if self
                .processing
                .recorded_source(item.collection_id, source.source_fingerprint.source)?
                != source.source_fingerprint
            {
                return Err(Error::Conflict);
            }
            let catalog = if source.operation.as_str() == "org.junk.games.catalog-verification" {
                match source
                    .typed_result
                    .payload
                    .parse::<collector_modules::games::GameProcessingResult>()?
                {
                    collector_modules::games::GameProcessingResult::CatalogMatch { catalog } => {
                        catalog
                    }
                    _ => {
                        return Err(Error::Invalid(
                            "DAT metadata requires a catalog match result".into(),
                        ));
                    }
                }
            } else if source.operation.as_str() == "org.junk.games.import-analysis" {
                let value: collector_modules::games::GameImportAnalysisOutput =
                    source.typed_result.payload.parse()?;
                let raw = value.observations.get(1).ok_or_else(|| {
                    Error::Invalid("DAT Import analysis contains no catalog result".into())
                })?;
                match raw.parse::<collector_modules::games::GameProcessingResult>()? {
                    collector_modules::games::GameProcessingResult::CatalogMatch { catalog } => {
                        catalog
                    }
                    _ => {
                        return Err(Error::Invalid(
                            "DAT Import analysis has no catalog match".into(),
                        ));
                    }
                }
            } else {
                return Err(Error::Invalid(
                    "DAT metadata requires catalog or Import analysis evidence".into(),
                ));
            };
            let candidates = collector_modules::games::dat_metadata_candidates(
                snapshot.provider.clone(),
                &snapshot.digest,
                &parsed.entries,
                &catalog,
            )?;
            let raw = RawJson::from_value(serde_json::json!({
                "provider":"org.junk.providers.local-dat",
                "snapshot_id":snapshot.id,
                "snapshot_digest":snapshot.digest,
                "source_observation_id":source_id
            }));
            (candidates, raw)
        } else {
            return Err(Error::Invalid(
                "metadata provider is incompatible with the collection owner".into(),
            ));
        };
        let candidate_ids = candidates
            .iter()
            .map(|candidate| candidate.identity.provider_record_id.as_str())
            .collect::<BTreeSet<_>>();
        if explicit_artwork
            .keys()
            .any(|id| !candidate_ids.contains(id.as_str()))
        {
            return Err(Error::Invalid(
                "metadata artwork link does not identify an observed candidate".into(),
            ));
        }
        Ok(MetadataRefreshObservation {
            id: observation_id,
            outcome: if candidates.is_empty() {
                MetadataRefreshOutcome::NoMatch
            } else {
                MetadataRefreshOutcome::Candidates
            },
            candidates,
            raw_observation,
            observed_at: self.authentication.now(),
        })
    }

    /// Curator detail, including raw candidate observations.
    pub fn metadata_view(&self, actor: &Principal, item_id: ItemId) -> Result<MetadataView> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        self.metadata_view_for_language(&item, &self.metadata_language(actor.user_id)?)
    }
    pub(super) fn metadata_view_for_language(
        &self,
        item: &Item,
        language: &str,
    ) -> Result<MetadataView> {
        for attempt in 0..2 {
            match self.metadata_view_for_language_once(item, language) {
                Err(Error::CatalogBusy) if attempt == 0 => continue,
                result => return result,
            }
        }
        Err(Error::CatalogBusy)
    }
    fn metadata_view_for_language_once(&self, item: &Item, language: &str) -> Result<MetadataView> {
        let generation = self.care.metadata_read_clock(item.id)?;
        let key = Digest::sha256(
            &serde_json::to_vec(&(item.id, item.revision, language, &generation))
                .map_err(|e| Error::Storage(e.to_string()))?,
        )
        .hex;
        let cached = self
            .metadata_reads
            .lock()
            .map_err(|_| Error::Unavailable("metadata cache lock failed".into()))?
            .get(&key)
            .map(|(view, _)| view.clone());
        if let Some(view) = cached {
            if generation != self.care.metadata_read_clock(item.id)? {
                return Err(Error::CatalogBusy);
            }
            return Ok(view);
        }
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy,
            current,
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        let active = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        self.reassess_music_edition(item, &mut authority, &active, language)?;
        let display = resolve_metadata_display(
            item,
            &authority,
            &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
            language,
        )?;
        let current_candidates = current.unwrap_or_else(|| {
            candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect()
        });
        let preferred = authority
            .selected_candidate
            .iter()
            .chain(display.candidate.iter())
            .chain(authority.automatic_candidate.iter())
            .collect::<Vec<_>>();
        let (candidates, current_candidates) =
            maintenance::consolidate_matches(&candidates, &current_candidates, &preferred)?;
        let view = MetadataView {
            item_id: item.id,
            revision,
            authority,
            display,
            candidates,
            current_candidates,
        };
        if generation != self.care.metadata_read_clock(item.id)? {
            return Err(Error::CatalogBusy);
        }
        let bytes = serde_json::to_vec(&view)
            .map_err(|e| Error::Storage(e.to_string()))?
            .len();
        if bytes <= 1024 * 1024 {
            let mut cache = self
                .metadata_reads
                .lock()
                .map_err(|_| Error::Unavailable("metadata cache lock failed".into()))?;
            cache.retain(|_, (v, _)| v.item_id != item.id);
            while cache.len() >= 32
                || cache.values().map(|(_, n)| n).sum::<usize>() + bytes > 8 * 1024 * 1024
            {
                cache.pop_first();
            }
            cache.insert(key, (view.clone(), bytes));
        }
        Ok(view)
    }

    pub(crate) fn has_computed_disc_id(&self, item: &Item, disc_id: &str) -> Result<bool> {
        for representation in item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
        {
            let source = PackageScope::Representation(representation.id);
            let fingerprint = self
                .processing
                .recorded_source(item.collection_id, source)?;
            let mut after = None;
            loop {
                let page = self.processing.observations(&crate::ProcessingQuery {
                    collection_id: item.collection_id,
                    source,
                    source_fingerprint: fingerprint.clone(),
                    operation: None,
                    after,
                    limit: 100,
                })?;
                for observation in &page.items {
                    if observation.source_fingerprint == fingerprint
                        && let Some(collector_modules::music::CdProcessingResult::Layout {
                            disc_ids: Some(ids),
                            ..
                        }) = recorded_music_layout(observation)?
                        && ids.musicbrainz == disc_id
                    {
                        return Ok(true);
                    }
                }
                let Some(cursor) = page.next_cursor else {
                    break;
                };
                after = Some(
                    cursor
                        .parse()
                        .map_err(|_| Error::Storage("invalid layout cursor".into()))?,
                );
            }
        }
        Ok(false)
    }

    pub(crate) fn effective_music_release(
        &self,
        item: &Item,
    ) -> Result<Option<collector_modules::music::MusicBrainzReleaseObservation>> {
        let LoadedMetadataAuthority {
            mut authority,
            legacy,
            current,
            ..
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        let current = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        let language = authority
            .automatic_language
            .as_ref()
            .map_or("en", LanguageTag::as_str)
            .to_owned();
        self.reassess_music_edition(item, &mut authority, &current, &language)?;
        let display = resolve_metadata_display(
            item,
            &authority,
            &current,
            authority
                .automatic_language
                .as_ref()
                .map_or("en", LanguageTag::as_str),
        )?;
        if display.resolution == MetadataResolutionKind::Tentative {
            return Ok(None);
        }
        let Some(identity) = display.candidate else {
            return Ok(None);
        };
        if identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
            return Ok(None);
        }
        current
            .iter()
            .find(|candidate| {
                candidate.identity == identity
                    && (candidate.complete_identity
                        || authority.selected_candidate.as_ref() == Some(&identity))
            })
            .map(|candidate| candidate.observation.parse())
            .transpose()
    }

    /// Registration eligibility follows a refreshed observation of the same
    /// release, even when a curator retains an older immutable metadata choice.
    pub(crate) fn music_release_submission_observation(
        &self,
        item: &Item,
        selected: &collector_modules::music::MusicBrainzReleaseObservation,
    ) -> Result<collector_modules::music::MusicBrainzReleaseObservation> {
        let LoadedMetadataAuthority {
            legacy, current, ..
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        if let Some(current) = current
            && let Some(candidate) = candidates.iter().find(|candidate| {
                candidate.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                    && candidate.identity.provider_record_id == selected.release_id
                    && current.contains(&candidate.identity)
            })
        {
            return candidate.observation.parse();
        }
        Ok(selected.clone())
    }

    pub(crate) fn music_disc_assignments(
        &self,
        item: &Item,
    ) -> Result<Vec<collector_modules::music::MusicDiscAssignment>> {
        let authority = self.authority_or_inventory(item)?.authority;
        authority
            .domain_overrides
            .filter(|data| {
                data.module == item.domain.module
                    && data.schema_version == 1
                    && item.domain.schema_version == 1
            })
            .map(|value| {
                value
                    .payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
                    .map(|value| value.disc_assignments)
            })
            .transpose()
            .map(|value| value.unwrap_or_default())
    }

    pub fn metadata_review(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<MetadataReviewView> {
        for attempt in 0..2 {
            match self.metadata_review_once(actor, item_id) {
                Err(Error::CatalogBusy) if attempt == 0 => continue,
                result => return result,
            }
        }
        Err(Error::CatalogBusy)
    }

    fn metadata_review_once(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<MetadataReviewView> {
        let read_revision = self.metadata_read_revision(actor, item_id)?.revision;
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let view = self.metadata_view(actor, item_id)?;
        let current = view.current_candidates.iter().collect::<BTreeSet<_>>();
        let can_update = self
            .content_write_eligibility(actor, item.collection_id)
            .and_then(|eligibility| self.validate_owned_domain(&eligibility, &item.domain))
            .is_ok()
            && !item.deleted;
        let music = item.domain.module.0 == "org.junk.music";
        let games = item.domain.module.0 == "org.junk.games";
        let provider = |id: &str, label: &str, applicable: bool, guidance: &str| {
            let configured =
                self.streaming_providers.contains_key(id) && self.catalog_parsers.contains_key(id);
            MetadataProviderView {
                id: ModuleId(id.into()),
                label: label.into(),
                availability: if !applicable {
                    MetadataProviderAvailability::Inapplicable
                } else if configured {
                    MetadataProviderAvailability::Available
                } else {
                    MetadataProviderAvailability::Unconfigured
                },
                can_acquire: applicable && configured && can_update,
                guidance: if applicable && configured {
                    guidance.into()
                } else if applicable {
                    "Ask the server administrator to configure a meaningful MusicBrainz User-Agent, then restart the server. Copies, original files and existing covers stay available."
                        .into()
                } else {
                    "This provider does not apply to this collection type.".into()
                },
            }
        };
        let mut lookup_choices = Vec::new();
        if music {
            for identity in &item.identifiers {
                let release = collector_modules::music::MusicBrainzQuery::ReleaseId {
                    release_id: identity.value.clone(),
                    refresh: false,
                };
                let disc = collector_modules::music::MusicBrainzQuery::DiscId {
                    disc_id: identity.value.clone(),
                    refresh: false,
                };
                let (kind, label) = if identity.provider.0.contains("musicbrainz")
                    && identity.provider.0.contains("disc")
                    && disc.validate().is_ok()
                {
                    (MetadataLookupKind::DiscId, "Recorded disc identifier")
                } else if identity.provider.0.contains("musicbrainz") && release.validate().is_ok()
                {
                    (
                        MetadataLookupKind::ReleaseId,
                        "Recorded MusicBrainz release",
                    )
                } else {
                    continue;
                };
                let digest = Digest::sha256(
                    format!("{}:{}", identity.provider.0, identity.value).as_bytes(),
                );
                lookup_choices.push(MetadataLookupChoice {
                    id: format!("recorded:{}", digest.hex),
                    kind,
                    label: format!("{label}: {}", identity.value),
                    value: identity.value.clone(),
                    recommended: false,
                });
            }
            for capture in &item.captures {
                for representation in &capture.representations {
                    let source = PackageScope::Representation(representation.id);
                    let fingerprint = self
                        .processing
                        .recorded_source(item.collection_id, source)?;
                    let mut after = None;
                    loop {
                        let page = self.processing.observations(&crate::ProcessingQuery {
                            collection_id: item.collection_id,
                            source,
                            source_fingerprint: fingerprint.clone(),
                            operation: None,
                            after,
                            limit: 100,
                        })?;
                        let next = page.items.last().map(|o| o.id);
                        let mut found = false;
                        for observation in page.items {
                            if observation.source_fingerprint != fingerprint {
                                continue;
                            }
                            if let Some(collector_modules::music::CdProcessingResult::Layout {
                                disc_ids: Some(ids),
                                ..
                            }) = recorded_music_layout(&observation)?
                            {
                                if !lookup_choices.iter().any(|choice| {
                                    choice.kind == MetadataLookupKind::DiscId
                                        && choice.value == ids.musicbrainz
                                }) {
                                    lookup_choices.push(MetadataLookupChoice {
                                        id: format!("layout:{}", observation.id),
                                        kind: MetadataLookupKind::DiscId,
                                        label: format!(
                                            "Disc identifier from recorded layout: {}",
                                            ids.musicbrainz
                                        ),
                                        value: ids.musicbrainz,
                                        recommended: false,
                                    });
                                }
                                found = true;
                                break;
                            }
                        }
                        if found || page.next_cursor.is_none() {
                            break;
                        }
                        after = next;
                    }
                }
            }
            let search_value = [view.display.title.value.as_str()]
                .into_iter()
                .chain(
                    view.display
                        .subtitle
                        .as_ref()
                        .map(|value| value.value.as_str()),
                )
                .collect::<Vec<_>>()
                .join(" ");
            let search_value = search_value
                .chars()
                .scan(0usize, |bytes, character| {
                    *bytes += character.len_utf8();
                    (*bytes <= 255).then_some(character)
                })
                .collect::<String>();
            lookup_choices.push(MetadataLookupChoice {
                id: format!("search:{}", Digest::sha256(search_value.as_bytes()).hex),
                kind: MetadataLookupKind::Search,
                label: format!("Search by current text: {search_value}"),
                value: search_value,
                recommended: false,
            });
            let recorded = lookup_choices
                .iter()
                .filter(|choice| choice.kind != MetadataLookupKind::Search)
                .count();
            if recorded == 1 {
                if let Some(choice) = lookup_choices
                    .iter_mut()
                    .find(|choice| choice.kind != MetadataLookupKind::Search)
                {
                    choice.recommended = true;
                }
            } else if recorded == 0
                && let Some(choice) = lookup_choices
                    .iter_mut()
                    .find(|choice| choice.kind == MetadataLookupKind::Search)
            {
                choice.recommended = true;
            }
        }
        let mut catalog_sources = Vec::new();
        if games {
            for capture in &item.captures {
                for representation in &capture.representations {
                    let source = PackageScope::Representation(representation.id);
                    let source_fingerprint = self
                        .processing
                        .recorded_source(item.collection_id, source)?;
                    let page = self.processing.observations(&crate::ProcessingQuery {
                        collection_id: item.collection_id,
                        source,
                        source_fingerprint: source_fingerprint.clone(),
                        operation: Some(OperationId::new("org.junk.games.catalog-verification")?),
                        after: None,
                        limit: 200,
                    })?;
                    for observation in page.items {
                        let Some(snapshot_id) = observation.snapshot_id else {
                            continue;
                        };
                        if observation.typed_result.module.0 != "org.junk.games"
                            || observation
                                .typed_result
                                .payload
                                .parse::<collector_modules::games::GameProcessingResult>()
                                .is_err()
                        {
                            continue;
                        }
                        catalog_sources.push(MetadataCatalogSourceView {
                            observation_id: observation.id,
                            snapshot_id,
                            label: format!(
                                "Recorded DAT result from {}",
                                observation.created_at.format("%Y-%m-%d %H:%M UTC")
                            ),
                            current: observation.source_fingerprint == source_fingerprint,
                        });
                    }
                }
            }
        }
        catalog_sources.sort_by(|left, right| {
            right
                .current
                .cmp(&left.current)
                .then_with(|| left.observation_id.cmp(&right.observation_id))
        });
        let preferred_language = LanguageTag::new(self.metadata_language(actor.user_id)?)?;
        let current_candidates = view
            .candidates
            .iter()
            .filter(|candidate| current.contains(&candidate.identity))
            .cloned()
            .collect::<Vec<_>>();
        let music_source = imported_music_source(&item);
        let (ranked, _) = automatic_metadata_candidate_for_source(
            &current_candidates,
            preferred_language.as_str(),
            music_source,
        );
        let proposed = view
            .display
            .candidate
            .as_ref()
            .and_then(|id| {
                current_candidates
                    .iter()
                    .find(|candidate| &candidate.identity == id)
            })
            .or(ranked);
        let last_lookup_no_match = self
            .processing
            .last_metadata_refresh_no_match(item.collection_id, item.id)?;
        let proposed_candidate = proposed.map(|value| value.identity.clone());
        // A label for every provider the page can name: each match's, and
        // whichever one the shown name and fields come from.
        let provider_labels = view
            .candidates
            .iter()
            .map(|candidate| &candidate.identity.provider)
            .chain(
                std::iter::once(&view.display.title)
                    .chain(view.display.subtitle.as_ref())
                    .chain(view.display.domain_fields.values())
                    .filter_map(|text| match &text.source {
                        MetadataValueSource::Candidate { identity } => Some(&identity.provider),
                        _ => None,
                    }),
            )
            .chain(
                view.display
                    .candidate
                    .iter()
                    .map(|identity| &identity.provider),
            )
            .map(|provider| {
                (
                    provider.0.clone(),
                    collector_modules::metadata_provider_label(&provider.0),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let candidates = view
            .candidates
            .into_iter()
            .map(|candidate| MetadataCandidateView {
                current: current.contains(&candidate.identity),
                selected: view.authority.selected_candidate.as_ref() == Some(&candidate.identity),
                unmatched: (view.authority.selected_candidate.as_ref()
                    == Some(&candidate.identity)
                    || view.authority.automatic_candidate.as_ref() == Some(&candidate.identity))
                    && !current.contains(&candidate.identity),
                provider_priority: candidate.provider_priority,
                details: safe_candidate_details(&candidate),
                music_layout: music_layout(&candidate),
                accepted_automatically: view.authority.selected_candidate.is_none()
                    && view.display.candidate.as_ref() == Some(&candidate.identity),
                provider_label: collector_modules::metadata_provider_label(
                    &candidate.identity.provider.0,
                ),
                identity: candidate.identity,
                title: candidate.title,
                subtitle: candidate.subtitle,
                artwork: candidate.artwork,
                complete_identity: candidate.complete_identity,
                strength: candidate.strength,
            })
            .collect();
        let identification = if games {
            self.recorded_game_identifications(&item)?
                .into_iter()
                .next()
        } else {
            None
        };
        let missing_audio = entry_missing_audio(&item);
        // Albums made of several imports: whether, and which, need numbers.
        let disc_choices = if review_reasons_for(&item.domain.module.0)
            .contains(&review_reasons::DISCS_NEED_NUMBERS)
        {
            let sources = self.music_disc_sources(&item)?;
            let overrides = crate::disc_numbering::read_music_overrides(
                view.authority.domain_overrides.as_ref(),
            )
            .unwrap_or_default();
            if crate::disc_numbering::discs_unnumbered(&sources, &overrides) {
                crate::disc_numbering::disc_choices(&sources, &overrides)
            } else {
                vec![]
            }
        } else {
            vec![]
        };
        let health = metadata_health(MetadataHealthInput {
            module: &item.domain.module.0,
            authority: &view.authority,
            display: &view.display,
            current_candidates: &current_candidates,
            language: preferred_language.as_str(),
            has_cover: item
                .assets
                .iter()
                .any(|asset| asset.kind == AssetKind::Cover),
            last_lookup_no_match,
            identification: identification.as_ref(),
            partial_saved_format: self.care.partial_saved_format(item.id)?,
            missing_audio: missing_audio
                .as_ref()
                .map(|(reason, files)| (*reason, files.as_str())),
            unnumbered_discs: (!disc_choices.is_empty()).then_some(disc_choices.len()),
            checks: &self.recorded_audio_check_reasons(&item)?,
            music_source,
        })?;
        // The same facts and words the Review list shows for this entry.
        let module = item.domain.module.0.as_str();
        let mut facts = health
            .reasons
            .iter()
            .map(|reason| {
                let stored = stored_reason_facts(
                    module,
                    *reason,
                    missing_audio.as_ref(),
                    identification.as_ref(),
                );
                let mut facts = stored.facts();
                if *reason == review_reasons::DISCS_NEED_NUMBERS {
                    facts.discs = Some(disc_choices.clone());
                }
                (*reason, facts)
            })
            .collect::<Vec<_>>();
        let mut live = self
            .care
            .live_review_reasons(actor.user_id, item.id, module)?;
        // The reasons known once the tracks are read are saved only when the
        // background library build reaches the entry, so right after a
        // change the saved copy is missing or old. The entry's own review
        // works them out now from recorded results instead. While an import
        // of it still works they are not known yet, as in the Review list.
        let mut track_reasons_pending = false;
        let mut album_playback_note = None;
        // While an import works: why the album can't play as a whole.
        let mut pending_issue = None;
        if self.modules.supports_listening(&item.domain.module) {
            let derived = crate::review_states::derived_reasons();
            live.retain(|(reason, _)| !derived.contains(reason));
            let playback = self.entry_album_playback(actor, &item)?;
            if self.care.entry_import_working(actor.user_id, item.id)? {
                track_reasons_pending = true;
                if let Some(collector_api_types::AlbumPlaybackReadiness::NeedsAttention {
                    sentence,
                    issue,
                    ..
                }) = playback
                {
                    album_playback_note = Some(sentence);
                    pending_issue = Some(issue);
                }
            } else {
                let found = self.track_reading_reasons(actor, item.id, playback.as_ref())?;
                facts.extend(
                    found
                        .reasons
                        .into_iter()
                        .map(|(reason, stored)| (reason, stored.facts())),
                );
                album_playback_note = found.playback_note;
            }
        }
        facts.extend(live);
        // A reason the entry already shows (such as discs that need
        // numbers) may say the same thing as the album's sentence; then the
        // sentence is left out.
        if let Some(code) = pending_issue.and_then(crate::review_states::playback_reason)
            && facts.iter().any(|(reason, _)| *reason == code)
        {
            album_playback_note = None;
        }
        let review_reasons = review_reason_views(module, facts);
        let accepted_reasons = health
            .accepted
            .iter()
            .filter_map(|reason| review_reason_view(module, *reason, &ReviewReasonFacts::default()))
            .collect::<Vec<_>>();
        if read_revision != self.metadata_read_revision(actor, item_id)?.revision {
            return Err(Error::CatalogBusy);
        }
        Ok(MetadataReviewView {
            track_reasons_pending,
            album_playback_note,
            read_revision,
            terms: self
                .modules
                .descriptors()
                .into_iter()
                .find(|descriptor| descriptor.id == item.domain.module)
                .map_or_else(
                    || collector_modules::metadata_terms(&item.domain.module.0),
                    |descriptor| descriptor.metadata_terms,
                ),
            recognized_systems: if item.domain.module.0 == "org.junk.games" {
                collector_modules::games::standard_game_systems()
            } else {
                vec![]
            },
            catalog_identification: games,
            provider_labels,
            domain_schema_version: self
                .modules
                .descriptors()
                .into_iter()
                .find(|descriptor| descriptor.id == item.domain.module)
                .map(|descriptor| descriptor.schema_version),
            identification,
            item_id,
            revision: view.revision,
            authority: view.authority,
            display: view.display,
            candidates,
            providers: vec![
                provider(
                    collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
                    &collector_modules::metadata_provider_label(
                        collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
                    ),
                    music,
                    "Search by disc ID or album name.",
                ),
                provider(
                    collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
                    &collector_modules::metadata_provider_label(
                        collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
                    ),
                    music,
                    "Find cover art, save an image, then choose it as the cover.",
                ),
                provider(
                    collector_modules::music::DISCOGS_PROVIDER_ID,
                    "Discogs",
                    music,
                    "Fetch supplemental credits, labels, and dates from Discogs.",
                ),
            ],
            lookup_choices,
            catalog_sources,
            digital_source_eligible: digital_source_eligible(&item),
            permissions: MetadataPermissions { can_update },
            review_reasons,
            accepted_reasons,
            review_state: health.state,
            proposed_candidate,
            preferred_language,
        })
    }
}
