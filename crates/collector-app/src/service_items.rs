use crate::*;

impl CollectionService {
    pub fn new<C>(catalog: Arc<C>, modules: Arc<Registry>) -> Self
    where
        C: CollectionReadPort
            + CollectionWritePort
            + AccessPort
            + ContentPort
            + ImportPort
            + AdministrationPort
            + AuthenticationPort
            + EnrollmentPort
            + IdempotencyPort
            + JobPort
            + ProvisionalImportPort
            + ProcessingPort
            + LibraryCarePort
            + AlbumGroupingPort
            + BulkIntakePort
            + BulkLibraryPort
            + CollectionListPort
            + CollectionManagementPort
            + 'static,
    {
        let reader: Arc<dyn CollectionReadPort> = catalog.clone();
        let writer: Arc<dyn CollectionWritePort> = catalog.clone();
        let content: Arc<dyn ContentPort> = catalog.clone();
        let imports: Arc<dyn ImportPort> = catalog.clone();
        let provisional_imports: Arc<dyn ProvisionalImportPort> = catalog.clone();
        let administration: Arc<dyn AdministrationPort> = catalog.clone();
        let authentication: Arc<dyn AuthenticationPort> = catalog.clone();
        let enrollments: Arc<dyn EnrollmentPort> = catalog.clone();
        let idempotency: Arc<dyn IdempotencyPort> = catalog.clone();
        let jobs: Arc<dyn JobPort> = catalog.clone();
        let access: Arc<dyn AccessPort> = catalog.clone();
        let processing: Arc<dyn ProcessingPort> = catalog.clone();
        let care: Arc<dyn LibraryCarePort> = catalog.clone();
        let grouping: Arc<dyn AlbumGroupingPort> = catalog.clone();
        let intake_port: Arc<dyn BulkIntakePort> = catalog.clone();
        let bulk_port: Arc<dyn BulkLibraryPort> = catalog.clone();
        let lists: Arc<dyn CollectionListPort> = catalog.clone();
        let management: Arc<dyn CollectionManagementPort> = catalog.clone();
        Self {
            reader,
            browser_media_grants: Arc::new(Default::default()),
            metadata_reads: Arc::new(Default::default()),
            remote_media_grants: Arc::new(Default::default()),
            writer,
            guided_transitions: Arc::new(std::sync::Mutex::new(())),
            preparation_failures_checked: Default::default(),
            access,
            content,
            imports,
            provisional_imports,
            administration,
            authentication,
            enrollments,
            idempotency,
            jobs,
            processing,
            care,
            grouping,
            intake_port,
            bulk_port,
            lists,
            management,
            audio_converter: None,
            artwork_source: None,
            musicbrainz_edition_lookup: None,
            catalog_uploads: None,
            backup_history: None,
            purchase_inbox: None,
            mail_provider: None,
            mail_setup: None,
            catalog_inspector: None,
            streaming_providers: Arc::new(Default::default()),
            acoustid_submitter: None,
            catalog_parsers: Arc::new(Default::default()),
            modules,
        }
    }
    pub fn with_streaming_provider(
        mut self,
        id: ModuleId,
        provider: Arc<dyn StreamingProviderPort>,
    ) -> Result<Self> {
        id.validate()?;
        let mut providers = (*self.streaming_providers).clone();
        if providers.insert(id.0, provider).is_some() {
            return Err(Error::Invalid("duplicate streaming provider".into()));
        }
        self.streaming_providers = Arc::new(providers);
        Ok(self)
    }

    pub fn with_catalog_parser(
        mut self,
        id: ModuleId,
        parser: Arc<dyn CatalogParserPort>,
    ) -> Result<Self> {
        id.validate()?;
        let mut parsers = (*self.catalog_parsers).clone();
        if parsers.insert(id.0, parser).is_some() {
            return Err(Error::Invalid("duplicate catalog parser".into()));
        }
        self.catalog_parsers = Arc::new(parsers);
        Ok(self)
    }
    pub(crate) fn execute_command<Request, Response>(
        &self,
        actor: &Principal,
        context: &CommandContext,
        operation: &str,
        request: &Request,
        effect: impl FnOnce(&dyn CommandEffects) -> Result<Response>,
    ) -> Result<Response>
    where
        Request: Serialize,
        Response: Serialize + DeserializeOwned,
    {
        let request = serde_json::to_vec(&(operation, request))
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let request_sha256 = Digest::sha256(&request).hex;
        match self.idempotency.begin_command(
            actor.user_id,
            1,
            operation,
            context.key(),
            &request_sha256,
        )? {
            ReceiptDecision::Replay(value) => serde_json::from_value(value)
                .map_err(|error| Error::Storage(format!("invalid command receipt: {error}"))),
            ReceiptDecision::Execute => match effect(
                self.idempotency
                    .command_effects(CommandReceipt {
                        user: actor.user_id,
                        api_major: 1,
                        operation: operation.into(),
                        key: context.key().into(),
                        request_sha256: request_sha256.clone(),
                    })
                    .as_ref(),
            ) {
                Ok(result) => {
                    let value = serde_json::to_value(&result)
                        .map_err(|error| Error::Storage(error.to_string()))?;
                    self.idempotency.complete_command(
                        actor.user_id,
                        1,
                        operation,
                        context.key(),
                        &request_sha256,
                        value,
                    )?;
                    Ok(result)
                }
                Err(error) => {
                    let _ = self.idempotency.abandon_command(
                        actor.user_id,
                        1,
                        operation,
                        context.key(),
                        &request_sha256,
                    );
                    Err(error)
                }
            },
        }
    }
    pub fn collections(&self, actor: &Principal) -> Result<Vec<PresentedCollection>> {
        self.reader
            .collections(actor.user_id)?
            .into_iter()
            .map(|collection| self.present_collection(actor, collection))
            .collect()
    }

    pub(crate) fn present_collection(
        &self,
        actor: &Principal,
        collection: Collection,
    ) -> Result<PresentedCollection> {
        let role = self.reader.role(actor.user_id, collection.id)?;
        let (effective_permissions, content_permissions) =
            self.presented_content_permissions(role, &collection, None);
        let supports_listening = matches!(&collection.binding, CollectionBinding::Assigned { module } if self.modules.supports_listening(module))
            || !self
                .reader
                .browse(
                    actor.user_id,
                    BrowseQuery {
                        listening_only: true,
                        collection_id: Some(collection.id),
                        limit: Some(1),
                        ..Default::default()
                    },
                )?
                .items
                .is_empty();
        Ok(PresentedCollection {
            supports_listening,
            id: collection.id,
            revision: collection.revision,
            name: collection.name,
            created_at: collection.created_at,
            binding: collection.binding,
            effective_permissions,
            content_permissions,
        })
    }

