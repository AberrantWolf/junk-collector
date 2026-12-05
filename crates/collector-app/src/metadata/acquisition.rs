use super::*;

impl CollectionService {
    /// Dispatch one completed acquisition to its result action.
    pub fn complete_metadata_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: CompleteMetadataAcquisitionCommand,
        context: &CommandContext,
    ) -> Result<CompletedMetadataAcquisition> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let job = self.job(actor, command.job_id)?;
        if job.item_id != Some(item_id) || job.collection_id != Some(item.collection_id) {
            return Err(Error::NotFound);
        }
        if job.state != crate::JobState::Completed {
            return Err(Error::Conflict);
        }
        let Some(crate::JobResultView::CatalogSnapshot { snapshot_id, .. }) = job.result else {
            return Err(Error::Invalid("job has no metadata snapshot".into()));
        };
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        if snapshot.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
            let record = self.refresh_provider_metadata(
                actor,
                item_id,
                RefreshProviderMetadataCommand {
                    expected_revision: command.expected_revision,
                    snapshot_id,
                    source_observation_id: None,
                    artwork: Vec::new(),
                },
                context,
            )?;
            let outcome = record
                .observations
                .last()
                .ok_or_else(|| Error::Invalid("metadata refresh has no observation".into()))?
                .outcome;
            return Ok(CompletedMetadataAcquisition::Metadata {
                review: Box::new(self.metadata_review(actor, item_id)?),
                outcome,
            });
        }
        if snapshot.provider.0 != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID {
            return Err(Error::Invalid("job is not a metadata acquisition".into()));
        }
        let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
            snapshot.parsed_observation.parse()?;
        observation.validate()?;
        match observation.query {
            collector_modules::music::CoverArtArchiveQuery::Listing { .. } => {
                Ok(CompletedMetadataAcquisition::ArtworkOptions {
                    options: self.metadata_artwork_options(actor, item_id, snapshot_id)?,
                })
            }
            collector_modules::music::CoverArtArchiveQuery::Image { .. } => {
                let asset = self.publish_provider_artwork(
                    actor,
                    item_id,
                    PublishProviderArtworkCommand { snapshot_id },
                    context,
                )?;
                Ok(CompletedMetadataAcquisition::ArtworkPublished {
                    asset: Box::new(self.asset_presented(
                        actor,
                        item.collection_id,
                        asset.asset.id,
                    )?),
                })
            }
        }
    }

    pub fn acquire_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: AcquireMetadataCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        match command {
            AcquireMetadataCommand::DigitalAlbumChoice { .. } => Err(Error::Invalid(
                "Use the metadata resolution workflow for a digital album choice".into(),
            )),
            AcquireMetadataCommand::MusicBrainzRelease {
                release_id,
                refresh,
                ..
            } => {
                let release_id =
                    collector_modules::music::parse_musicbrainz_release_id(&release_id)
                        .ok_or_else(|| {
                            Error::Invalid("Enter a valid MusicBrainz release ID or URL.".into())
                        })?;
                self.enqueue_musicbrainz_metadata_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::MusicBrainzQuery::ReleaseId {
                        release_id,
                        refresh,
                    },
                    context,
                )
            }
            AcquireMetadataCommand::MusicBrainzDisc { disc_id, refresh } => self
                .enqueue_musicbrainz_metadata_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::MusicBrainzQuery::DiscId { disc_id, refresh },
                    context,
                ),
            AcquireMetadataCommand::MusicBrainzSearch { query, refresh } => self
                .enqueue_musicbrainz_metadata_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::MusicBrainzQuery::Search { query, refresh },
                    context,
                ),
            AcquireMetadataCommand::DiscogsRelease {
                release_id,
                refresh,
                explicit_link,
            } => self.enqueue_discogs_metadata_acquisition(
                actor,
                item_id,
                &release_id,
                refresh,
                explicit_link,
                context,
            ),
            AcquireMetadataCommand::CoverArtRelease {
                release_id,
                image_id,
            } => {
                let query = match image_id {
                    Some(image_id) => collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id,
                        image_id,
                    },
                    None => collector_modules::music::CoverArtArchiveQuery::Listing { release_id },
                };
                self.enqueue_cover_art_acquisition(actor, item_id, query, context)
            }
            AcquireMetadataCommand::CoverArtListing { candidate } => {
                self.validate_musicbrainz_candidate(actor, item_id, &candidate)?;
                self.enqueue_cover_art_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::CoverArtArchiveQuery::Listing {
                        release_id: candidate.provider_record_id,
                    },
                    context,
                )
            }
            AcquireMetadataCommand::CoverArtImage {
                candidate,
                image_id,
            } => {
                self.validate_musicbrainz_candidate(actor, item_id, &candidate)?;
                self.enqueue_cover_art_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id: candidate.provider_record_id,
                        image_id,
                    },
                    context,
                )
            }
        }
    }

    pub fn apply_metadata_snapshot(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: ApplyMetadataSnapshotCommand,
        context: &CommandContext,
    ) -> Result<MetadataReviewView> {
        self.refresh_provider_metadata(
            actor,
            item_id,
            RefreshProviderMetadataCommand {
                expected_revision: command.expected_revision,
                snapshot_id: command.snapshot_id,
                source_observation_id: command.source_observation_id,
                artwork: command.artwork,
            },
            context,
        )?;
        self.metadata_review(actor, item_id)
    }

    pub fn with_artwork_source(mut self, provider: std::sync::Arc<dyn ArtworkSourcePort>) -> Self {
        self.artwork_source = Some(provider);
        self
    }

    pub fn with_musicbrainz_edition_lookup(
        mut self,
        provider: std::sync::Arc<dyn MusicBrainzEditionLookupPort>,
    ) -> Self {
        self.musicbrainz_edition_lookup = Some(provider);
        self
    }

    pub fn metadata_artwork_preview(
        &self,
        actor: &Principal,
        item_id: ItemId,
        snapshot_id: SnapshotId,
        image_id: &str,
        cancelled: &dyn Fn() -> Result<bool>,
    ) -> Result<ArtworkPreview> {
        // Reuse collection authorization and verified listing parsing. A caller
        // cannot turn this into an arbitrary URL/image proxy.
        let option = self
            .metadata_artwork_options(actor, item_id, snapshot_id)?
            .into_iter()
            .find(|option| option.image_id == image_id)
            .ok_or(Error::NotFound)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        let preview = self
            .artwork_source
            .as_ref()
            .ok_or_else(|| Error::Unavailable("Cover previews are not set up.".into()))?
            .preview(&option.release_id, &option.image_id, cancelled)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if preview.bytes.is_empty()
            || preview.bytes.len() as u64 > MAX_ARTWORK_PREVIEW_BYTES
            || !matches!(
                preview.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/webp"
            )
        {
            return Err(Error::Unavailable(
                "Invalid or oversized cover preview.".into(),
            ));
        }
        Ok(preview)
    }

    pub fn metadata_artwork_options(
        &self,
        actor: &Principal,
        item_id: ItemId,
        snapshot_id: SnapshotId,
    ) -> Result<Vec<MetadataArtworkOption>> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        if snapshot.provider.0 != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID {
            return Err(Error::Invalid(
                "artwork choices require a Cover Art Archive listing".into(),
            ));
        }
        let parser = self
            .catalog_parsers
            .get(&snapshot.provider.0)
            .ok_or_else(|| Error::Unavailable("artwork provider parser is unavailable".into()))?;
        let mut reader = self.processing.snapshot_bytes(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let parsed = parser.parse_snapshot(&snapshot, reader.as_mut(), &mut || Ok(false))?;
        let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
            parsed.observation.parse()?;
        if !matches!(
            observation.query,
            collector_modules::music::CoverArtArchiveQuery::Listing { .. }
        ) {
            return Err(Error::Invalid(
                "artwork choices require a Cover Art Archive listing".into(),
            ));
        }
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

    pub(super) fn validate_musicbrainz_candidate(
        &self,
        actor: &Principal,
        item_id: ItemId,
        candidate: &MetadataCandidateIdentity,
    ) -> Result<()> {
        if candidate.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID
            || !self
                .metadata_view(actor, item_id)?
                .candidates
                .iter()
                .any(|value| &value.identity == candidate)
        {
            return Err(Error::Invalid(
                "artwork lookup requires an observed MusicBrainz release candidate".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn apply_import_album_selection(
        &self,
        intent: &crate::GuidedIngestIntent,
        import: &crate::ImportRecord,
        item: &Item,
    ) -> Result<()> {
        // A folder of an album group: once its files are read, the album's
        // discs are numbered (tags, then folder names, then listing order).
        let grouped = intent
            .bulk_context
            .as_ref()
            .is_some_and(|context| context.album_order.is_some());
        if !grouped
            && !import
                .view
                .files
                .iter()
                .any(|file| file.album_selected.is_some())
        {
            return Ok(());
        }
        let Some(manifest) =
            self.recorded_file_tracks(item.collection_id, import.view.representation_id)?
        else {
            return Ok(());
        };
        let actor = Principal {
            user_id: intent.user_id,
            administrator: false,
            device_id: None,
        };
        let context = CommandContext::new(format!("import-album-selection-{}", intent.import_id))?;
        self.execute_command(
            &actor,
            &context,
            "import.album-selection",
            &(intent.import_id, &import.view.files),
            |effects| {
                let item = self.reader.item(item.id)?;
                self.content_write_eligibility(&actor, item.collection_id)?;
                let LoadedMetadataAuthority {
                    revision,
                    mut authority,
                    legacy,
                    current,
                } = self.authority_or_inventory(&item)?;
                let mut overrides = crate::disc_numbering::read_music_overrides(
                    authority.domain_overrides.as_ref(),
                )?;
                let previous = overrides.track_overrides.clone();
                let positions = previous
                    .iter()
                    .enumerate()
                    .filter(|(_, edit)| {
                        edit.source_representation_id == import.view.representation_id
                    })
                    .map(|(index, edit)| (edit.track_position, index))
                    .collect::<BTreeMap<_, _>>();
                for track in &manifest.tracks {
                    let file = import
                        .view
                        .files
                        .get(track.file_index)
                        .ok_or(Error::Conflict)?;
                    // A reviewed choice; tags, folder names and order are
                    // settled for the whole album below.
                    let disc = file.album_disc_position;
                    if file.album_selected.is_none() && disc.is_none() {
                        continue;
                    }
                    let selected = file.album_selected;
                    if let Some(index) = positions.get(&track.position) {
                        let edit = &mut overrides.track_overrides[*index];
                        if let Some(selected) = selected {
                            edit.album_selected.get_or_insert(selected);
                        }
                        if edit.disc_position.is_none() {
                            edit.disc_position = disc;
                        }
                        if edit.display_position.is_none() {
                            edit.display_position = file.album_display_position;
                        }
                    } else {
                        overrides.track_overrides.push(
                            collector_modules::disc_audio::TrackMetadataOverride {
                                source_representation_id: import.view.representation_id,
                                track_position: track.position,
                                album_selected: selected,
                                disc_position: disc,
                                display_position: file.album_display_position,
                                title: None,
                            },
                        );
                    }
                }
                if grouped {
                    let sources = self.music_disc_sources(&item)?;
                    crate::disc_numbering::number_automatically(&mut overrides, &sources, true);
                }
                authority.domain_overrides = Some(ModuleData {
                    module: item.domain.module.clone(),
                    schema_version: item.domain.schema_version,
                    payload: RawJson::from_value(
                        serde_json::to_value(overrides)
                            .map_err(|error| Error::Invalid(error.to_string()))?,
                    ),
                });
                self.modules
                    .validate_metadata_authority(&item.domain.module, &authority)
                    .map_err(Error::from)?;
                self.validate_listening_track_edits(&item, &authority, &previous)?;
                let candidates = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?;
                let active =
                    current_metadata_candidates(&authority, &candidates, current.as_deref())?;
                let record = MetadataAuthorityRecord {
                    resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                    inventory: Some((&item).into()),
                    collection_id: item.collection_id,
                    item_id: item.id,
                    revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                    display: Some(resolve_metadata_display(
                        &item,
                        &authority,
                        &active,
                        &self.metadata_language(actor.user_id)?,
                    )?),
                    authority,
                    observations: legacy,
                    current_candidates: current,
                    updated_at: self.authentication.now(),
                };
                effects.publish_metadata_authority(
                    TransactionId::new(),
                    record,
                    Some(crate::ItemEffectContext {
                        item_id: item.id,
                        generation: item.lifecycle.generation,
                        source: crate::ItemEffectSource::GuidedImport(intent.import_id),
                    }),
                )
            },
        )
    }

    pub fn update_metadata_authority(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: UpdateMetadataAuthorityCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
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
            "metadata.authority.update",
            &request,
            |effects| {
                let LoadedMetadataAuthority {
                    revision,
                    mut authority,
                    legacy,
                    current,
                } = self.authority_or_inventory(&item)?;
                if revision != command.expected_revision {
                    return Err(Error::Conflict);
                }
                let previous_music_overrides = authority
                    .domain_overrides
                    .as_ref()
                    .and_then(|overrides| {
                        overrides
                            .payload
                            .parse::<collector_modules::music::MusicMetadataOverrides>()
                            .ok()
                    })
                    .unwrap_or_default();
                let mut candidates = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?;
                merge_metadata_candidates(
                    &mut candidates,
                    legacy.iter().flat_map(|value| &value.candidates),
                )?;
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetAlbumOverrides { .. }
                ) && item.domain.module.0 != "org.junk.music"
                {
                    return Err(Error::Invalid(
                        "album overrides require a music album".into(),
                    ));
                }
                if let MetadataAuthorityChange::AcceptReview { reason, .. } = &command.change
                    && !collector_modules::review::acceptable(&item.domain.module.0, *reason)
                {
                    return Err(Error::Invalid(
                        "this review reason must be fixed, not accepted".into(),
                    ));
                }
                if let MetadataAuthorityChange::KeepSeparate { item_ids } = &command.change {
                    for id in item_ids {
                        let other = self.reader.item(*id)?;
                        if *id == item.id || other.collection_id != item.collection_id {
                            return Err(Error::Invalid(
                                "Only other entries of this collection can be kept separate."
                                    .into(),
                            ));
                        }
                    }
                }
                if let MetadataAuthorityChange::NumberDiscs { discs } = &command.change {
                    if !collector_modules::review::reasons_for(&item.domain.module.0)
                        .contains(&crate::review_reasons::DISCS_NEED_NUMBERS)
                    {
                        return Err(Error::Invalid(
                            "Only albums made of several discs can be numbered.".into(),
                        ));
                    }
                    let sources = self.music_disc_sources(&item)?;
                    // Read the saved choices strictly: writing back a default
                    // would lose names, versions and disc choices we could
                    // not read.
                    let mut overrides = crate::disc_numbering::read_music_overrides(
                        authority.domain_overrides.as_ref(),
                    )?;
                    let changed = if discs.is_empty() {
                        // Only numbers the rules can give without guessing;
                        // otherwise say so, so the form asks a person.
                        let changed = crate::disc_numbering::number_automatically(
                            &mut overrides,
                            &sources,
                            false,
                        );
                        if crate::disc_numbering::discs_unnumbered(&sources, &overrides) {
                            return Err(Error::Invalid(
                                "Some imports can't be numbered automatically. Give each one its disc number."
                                    .into(),
                            ));
                        }
                        changed
                    } else {
                        crate::disc_numbering::number_explicitly(&mut overrides, &sources, discs)?
                    };
                    if changed {
                        authority.domain_overrides = Some(ModuleData {
                            module: item.domain.module.clone(),
                            schema_version: item.domain.schema_version,
                            payload: RawJson::from_value(
                                serde_json::to_value(&overrides)
                                    .map_err(|error| Error::Invalid(error.to_string()))?,
                            ),
                        });
                    }
                }
                apply_authority_change(&mut authority, &command.change, &candidates)?;
                self.modules
                    .validate_metadata_authority(&eligibility.owner, &authority)
                    .map_err(Error::from)?;
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetDomainOverrides { .. }
                        | MetadataAuthorityChange::SetAlbumOverrides {
                            digital_source: Some(_),
                            ..
                        }
                ) && item.domain.module.0 == "org.junk.music"
                {
                    let next: collector_modules::music::MusicMetadataOverrides = authority
                        .domain_overrides
                        .as_ref()
                        .ok_or(Error::Conflict)?
                        .payload
                        .parse()?;
                    if next.digital_source.is_some()
                        && next.digital_source != previous_music_overrides.digital_source
                        && !digital_source_eligible(&item)
                    {
                        return Err(Error::Invalid(
                            "digital source requires a digital-only album".into(),
                        ));
                    }
                    self.validate_listening_track_edits(
                        &item,
                        &authority,
                        &previous_music_overrides.track_overrides,
                    )?;
                    validate_music_disc_assignment_change(
                        &item,
                        &authority,
                        &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
                        &previous_music_overrides.disc_assignments,
                    )?;
                }
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetDomainOverrides { .. }
                ) && item.domain.module.0 == "org.junk.games"
                {
                    let previous = self.listening_track_overrides(&item)?;
                    self.validate_listening_track_edits(&item, &authority, &previous)?;
                }
                if let MetadataAuthorityChange::SetArtworkChoice { asset_id } = &command.change
                    && !self
                        .content
                        .asset_states_for_item(item.id)?
                        .iter()
                        .any(|state| {
                            !state.deleted
                                && state.asset.id == *asset_id
                                && state.asset.kind != AssetKind::Document
                        })
                {
                    return Err(Error::Invalid(
                        "metadata artwork choice is not an active asset for this item".into(),
                    ));
                }
                authority.automatic_language =
                    Some(LanguageTag::new(self.metadata_language(actor.user_id)?)?);
                let active =
                    current_metadata_candidates(&authority, &candidates, current.as_deref())?;
                self.reassess_music_edition(
                    &item,
                    &mut authority,
                    &active,
                    &self.metadata_language(actor.user_id)?,
                )?;
                let record = MetadataAuthorityRecord {
                    resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                    inventory: Some((&item).into()),
                    collection_id: item.collection_id,
                    item_id,
                    revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                    display: Some(resolve_metadata_display(
                        &item,
                        &authority,
                        &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
                        &self.metadata_language(actor.user_id)?,
                    )?),
                    authority,
                    observations: legacy,
                    current_candidates: current,
                    updated_at: Utc::now(),
                };
                record.validate()?;
                effects.publish_metadata_authority(TransactionId::new(), record.clone(), None)?;
                Ok(record)
            },
        )
    }

    pub fn refresh_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: RefreshMetadataCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
        command.observation.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, &command);
        self.execute_command(actor, context, "metadata.refresh", &request, |effects| {
            self.refresh_metadata_effect(
                &item,
                &eligibility.owner,
                &command,
                &self.metadata_language(actor.user_id)?,
                None,
                effects,
            )
        })
    }

    pub(crate) fn refresh_metadata_effect(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshMetadataCommand,
        preferred_language: &str,
        claim: Option<&JobClaim>,
        effects: &dyn ProcessingPort,
    ) -> Result<MetadataAuthorityRecord> {
        command.observation.validate()?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: mut observations,
            current,
        } = self.authority_or_inventory(item)?;
        if revision != command.expected_revision {
            return Err(Error::Conflict);
        }
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            observations.iter().flat_map(|value| &value.candidates),
        )?;
        let assets = self.content.asset_states_for_item(item.id)?;
        if command
            .observation
            .candidates
            .iter()
            .filter_map(|candidate| candidate.artwork)
            .any(|id| {
                !assets
                    .iter()
                    .any(|state| !state.deleted && state.asset.id == id)
            })
        {
            return Err(Error::Invalid(
                "metadata artwork is not an active asset for this item".into(),
            ));
        }
        let previous_current = current.unwrap_or_else(|| {
            candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect()
        });
        let previous_choice = authority
            .selected_candidate
            .as_ref()
            .and_then(|identity| candidates.iter().find(|value| &value.identity == identity))
            .cloned();
        let is_supplemental_discogs = command
            .observation
            .raw_observation
            .parse::<serde_json::Value>()
            .ok()
            .and_then(|v| v.get("provider").and_then(|p| p.as_str()).map(String::from))
            .as_deref()
            == Some(collector_modules::music::DISCOGS_PROVIDER_ID)
            || (!command.observation.candidates.is_empty()
                && command.observation.candidates.iter().all(|c| {
                    c.identity.provider.0 == collector_modules::music::DISCOGS_PROVIDER_ID
                }));
        let available = command.observation.outcome != MetadataRefreshOutcome::Unavailable;
        let mut current = if is_supplemental_discogs || !available {
            previous_current.clone()
        } else {
            command
                .observation
                .candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect::<Vec<_>>()
        };
        // Disc-by-disc lookups contribute to one evolving edition decision.
        // Replace returned release versions, but keep other current strong matches;
        // a response for disc 2 must not erase viable editions learned from disc 1.
        if available && !is_supplemental_discogs && item.domain.module.0 == "org.junk.music" {
            let incoming = command
                .observation
                .candidates
                .iter()
                .map(|candidate| {
                    (
                        &candidate.identity.provider,
                        &candidate.identity.provider_record_id,
                    )
                })
                .collect::<BTreeSet<_>>();
            for id in &previous_current {
                if !incoming.contains(&(&id.provider, &id.provider_record_id))
                    && candidates.iter().any(|candidate| {
                        &candidate.identity == id
                            && candidate.complete_identity
                            && candidate.strength != MatchStrength::Name
                    })
                {
                    current.push(id.clone());
                }
            }
        }
        current.sort();
        current.dedup();
        if is_supplemental_discogs {
            // Skip inserting a duplicate candidate row when a Discogs refetch returns identical
            // content to an already-stored candidate for the same release ID.
            let incoming_for_merge: Vec<MetadataCandidateObservation> = command
                .observation
                .candidates
                .iter()
                .filter(|incoming| {
                    !candidates.iter().any(|existing| {
                        existing.identity.provider == incoming.identity.provider
                            && existing.identity.provider_record_id
                                == incoming.identity.provider_record_id
                            && metadata_candidates_equivalent(existing, incoming)
                    })
                })
                .cloned()
                .collect();
            merge_metadata_candidates(&mut candidates, &incoming_for_merge)?;
            let explicit_link = command
                .observation
                .raw_observation
                .parse::<serde_json::Value>()
                .ok()
                .and_then(|v| v.get("explicit_link").and_then(|b| b.as_bool()))
                .unwrap_or(false);
            if let Some(discogs) = command.observation.candidates.first() {
                if explicit_link {
                    authority.domain_overrides = Some(
                        collector_modules::music::set_discogs_release_id(
                            authority.domain_overrides.as_ref(),
                            &discogs.identity.provider_record_id,
                        )
                        .map_err(Error::from)?,
                    );
                } else {
                    authority.domain_overrides = collector_modules::music::clear_discogs_detached(
                        authority.domain_overrides.as_ref(),
                    )
                    .map_err(Error::from)?;
                }
            }
        } else {
            merge_metadata_candidates(&mut candidates, &command.observation.candidates)?;
            if let Some(previous) = previous_choice.filter(|_| available) {
                let explicit_same_release_refresh = command.observation.candidates.len() == 1
                    && command.observation.candidates[0].identity.provider
                        == previous.identity.provider
                    && command.observation.candidates[0]
                        .identity
                        .provider_record_id
                        == previous.identity.provider_record_id
                    && matches!(
                        command.observation.candidates[0].strength,
                        MatchStrength::Identifier | MatchStrength::DiscLayout
                    );
                authority.selected_candidate = Some(
                    command
                        .observation
                        .candidates
                        .iter()
                        .find(|incoming| {
                            explicit_same_release_refresh
                                || metadata_candidates_equivalent(&previous, incoming)
                                || metadata_candidate_adds_artwork(&previous, incoming)
                                || metadata_candidate_adds_track_lengths(&previous, incoming)
                        })
                        .map(|incoming| incoming.identity.clone())
                        .unwrap_or(previous.identity),
                );
            }
        }
        authority.automatic_language = Some(LanguageTag::new(preferred_language)?);
        if !is_supplemental_discogs
            && available
            && !authority.detached
            && authority.selected_candidate.is_none()
        {
            let (automatic, _) = automatic_metadata_candidate_for_source(
                &command.observation.candidates,
                preferred_language,
                imported_music_source(item),
            );
            if let Some(automatic) = automatic {
                authority.automatic_candidate = Some(automatic.identity.clone());
            }
        }
        let active = current_metadata_candidates(&authority, &candidates, Some(&current))?;
        if !is_supplemental_discogs {
            self.reassess_music_edition(item, &mut authority, &active, preferred_language)?;
        }
        let preferred = authority
            .selected_candidate
            .iter()
            .chain(authority.automatic_candidate.iter())
            .collect::<Vec<_>>();
        let (_, consolidated) =
            maintenance::consolidate_matches(&candidates, &current, &preferred)?;
        current = consolidated;
        observations.push(command.observation.clone());
        self.modules
            .validate_metadata_authority(owner, &authority)
            .map_err(Error::from)?;
        let record = MetadataAuthorityRecord {
            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
            inventory: Some(item.into()),
            collection_id: item.collection_id,
            item_id: item.id,
            revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
            display: Some(resolve_metadata_display(
                item,
                &authority,
                &current_metadata_candidates(&authority, &candidates, Some(&current))?,
                preferred_language,
            )?),
            authority,
            observations,
            current_candidates: Some(current),
            updated_at: self.authentication.now(),
        };
        record.validate()?;
        if let Some(old) = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
        {
            let same_observation = match (old.observations.last(), record.observations.last()) {
                (Some(old), Some(new)) => {
                    let normalize =
                        |observation: &MetadataRefreshObservation| -> Result<serde_json::Value> {
                            let mut value = serde_json::to_value(observation)
                                .map_err(|e| Error::Invalid(e.to_string()))?;
                            if let Some(object) = value.as_object_mut() {
                                object.remove("id");
                                object.remove("observed_at");
                            }
                            // Snapshot references for empty/non-JSON responses describe
                            // content and interpretation, rather than an occurrence ID.
                            if let Some(raw) = value
                                .get_mut("raw_observation")
                                .and_then(|v| v.as_object_mut())
                                && raw.get("provider").and_then(|v| v.as_str())
                                    == Some(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
                                && raw.keys().all(|key| {
                                    matches!(
                                        key.as_str(),
                                        "provider"
                                            | "snapshot_id"
                                            | "snapshot_digest"
                                            | "outcome"
                                            | "observation"
                                    )
                                })
                                && let Some(id) = raw.get("snapshot_id").and_then(|v| {
                                    serde_json::from_value::<SnapshotId>(v.clone()).ok()
                                })
                                && let Ok(snapshot) = self.processing.snapshot(SnapshotQuery {
                                    collection_id: item.collection_id,
                                    snapshot_id: id,
                                })
                                && raw.get("snapshot_digest")
                                    == Some(
                                        &serde_json::to_value(&snapshot.digest)
                                            .map_err(|e| Error::Invalid(e.to_string()))?,
                                    )
                                && snapshot.provider.0
                                    == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                            {
                                let mut interpretation = snapshot.parsed_observation.value()?;
                                if let Some(query) = interpretation
                                    .get_mut("query")
                                    .and_then(|v| v.as_object_mut())
                                {
                                    query.remove("refresh");
                                }
                                raw.remove("snapshot_id");
                                raw.insert("observation".into(), interpretation);
                                raw.insert(
                                    "media_type".into(),
                                    serde_json::json!(snapshot.media_type),
                                );
                                raw.insert("bytes".into(), serde_json::json!(snapshot.bytes));
                            }
                            Ok(value)
                        };
                    normalize(old)? == normalize(new)?
                }
                _ => false,
            };
            if same_observation
                && serde_json::to_value(&old.inventory)
                    .map_err(|e| Error::Invalid(e.to_string()))?
                    == serde_json::to_value(&record.inventory)
                        .map_err(|e| Error::Invalid(e.to_string()))?
                && serde_json::to_value(&old.authority)
                    .map_err(|e| Error::Invalid(e.to_string()))?
                    == serde_json::to_value(&record.authority)
                        .map_err(|e| Error::Invalid(e.to_string()))?
                && old.display == record.display
                && old.current_candidates == record.current_candidates
                && old.resolution_policy == record.resolution_policy
            {
                return Ok(old);
            }
        }
        if let Some(claim) = claim {
            effects.publish_metadata_for_job(claim, record.clone())?;
        } else {
            effects.publish_metadata_authority(
                TransactionId::new(),
                record.clone(),
                command
                    .source_import
                    .map(|import| crate::ItemEffectContext {
                        item_id: item.id,
                        generation: item.lifecycle.generation,
                        source: crate::ItemEffectSource::GuidedImport(import),
                    }),
            )?;
        }
        Ok(record)
    }

    pub(crate) fn freeze_existing_dat_metadata(
        &self,
        user: UserId,
        item: &Item,
        job_id: collector_core::JobId,
    ) -> Result<crate::FrozenJobInput> {
        let eligibility = self.content_write_eligibility_for_user(user, item.collection_id)?;
        for representation in item.captures.iter().flat_map(|c| &c.representations) {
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
                for observation in page.items {
                    if observation.source_fingerprint == fingerprint
                        && observation.typed_result.module.0 == "org.junk.games"
                        && matches!(
                            observation.operation.as_str(),
                            "org.junk.games.catalog-verification"
                                | "org.junk.games.import-analysis"
                        )
                        && let Some(snapshot_id) = observation.snapshot_id
                    {
                        self.processing
                            .ensure_snapshot_current(item.id, snapshot_id)?;
                        return Ok(crate::FrozenJobInput::ExistingMetadata(
                            crate::FrozenExistingMetadata {
                                job_id,
                                item_id: item.id,
                                collection_id: item.collection_id,
                                inventory_revision: item.revision,
                                generation: item.lifecycle.generation,
                                snapshot_id,
                                source_observation_id: observation.id,
                                source: fingerprint,
                                binding: eligibility.binding,
                                language: LanguageTag::new(self.metadata_language(user)?)?,
                            },
                        ));
                    }
                }
                let Some(next) = page.next_cursor else {
                    break;
                };
                after = Some(
                    next.parse()
                        .map_err(|_| Error::Storage("invalid DAT observation cursor".into()))?,
                );
            }
        }
        Err(Error::Unavailable(
            "Check the original files against a game catalog before looking up names again.".into(),
        ))
    }
    pub(crate) fn run_existing_metadata(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        let Some(crate::FrozenJobInput::ExistingMetadata(frozen)) = &claim.frozen_input else {
            return Err(Error::Conflict);
        };
        frozen.validate()?;
        let item = self.reader.item(frozen.item_id)?;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.binding)?;
        if item.deleted
            || item.revision != frozen.inventory_revision
            || item.lifecycle.generation != frozen.generation
            || self
                .processing
                .recorded_source(item.collection_id, frozen.source.source)?
                != frozen.source
        {
            return Err(Error::Conflict);
        }
        self.processing
            .ensure_snapshot_current(item.id, frozen.snapshot_id)?;
        let observation_id = ObservationId(claim.id.0);
        if !self.processing.metadata_refresh_observed(
            item.collection_id,
            item.id,
            observation_id,
        )? {
            let revision = self.authority_or_inventory(&item)?.revision;
            let observation = self.provider_metadata_observation_controlled(
                &item,
                &eligibility.owner,
                &RefreshProviderMetadataCommand {
                    expected_revision: revision,
                    snapshot_id: frozen.snapshot_id,
                    source_observation_id: Some(frozen.source_observation_id),
                    artwork: vec![],
                },
                observation_id,
                &mut || {
                    self.jobs
                        .cancellation_requested(claim.id, &claim.claim_token)
                },
            )?;
            self.refresh_metadata_effect(
                &item,
                &eligibility.owner,
                &RefreshMetadataCommand {
                    source_import: None,
                    expected_revision: revision,
                    observation,
                },
                frozen.language.as_str(),
                Some(claim),
                self.processing.as_ref(),
            )?;
        }
        Ok(serde_json::json!({"item_id":item.id,"snapshot_id":frozen.snapshot_id}))
    }

    pub(crate) fn refresh_resolution_metadata(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
        artwork: Vec<ProviderArtworkLink>,
        stage: &str,
    ) -> Result<(MetadataAuthorityRecord, MetadataRefreshOutcome)> {
        // Discs of one album resolve in parallel jobs that save to the same
        // entry, so another job can save between reading the revision and
        // saving here. This save carries no curator decision: it applies a
        // stored provider response, which merges with what the other discs
        // found. Read the entry again and retry rather than failing the step.
        const ATTEMPTS: usize = 5;
        for attempt in 1.. {
            match self.refresh_resolution_metadata_once(
                claim,
                frozen,
                snapshot_id,
                artwork.clone(),
                stage,
            ) {
                Err(Error::Conflict) if attempt < ATTEMPTS => continue,
                result => return result,
            }
        }
        unreachable!("the retry loop returns on its last attempt")
    }

    pub(super) fn refresh_resolution_metadata_once(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
        artwork: Vec<ProviderArtworkLink>,
        stage: &str,
    ) -> Result<(MetadataAuthorityRecord, MetadataRefreshOutcome)> {
        let item = self.resolution_item(claim, frozen)?;
        let observation_id = ObservationId(deterministic_inventory_uuid(
            claim.user_id,
            stage,
            &claim.id.to_string(),
        ));
        let revision = self.authority_or_inventory(&item)?.revision;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        let observation = self.provider_metadata_observation_controlled(
            &item,
            &eligibility.owner,
            &RefreshProviderMetadataCommand {
                expected_revision: revision,
                snapshot_id,
                source_observation_id: None,
                artwork,
            },
            observation_id,
            &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            },
        )?;
        // A resumed text stage must recover its outcome from the validated
        // snapshot, not the authority's disposable observation list. Otherwise
        // yielding for artwork acquisition can silently skip artwork on resume.
        let outcome = observation.outcome;
        if self
            .processing
            .metadata_refresh_observed(item.collection_id, item.id, observation_id)?
        {
            let record = self
                .processing
                .metadata_authority(item.collection_id, item.id)?
                .ok_or(Error::Conflict)?;
            return Ok((record, outcome));
        }
        let record = self.refresh_metadata_effect(
            &item,
            &eligibility.owner,
            &RefreshMetadataCommand {
                source_import: None,
                expected_revision: revision,
                observation,
            },
            frozen.language.as_str(),
            Some(claim),
            self.processing.as_ref(),
        )?;
        Ok((record, outcome))
    }

    pub(crate) fn select_resolution_artwork(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        asset: AssetId,
    ) -> Result<()> {
        let item = self.resolution_item(claim, frozen)?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: observations,
            current,
        } = self.authority_or_inventory(&item)?;
        if authority.artwork_choice == Some(asset) {
            return Ok(());
        }
        if revision != frozen.authority_revision {
            return Err(Error::Conflict);
        }
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            observations.iter().flat_map(|value| &value.candidates),
        )?;
        apply_authority_change(
            &mut authority,
            &MetadataAuthorityChange::SetArtworkChoice { asset_id: asset },
            &candidates,
        )?;
        let display = resolve_metadata_display(
            &item,
            &authority,
            &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
            frozen.language.as_str(),
        )?;
        let published = self.processing.publish_metadata_for_job(
            claim,
            MetadataAuthorityRecord {
                resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                inventory: Some((&item).into()),
                collection_id: item.collection_id,
                item_id: item.id,
                revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                authority,
                observations,
                current_candidates: current,
                display: Some(display),
                updated_at: self.authentication.now(),
            },
        );
        match published {
            Err(Error::Conflict) => {
                // A concurrent equal selection can commit after our read. Only
                // accept the requested choice; never replay stale other fields.
                let current = self.resolution_item(claim, frozen)?;
                if self
                    .authority_or_inventory(&current)?
                    .authority
                    .artwork_choice
                    == Some(asset)
                {
                    Ok(())
                } else {
                    Err(Error::Conflict)
                }
            }
            result => result,
        }
    }

    pub(super) fn authority_or_inventory(&self, item: &Item) -> Result<LoadedMetadataAuthority> {
        if let Some(record) = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
        {
            let authority = metadata_authority_for_inventory(item, &record)?;
            return Ok(LoadedMetadataAuthority {
                revision: record.revision,
                authority,
                legacy: Vec::new(),
                current: if record.revision.0 <= item.lifecycle.automatic_metadata_through
                    && item.lifecycle.automatic_metadata_through > 0
                {
                    Some(vec![])
                } else {
                    record.current_candidates
                },
            });
        }
        let mut authority = MetadataAuthority {
            field_overrides: vec![MetadataFieldOverride {
                field: MetadataField::Title,
                value: item.title.clone(),
                language: None,
            }],
            ..Default::default()
        };
        if !item.subtitle.is_empty() {
            authority.field_overrides.push(MetadataFieldOverride {
                field: MetadataField::Subtitle,
                value: item.subtitle.clone(),
                language: None,
            });
        }
        for (field, value) in &item.metadata.overrides {
            authority
                .preserved_field_overrides
                .push(RawJson::from_value(
                    serde_json::json!({"field": field, "value": value}),
                ));
        }
        let mut legacy_candidates = item
            .metadata
            .candidates
            .iter()
            .map(|candidate| MetadataCandidateObservation {
                identity: MetadataCandidateIdentity {
                    provider: candidate.provider.clone(),
                    provider_record_id: candidate.id.clone(),
                    provider_record_version: None,
                },
                title: MetadataText {
                    value: candidate.title.clone(),
                    language: Some(candidate.language.clone()),
                },
                subtitle: (!candidate.subtitle.is_empty()).then(|| MetadataText {
                    value: candidate.subtitle.clone(),
                    language: Some(candidate.language.clone()),
                }),
                artwork: None,
                complete_identity: candidate.strength == MatchStrength::CompleteHashes,
                strength: candidate.strength,
                provider_priority: u16::MAX,
                observation: candidate.observation.clone(),
            })
            .collect::<Vec<_>>();
        legacy_candidates.sort_by(|left, right| left.identity.cmp(&right.identity));
        if let Some(selected) = &item.metadata.selected {
            let mut matches = legacy_candidates
                .iter()
                .filter(|candidate| candidate.identity.provider_record_id == *selected);
            if let Some(candidate) = matches.next()
                && matches.next().is_none()
            {
                authority.selected_candidate = Some(candidate.identity.clone());
                authority.detached = false;
            }
        }
        authority.validate()?;
        let observations = if legacy_candidates.is_empty() && item.metadata.overrides.is_empty() {
            Vec::new()
        } else {
            vec![MetadataRefreshObservation {
                id: legacy_observation_id(item.id),
                outcome: if legacy_candidates.is_empty() {
                    MetadataRefreshOutcome::NoMatch
                } else {
                    MetadataRefreshOutcome::Candidates
                },
                candidates: legacy_candidates,
                raw_observation: RawJson::from_value(
                    serde_json::to_value(&item.metadata)
                        .map_err(|error| Error::Invalid(error.to_string()))?,
                ),
                observed_at: item.updated_at,
            }]
        };
        Ok(LoadedMetadataAuthority {
            revision: Revision(0),
            authority,
            legacy: observations,
            current: None,
        })
    }
}

