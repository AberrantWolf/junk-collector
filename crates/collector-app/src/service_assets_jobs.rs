use crate::*;

impl CollectionService {
    pub fn create_asset(
        &self,
        actor: &Principal,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        let role = self.authorize(actor, command.collection_id, Action::Curate)?;
        validate_asset_upload(&command.kind, &command.alt_text, bytes)?;
        self.content_write_eligibility(actor, command.collection_id)?;
        let subject_collection = self.content.asset_subject_collection(command.subject)?;
        if subject_collection != command.collection_id {
            return Err(Error::Invalid(
                "asset subject is outside the selected collection".into(),
            ));
        }
        let asset_id = deterministic_new_asset_id(actor.user_id, context.key());
        let request = (asset_id, command.clone(), Digest::sha256(bytes));
        let state = self.execute_command(actor, context, "asset.create", &request, |effects| {
            effects.create_asset(asset_id, command, bytes, AssetWriteContext::Manual)
        })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn update_asset(
        &self,
        actor: &Principal,
        asset_id: AssetId,
        expected: Revision,
        command: UpdateAssetCommand,
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        if command.alt_text.len() > 4096 {
            return Err(Error::Invalid("alt text exceeds upload limit".into()));
        }
        let current = self.content.asset_state(asset_id)?;
        let role = self.authorize(actor, current.collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, current.collection_id)?;
        if current.deleted {
            return Err(Error::NotFound);
        }
        let request = (asset_id, expected, command.clone());
        let state = self.execute_command(actor, context, "asset.update", &request, |effects| {
            effects.update_asset(asset_id, expected, command.visibility, command.alt_text)
        })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn tombstone_asset(
        &self,
        actor: &Principal,
        asset_id: AssetId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        let current = self.content.asset_state(asset_id)?;
        let role = self.authorize(actor, current.collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, current.collection_id)?;
        if current.deleted {
            return Err(Error::NotFound);
        }
        let request = (asset_id, expected);
        let state =
            self.execute_command(actor, context, "asset.tombstone", &request, |effects| {
                effects.tombstone_asset(asset_id, expected)
            })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    /// Photos, scans and documents of an entry that were hidden with the older
    /// archive action. Their files still take space, so curators can find and
    /// delete them. Hidden covers are left out: Find cover art can still bring
    /// them back.
    pub fn hidden_attachments(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<Vec<HiddenAttachment>> {
        self.hidden_assets(actor, item_id, false)
    }
    /// Covers of an entry hidden with the older archive action, still taking
    /// space, so curators can delete them from the Identity tab. Curators
    /// only.
    pub fn hidden_covers(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<Vec<HiddenAttachment>> {
        self.hidden_assets(actor, item_id, true)
    }
    pub(crate) fn hidden_assets(
        &self,
        actor: &Principal,
        item_id: ItemId,
        covers: bool,
    ) -> Result<Vec<HiddenAttachment>> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(actor, item.collection_id, Action::Curate)?;
        self.content
            .asset_states_for_item(item_id)?
            .into_iter()
            .filter(|state| {
                state.deleted
                    && state.collection_id == item.collection_id
                    && (state.asset.kind == AssetKind::Cover) == covers
            })
            .map(|state| {
                let frees_bytes = self.content.asset_purge_bytes(state.asset.id)?;
                Ok(HiddenAttachment {
                    asset: PresentedAsset::from_state(state, role),
                    frees_bytes,
                })
            })
            .collect()
    }
    /// Delete one attachment for good: its record and its stored files, so
    /// the space comes back. This can't be undone. Curators only, the same as
    /// changing or hiding an attachment.
    pub fn purge_asset(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
        expected: Revision,
    ) -> Result<AssetPurgeResult> {
        self.authorize(actor, collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, collection_id)?;
        self.content.purge_asset(collection_id, asset_id, expected)
    }
    pub fn publish_cover(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
        bytes: &[u8],
        alt_text: String,
        context: &CommandContext,
    ) -> Result<Item> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        let asset_id = deterministic_asset_id(actor.user_id, context.key());
        validate_asset_upload(&AssetKind::Cover, &alt_text, bytes)?;
        let request = (item_id, expected, Digest::sha256(bytes), alt_text.clone());
        self.execute_command(
            actor,
            context,
            "asset.create.compat-cover",
            &request,
            |effects| {
                effects.create_asset(
                    asset_id,
                    CreateAssetCommand {
                        collection_id: item.collection_id,
                        subject: AssetSubject::Item { item_id },
                        kind: AssetKind::Cover,
                        visibility: Visibility::Shared,
                        alt_text,
                    },
                    bytes,
                    AssetWriteContext::Item(ItemEffectContext {
                        item_id,
                        generation: item.lifecycle.generation,
                        source: ItemEffectSource::Command,
                    }),
                )
            },
        )?;
        self.reader.item(item_id)
    }
    pub(crate) fn authorized_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
    ) -> Result<ImportRecord> {
        let record = self.provisional_imports.import_record(id)?;
        if record.user_id != actor.user_id {
            return Err(Error::NotFound);
        }
        self.authorize(actor, record.view.collection_id, Action::Curate)?;
        Ok(record)
    }
    pub(crate) fn provisional_import_for_write(
        &self,
        actor: &Principal,
        id: ImportId,
    ) -> Result<(ImportRecord, ContentWriteEligibility)> {
        let record = self.authorized_provisional_import(actor, id)?;
        let eligibility = self.content_write_eligibility(actor, record.view.collection_id)?;
        Ok((record, eligibility))
    }
    pub fn create_provisional_import(
        &self,
        actor: &Principal,
        command: CreateImportCommand,
        context: &CommandContext,
    ) -> Result<ImportView> {
        let CreateImportCommand {
            collection_id,
            source,
            files,
            association,
            expected_item_revision,
        } = command;
        let eligibility = self.content_write_eligibility(actor, collection_id)?;
        let item = self.validate_import_association(collection_id, association)?;
        if let Some(item) = &item {
            self.validate_owned_domain(&eligibility, &item.domain)?;
        }
        if item.is_some() != expected_item_revision.is_some() {
            return Err(Error::Invalid(
                "an Item association requires its expected revision".into(),
            ));
        }
        if let (Some(item), Some(expected)) = (item, expected_item_revision)
            && item.revision != expected
        {
            return Err(Error::Conflict);
        }
        let request = (
            collection_id,
            source.clone(),
            files.clone(),
            association,
            expected_item_revision,
        );
        let file_audio = eligibility.owner.0 == "org.junk.music"
            && collector_modules::music::files::is_file_package(
                &files
                    .iter()
                    .map(|f| PackageFileName::new(&f.name))
                    .collect::<Result<Vec<_>>>()?,
            );
        let empty_digest = Digest::sha256(b"");
        let declared_files = files
            .into_iter()
            .map(|file| {
                let supplied_digest = file
                    .sha256
                    .map(|value| Digest::new(HashAlgorithm::Sha256, value))
                    .transpose()?;
                let digest = if file.bytes.0 == 0 {
                    if supplied_digest
                        .as_ref()
                        .is_some_and(|digest| digest != &empty_digest)
                    {
                        return Err(Error::Invalid(
                            "declared digest does not match the empty file".into(),
                        ));
                    }
                    Some(empty_digest.clone())
                } else {
                    supplied_digest
                };
                Ok(ImportDeclaredFile {
                    album_selected: None,
                    album_disc_position: None,
                    album_display_position: None,
                    visibility: file
                        .visibility
                        .unwrap_or_else(|| default_import_visibility(file_audio, &file.name)),
                    name: file.name,
                    bytes: file.bytes,
                    received_bytes: ByteLength(0),
                    digest,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let phase = if declared_files.iter().all(|file| file.bytes.0 == 0) {
            ImportPhase::Analyzing
        } else {
            ImportPhase::Staging
        };
        let now = self.authentication.now();
        let record = ImportRecord {
            user_id: actor.user_id,
            view: ImportView {
                id: ImportId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-create",
                    context.key(),
                )),
                revision: 1,
                collection_id,
                source,
                files: declared_files,
                capture_id: CaptureId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-capture",
                    context.key(),
                )),
                representation_id: RepresentationId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-representation",
                    context.key(),
                )),
                association,
                expected_item_revision,
                candidates: vec![],
                limitations: vec![],
                review: None,
                analysis_job_id: None,
                phase,
                created_at: now,
                updated_at: now,
            },
        };
        self.execute_command(actor, context, "import.create", &request, |effects| {
            effects.create_import(record).map(|record| record.view)
        })
    }
    pub fn provisional_import(&self, actor: &Principal, id: ImportId) -> Result<ImportView> {
        let mut view = self.authorized_provisional_import(actor, id)?.view;
        if view.phase == ImportPhase::Analyzing {
            view.analysis_job_id = self
                .provisional_imports
                .import_job_records(id, actor.user_id)?
                .into_iter()
                .filter(|job| job.kind == "import_analysis")
                .max_by_key(|job| {
                    (
                        matches!(
                            job.state,
                            JobState::Queued | JobState::Running | JobState::CancelRequested
                        ),
                        job.created_at,
                        job.updated_at,
                        job.id,
                    )
                })
                .map(|job| job.id)
                .or(view.analysis_job_id);
        }
        Ok(view)
    }
    pub fn stage_provisional_import_chunk(
        &self,
        actor: &Principal,
        id: ImportId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<ImportView> {
        self.provisional_import_for_write(actor, id)?;
        self.provisional_imports
            .stage_import_chunk(id, index, offset, bytes)?;
        self.reconcile_guided_ingest(id)?;
        self.provisional_imports
            .import_record(id)
            .map(|record| record.view)
    }
    pub fn enqueue_inbox_import_staging(
        &self,
        actor: &Principal,
        id: ImportId,
        source_locator: &str,
        context: &CommandContext,
    ) -> Result<JobId> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        if record.view.source.kind != ImportSourceKind::Inbox {
            return Err(Error::Invalid(
                "only configured inbox Imports can stage from an inbox source".into(),
            ));
        }
        let job = JobId::new();
        let total_units = record.view.files.iter().map(|file| file.bytes.0).sum();
        let spec = JobSpec {
            id: job,
            user_id: actor.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: None,
            kind: "import_staging".into(),
            phase: "queued".into(),
            total_units,
            request: serde_json::json!({
                "import_id": id,
                "source_locator": source_locator,
            }),
            frozen_input: None,
        };
        self.execute_command(
            actor,
            context,
            "import.inbox.stage.enqueue",
            &(id, source_locator),
            |effects| effects.enqueue_job(spec),
        )
    }
    pub fn enqueue_import_analysis(
        &self,
        actor: &Principal,
        id: ImportId,
        module: ModuleId,
        context: &CommandContext,
    ) -> Result<JobId> {
        module.validate()?;
        let (record, eligibility) = self.provisional_import_for_write(actor, id)?;
        self.execute_command(
            actor,
            context,
            "import.analyze.enqueue",
            &(id, module.clone()),
            |effects| {
                let job = deterministic_job_id(actor.user_id, "import.analyze", context.key());
                let capability = CapabilityId::new(format!("{}.import-analysis", module.0))?;
                let contract = self.modules.capability_contract(&capability)?;
                if contract.scope != collector_modules::OperationScope::CollectionDomain
                    || contract.owner != eligibility.owner
                    || module != eligibility.owner
                {
                    return Err(Error::Invalid(
                        "import identity analysis must be owned by the collection module".into(),
                    ));
                }
                let operation_version = contract.schema_version;
                let inventory = self
                    .processing
                    .package_inventory(record.view.collection_id, PackageScope::Import(id))?;
                let source_fingerprint = self
                    .processing
                    .recorded_source(record.view.collection_id, inventory.scope)?;
                let provider = ModuleId("org.junk.providers.local-dat".into());
                let domain = record
                    .view
                    .association
                    .item_id
                    .map(|item| self.reader.item(item).map(|item| item.domain))
                    .transpose()?;
                let snapshot_id = if module.0 == "org.junk.games" {
                    let system = domain
                        .as_ref()
                        .and_then(|d| {
                            d.payload
                                .parse::<collector_modules::games::GameItemData>()
                                .ok()
                        })
                        .and_then(|d| d.platform)
                        .and_then(|p| collector_modules::games::standard_system(&p));
                    let mut compatible = vec![];
                    if let Some(system) = system {
                        for id in self
                            .processing
                            .active_game_snapshots(record.view.collection_id)?
                        {
                            let snapshot = self.processing.snapshot(SnapshotQuery {
                                collection_id: record.view.collection_id,
                                snapshot_id: id,
                            })?;
                            if game_catalog_slot(&snapshot)?.is_some_and(|slot| {
                                slot.system == system.id
                                    && slot.byte_domain == "org.junk.game.raw-bytes"
                            }) {
                                compatible.push(id);
                            }
                        }
                    }
                    (compatible.len() == 1).then(|| compatible[0])
                } else {
                    self.processing
                        .active_snapshot(record.view.collection_id, &provider)?
                };
                let mut selection = serde_json::json!({
                    "import_id": id,
                    "representation_id": record.view.representation_id,
                    "snapshot_id": snapshot_id,
                    "system": null,
                    "domain": domain,
                });
                guided_ingest::set_import_analysis_files(
                    &mut selection,
                    &module,
                    &inventory,
                    &record.view.files,
                );
                let selection = RawJson::from_value(selection);
                let selection = match self
                    .modules
                    .scan_inputs(&capability, &inventory, &selection)
                {
                    Ok(planned) if planned.blockers.is_empty() => planned.selection,
                    _ => selection, // Optional import analysis must still allow preserving unsupported bytes.
                };
                let frozen = FrozenProcessingJob {
                    collection_id: record.view.collection_id,
                    collection_binding: eligibility.binding,
                    operation: capability,
                    operation_version,
                    source: PackageScope::Import(id),
                    source_fingerprint,
                    snapshot_id,
                    observation_id: ObservationId(job.0),
                    selection,
                    created_at: self.authentication.now(),
                };
                frozen.validate()?;
                let spec = JobSpec {
                    id: job,
                    user_id: actor.user_id,
                    collection_id: Some(record.view.collection_id),
                    item_id: record.view.association.item_id,
                    kind: "import_analysis".into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({"import_id":id,"module":module}),
                    frozen_input: Some(FrozenJobInput::Processing(frozen)),
                };
                if effects.import_record(id)?.view.phase != ImportPhase::Analyzing {
                    return Err(Error::Conflict);
                }
                effects.enqueue_job(spec)
            },
        )
    }
    pub(crate) fn analyze_import_for_job(&self, claim: &JobClaim) -> Result<ImportView> {
        let id: ImportId = claim
            .request
            .get("import_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Storage("analysis job has no Import identity".into()))?
            .parse()
            .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
        let frozen = match claim.frozen_input.as_ref() {
            Some(FrozenJobInput::Processing(value)) => value,
            _ => {
                return Err(Error::Storage(
                    "analysis job has no frozen processing input".into(),
                ));
            }
        };
        frozen.validate()?;
        let (module, operation_version) = self.modules.capability_owner(&frozen.operation)?;
        if operation_version != frozen.operation_version
            || frozen.source != PackageScope::Import(id)
        {
            return Err(Error::Conflict);
        }
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let mut record = self.provisional_imports.import_record(id)?;
        if record.user_id != claim.user_id {
            return Err(Error::Conflict);
        }
        if record.view.phase == ImportPhase::Published
            && module.0 == "org.junk.music"
            && collector_modules::music::files::is_file_package(
                &record
                    .view
                    .files
                    .iter()
                    .map(|file| PackageFileName::new(file.name.clone()))
                    .collect::<Result<Vec<_>>>()?,
            )
        {
            return self.analyze_preserved_import_for_job(claim, frozen, record);
        }
        if record.view.phase != ImportPhase::Analyzing {
            return Err(Error::Conflict);
        }
        if record.view.collection_id != frozen.collection_id
            || !self
                .reader
                .role(claim.user_id, frozen.collection_id)?
                .allows(Action::Curate)
        {
            return Err(Error::Forbidden);
        }
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, frozen.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.collection_binding)?;
        let contract = self.modules.capability_contract(&frozen.operation)?;
        if contract.scope != collector_modules::OperationScope::CollectionDomain
            || contract.owner != eligibility.owner
            || contract.owner != module
        {
            return Err(Error::Conflict);
        }
        let inventory = self
            .processing
            .package_inventory(frozen.collection_id, frozen.source)?;
        frozen.source_fingerprint.validate_inventory(&inventory)?;
        self.report_processing_phase(claim, "validating_source")?;
        if self.fingerprint_inventory_checked(&inventory, &mut || {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                Err(Error::JobCancelled)
            } else {
                Ok(())
            }
        })? != frozen.source_fingerprint
        {
            return Err(Error::Conflict);
        }
        self.report_processing_phase(claim, "processing_files")?;
        let host = ProcessingHost {
            port: self.processing.as_ref(),
            access: PackageAccess {
                collection_id: frozen.collection_id,
                scope: frozen.source,
            },
            source_fingerprint: &frozen.source_fingerprint,
            validated_input: false,
            frozen_snapshot_id: frozen.snapshot_id,
            catalog_parsers: self.catalog_parsers.as_ref(),
            cancellation: Arc::new(ProcessingCancellation::new(
                self.jobs.clone(),
                claim.id,
                claim.claim_token.clone(),
            )),
        };
        let analyzed = self.modules.operate(
            OperationRequest {
                capability: frozen.operation.clone(),
                input: frozen.selection.clone(),
                collection_id: frozen.collection_id,
                entity: OperationEntity::Import(id),
                idempotency_key: claim.id.to_string(),
            },
            &host,
        );
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let (support, typed_result, limitations) = match analyzed {
            Ok(output) => {
                let parsed: collector_modules::ImportAnalysisSummary = output.value.parse()?;
                record.view.candidates = parsed
                    .candidates
                    .into_iter()
                    .map(|candidate| ImportCandidate {
                        key: candidate.key,
                        module: module.clone(),
                        label: candidate.label,
                        observation: candidate.observation,
                    })
                    .collect();
                record.view.limitations = parsed.limitations.clone();
                (
                    OperationSupport::Supported,
                    ModuleData {
                        module: module.clone(),
                        schema_version: operation_version,
                        payload: output.value,
                    },
                    parsed.limitations,
                )
            }
            Err(ModuleError::UnavailableCapability(limitation)) => {
                record.view.candidates.clear();
                record.view.limitations = vec![limitation.clone()];
                (
                    OperationSupport::UnavailableDependency {
                        dependency: module.0.clone(),
                        reason: limitation.clone(),
                    },
                    ModuleData {
                        module: module.clone(),
                        schema_version: operation_version,
                        payload: RawJson::from_value(serde_json::json!({"unavailable":limitation})),
                    },
                    vec![limitation],
                )
            }
            Err(error) => return Err(error.into()),
        };
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let current =
            self.content_write_eligibility_for_user(claim.user_id, frozen.collection_id)?;
        self.validate_frozen_binding(&current, &frozen.collection_binding)?;
        let current_contract = self.modules.capability_contract(&frozen.operation)?;
        if current_contract.scope != collector_modules::OperationScope::CollectionDomain
            || current_contract.owner != current.owner
            || current_contract.owner != module
            || current_contract.schema_version != frozen.operation_version
        {
            return Err(Error::Conflict);
        }
        self.report_processing_phase(claim, "rechecking_source")?;
        if self.fingerprint_inventory_checked(&inventory, &mut || {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                Err(Error::JobCancelled)
            } else {
                Ok(())
            }
        })? != frozen.source_fingerprint
        {
            return Err(Error::Conflict);
        }
        let observation = ProcessingObservation {
            id: frozen.observation_id,
            collection_id: frozen.collection_id,
            operation: frozen.operation.clone(),
            operation_version: frozen.operation_version,
            source_fingerprint: frozen.source_fingerprint.clone(),
            snapshot_id: frozen.snapshot_id,
            support,
            raw_observations: vec![],
            typed_result,
            limitations,
            created_at: self
                .processing
                .provisional_observations(id)?
                .into_iter()
                .find(|prior| prior.id == frozen.observation_id)
                .map_or_else(|| self.authentication.now(), |prior| prior.created_at),
        };
        observation.validate()?;
        self.report_processing_phase(claim, "recording_check")?;
        self.processing
            .save_provisional_observation(id, claim.id, &observation)?;
        record.view.analysis_job_id = Some(claim.id);
        record.view.phase = ImportPhase::AwaitingReview;
        let revision = record.view.revision;
        Ok(self.provisional_imports.save_import(record, revision)?.view)
    }

    pub(crate) fn fingerprint_inventory_checked(
        &self,
        inventory: &PackageInventory,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<SourceFingerprint> {
        inventory.validate()?;
        let mut files = Vec::with_capacity(inventory.files.len());
        for file in &inventory.files {
            checkpoint()?;
            let mut reader =
                self.processing
                    .package_file(inventory.collection_id, inventory.scope, file.id)?;
            let mut bytes = 0_u64;
            let mut hasher = sha2::Sha256::new();
            let mut buffer = vec![0; 1024 * 1024];
            loop {
                checkpoint()?;
                let read = reader
                    .read(&mut buffer)
                    .map_err(|error| Error::Storage(error.to_string()))?;
                if read == 0 {
                    break;
                }
                bytes = bytes
                    .checked_add(read as u64)
                    .ok_or_else(|| Error::Invalid("package length overflow".into()))?;
                if bytes > file.bytes.0 {
                    return Err(Error::Conflict);
                }
                use sha2::Digest as _;
                hasher.update(&buffer[..read]);
            }
            if bytes != file.bytes.0 {
                return Err(Error::Conflict);
            }
            files.push(PackageFileFingerprint {
                id: file.id,
                bytes: file.bytes,
                sha256: Digest::new(HashAlgorithm::Sha256, hex::encode(hasher.finalize()))?,
            });
        }
        SourceFingerprint::calculate(inventory.scope, files, None, Default::default())
    }
    pub(crate) fn validate_import_association(
        &self,
        collection: CollectionId,
        association: CaptureAssociation,
    ) -> Result<Option<Item>> {
        let Some(item_id) = association.item_id else {
            if association.specimen_id.is_some()
                || association.component_id.is_some()
                || association.carrier_id.is_some()
            {
                return Err(Error::Invalid(
                    "physical Import association requires its enclosing Item".into(),
                ));
            }
            return Ok(None);
        };
        let item = self.reader.item(item_id)?;
        if item.collection_id != collection {
            return Err(Error::NotFound);
        }
        if item.deleted {
            return Err(Error::Conflict);
        }
        let specimen = association
            .specimen_id
            .map(|id| {
                item.specimens
                    .iter()
                    .find(|specimen| specimen.id == id)
                    .ok_or(Error::NotFound)
            })
            .transpose()?;
        if association.component_id.is_some() && specimen.is_none() {
            return Err(Error::Invalid(
                "component association requires its enclosing specimen".into(),
            ));
        }
        let component = association
            .component_id
            .map(|id| {
                specimen
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == id)
                    })
                    .ok_or(Error::NotFound)
            })
            .transpose()?;
        if association.carrier_id.is_some() && component.is_none() {
            return Err(Error::Invalid(
                "carrier association requires its enclosing component".into(),
            ));
        }
        if let Some(carrier_id) = association.carrier_id
            && component
                .and_then(|value| value.carrier.as_ref())
                .map(|value| value.id)
                != Some(carrier_id)
        {
            return Err(Error::NotFound);
        }
        Ok(Some(item))
    }
    pub fn review_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
        command: ReviewImportCommand,
        context: &CommandContext,
    ) -> Result<ImportView> {
        let (current, eligibility) = self.provisional_import_for_write(actor, id)?;
        if !matches!(
            current.view.phase,
            ImportPhase::Analyzing | ImportPhase::AwaitingReview
        ) {
            return Err(Error::Conflict);
        }
        let item =
            self.validate_import_association(current.view.collection_id, command.association)?;
        if let Some(item) = &item {
            self.validate_owned_domain(&eligibility, &item.domain)?;
        }
        if item.is_some() != command.expected_item_revision.is_some() {
            return Err(Error::Invalid(
                "an Item association requires its expected revision".into(),
            ));
        }
        if let (Some(item), Some(expected)) = (&item, command.expected_item_revision)
            && item.revision != expected
        {
            if current.view.revision == command.expected_revision {
                let mut preserved = current;
                preserved.view.association = command.association;
                preserved.view.expected_item_revision = Some(expected);
                preserved.view.review = Some(ImportReviewDecision {
                    identity: command.identity.clone(),
                    association: command.association,
                });
                preserved.view.phase = ImportPhase::AwaitingReview;
                let revision = preserved.view.revision;
                self.provisional_imports.save_import(preserved, revision)?;
            }
            return Err(Error::Conflict);
        }
        if let ImportIdentityDecision::Candidate { key } = &command.identity {
            let candidate = current
                .view
                .candidates
                .iter()
                .find(|candidate| &candidate.key == key)
                .ok_or_else(|| Error::Invalid("selected import candidate is unavailable".into()))?;
            if candidate.module != eligibility.owner {
                return Err(Error::Invalid(
                    "selected import candidate conflicts with the collection owner".into(),
                ));
            }
        }
        self.execute_command(actor, context, "import.review", &(id, &command), |effects| {
            let mut record = effects.import_record(id)?;
            if record.view.revision != command.expected_revision
                || !matches!(
                    record.view.phase,
                    ImportPhase::Analyzing | ImportPhase::AwaitingReview
                )
            {
                return Err(Error::Conflict);
            }
            if record.view.phase == ImportPhase::Analyzing && record.view.limitations.is_empty() {
                record.view.limitations.push(
                    "No analyzer was selected; review continued unidentified or by manual association."
                        .into(),
                );
            }
            record.view.association = command.association;
            record.view.expected_item_revision = command.expected_item_revision;
            record.view.review = Some(ImportReviewDecision {
                identity: command.identity.clone(),
                association: command.association,
            });
            record.view.phase = ImportPhase::AwaitingReview;
            effects
                .save_import(record, command.expected_revision)
                .map(|record| record.view)
        })
    }
    pub fn enqueue_import_publication(
        &self,
        actor: &Principal,
        id: ImportId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        let job = deterministic_job_id(actor.user_id, "import.publish", context.key());
        let spec = JobSpec {
            id: job,
            user_id: actor.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: record.view.association.item_id,
            kind: "import_publication".into(),
            phase: "queued".into(),
            total_units: record.view.files.iter().map(|file| file.bytes.0).sum(),
            request: serde_json::json!({"import_id":id}),
            frozen_input: None,
        };
        self.execute_command(actor, context, "import.publish.enqueue", &id, |effects| {
            let current = effects.import_record(id)?;
            if current.view.phase != ImportPhase::AwaitingReview || current.view.review.is_none() {
                return Err(Error::Conflict);
            }
            effects.enqueue_job(spec)
        })
    }
    pub(crate) fn authorized_upload(&self, actor: &Principal, id: JobId) -> Result<Upload> {
        let upload = self.imports.upload(id)?;
        if upload.user_id != actor.user_id {
            return Err(Error::Forbidden);
        }
        let item = self.reader.item(upload.item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        Ok(upload)
    }
    pub(crate) fn upload_for_write(
        &self,
        actor: &Principal,
        id: JobId,
    ) -> Result<(Upload, ContentWriteEligibility)> {
        let upload = self.authorized_upload(actor, id)?;
        let item = self.reader.item(upload.item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        Ok((upload, eligibility))
    }
    pub fn create_upload(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
        files: Vec<UploadFile>,
        context: &CommandContext,
    ) -> Result<Upload> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, expected, files.clone());
        self.execute_command(actor, context, "upload.create", &request, |effects| {
            effects.create_upload(actor.user_id, item_id, expected, files)
        })
    }
    pub fn authorize_import(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
    ) -> Result<()> {
        self.require_administrator(actor)?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub fn upload(&self, actor: &Principal, id: JobId) -> Result<Upload> {
        self.authorized_upload(actor, id)
    }
    pub fn upload_chunk(
        &self,
        actor: &Principal,
        id: JobId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<Upload> {
        self.upload_for_write(actor, id)?;
        self.imports.upload_chunk(id, index, offset, bytes)
    }
    pub fn cancel_upload(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<()> {
        self.authorized_upload(actor, id)?;
        self.execute_command(actor, context, "upload.cancel", &id, |effects| {
            effects.request_job_cancellation(id, actor.user_id)
        })
    }
    pub fn commit_upload(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<Item> {
        self.upload_for_write(actor, id)?;
        let result = self.execute_command(actor, context, "upload.commit", &id, |effects| {
            effects.commit_upload(id)
        });
        if let Err(error) = &result
            && !matches!(error, Error::IdempotencyConflict | Error::CommandInProgress)
        {
            let _ = self.imports.fail_upload(
                id,
                "Saving the original files failed. Check the server logs and retry the upload.",
            );
        }
        result
    }
    pub fn enqueue_upload_commit(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.upload_for_write(actor, id)?;
        self.execute_command(actor, context, "upload.commit.enqueue", &id, |effects| {
            effects.queue_upload(id)
        })
    }
    pub fn retry_upload_job(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.upload_for_write(actor, id)?;
        self.execute_command(actor, context, "upload.retry", &id, |effects| {
            effects.retry_upload(id)
        })
    }
    pub fn enqueue_inbox_upload(
        &self,
        actor: &Principal,
        id: JobId,
        source_locator: &str,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.require_administrator(actor)?;
        self.upload_for_write(actor, id)?;
        let request = (id, source_locator);
        self.execute_command(
            actor,
            context,
            "upload.inbox.enqueue",
            &request,
            |effects| effects.queue_inbox_upload(id, source_locator),
        )
    }
    pub fn cancel_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
        context: &CommandContext,
    ) -> Result<ImportView> {
        self.authorized_provisional_import(actor, id)?;
        self.execute_command(actor, context, "import.cancel", &id, |effects| {
            effects.cancel_import(id).map(|record| record.view)
        })
    }
    pub fn fail_upload(&self, actor: &Principal, id: JobId, message: &str) -> Result<()> {
        self.upload_for_write(actor, id)?;
        self.imports.fail_upload(id, message)
    }
    pub fn verify_integrity(
        &self,
        actor: &Principal,
        item_id: ItemId,
        context: &CommandContext,
    ) -> Result<Item> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        self.execute_command(actor, context, "integrity.verify", &item_id, |effects| {
            effects.verify_integrity(item_id)
        })
    }

    pub fn enqueue_integrity_verification(
        &self,
        actor: &Principal,
        item_id: ItemId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let id = deterministic_job_id(actor.user_id, "integrity.verify", context.key());
        let spec = JobSpec {
            id,
            user_id: actor.user_id,
            collection_id: Some(item.collection_id),
            item_id: Some(item_id),
            kind: "integrity_verification".into(),
            phase: "queued".into(),
            total_units: item
                .captures
                .iter()
                .flat_map(|capture| &capture.representations)
                .flat_map(|representation| &representation.files)
                .count() as u64,
            request: serde_json::json!({"item_id":item_id}),
            frozen_input: None,
        };
        if spec.total_units == 0 {
            return Err(Error::Invalid(
                "integrity verification requires at least one stored file".into(),
            ));
        }
        self.execute_command(
            actor,
            context,
            "job.integrity.enqueue",
            &item_id,
            |effects| effects.enqueue_job(spec),
        )
    }

    pub fn enqueue_catalog_acquisition(
        &self,
        actor: &Principal,
        frozen: FrozenAcquisitionJob,
        context: &CommandContext,
    ) -> Result<JobId> {
        let id = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
        self.execute_command(
            actor,
            context,
            "catalog.acquire.enqueue",
            &(frozen.request.clone(), frozen.item_id),
            |effects| effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, id)?),
        )
    }

    pub(crate) fn catalog_acquisition_spec(
        &self,
        actor: &Principal,
        frozen: &FrozenAcquisitionJob,
        id: JobId,
    ) -> Result<JobSpec> {
        frozen.request.validate()?;
        let eligibility = self.content_write_eligibility(actor, frozen.request.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.collection_binding)?;
        if let Some(item_id) = frozen.item_id {
            let item = self.reader.item(item_id)?;
            if item.deleted || item.collection_id != frozen.request.collection_id {
                return Err(Error::Invalid(
                    "catalog acquisition item does not belong to its collection".into(),
                ));
            }
        }
        let input = FrozenJobInput::Acquisition(frozen.clone());
        input.validate()?;
        let spec = JobSpec {
            id,
            user_id: actor.user_id,
            collection_id: Some(frozen.request.collection_id),
            item_id: frozen.item_id,
            kind: "catalog_acquisition".into(),
            phase: "queued".into(),
            total_units: frozen.request.maximum_response_bytes,
            request: serde_json::json!({
                "provider": frozen.request.provider,
                "snapshot_id": frozen.snapshot_id,
            }),
            frozen_input: Some(input),
        };
        Ok(spec)
    }

    pub fn enqueue_accuraterip_acquisition(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        command: AcquireAccurateRipCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.execute_command(
            actor,
            context,
            "accuraterip.acquire",
            &(capture_id, &command),
            |effects| {
                let capture = self.reader.capture(capture_id)?;
                let eligibility = self.content_write_eligibility(actor, capture.collection_id)?;
                if eligibility.owner.0 != "org.junk.music"
                    || !capture
                        .representations
                        .iter()
                        .any(|value| value.id == command.representation_id)
                {
                    return Err(Error::NotFound);
                }
                let structure = self
                    .processing
                    .processing_record(command.structure_observation_id)?
                    .observation;
                if structure.collection_id != capture.collection_id
                    || !matches!(
                        structure.operation.as_str(),
                        collector_modules::music::CD_STRUCTURE_OPERATION
                            | "org.junk.music.import-analysis"
                    )
                    || structure.operation_version != eligibility.schema_version
                    || structure.typed_result.module != eligibility.owner
                    || structure.typed_result.schema_version != eligibility.schema_version
                    || structure.source_fingerprint.source
                        != PackageScope::Representation(command.representation_id)
                    || !matches!(structure.support, OperationSupport::Supported)
                {
                    return Err(Error::Invalid(
                        "AccurateRip needs a CD structure check of these files first".into(),
                    ));
                }
                let inventory = self.processing.package_inventory(
                    capture.collection_id,
                    PackageScope::Representation(command.representation_id),
                )?;
                structure
                    .source_fingerprint
                    .validate_inventory(&inventory)?;
                if self
                    .processing
                    .recorded_source(capture.collection_id, inventory.scope)?
                    != structure.source_fingerprint
                {
                    return Err(Error::Conflict);
                }
                let result = cd_checks::recorded_cd_layout_observation(&structure)?;
                let query = collector_modules::music::accuraterip_query_from_structure(&result)
                    .map_err(|error| Error::Invalid(error.to_string()))?;
                let job = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: capture.collection_id,
                        provider: ModuleId("org.junk.providers.accuraterip".into()),
                        operation: OperationId::new("org.junk.providers.accuraterip.acquire")?,
                        source_fingerprint: Some(structure.source_fingerprint),
                        query: RawJson::from_value(
                            serde_json::to_value(query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes: 8 * 1024 * 1024,
                    },
                    collection_binding: eligibility.binding,
                    item_id: None,
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, job)?)
            },
        )
    }

    pub fn import_catalog_snapshot(
        &self,
        actor: &Principal,
        command: ImportCatalogSnapshotCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.require_administrator(actor)?;
        command.validate()?;
        if command.provider.0 != "org.junk.providers.local-dat" {
            return Err(Error::Invalid(
                "the configured DAT import route requires the local DAT provider".into(),
            ));
        }
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        if eligibility.owner.0 != "org.junk.games" {
            return Err(Error::Invalid(
                "DAT catalogs can only be imported for a Games collection".into(),
            ));
        }
        let job = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
        let frozen = FrozenAcquisitionJob {
            request: ProviderRequest {
                collection_id: command.collection_id,
                provider: command.provider,
                operation: OperationId::new("org.junk.providers.local-dat.acquire")?,
                source_fingerprint: None,
                query: RawJson::from_value(serde_json::json!({"source":command.source})),
                maximum_response_bytes: 512 * 1024 * 1024,
            },
            collection_binding: eligibility.binding,
            item_id: None,
            snapshot_id: SnapshotId(job.0),
            created_at: self.authentication.now(),
        };
        self.enqueue_catalog_acquisition(actor, frozen, context)
    }

    pub fn with_catalog_uploads(mut self, uploads: Arc<dyn UploadedCatalogPort>) -> Self {
        self.catalog_uploads = Some(uploads);
        self
    }
    pub fn upload_dat_catalog(
        &self,
        actor: &Principal,
        collection: CollectionId,
        metadata: DatUploadMetadata,
        bytes: &[u8],
        context: &CommandContext,
    ) -> Result<JobId> {
        self.validate_dat_upload(actor, collection, &metadata)?;
        let port = self
            .catalog_uploads
            .as_ref()
            .ok_or_else(|| Error::Unavailable("DAT upload storage is unavailable.".into()))?;
        if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
            return Err(Error::Invalid("ZIP uploads are not supported. Extract the archive on your computer and upload the individual DAT file.".into()));
        }
        let digest = port.stage_uploaded_catalog(bytes)?;
        self.import_uploaded_catalog(
            actor,
            collection,
            UploadedDatCatalog {
                metadata,
                digest,
                bytes: ByteLength(bytes.len() as u64),
            },
            context,
        )
    }

    pub fn validate_dat_upload(
        &self,
        actor: &Principal,
        collection: CollectionId,
        metadata: &DatUploadMetadata,
    ) -> Result<()> {
        self.require_administrator(actor)?;
        metadata.validate()?;
        let eligibility = self.content_write_eligibility(actor, collection)?;
        if eligibility.owner.0 != "org.junk.games" {
            return Err(Error::Invalid(
                "DAT catalogs require a Games collection.".into(),
            ));
        }
        Ok(())
    }

    pub fn import_uploaded_catalog(
        &self,
        actor: &Principal,
        collection: CollectionId,
        upload: UploadedDatCatalog,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.validate_dat_upload(actor, collection, &upload.metadata)?;
        upload.validate()?;
        // Bind receipts to submitted metadata and bytes, before resolving mutable binding/time.
        self.execute_command(
            actor,
            context,
            "catalog.upload.enqueue",
            &(collection, upload.clone()),
            |effects| {
                let eligibility = self.content_write_eligibility(actor, collection)?;
                let id = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: collection,
                        provider: ModuleId("org.junk.providers.local-dat".into()),
                        operation: OperationId::new("org.junk.providers.local-dat.acquire")?,
                        source_fingerprint: None,
                        query: RawJson::from_value(serde_json::json!({"upload":upload})),
                        maximum_response_bytes: MAX_DAT_UPLOAD_BYTES as u64,
                    },
                    collection_binding: eligibility.binding,
                    item_id: None,
                    snapshot_id: SnapshotId(id.0),
                    created_at: self.authentication.now(),
                };
                effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, id)?)
            },
        )
    }

    pub fn catalog_snapshots(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        self.require_administrator(actor)?;
        self.authorize(actor, collection_id, Action::Curate)?;
        self.catalog_snapshot_page(collection_id, after, limit)
    }

    pub fn curation_catalog_snapshots(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        self.authorize(actor, collection_id, Action::Curate)?;
        self.catalog_snapshot_page(collection_id, after, limit)
    }

    pub(crate) fn catalog_snapshot_page(
        &self,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid("snapshot page limit must be 1..=200".into()));
        }
        let page = self.processing.snapshots(collection_id, after, limit)?;
        let mut items = Vec::with_capacity(page.items.len());
        for snapshot in page.items {
            let active = if snapshot.provider.0 == "org.junk.providers.local-dat" {
                self.processing
                    .active_game_snapshots(collection_id)?
                    .contains(&snapshot.id)
            } else {
                self.processing
                    .active_snapshot(collection_id, &snapshot.provider)?
                    == Some(snapshot.id)
            };
            let inactive_reason = if game_catalog_slot(&snapshot)?.is_none() {
                Some("Historical system, convention or byte variant is unsupported; retained inactive".into())
            } else {
                None
            };
            items.push(CatalogSnapshotStatus {
                snapshot,
                active,
                identification_job_id: None,
                inactive_reason,
            });
        }
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }

    pub fn activate_catalog_snapshot(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        snapshot_id: SnapshotId,
        context: &CommandContext,
    ) -> Result<CatalogSnapshotStatus> {
        self.require_administrator(actor)?;
        self.content_write_eligibility(actor, collection_id)?;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id,
            snapshot_id,
        })?;
        let provider = snapshot.provider.clone();
        self.execute_command(
            actor,
            context,
            "catalog.snapshot.activate",
            &(collection_id, snapshot_id),
            |effects| {
                let eligibility = self.content_write_eligibility(actor, collection_id)?;
                let scan = FrozenGameCatalogScan {
                    collection_id,
                    collection_binding: eligibility.binding,
                    activated_snapshot: snapshot_id,
                };
                effects.activate_catalog_snapshot(
                    collection_id,
                    &provider,
                    snapshot_id,
                    JobSpec {
                        id: deterministic_job_id(actor.user_id, "game.catalog.scan", context.key()),
                        user_id: actor.user_id,
                        collection_id: Some(collection_id),
                        item_id: None,
                        kind: "game_catalog_scan".into(),
                        phase: "queued".into(),
                        total_units: 0,
                        request: serde_json::json!({"snapshot_id":snapshot_id}),
                        frozen_input: Some(FrozenJobInput::GameCatalogScan(scan)),
                    },
                )
            },
        )
    }

    pub fn enqueue_processing_operation(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        command: StartProcessingCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        let capture = self.reader.capture(capture_id)?;
        self.content_write_eligibility(actor, capture.collection_id)?;
        self.execute_command(
            actor, context, "processing.operation.enqueue", &(capture_id, command.clone()),
            |effects| {
                let plan = self.processing_plan(actor, capture_id, command)?;
                if !plan.blockers.is_empty() {
                    return Err(Error::Invalid(plan.blockers.join(" ")));
                }
                let command = plan.command;
                let eligibility = self.content_write_eligibility(actor, capture.collection_id)?;
                let source = PackageScope::Representation(command.representation_id);
                let fingerprint = self.processing.recorded_source(capture.collection_id, source)?;
                let id = deterministic_job_id(actor.user_id, "processing.operation", context.key());
                let total_units = fingerprint.files.iter().map(|v| v.bytes.0).sum();
                let frozen = FrozenProcessingJob {
                    collection_id: capture.collection_id,
                    collection_binding: eligibility.binding,
                    operation: command.operation,
                    operation_version: command.operation_version,
                    source,
                    source_fingerprint: fingerprint,
                    snapshot_id: command.snapshot_id,
                    observation_id: ObservationId(id.0),
                    selection: command.selection,
                    created_at: self.authentication.now(),
                };
                frozen.validate()?;
                effects.enqueue_job(JobSpec {
                    id, user_id: actor.user_id, collection_id: Some(capture.collection_id),
                    item_id: capture.association.item_id, kind: "processing_operation".into(),
                    phase: "queued".into(), total_units,
                    request: serde_json::json!({"capture_id":capture_id,"observation_id":frozen.observation_id}),
                    frozen_input: Some(FrozenJobInput::Processing(frozen)),
                })
            },
        )
    }

    pub(crate) fn report_processing_phase(&self, claim: &JobClaim, phase: &str) -> Result<()> {
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        match self.jobs.heartbeat_job(
            claim.id,
            &claim.claim_token,
            phase,
            claim.completed_units,
            30,
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Cancellation can arrive between the checkpoint and phase write.
                if self
                    .jobs
                    .cancellation_requested(claim.id, &claim.claim_token)?
                {
                    Err(Error::JobCancelled)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub fn job_settings(&self) -> Result<JobSettings> {
        self.jobs.job_settings()
    }

    pub fn run_next_job(&self, worker_instance: &str) -> Result<bool> {
        self.run_next_job_in_lane(worker_instance, JobLane::Any)
    }

    pub fn run_next_job_in_lane(&self, worker_instance: &str, lane: JobLane) -> Result<bool> {
        let Some(claim) = self.jobs.claim_job_in_lane(worker_instance, 30, lane)? else {
            return Ok(false);
        };
        if let Err(error) = self.jobs.heartbeat_job(
            claim.id,
            &claim.claim_token,
            &claim.phase,
            claim.completed_units,
            30,
        ) {
            // Cancellation can arrive between the claim and this first
            // heartbeat. Carry on: the job's own cancellation checks end it
            // through the usual path. Giving up here would leave it looking
            // like it is running, with no worker, until its lease expired.
            if !self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                return Err(error);
            }
        }
        let (stop_heartbeat, heartbeat_stop) = std::sync::mpsc::channel();
        let heartbeat_jobs = self.jobs.clone();
        let heartbeat_id = claim.id;
        let heartbeat_token = claim.claim_token.clone();
        let heartbeat = std::thread::Builder::new()
            .name(format!("collector-job-heartbeat-{heartbeat_id}"))
            .spawn(move || {
                loop {
                    match heartbeat_stop.recv_timeout(std::time::Duration::from_secs(5)) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            heartbeat_jobs.renew_job_lease(heartbeat_id, &heartbeat_token, 30)?;
                        }
                    }
                }
                Ok(())
            })
            .map_err(|error| Error::Unavailable(error.to_string()))?;
        let heartbeat = JobHeartbeat {
            stop: Some(stop_heartbeat),
            thread: Some(heartbeat),
        };
        let guided_import_id = claim
            .request
            .get("import_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|value| value.parse::<ImportId>().ok());
        let guided_import_id = match guided_import_id {
            Some(id) if self.provisional_imports.guided_ingest_intent(id)?.is_some() => Some(id),
            _ => None,
        };
        let result = match claim.kind.as_str() {
            "inbox_cleanup" => self.run_inbox_cleanup(&claim),
            "integrity_verification" => (|| {
                if claim.phase == "revision_committed" {
                    let item = self.reader.item(claim.item_id.ok_or_else(|| {
                        Error::Storage("integrity job has no Item identity".into())
                    })?)?;
                    return Ok(serde_json::json!({"item_id":item.id,"revision":item.revision}));
                }
                self.content_write_eligibility_for_job(
                    claim.user_id,
                    claim.collection_id,
                    claim.item_id,
                )?;
                let item_id = claim
                    .item_id
                    .ok_or_else(|| Error::Storage("integrity job has no Item identity".into()))?;
                let progress_jobs = self.jobs.clone();
                let progress_token = claim.claim_token.clone();
                let mut progress = |completed_units| {
                    self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        claim.item_id,
                    )?;
                    if progress_jobs.cancellation_requested(claim.id, &progress_token)? {
                        return Err(Error::JobCancelled);
                    }
                    progress_jobs.heartbeat_job(
                        claim.id,
                        &progress_token,
                        "verifying_integrity",
                        completed_units,
                        30,
                    )
                };
                self.imports
                    .verify_integrity_for_job(
                        item_id,
                        claim.id,
                        &claim.claim_token,
                        claim.created_at,
                        &mut progress,
                    )
                    .map(|item| serde_json::json!({"item_id":item.id,"revision":item.revision}))
            })(),
            "preservation_import" => (|| {
                if claim.phase != "revision_committed" {
                    self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        claim.item_id,
                    )?;
                }
                self.imports
                    .commit_upload_for_job(claim.id, &claim.claim_token, &mut || {
                        self.content_write_eligibility_for_job(
                            claim.user_id,
                            claim.collection_id,
                            claim.item_id,
                        )
                        .map(|_| ())
                    })
                    .map(|item| serde_json::json!({"item_id":item.id,"revision":item.revision}))
            })(),
            "import_staging" => (|| {
                self.content_write_eligibility_for_job(
                    claim.user_id,
                    claim.collection_id,
                    claim.item_id,
                )?;
                let import_id = claim
                    .request
                    .get("import_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("staging job has no Import identity".into()))?
                    .parse()
                    .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
                if let Some(representation) = claim
                    .request
                    .get("retained_representation_id")
                    .and_then(serde_json::Value::as_str)
                {
                    return self
                        .provisional_imports
                        .stage_retained_import(
                            import_id,
                            claim.id,
                            &claim.claim_token,
                            representation.parse().map_err(|_| Error::Conflict)?,
                        )
                        .map(|record| serde_json::json!({"import_id": record.view.id}));
                }
                let source_locator = claim
                    .request
                    .get("source_locator")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("staging job has no source locator".into()))?;
                let record = self.provisional_imports.import_record(import_id)?;
                if claim.collection_id != Some(record.view.collection_id) {
                    return Err(Error::Conflict);
                }
                self.provisional_imports
                    .stage_inbox_import(import_id, claim.id, &claim.claim_token, source_locator)
                    .map(|record| serde_json::json!({"import_id":record.view.id}))
            })(),
            "import_analysis" => self
                .analyze_import_for_job(&claim)
                .map(|view| serde_json::json!({"import_id":view.id,"revision":view.revision})),
            "import_publication" => (|| {
                let import_id = claim
                    .request
                    .get("import_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("publication job has no Import identity".into()))?
                    .parse()
                    .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
                let record = self.provisional_imports.import_record(import_id)?;
                let collection_id = record.view.collection_id;
                if claim.collection_id != Some(collection_id) {
                    return Err(Error::Conflict);
                }
                // Archive publication is irreversible. If a crash left the
                // private receipt behind, finish that receipt even after the
                // Item was removed or the submitting grant was revoked.
                let capture_committed = match self.reader.capture(record.view.capture_id) {
                    Ok(_) => true,
                    Err(Error::NotFound) => false,
                    Err(error) => return Err(error),
                };
                if !capture_committed {
                    if !self
                        .reader
                        .role(claim.user_id, collection_id)?
                        .allows(Action::Curate)
                    {
                        return Err(Error::Forbidden);
                    }
                    let eligibility = self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        record.view.association.item_id,
                    )?;
                    if let Some(ImportReviewDecision {
                        identity: ImportIdentityDecision::Candidate { key },
                        ..
                    }) = &record.view.review
                    {
                        let candidate = record
                            .view
                            .candidates
                            .iter()
                            .find(|candidate| &candidate.key == key)
                            .ok_or_else(|| {
                                Error::Invalid("selected import candidate is unavailable".into())
                            })?;
                        if candidate.module != eligibility.owner {
                            return Err(Error::Invalid(
                                "selected import candidate conflicts with the collection owner"
                                    .into(),
                            ));
                        }
                    }
                }
                if lane == JobLane::Background {
                    self.provisional_imports.prepare_import_publication(
                        import_id,
                        claim.id,
                        &claim.claim_token,
                    )?;
                    return Ok(serde_json::Value::Null);
                }
                self.provisional_imports
                    .publish_import_for_job(import_id, claim.id, &claim.claim_token, &mut || {
                        let record = self.provisional_imports.import_record(import_id)?;
                        self.content_write_eligibility_for_job(
                            claim.user_id,
                            claim.collection_id,
                            record.view.association.item_id,
                        )
                        .map(|_| ())
                    })
                    .map(|record| {
                        serde_json::json!({
                            "import_id":record.view.id,
                            "capture_id":record.view.capture_id,
                            "representation_id":record.view.representation_id
                        })
                    })
            })(),
            "catalog_acquisition" | "provider_acquisition" => (|| {
                let frozen = match claim.frozen_input.clone() {
                    Some(FrozenJobInput::Acquisition(value)) => value,
                    _ => return Err(Error::Storage("acquisition job has no frozen input".into())),
                };
                let snapshot_id = self.acquire_snapshot_for_job(&claim, &frozen)?;
                let response_status = if claim.kind == "provider_acquisition" {
                    Some(if snapshot_id == frozen.snapshot_id {
                        ProviderResponseStatus::Downloaded
                    } else {
                        ProviderResponseStatus::Unchanged
                    })
                } else {
                    self.jobs.acquisition_response_status(&claim)?
                };
                Ok(serde_json::json!({"snapshot_id":snapshot_id,"response_status":response_status}))
            })(),
            "metadata_resolution" => self.run_metadata_resolution(&claim),
            "digital_album_matching" => self.run_digital_matching(&claim),
            "bulk_intake" => self.run_bulk_intake(&claim),
            "bulk_library" => self.run_bulk_library(&claim),
            "game_identification" => self.run_game_identification(&claim),
            "game_catalog_scan" => self.run_game_catalog_scan(&claim),
            "metadata_existing" => self.run_existing_metadata(&claim),
            "music_derivative" => self.run_music_derivative(&claim),
            "music_derivative_batch" => self.run_music_derivative_batch(&claim),
            "accuraterip_check" => self.run_accuraterip_check(&claim),
            "processing_operation" => match claim.frozen_input.clone() {
                Some(FrozenJobInput::Processing(frozen)) => {
                    self.run_frozen_processing(&claim, frozen)
                }
                _ => Err(Error::Storage("processing job has no frozen input".into())),
            },
            _ => Err(Error::Unavailable(format!(
                "job kind {} has no registered executor",
                claim.kind
            ))),
        };
        let heartbeat_result = heartbeat.stop();
        // A lost lease after a successful effect leaves the claim recoverable
        // rather than failed. If execution also failed, keep that error.
        if result.is_ok() {
            heartbeat_result?;
        }
        // Once cancellation is requested, progress writes stop being accepted.
        // A job that tripped over one was cancelled, not failed.
        let result = match result {
            Err(Error::CommandInProgress)
                if self
                    .jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
                    .unwrap_or(false) =>
            {
                Err(Error::JobCancelled)
            }
            other => other,
        };
        match result {
            Ok(result) => {
                if lane == JobLane::Background && claim.kind == "import_publication" {
                    self.jobs.defer_busy_job(claim.id, &claim.claim_token)?;
                    return Ok(true);
                }
                if claim.kind == "bulk_library"
                    && result.get("yielded").and_then(serde_json::Value::as_bool) == Some(true)
                {
                    self.bulk_port.yield_bulk_library(&claim)?;
                    return Ok(true);
                }
                self.jobs
                    .complete_job(claim.id, &claim.claim_token, result)?;
            }
            Err(Error::CommandInProgress) if claim.kind == "game_catalog_scan" => {}
            Err(Error::CommandInProgress)
                if claim.kind == "digital_album_matching"
                    && self.jobs.job_record(claim.id, claim.user_id)?.state == JobState::Queued => {
            }
            Err(Error::CommandInProgress)
                if self
                    .jobs
                    .job_record(claim.id, claim.user_id)?
                    .phase
                    .starts_with("waiting_") => {}
            // A slow archive probe is temporary: requeue without a failed
            // attempt, so imports finish once the archive is confirmed again.
            Err(Error::CatalogBusy | Error::ArchiveCheckOverdue) => {
                self.jobs.defer_busy_job(claim.id, &claim.claim_token)?;
                return Ok(false);
            }
            Err(Error::JobCancelled) => {
                if claim.kind.starts_with("import_")
                    && let Some(import_id) = claim
                        .request
                        .get("import_id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|value| value.parse().ok())
                {
                    let _ = self.provisional_imports.cancel_import(import_id);
                }
                if self.jobs.job_record(claim.id, claim.user_id)?.state == JobState::Running {
                    self.jobs
                        .request_job_cancellation(claim.id, claim.user_id)?;
                }
                self.jobs.cancel_claimed_job(claim.id, &claim.claim_token)?
            }
            Err(error) => {
                if claim.kind == "music_derivative"
                    && self.jobs.job_record(claim.id, claim.user_id)?.phase == "revision_committed"
                {
                    // Keep committed work recoverable; it must never become a fresh encoding attempt.
                    return Err(error);
                }
                if claim.kind == "preservation_import" {
                    let _ = self.imports.fail_upload(claim.id, &error.to_string());
                }
                self.jobs.fail_job(
                    claim.id,
                    &claim.claim_token,
                    &error.to_string().chars().take(512).collect::<String>(),
                )?;
            }
        }
        self.reconcile_background_jobs()?;
        if let Some(id) = guided_import_id {
            self.reconcile_guided_ingest(id)?;
        }
        Ok(true)
    }
    pub(crate) fn acquire_snapshot_for_job(
        &self,
        claim: &JobClaim,
        frozen: &FrozenAcquisitionJob,
    ) -> Result<SnapshotId> {
        if claim.kind != "provider_acquisition" {
            return self
                .jobs
                .acquisition_for_job(claim, frozen)?
                .ok_or(Error::CommandInProgress);
        }
        if let Some(snapshot_id) = self.jobs.acquisition_committed_snapshot(claim)? {
            return Ok(snapshot_id);
        }
        if let Ok(existing) = self.processing.snapshot(SnapshotQuery {
            collection_id: frozen.request.collection_id,
            snapshot_id: frozen.snapshot_id,
        }) {
            return Ok(existing.id);
        }
        FrozenJobInput::Acquisition(frozen.clone()).validate()?;
        self.validate_acquisition_owners(claim, frozen)?;
        let mut execution = DurableProcessingContext {
            progress_base: if claim.kind == "metadata_resolution" {
                self.jobs
                    .job_record(claim.id, claim.user_id)?
                    .completed_units
            } else {
                0
            },
            frozen: FrozenJobInput::Acquisition(frozen.clone()),
            jobs: self.jobs.clone(),
            id: claim.id,
            claim_token: claim.claim_token.clone(),
        };
        if execution.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        let provider = self
            .streaming_providers
            .get(&frozen.request.provider.0)
            .ok_or_else(|| Error::Unavailable("configured provider is unavailable".into()))?;
        self.report_processing_phase(claim, "acquiring")?;
        let mut response = provider.acquire_stream(&frozen.request, &mut execution)?;
        let snapshot = SnapshotRecord {
            acquisition_key: Some(acquisition_key(frozen)?),
            id: frozen.snapshot_id,
            collection_id: frozen.request.collection_id,
            provider: frozen.request.provider.clone(),
            media_type: response.media_type,
            bytes: response.bytes,
            digest: response.digest,
            parsed_observation: response.parsed_observation,
            created_at: frozen.created_at,
        };
        snapshot.validate()?;
        if snapshot.bytes.0 > frozen.request.maximum_response_bytes {
            return Err(Error::Invalid(
                "provider stream exceeds its frozen request limit".into(),
            ));
        }
        self.processing
            .publish_snapshot(claim, snapshot, response.reader.as_mut(), &mut || {
                self.validate_acquisition_owners(claim, frozen)?;
                execution.cancellation_requested()
            })
    }
    pub fn jobs(&self, actor: &Principal) -> Result<Vec<Job>> {
        let jobs = self.imports.jobs(actor.user_id)?;
        if jobs.iter().any(|job| job.user_id != actor.user_id) {
            return Err(Error::Storage(
                "job adapter returned another user's private record".into(),
            ));
        }
        Ok(jobs)
    }
    pub fn job(&self, actor: &Principal, id: JobId) -> Result<JobView> {
        self.jobs.job_record(id, actor.user_id).map(Into::into)
    }
    pub fn job_page(
        &self,
        actor: &Principal,
        cursor: Option<JobId>,
        limit: Option<u16>,
    ) -> Result<Page<JobView>> {
        let page = self
            .jobs
            .job_records(actor.user_id, cursor, limit.unwrap_or(50).min(100))?;
        Ok(Page {
            items: page.items.into_iter().map(Into::into).collect(),
            next_cursor: page.next_cursor,
        })
    }
    pub fn cancel_job(&self, actor: &Principal, id: JobId, context: &CommandContext) -> Result<()> {
        let job = self.jobs.job_record(id, actor.user_id)?;
        self.execute_command(actor, context, "job.cancel", &id, |effects| {
            if job.kind == "music_derivative_batch" {
                effects.cancel_preparation_batch(id, actor.user_id)
            } else {
                effects.request_job_cancellation(id, actor.user_id)
            }
        })
    }
    pub fn retry_job(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let job = self.jobs.job_record(id, actor.user_id)?;
        if matches!(
            job.kind.as_str(),
            "preservation_import"
                | "integrity_verification"
                | "import_staging"
                | "import_analysis"
                | "import_publication"
                | "catalog_acquisition"
                | "processing_operation"
                | "accuraterip_check"
                | "music_derivative"
                | "music_derivative_batch"
                | "digital_album_matching"
                | "metadata_resolution"
                | "bulk_intake"
                | "metadata_existing"
                | "game_identification"
                | "game_catalog_scan"
        ) {
            self.content_write_eligibility_for_job(actor.user_id, job.collection_id, job.item_id)?;
        }
        self.execute_command(actor, context, "job.retry", &id, |effects| {
            if job.state != JobState::Failed
                && !(job.state == JobState::Completed
                    && metadata_artwork_error(&job.kind, job.result.as_ref()).is_some())
            {
                return Err(Error::Conflict);
            }
            match job.kind.as_str() {
                "preservation_import" => effects.retry_upload(id),
                "digital_album_matching" => {
                    let Some(FrozenJobInput::DigitalMatching(frozen)) =
                        self.jobs.frozen_job_input(id, actor.user_id)?
                    else {
                        return Err(Error::Conflict);
                    };
                    let item = self.reader.item(frozen.item_id)?;
                    if !self.digital_matching_inputs_current(&item, &frozen)? {
                        return Err(Error::Conflict);
                    }
                    effects.retry_failed_job(id, actor.user_id)
                }
                "integrity_verification"
                | "import_staging"
                | "import_analysis"
                | "import_publication"
                | "catalog_acquisition"
                | "metadata_resolution"
                | "bulk_intake"
                | "metadata_existing"
                | "game_identification"
                | "game_catalog_scan"
                | "music_derivative"
                | "processing_operation"
                | "accuraterip_check" => effects.retry_failed_job(id, actor.user_id),
                "music_derivative_batch" => effects
                    .retry_preparation_batch(id, actor.user_id)
                    .map(|()| id),
                _ => Err(Error::Unavailable("this job kind cannot be retried".into())),
            }
        })
    }
    pub fn dismiss_job(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<()> {
        let job = self.jobs.job_record(id, actor.user_id)?;
        if job.kind != "metadata_resolution" {
            return Err(Error::Conflict);
        }
        self.content_write_eligibility_for_job(actor.user_id, job.collection_id, job.item_id)?;
        self.execute_command(actor, context, "job.dismiss", &id, |effects| {
            if job.state != JobState::Failed
                && !(job.state == JobState::Completed
                    && metadata_artwork_error(&job.kind, job.result.as_ref()).is_some())
            {
                return Err(Error::Conflict);
            }
            effects.dismiss_metadata_lookup(id, actor.user_id)
        })
    }
    pub fn require_administrator(&self, actor: &Principal) -> Result<()> {
        if actor.administrator {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }
    pub fn require_recent_authentication(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<()> {
        authenticated.require_recent_at(self.authentication.now())
    }
}