    pub fn collections_page(
        &self,
        actor: &Principal,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
        min_role: Option<u8>,
        module: Option<&str>,
    ) -> Result<Page<PresentedCollection>> {
        if !(1..=100).contains(&limit)
            || min_role.is_some_and(|value| value > 2)
            || module.is_some_and(|value| value.len() > 256)
        {
            return Err(Error::Invalid(
                "invalid collection search or page size".into(),
            ));
        }
        let cursor = cursor
            .map(str::parse::<CollectionId>)
            .transpose()
            .map_err(|_| Error::Invalid("invalid collection cursor".into()))?;
        let page =
            self.reader
                .collections_page(actor.user_id, search, cursor, limit, min_role, module)?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|collection| self.present_collection(actor, collection))
                .collect::<Result<_>>()?,
            next_cursor: page.next_cursor,
        })
    }

    pub fn presented_collection(
        &self,
        actor: &Principal,
        id: CollectionId,
    ) -> Result<PresentedCollection> {
        self.authorize(actor, id, Action::Browse)?;
        self.present_collection(actor, self.reader.collection(id)?)
    }

    pub fn create_collection(
        &self,
        authenticated: &AuthenticatedPrincipal,
        command: CreateCollectionCommand,
        context: &CommandContext,
    ) -> Result<Collection> {
        authenticated.require_recent_at(self.authentication.now())?;
        let actor = &authenticated.principal;
        if !actor.administrator {
            return Err(Error::Forbidden);
        }
        command.validate()?;
        if !self.modules.has_module(&command.module) {
            return Err(Error::Unavailable(format!(
                "collection module {} is not registered",
                command.module.0
            )));
        }
        let name = validate_collection_name(&command.name)?;
        let collection = Collection {
            id: deterministic_collection_id(actor.user_id, context.key()),
            revision: Revision(1),
            name: name.clone(),
            created_at: self.authentication.now(),
            binding: CollectionBinding::Assigned {
                module: command.module.clone(),
            },
        };
        let command = CreateCollectionCommand {
            name,
            module: command.module,
        };
        self.execute_command(actor, context, "collection.create", &command, |effects| {
            // The store refuses an id that belonged to a deleted collection.
            self.require_distinct_collection_name(actor, &collection.name, collection.id, true)?;
            effects.create_collection(actor.user_id, collection.clone())
        })
    }
    /// The person's role in a collection. Someone with no access to it at
    /// all gets the same answer as for a collection or entry that doesn't
    /// exist, so they can't tell which ids exist; callers answer Forbidden
    /// only to someone who can see it but lacks the role for an action.
    pub(crate) fn visible_role(&self, user: UserId, collection: CollectionId) -> Result<Role> {
        self.reader
            .role(user, collection)
            .map_err(|error| match error {
                Error::Forbidden => Error::NotFound,
                other => other,
            })
    }
    pub fn authorize(
        &self,
        actor: &Principal,
        collection: CollectionId,
        action: Action,
    ) -> Result<Role> {
        let role = self.visible_role(actor.user_id, collection)?;
        if !role.allows(action) {
            return Err(Error::Forbidden);
        }
        Ok(role)
    }
    /// Presentation is calculated after role-based redaction.
    pub fn browse_presented(
        &self,
        actor: &Principal,
        query: BrowseQuery,
    ) -> Result<Page<PresentedItem>> {
        if let Some(collection) = query.collection_id {
            self.authorize(
                actor,
                collection,
                if query.filter == BrowseFilter::Removed {
                    Action::Curate
                } else {
                    Action::Browse
                },
            )?;
        }
        let page = self.reader.browse(actor.user_id, query)?;
        let mut items = Vec::with_capacity(page.items.len());
        for item in page.items {
            let role = self.authorize(actor, item.collection_id, Action::Browse)?;
            let effective_metadata = self.effective_metadata_for_user(&item, actor.user_id)?;
            items.push(self.presented(item, role, actor, effective_metadata)?);
        }
        let next_cursor = page.next_cursor;
        Ok(Page { items, next_cursor })
    }
    pub fn item_presented(&self, actor: &Principal, id: ItemId) -> Result<PresentedItem> {
        let item = self.reader.item(id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let effective_metadata = self.effective_metadata_for_user(&item, actor.user_id)?;
        let music_details = if item.domain.module.0 == "org.junk.music" {
            self.presented_music_details(&item, &effective_metadata)?
        } else {
            None
        };
        let mut presented = self.presented(item, role, actor, effective_metadata)?;
        presented.music_details = music_details;
        Ok(presented)
    }
    /// Whether the entry's album plays as a whole. An entry with no
    /// imported files (a wishlist or hand-entered album) has no album to
    /// play, and nothing about its playback is wrong. Files with nothing to
    /// play have none either; their entry says "No audio" instead. Reads
    /// recorded results only.
    pub(crate) fn entry_album_playback(
        &self,
        actor: &Principal,
        item: &Item,
    ) -> Result<Option<collector_api_types::AlbumPlaybackReadiness>> {
        if !item.deleted
            && item.domain.module.0 == "org.junk.music"
            && crate::entry_has_originals(item)
            && crate::entry_missing_audio(item).is_none()
        {
            Ok(Some(self.album_playback_readiness(actor, item)?))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn presented(
        &self,
        mut item: Item,
        role: Role,
        actor: &Principal,
        mut effective_metadata: ResolvedMetadataDisplay,
    ) -> Result<PresentedItem> {
        let user = actor.user_id;
        // An import's files are saved a moment before the entry takes them
        // in (its next revision). Until then the entry is shown as it is at
        // this revision, without them, so anything started from what is
        // shown, such as "Run this import again", names the right revision.
        let publishing = self.provisional_imports.captures_still_publishing(
            &item.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
            item.revision,
        )?;
        item.captures
            .retain(|capture| !publishing.contains(&capture.id));
        let import_in_progress = !item.deleted
            && item.domain.module.0 == "org.junk.music"
            && self.provisional_imports.item_has_active_ingest(item.id)?;
        let album_playback = self.entry_album_playback(actor, &item)?;
        let album_playback_ways_out = match &album_playback {
            Some(collector_api_types::AlbumPlaybackReadiness::NeedsAttention { issue, .. }) => {
                crate::review_states::playback_ways_out(
                    &item.domain.module.0,
                    *issue,
                    // A release counts as chosen once it is no longer only a
                    // suggestion.
                    effective_metadata.candidate.is_some()
                        && effective_metadata.resolution != MetadataResolutionKind::Tentative,
                )
            }
            _ => Vec::new(),
        };
        item.redact_for(role);
        let collection = self.reader.collection(item.collection_id)?;
        let (effective_permissions, content_permissions) =
            self.presented_content_permissions(role, &collection, Some(&item.domain));
        let mut presentation = self.modules.presentation(&item.domain);
        if presentation.available && item.domain.module.0 == "org.junk.games" {
            for (key, value) in &effective_metadata.domain_fields {
                if let Some(field) = presentation
                    .values
                    .iter_mut()
                    .find(|v| v.label.eq_ignore_ascii_case(key))
                {
                    field.value = serde_json::Value::String(value.value.clone());
                } else {
                    presentation
                        .values
                        .push(collector_modules::PresentationValue {
                            label: "Platform".into(),
                            value: serde_json::Value::String(value.value.clone()),
                        });
                }
            }
        }
        let mut asset_states = self
            .content
            .asset_states_for_item(item.id)?
            .into_iter()
            .filter(|state| {
                !state.deleted
                    && (role != Role::Viewer || state.asset.visibility == Visibility::Shared)
            })
            .collect::<Vec<_>>();
        presentation.artwork.retain(|reference| {
            asset_states.iter().any(|state| {
                state.asset.id == reference.asset_id && state.asset.kind != AssetKind::Document
            })
        });
        let module_artwork = presentation.artwork.first().map(|value| value.asset_id);
        let mut fallback = asset_states
            .iter()
            .filter(|state| {
                state.asset.kind == AssetKind::Cover
                    && matches!(
                        state.asset.subject,
                        AssetSubject::Item { .. }
                            | AssetSubject::Edition { .. }
                            | AssetSubject::Work { .. }
                    )
            })
            .collect::<Vec<_>>();
        fallback.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.asset.id.cmp(&right.asset.id))
        });
        let primary_artwork =
            module_artwork.or_else(|| fallback.first().map(|state| state.asset.id));
        if role == Role::Viewer && !presentation.available {
            presentation.values.clear();
        }
        let private = role != Role::Viewer;
        asset_states.sort_by_key(|state| state.asset.id);
        effective_metadata.artwork = effective_metadata.artwork.filter(|asset_id| {
            asset_states
                .iter()
                .any(|state| state.asset.id == *asset_id && state.asset.kind != AssetKind::Document)
        });
        let primary_artwork = effective_metadata.artwork.or(primary_artwork);
        let mut digital_audio = false;
        let accuraterip = if item.domain.module.0 == "org.junk.music" {
            let mut checks = Vec::new();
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
                    if source.format == "original-file-audio-package"
                        || self
                            .recorded_file_tracks(item.collection_id, source.id)?
                            .is_some()
                    {
                        digital_audio = true;
                        continue;
                    }
                    let status = match self.latest_music_result(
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
                    checks.push(PresentedAudioCheck {
                        source_id: source.id,
                        status,
                    });
                }
            }
            Some(checks)
        } else {
            None
        };
        let has_cd_audio_input = item
            .captures
            .iter()
            .flat_map(|c| &c.representations)
            .any(|r| {
                r.role == RepresentationRole::PreservationMaster
                    && r.files
                        .iter()
                        .any(|f| f.name.to_ascii_lowercase().ends_with(".cue"))
            });
        let supports_listening = (self.modules.supports_listening(&item.domain.module)
            && (item.domain.module.0 == "org.junk.music" || has_cd_audio_input))
            || !self
                .music_track_availability_recorded(user, &item)?
                .is_empty();
        let album_downloads = self.album_downloads(&item);
        let files_only = crate::entry_missing_audio(&item).map(|(_, files)| files);
        let detected_system = if item.domain.module.0 == "org.junk.games" {
            self.detected_game_system(&item)?
        } else {
            None
        };
        let mut origins = self.capture_origins(
            role,
            &item.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
        )?;
        let inventory_title = item.title;
        let inventory_subtitle = item.subtitle;
        Ok(PresentedItem {
            purchase_orders: item.purchase_orders,
            import_in_progress,
            album_playback,
            album_playback_ways_out,
            files_only,
            detected_system,
            supports_listening,
            album_downloads,
            digital_audio,
            workflow_generation: item.lifecycle.generation,
            merged_into: item.lifecycle.merged_into,
            merge_group: item.lifecycle.merge_group,
            reimport_import_id: if private {
                item.lifecycle
                    .reimport
                    .as_ref()
                    // Only a replacement still under way: not yet swapped in,
                    // and not cancelled.
                    .filter(|value| !value.completed)
                    .filter(|value| {
                        self.provisional_imports
                            .import_record(value.import_id)
                            .is_ok_and(|record| {
                                record.user_id == user
                                    && record.view.phase != ImportPhase::Cancelled
                            })
                    })
                    .map(|value| value.import_id)
            } else {
                None
            },
            id: item.id,
            collection_id: item.collection_id,
            revision: item.revision,
            title: effective_metadata.title.value.clone(),
            subtitle: effective_metadata
                .subtitle
                .as_ref()
                .map(|value| value.value.clone())
                .unwrap_or_default(),
            inventory_title: private.then_some(inventory_title),
            inventory_subtitle: private.then_some(inventory_subtitle),
            identity_link: item.identity_link,
            domain: PresentedModuleData {
                module: item.domain.module,
                schema_version: item.domain.schema_version,
                payload: private.then_some(item.domain.payload),
            },
            identity: presented_identity(item.identity, &effective_metadata),
            translations: item.translations,
            identifiers: item.identifiers,
            specimens: item
                .specimens
                .into_iter()
                .map(|specimen| PresentedSpecimen::from_stored(specimen, private))
                .collect(),
            wishlist: item.wishlist,
            accuraterip,
            captures: item
                .captures
                .into_iter()
                .map(|capture| {
                    let origin = origins.remove(&capture.id);
                    PresentedCapture::for_role(capture, role, origin)
                })
                .collect(),
            assets: asset_states
                .into_iter()
                .map(|state| PresentedAsset::from_state(state, role))
                .collect(),
            primary_artwork,
            music_details: None,
            effective_metadata,
            deleted: item.deleted,
            updated_at: item.updated_at,
            presentation,
            effective_permissions,
            content_permissions,
        })
    }

    pub(crate) fn adopted_musicbrainz_release(
        &self,
        item: &Item,
        effective_metadata: &ResolvedMetadataDisplay,
    ) -> Result<Option<collector_modules::music::MusicBrainzReleaseObservation>> {
        let Some(candidate_id) = effective_metadata
            .candidate
            .as_ref()
            .filter(|id| id.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
        else {
            return Ok(None);
        };
        if effective_metadata.resolution == MetadataResolutionKind::Tentative {
            return Ok(None);
        }
        let candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        let Some(candidate) = candidates.iter().find(|c| &c.identity == candidate_id) else {
            return Ok(None);
        };
        Ok(candidate
            .observation
            .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
            .ok())
    }

    fn presented_music_details(
        &self,
        item: &Item,
        effective_metadata: &ResolvedMetadataDisplay,
    ) -> Result<Option<PresentedMusicDetails>> {
        let manual = (item.domain.schema_version == 1)
            .then(|| {
                item.domain
                    .payload
                    .parse::<collector_modules::music::MusicItemData>()
                    .ok()
            })
            .flatten();
        let candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        let authority = self
            .processing
            .metadata_authority(item.collection_id, item.id)?;
        let explicit_discogs_id = authority.as_ref().and_then(|record| {
            crate::discogs_release_id_from_domain_overrides(
                record.authority.domain_overrides.as_ref(),
            )
        });
        let mb = (effective_metadata.resolution != MetadataResolutionKind::Tentative)
            .then_some(effective_metadata.candidate.as_ref())
            .flatten()
            .filter(|id| id.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            .and_then(|id| candidates.iter().find(|c| &c.identity == id))
            .and_then(|c| {
                c.observation
                    .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                    .ok()
            });
        let (discogs_id, discogs) =
            crate::active_discogs_release(explicit_discogs_id.as_deref(), mb.as_ref(), &candidates);
        let mut details = PresentedMusicDetails {
            discogs_release_id: discogs_id.clone(),
            discogs_fetched: discogs.is_some(),
            ..Default::default()
        };
        if let Some(release) = mb {
            details.musicbrainz_release_id = Some(release.release_id);
            details.musicbrainz_release_group_id = release.release_group_id;
            details.details_fetched = release.details_fetched;
            details.release_date = release.date;
            details.original_release_date = release.first_release_date;
            details.country = release.country;
            details.barcode = release.barcode;
            details.status = release.status;
            details.labels = release
                .labels
                .into_iter()
                .map(|label| PresentedMusicLabel {
                    person_key: crate::label_person_key(label.label_id.as_deref(), &label.name),
                    name: label.name,
                    catalog_number: label.catalog_number,
                    label_id: label.label_id,
                })
                .collect();
            details.credits = music_credits_to_api(&release.credits);
            details.external_urls = release.external_urls;
        }
        if let Some(discogs) = discogs {
            if details.release_date.is_none() {
                details.release_date = discogs.released;
            }
            if details.country.is_none() {
                details.country = discogs.country;
            }
            let mut seen_labels: BTreeSet<(String, String)> = details
                .labels
                .iter()
                .map(|l| {
                    (
                        crate::normalized_music_search(&l.name),
                        l.catalog_number
                            .as_deref()
                            .unwrap_or("")
                            .to_ascii_lowercase(),
                    )
                })
                .collect();
            for label in discogs.labels {
                let key = (
                    crate::normalized_music_search(&label.name),
                    label
                        .catalog_number
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                );
                if seen_labels.insert(key) {
                    details.labels.push(PresentedMusicLabel {
                        person_key: crate::label_person_key(label.label_id.as_deref(), &label.name),
                        name: label.name,
                        catalog_number: label.catalog_number,
                        label_id: label.label_id,
                    });
                }
            }
            let mut seen_credits: BTreeSet<(String, String, String)> = details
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
            for credit in music_credits_to_api(&discogs.credits) {
                if seen_credits.insert((
                    credit.role.clone(),
                    crate::normalized_music_search(&credit.name),
                    credit.detail.as_deref().unwrap_or("").to_ascii_lowercase(),
                )) {
                    details.credits.push(credit);
                }
            }
            if let Some(uri) = discogs.uri.or_else(|| {
                discogs_id
                    .as_deref()
                    .map(|id| format!("https://www.discogs.com/release/{id}"))
            }) && !details
                .external_urls
                .iter()
                .any(|u| u.kind.eq_ignore_ascii_case("discogs") || u.url.contains("discogs.com"))
            {
                details
                    .external_urls
                    .push(collector_modules::music::MusicExternalLink {
                        kind: "discogs".into(),
                        url: uri,
                    });
            }
        }
        // Manual choices always override provider values.
        if let Some(data) = manual {
            if let Some(year) = data.release_year {
                let year_str = year.to_string();
                let mb_same_year = details
                    .release_date
                    .as_deref()
                    .is_some_and(|d| d.starts_with(&year_str));
                if !mb_same_year {
                    details.release_date = Some(year_str);
                }
            }
            if let Some(label) = data.label.filter(|s| !s.trim().is_empty()) {
                let person_key = crate::label_person_key(None, &label);
                details.labels = vec![PresentedMusicLabel {
                    name: label,
                    catalog_number: None,
                    label_id: None,
                    person_key,
                }];
            }
        }
        let has_any = details.musicbrainz_release_id.is_some()
            || details.discogs_release_id.is_some()
            || details.release_date.is_some()
            || details.original_release_date.is_some()
            || details.country.is_some()
            || details.barcode.is_some()
            || details.status.is_some()
            || !details.labels.is_empty()
            || !details.credits.is_empty()
            || !details.external_urls.is_empty();
        Ok(has_any.then_some(details))
    }
}

pub(crate) fn music_credits_to_api(
    credits: &[collector_modules::music::MusicCredit],
) -> Vec<collector_api_types::MusicTrackCredit> {
    credits
        .iter()
        .map(|credit| collector_api_types::MusicTrackCredit {
            role: serde_json::to_value(credit.role)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "other".into()),
            role_label: credit.role.label().into(),
            name: credit.name.clone(),
            person_key: crate::credit_person_key(credit.entity_id.as_deref(), &credit.name),
            entity_id: credit.entity_id.clone(),
            detail: credit.detail.clone(),
        })
        .collect()
}