impl CollectionService {
    /// The game identifications recorded for the entry's current files, one
    /// per file set that has one, in import order. Reads recorded results
    /// only, never the files.
    pub(crate) fn recorded_game_identifications(
        &self,
        item: &Item,
    ) -> Result<Vec<collector_modules::games::GameIdentification>> {
        let mut found = Vec::new();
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
                    operation: Some(OperationId::new("org.junk.games.identify")?),
                    after,
                    limit: 100,
                })?;
                if let Some(observation) = page
                    .items
                    .iter()
                    .find(|o| o.source_fingerprint == fingerprint)
                {
                    found.push(observation.typed_result.payload.parse()?);
                    break;
                }
                after = page
                    .next_cursor
                    .map(|value| value.parse())
                    .transpose()
                    .map_err(|_| Error::Conflict)?;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// The one standard system the entry's game files point to, by their
    /// header or their system-specific extension (see `catalog_systems`).
    /// `None` when nothing is recorded, or when the files of any import, or
    /// of several imports together, leave more than one system open. It is
    /// what the files suggest, not a catalog match.
    pub(crate) fn detected_game_system(&self, item: &Item) -> Result<Option<String>> {
        let identifications = self.recorded_game_identifications(item)?;
        Ok(detected_system(&identifications))
    }

    pub(crate) fn apply_reviewed_digital_metadata(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        reviewed: &crate::ReviewedDigitalMatch,
    ) -> Result<MetadataAuthorityRecord> {
        let item = self.resolution_item(claim, frozen)?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: observations,
            current,
        } = self.authority_or_inventory(&item)?;
        let candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        let candidate = candidates
            .iter()
            .filter(|c| {
                c.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                    && c.identity.provider_record_id == reviewed.release_id
            })
            .find(|c| current.as_ref().is_none_or(|ids| ids.contains(&c.identity)))
            .ok_or(Error::Conflict)?;
        let mut overrides = authority
            .domain_overrides
            .as_ref()
            .map(|v| {
                v.payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
            })
            .transpose()?
            .unwrap_or_default();
        let before = serde_json::to_value((&authority, &overrides))
            .map_err(|e| Error::Storage(e.to_string()))?;
        let manual = item
            .domain
            .payload
            .parse::<collector_modules::music::MusicItemData>()?;
        for proposed in &reviewed.tracks {
            if let Some(old) = overrides.track_overrides.iter_mut().find(|v| {
                v.source_representation_id == proposed.source_representation_id
                    && v.track_position == proposed.track_position
            }) {
                // Existing manual values always retain authority.
                if old.title.is_none()
                    && crate::manual_music_track_title(&manual.tracks, proposed.track_position)
                        .is_none()
                {
                    old.title = proposed.title.clone();
                }
                if old.disc_position.is_none() {
                    old.disc_position = proposed.disc_position;
                }
                if old.display_position.is_none() {
                    old.display_position = proposed.display_position;
                }
            } else {
                let mut proposed = proposed.clone();
                if crate::manual_music_track_title(&manual.tracks, proposed.track_position)
                    .is_some()
                {
                    proposed.title = None;
                }
                overrides.track_overrides.push(proposed);
            }
        }
        // For CD sources whose tracks all mapped to one release medium, also record
        // the disc assignment so music disc coverage reflects the chosen disc.
        let mut cd_discs: std::collections::BTreeMap<
            RepresentationId,
            std::collections::BTreeSet<u16>,
        > = std::collections::BTreeMap::new();
        for proposed in &reviewed.tracks {
            if let Some(disc) = proposed.disc_position {
                cd_discs
                    .entry(proposed.source_representation_id)
                    .or_default()
                    .insert(disc);
            }
        }
        for (source_id, discs) in cd_discs {
            if discs.len() == 1
                && self
                    .recorded_music_layout(item.collection_id, source_id)?
                    .is_some()
                && !overrides.disc_assignments.iter().any(|a| {
                    a.source_representation_id == source_id && a.release_id == reviewed.release_id
                })
            {
                let medium_position = *discs.iter().next().unwrap();
                overrides
                    .disc_assignments
                    .retain(|a| a.source_representation_id != source_id);
                overrides
                    .disc_assignments
                    .push(collector_modules::music::MusicDiscAssignment {
                        release_id: reviewed.release_id.clone(),
                        source_representation_id: source_id,
                        medium_position,
                    });
            }
        }
        authority.selected_candidate = Some(candidate.identity.clone());
        authority.detached = false;
        authority.domain_overrides = Some(ModuleData {
            module: item.domain.module.clone(),
            schema_version: item.domain.schema_version,
            payload: RawJson::from_value(
                serde_json::to_value(&overrides).map_err(|e| Error::Invalid(e.to_string()))?,
            ),
        });
        let changed = before
            != serde_json::to_value((&authority, &overrides))
                .map_err(|e| Error::Storage(e.to_string()))?;
        self.validate_listening_track_edits(&item, &authority, &[])?;
        let active = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        let record = MetadataAuthorityRecord {
            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
            inventory: Some((&item).into()),
            collection_id: item.collection_id,
            item_id: item.id,
            revision: if changed {
                Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?)
            } else {
                revision
            },
            display: Some(resolve_metadata_display(
                &item,
                &authority,
                &active,
                frozen.language.as_str(),
            )?),
            authority,
            observations,
            current_candidates: current,
            updated_at: self.authentication.now(),
        };
        if changed {
            self.processing
                .publish_metadata_for_job(claim, record.clone())?;
        }
        Ok(record)
    }
}