impl CollectionService {
    pub fn save_item_edit(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemEditCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, expected, command.clone());
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        if command.domain_edit.module != eligibility.owner {
            return Err(Error::Invalid(format!(
                "domain edit owner {} conflicts with collection owner {}",
                command.domain_edit.module.0, eligibility.owner.0
            )));
        }
        let current_domain = match self.reader.item(id) {
            Ok(previous) => {
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "moving items across collections is not supported".into(),
                    ));
                }
                if previous.deleted {
                    return Err(Error::Conflict);
                }
                self.validate_owned_domain(&eligibility, &previous.domain)?;
                previous.domain
            }
            Err(Error::NotFound) if expected == Revision(0) => ModuleData {
                module: eligibility.owner.clone(),
                schema_version: eligibility.schema_version,
                payload: RawJson::from_json("{}")?,
            },
            Err(error) => return Err(error),
        };
        let domain = self.modules.edit(&current_domain, command.domain_edit)?;
        self.save_item_with_receipt(
            actor,
            id,
            SaveItemCommand {
                collection_id: command.collection_id,
                title: command.title,
                subtitle: command.subtitle,
                identity_link: command.identity_link,
                domain,
                identity: command.identity,
                translations: command.translations,
                identifiers: command.identifiers,
                wishlist: command.wishlist,
            },
            expected,
            context,
            ("item.edit", &request),
        )
    }
    pub fn save_item(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, expected, command.clone());
        self.save_item_with_receipt(
            actor,
            id,
            command,
            expected,
            context,
            ("item.save", &request),
        )
    }

    pub(crate) fn save_item_with_receipt<Request: Serialize>(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemCommand,
        expected: Revision,
        context: &CommandContext,
        receipt: (&str, &Request),
    ) -> Result<Item> {
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        self.validate_owned_domain(&eligibility, &command.domain)?;
        let (
            lifecycle,
            specimens,
            captures,
            assets,
            metadata,
            deleted,
            revision,
            updated_at,
            purchase_orders,
        ) = match self.reader.item(id) {
            Ok(previous) => {
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "moving items across collections is not supported".into(),
                    ));
                }
                if previous.deleted {
                    return Err(Error::Conflict);
                }
                self.validate_owned_domain(&eligibility, &previous.domain)?;
                (
                    previous.lifecycle,
                    previous.specimens,
                    previous.captures,
                    previous.assets,
                    previous.metadata,
                    previous.deleted,
                    previous.revision,
                    previous.updated_at,
                    previous.purchase_orders,
                )
            }
            Err(Error::NotFound) => (
                ItemLifecycle::default(),
                vec![],
                vec![],
                vec![],
                MetadataState::default(),
                false,
                Revision(0),
                Utc::now(),
                vec![],
            ),
            Err(error) => return Err(error),
        };
        let item = Item {
            purchase_orders,
            lifecycle,
            id,
            collection_id: command.collection_id,
            revision,
            title: command.title,
            subtitle: command.subtitle,
            identity_link: command.identity_link,
            domain: command.domain,
            identity: command.identity,
            translations: command.translations,
            identifiers: command.identifiers,
            specimens,
            wishlist: command.wishlist,
            captures,
            assets,
            metadata,
            deleted,
            updated_at,
        };
        item.validate()?;
        self.execute_command(actor, context, receipt.0, receipt.1, |effects| {
            effects.save(item, expected)
        })
    }

    pub(crate) fn update_inventory<Request: Serialize>(
        &self,
        actor: &Principal,
        target: (ItemId, Revision),
        context: &CommandContext,
        operation: &str,
        request: &Request,
        change: impl FnOnce(&mut Item) -> Result<()>,
    ) -> Result<Item> {
        let (id, expected) = target;
        let mut item = self.reader.item(id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        self.execute_command(actor, context, operation, request, move |effects| {
            // A request made from an older version is a revision clash, never
            // a rule refusal: the rules below are checked against the version
            // the person saw. Rule refusals are `Invalid` with a sentence, so
            // the page can tell them apart from a clash.
            if item.revision != expected {
                return Err(Error::Conflict);
            }
            if item.deleted {
                return Err(Error::Invalid(
                    "This entry is removed. Restore it to change its copies.".into(),
                ));
            }
            change(&mut item)?;
            item.validate()?;
            effects.save(item, expected)
        })
    }

    pub fn create_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        expected: Revision,
        details: SpecimenDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_specimen_details(&details)?;
        if details.possession == Possession::Lent {
            return Err(Error::Invalid(
                "a new specimen cannot be lent without starting a loan".into(),
            ));
        }
        let specimen_id = deterministic_specimen_id(actor.user_id, context.key());
        let request = (id, expected, specimen_id, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.create",
            &request,
            move |item| {
                item.specimens.push(Specimen {
                    id: specimen_id,
                    label: details.label,
                    condition: details.condition,
                    ownership: details.ownership.into(),
                    possession: details.possession,
                    components: vec![],
                    acquisition: details.acquisition,
                    private_notes: details.private_notes,
                    loans: vec![],
                });
                Ok(())
            },
        )
    }

    pub fn update_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        details: SpecimenDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_specimen_details(&details)?;
        let request = (id, specimen_id, expected, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.update",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if matches!(specimen.ownership, Ownership::Disposed { .. }) {
                    return Err(Error::Invalid(
                        "disposed specimens are corrected through the disposal command".into(),
                    ));
                }
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none())
                    && details.possession != Possession::Lent
                {
                    return Err(Error::Invalid(
                        "an active loan keeps possession lent until it is returned".into(),
                    ));
                }
                if !specimen.loans.iter().any(|loan| loan.returned_at.is_none())
                    && details.possession == Possession::Lent
                {
                    return Err(Error::Invalid(
                        "start a loan before setting possession to lent".into(),
                    ));
                }
                specimen.label = details.label;
                specimen.condition = details.condition;
                specimen.ownership = details.ownership.into();
                specimen.possession = details.possession;
                specimen.acquisition = details.acquisition;
                specimen.private_notes = details.private_notes;
                Ok(())
            },
        )
    }

    pub fn create_component(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        details: ComponentDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_component_details(&details)?;
        let component_id = deterministic_component_id(actor.user_id, context.key());
        let carrier_id = details
            .carrier
            .as_ref()
            .map(|_| deterministic_carrier_id(actor.user_id, context.key()));
        let request = (
            id,
            specimen_id,
            component_id,
            carrier_id,
            expected,
            details.clone(),
        );
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.create",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                specimen.components.push(Component {
                    id: component_id,
                    label: details.label,
                    kind: details.kind,
                    position: details.position,
                    carrier: details.carrier.map(|carrier| Carrier {
                        id: carrier_id.expect("carrier identity was derived"),
                        label: carrier.label,
                        kind: carrier.kind,
                    }),
                    migration_provenance: None,
                });
                specimen
                    .components
                    .sort_by_key(|component| component.position);
                Ok(())
            },
        )
    }

    pub fn update_component(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, ComponentId),
        expected: Revision,
        details: ComponentDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, component_id) = target;
        validate_component_details(&details)?;
        let new_carrier_id = deterministic_carrier_id(actor.user_id, context.key());
        let request = (id, specimen_id, component_id, expected, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.update",
            &request,
            move |item| {
                let current = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == component_id)
                    })
                    .cloned()
                    .ok_or(Error::NotFound)?;
                if current.carrier.is_some()
                    && details.carrier.is_none()
                    && item.captures.iter().any(|capture| {
                        capture.association.carrier_id
                            == current.carrier.as_ref().map(|carrier| carrier.id)
                    })
                {
                    return Err(Error::Invalid(
                        "Imported files belong to this part, so it must stay a kind that holds data."
                            .into(),
                    ));
                }
                let specimen = specimen_mut(item, specimen_id)?;
                let component = specimen
                    .components
                    .iter_mut()
                    .find(|component| component.id == component_id)
                    .ok_or(Error::NotFound)?;
                let carrier_id = component
                    .carrier
                    .as_ref()
                    .map(|carrier| carrier.id)
                    .unwrap_or(new_carrier_id);
                component.label = details.label;
                component.kind = details.kind;
                component.position = details.position;
                component.carrier = details.carrier.map(|carrier| Carrier {
                    id: carrier_id,
                    label: carrier.label,
                    kind: carrier.kind,
                });
                specimen
                    .components
                    .sort_by_key(|component| component.position);
                Ok(())
            },
        )
    }

    pub fn remove_component(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        component_id: ComponentId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, specimen_id, component_id, expected);
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.remove",
            &request,
            move |item| {
                let component = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == component_id)
                    })
                    .ok_or(Error::NotFound)?;
                let carrier_id = component.carrier.as_ref().map(|carrier| carrier.id);
                if item.captures.iter().any(|capture| {
                    capture.association.component_id == Some(component_id)
                        || carrier_id.is_some_and(|carrier_id| {
                            capture.association.carrier_id == Some(carrier_id)
                        })
                }) || item
                    .assets
                    .iter()
                    .any(|asset| asset.subject == AssetSubject::Component { component_id })
                {
                    return Err(Error::Invalid(
                        "Imported files or attachments belong to this part, so it can't be removed."
                            .into(),
                    ));
                }
                let specimen = specimen_mut(item, specimen_id)?;
                specimen
                    .components
                    .retain(|component| component.id != component_id);
                Ok(())
            },
        )
    }

    pub fn start_loan(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        command: StartLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        if command.contact.trim().is_empty()
            || command.contact.len() > 4096
            || command.due_at.is_some_and(|due| due < command.lent_at)
        {
            return Err(Error::Invalid("loan details are invalid".into()));
        }
        let loan_id = deterministic_loan_id(actor.user_id, context.key());
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.start",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if matches!(specimen.ownership, Ownership::Disposed { .. }) {
                    return Err(Error::Invalid("A copy that is gone can't be lent.".into()));
                }
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "This copy is already lent. Mark it as returned first.".into(),
                    ));
                }
                specimen.loans.push(Loan {
                    id: loan_id,
                    contact: command.contact,
                    lent_at: command.lent_at,
                    due_at: command.due_at,
                    returned_at: None,
                });
                specimen.possession = Possession::Lent;
                Ok(())
            },
        )
    }

    pub fn return_loan(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, LoanId),
        expected: Revision,
        command: ReturnLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, loan_id) = target;
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.return",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let loan = specimen
                    .loans
                    .iter_mut()
                    .find(|loan| loan.id == loan_id)
                    .ok_or(Error::NotFound)?;
                if loan.returned_at.is_some() {
                    return Err(Error::Invalid("This loan was already returned.".into()));
                }
                if command.returned_at < loan.lent_at {
                    return Err(Error::Invalid(
                        "The return date is before the day it was lent.".into(),
                    ));
                }
                loan.returned_at = Some(command.returned_at);
                specimen.possession = command.possession.into();
                Ok(())
            },
        )
    }

    pub fn correct_loan(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, LoanId),
        expected: Revision,
        command: CorrectLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, loan_id) = target;
        if command.contact.trim().is_empty() || command.contact.len() > 4096 {
            return Err(Error::Invalid("Say who has the copy.".into()));
        }
        if command.due_at.is_some_and(|due| due < command.lent_at) {
            return Err(Error::Invalid(
                "The due date is before the day it was lent.".into(),
            ));
        }
        if command
            .returned_at
            .is_some_and(|returned| returned < command.lent_at)
        {
            return Err(Error::Invalid(
                "The return date is before the day it was lent.".into(),
            ));
        }
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.correct",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let other_active = specimen
                    .loans
                    .iter()
                    .any(|loan| loan.id != loan_id && loan.returned_at.is_none());
                let disposed = matches!(specimen.ownership, Ownership::Disposed { .. });
                let loan = specimen
                    .loans
                    .iter_mut()
                    .find(|loan| loan.id == loan_id)
                    .ok_or(Error::NotFound)?;
                let reopening = loan.returned_at.is_some() && command.returned_at.is_none();
                if loan.returned_at.is_none() && command.returned_at.is_some() {
                    return Err(Error::Invalid(
                        "Use Mark as returned to record a return.".into(),
                    ));
                }
                if reopening && (other_active || disposed) {
                    return Err(Error::Invalid(
                        "This loan can't be current again: the copy is lent to someone else or is gone."
                            .into(),
                    ));
                }
                loan.contact = command.contact;
                loan.lent_at = command.lent_at;
                loan.due_at = command.due_at;
                loan.returned_at = command.returned_at;
                if reopening {
                    specimen.possession = Possession::Lent;
                }
                Ok(())
            },
        )
    }

    pub fn dispose_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        command: DisposeSpecimenCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        if command.reason.trim().is_empty() || command.reason.len() > 4096 {
            return Err(Error::Invalid(
                "disposal reason is required and bounded".into(),
            ));
        }
        let request = (id, specimen_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.dispose",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "Mark the loan as returned before recording that this copy is gone.".into(),
                    ));
                }
                // The first record keeps how the copy was held, so it can be
                // undone exactly; a correction keeps what the first kept.
                let before = match &specimen.ownership {
                    Ownership::Disposed { before, .. } => before.clone(),
                    held => Some(HoldingBefore {
                        ownership: held.active().ok_or(Error::Conflict)?,
                        possession: specimen.possession.clone(),
                    }),
                };
                specimen.ownership = Ownership::Disposed {
                    date: command.date,
                    reason: command.reason,
                    before,
                };
                specimen.possession = command.possession.into();
                Ok(())
            },
        )
    }

    /// Undo a record that a copy is gone: the copy is held again exactly as
    /// it was before. Its parts, loans and purchase details were never
    /// changed by the record. A disposal recorded before the earlier state
    /// was kept needs the person to say how the copy is held now.
    pub fn undo_disposal(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId),
        expected: Revision,
        command: UndoDisposalCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id) = target;
        let request = (id, specimen_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.undo_disposal",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let Ownership::Disposed { before, .. } = &specimen.ownership else {
                    return Err(Error::Invalid("This copy isn't recorded as gone.".into()));
                };
                let (ownership, possession) = match (before, command.ownership, command.possession)
                {
                    (Some(before), _, _) => (before.ownership, before.possession.clone()),
                    (None, Some(ownership), Some(possession)) => (ownership, possession.into()),
                    (None, _, _) => {
                        return Err(Error::Invalid(
                            "This copy was recorded as gone before its earlier state was kept. Say whether you own it and where it is."
                                .into(),
                        ));
                    }
                };
                specimen.ownership = ownership.into();
                specimen.possession = possession;
                Ok(())
            },
        )
    }

    /// Delete a copy's record for good: its parts, loans and purchase
    /// details. Imported files, attachments and the entry's other copies are
    /// never touched, so a copy that files or attachments belong to, or that
    /// is lent out, is refused with what to do first.
    pub fn delete_specimen(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId),
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id) = target;
        let request = (id, specimen_id, expected);
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.delete",
            &request,
            move |item| {
                let specimen = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .ok_or(Error::NotFound)?;
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "This copy is lent out. Mark it as returned before deleting it, so you don't lose track of who has it."
                            .into(),
                    ));
                }
                let components = specimen
                    .components
                    .iter()
                    .map(|component| component.id)
                    .collect::<std::collections::BTreeSet<_>>();
                let carriers = specimen
                    .components
                    .iter()
                    .filter_map(|component| component.carrier.as_ref().map(|carrier| carrier.id))
                    .collect::<std::collections::BTreeSet<_>>();
                if item.captures.iter().any(|capture| {
                    capture.association.specimen_id == Some(specimen_id)
                        || capture
                            .association
                            .component_id
                            .is_some_and(|id| components.contains(&id))
                        || capture
                            .association
                            .carrier_id
                            .is_some_and(|id| carriers.contains(&id))
                }) {
                    return Err(Error::Invalid(
                        "Imported files belong to this copy. Delete them on the Files tab, which can delete the copy with them."
                            .into(),
                    ));
                }
                if item.assets.iter().any(|asset| match asset.subject {
                    AssetSubject::Specimen { specimen_id: owner } => owner == specimen_id,
                    AssetSubject::Component { component_id } => components.contains(&component_id),
                    _ => false,
                }) {
                    return Err(Error::Invalid(
                        "Attachments belong to this copy or its parts. Delete them on the Attachments tab first."
                            .into(),
                    ));
                }
                item.specimens.retain(|specimen| specimen.id != specimen_id);
                Ok(())
            },
        )
    }
    pub fn adapt_wave1_item_save(
        &self,
        actor: &Principal,
        path_id: ItemId,
        item: Item,
        expected: Revision,
    ) -> Result<SaveItemCommand> {
        if path_id != item.id {
            return Err(Error::Invalid("item ID mismatch".into()));
        }
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        match self.reader.item(path_id) {
            Ok(current) => {
                let current_eligibility =
                    self.content_write_eligibility(actor, current.collection_id)?;
                self.validate_owned_domain(&current_eligibility, &current.domain)?;
                let submitted_owned = serde_json::to_value((
                    item.revision,
                    &item.specimens,
                    &item.captures,
                    &item.assets,
                    &item.metadata,
                    &item.lifecycle,
                    item.deleted,
                    item.updated_at,
                ))
                .map_err(|error| Error::Invalid(error.to_string()))?;
                let canonical_owned = serde_json::to_value((
                    current.revision,
                    &current.specimens,
                    &current.captures,
                    &current.assets,
                    &current.metadata,
                    &current.lifecycle,
                    current.deleted,
                    current.updated_at,
                ))
                .map_err(|error| Error::Storage(error.to_string()))?;
                if item.collection_id != current.collection_id
                    || expected != current.revision
                    || submitted_owned != canonical_owned
                {
                    return Err(Error::Invalid(
                        "This save changes server-owned fields. Refresh and try again.".into(),
                    ));
                }
            }
            Err(Error::NotFound)
                if expected == Revision(0)
                    && item.revision == Revision(0)
                    && item.specimens.is_empty()
                    && item.captures.is_empty()
                    && item.assets.is_empty()
                    && !item.deleted
                    && serde_json::to_value(&item.lifecycle)
                        .map_err(|error| Error::Invalid(error.to_string()))?
                        == serde_json::to_value(ItemLifecycle::default())
                            .map_err(|error| Error::Invalid(error.to_string()))?
                    && serde_json::to_value(&item.metadata)
                        .map_err(|error| Error::Invalid(error.to_string()))?
                        == serde_json::to_value(MetadataState::default())
                            .map_err(|error| Error::Storage(error.to_string()))? => {}
            Err(Error::NotFound) => {
                return Err(Error::Invalid(
                    "A new entry cannot include server-owned fields.".into(),
                ));
            }
            Err(error) => return Err(error),
        }
        Ok(item.into())
    }
    pub fn capture(&self, actor: &Principal, id: CaptureId) -> Result<PresentedCapture> {
        let capture = self.reader.capture(id)?;
        let role = self.authorize(actor, capture.collection_id, Action::Browse)?;
        let origin = self
            .capture_origins(role, &[capture.id])?
            .remove(&capture.id);
        Ok(PresentedCapture::for_role(capture, role, origin))
    }
    /// Where these captures' files came from, for anyone but a viewer.
    pub(crate) fn capture_origins(
        &self,
        role: Role,
        captures: &[CaptureId],
    ) -> Result<std::collections::BTreeMap<CaptureId, CaptureSource>> {
        if role == Role::Viewer || captures.is_empty() {
            return Ok(Default::default());
        }
        self.provisional_imports
            .import_sources_for_captures(captures)
    }
    pub fn work(&self, actor: &Principal, id: WorkId) -> Result<Work> {
        let work = self.reader.work(id)?;
        self.authorize(actor, work.collection_id, Action::Browse)?;
        Ok(work)
    }
    pub fn save_work(
        &self,
        actor: &Principal,
        id: WorkId,
        command: SaveWorkCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Work> {
        let request = (id, expected, command.clone());
        self.content_write_eligibility(actor, command.collection_id)?;
        let (revision, migration_provenance, deleted, updated_at) = match self.reader.work(id) {
            Ok(previous) => {
                self.content_write_eligibility(actor, previous.collection_id)?;
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid("work cannot move across collections".into()));
                }
                (
                    previous.revision,
                    previous.migration_provenance,
                    previous.deleted,
                    previous.updated_at,
                )
            }
            Err(Error::NotFound) => (Revision(0), vec![], false, Utc::now()),
            Err(error) => return Err(error),
        };
        let work = Work {
            id,
            collection_id: command.collection_id,
            revision,
            provisional: command.provisional,
            title: command.title,
            translations: command.translations,
            identifiers: command.identifiers,
            migration_provenance,
            deleted,
            updated_at,
        };
        work.validate()?;
        self.execute_command(actor, context, "work.save", &request, |effects| {
            effects.save_work(work, expected)
        })
    }
    pub fn edition(&self, actor: &Principal, id: EditionId) -> Result<Edition> {
        let edition = self.reader.edition(id)?;
        self.authorize(actor, edition.collection_id, Action::Browse)?;
        Ok(edition)
    }
    pub fn save_edition(
        &self,
        actor: &Principal,
        id: EditionId,
        command: SaveEditionCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Edition> {
        let request = (id, expected, command.clone());
        self.content_write_eligibility(actor, command.collection_id)?;
        let (revision, migration_provenance, deleted, updated_at) = match self.reader.edition(id) {
            Ok(previous) => {
                self.content_write_eligibility(actor, previous.collection_id)?;
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "edition cannot move across collections".into(),
                    ));
                }
                (
                    previous.revision,
                    previous.migration_provenance,
                    previous.deleted,
                    previous.updated_at,
                )
            }
            Err(Error::NotFound) => (Revision(0), vec![], false, Utc::now()),
            Err(error) => return Err(error),
        };
        let edition = Edition {
            id,
            collection_id: command.collection_id,
            revision,
            work_id: command.work_id,
            provisional: command.provisional,
            title: command.title,
            expected_components: command.expected_components,
            identifiers: command.identifiers,
            migration_provenance,
            deleted,
            updated_at,
        };
        edition.validate()?;
        self.execute_command(actor, context, "edition.save", &request, |effects| {
            effects.save_edition(edition, expected)
        })
    }
    pub fn save_capture(
        &self,
        actor: &Principal,
        id: CaptureId,
        command: SaveCaptureCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Capture> {
        let request = (id, expected, command.clone());
        let (revision, created_at, representations, purchase) = match self.reader.capture(id) {
            Ok(previous) => {
                self.content_write_eligibility(actor, previous.collection_id)?;
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "capture cannot move across collections".into(),
                    ));
                }
                (
                    previous.revision,
                    previous.created_at,
                    previous.representations,
                    previous.purchase,
                )
            }
            Err(Error::NotFound) => (Revision(0), Utc::now(), vec![], None),
            Err(error) => return Err(error),
        };
        self.content_write_eligibility(actor, command.collection_id)?;
        let capture = Capture {
            purchase,
            id,
            collection_id: command.collection_id,
            revision,
            association: command.association,
            created_at,
            representations,
        };
        capture.validate()?;
        self.execute_command(actor, context, "capture.save", &request, |effects| {
            effects.save_capture(capture, expected)
        })
    }
    pub fn evidence(&self, actor: &Principal, id: ItemId) -> Result<Vec<PresentedEvidence>> {
        let item = self.reader.item(id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let private = role != Role::Viewer;
        Ok(self
            .reader
            .evidence(id)?
            .into_iter()
            .map(|evidence| PresentedEvidence {
                id: evidence.id,
                item_id: evidence.item_id,
                representation_id: evidence.representation_id,
                kind: evidence.kind,
                outcome: evidence.outcome,
                created_at: evidence.created_at,
                inputs: private.then_some(evidence.inputs),
                implementation: private.then_some(evidence.implementation),
                implementation_version: private.then_some(evidence.implementation_version),
                catalog: if private { evidence.catalog } else { None },
                details: private.then_some(evidence.details),
                provenance_limitation: Some(
                    "Recorded by an older version; source details are incomplete.".into(),
                ),
            })
            .collect())
    }
    pub fn processing_summaries(
        &self,
        actor: &Principal,
        query: ProcessingQuery,
    ) -> Result<Page<ProcessingSummary>> {
        query.validate()?;
        self.authorize(actor, query.collection_id, Action::Curate)?;
        let current_source = self
            .processing
            .recorded_source(query.collection_id, query.source)?;
        let page = self.processing.grouped_observations(&query)?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|group| self.present_processing_group(group, &current_source))
                .collect::<Result<Vec<_>>>()?,
            next_cursor: page.next_cursor,
        })
    }

    pub fn capture_processing_summaries(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        representation_id: RepresentationId,
        after: Option<ObservationId>,
        limit: u16,
    ) -> Result<Page<ProcessingSummary>> {
        let capture = self.reader.capture(capture_id)?;
        if !capture
            .representations
            .iter()
            .any(|representation| representation.id == representation_id)
        {
            return Err(Error::NotFound);
        }
        self.authorize(actor, capture.collection_id, Action::Curate)?;
        let source = PackageScope::Representation(representation_id);
        let source_fingerprint = self
            .processing
            .recorded_source(capture.collection_id, source)?;
        self.processing_summaries(
            actor,
            ProcessingQuery {
                collection_id: capture.collection_id,
                source,
                source_fingerprint,
                operation: None,
                after,
                limit,
            },
        )
    }
    pub fn activity(&self, actor: &Principal, id: ItemId) -> Result<serde_json::Value> {
        let item = self.reader.item(id)?;
        self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        self.content.activity(actor.user_id, id)
    }
    pub fn save_activity(
        &self,
        actor: &Principal,
        id: ItemId,
        value: serde_json::Value,
        context: &CommandContext,
    ) -> Result<()> {
        let item = self.reader.item(id)?;
        self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::Conflict);
        }
        if serde_json::to_vec(&value)
            .map_err(|error| Error::Invalid(error.to_string()))?
            .len()
            > 8192
        {
            return Err(Error::Invalid("activity too large".into()));
        }
        let request = (id, value.clone());
        self.execute_command(actor, context, "activity.save", &request, |effects| {
            effects.save_activity(actor.user_id, id, value)
        })
    }
    pub fn representation(
        &self,
        actor: &Principal,
        item_id: ItemId,
        representation: RepresentationId,
        index: usize,
    ) -> Result<MediaResource> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let resource = self
            .content
            .representation(item_id, representation, index)?;
        if resource.visibility == Visibility::Curators && role == Role::Viewer {
            return Err(Error::Forbidden);
        }
        Ok(resource)
    }
    pub fn asset(
        &self,
        actor: &Principal,
        item_id: ItemId,
        asset_id: AssetId,
        thumbnail: bool,
    ) -> Result<MediaResource> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let state = self
            .content
            .asset_states_for_item(item_id)?
            .into_iter()
            .find(|state| state.asset.id == asset_id && !state.deleted)
            .ok_or(Error::NotFound)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        self.content
            .asset_resource(asset_id, thumbnail, state.revision)
    }
    pub fn asset_presented(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
    ) -> Result<PresentedAsset> {
        let state = self.content.asset_state(asset_id)?;
        if state.collection_id != collection_id || state.deleted {
            return Err(Error::NotFound);
        }
        let role = self.asset_read_role(actor, collection_id, state.asset.subject)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn asset_resource(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
        thumbnail: bool,
        expected_revision: Option<Revision>,
    ) -> Result<MediaResource> {
        let state = self.content.asset_state(asset_id)?;
        if state.collection_id != collection_id {
            return Err(Error::NotFound);
        }
        // A picture hidden with the older archive action stays hidden, except
        // its thumbnail for curators, so they can see what they are about to
        // delete. Anyone else is told it doesn't exist.
        if state.deleted
            && !(thumbnail && self.authorize(actor, collection_id, Action::Curate).is_ok())
        {
            return Err(Error::NotFound);
        }
        let role = self.asset_read_role(actor, collection_id, state.asset.subject)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        if expected_revision.is_some_and(|revision| revision != state.revision) {
            return Err(Error::Conflict);
        }
        self.content
            .asset_resource(asset_id, thumbnail, state.revision)
    }
}
