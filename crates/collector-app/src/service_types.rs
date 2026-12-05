use crate::*;

#[derive(Clone)]
pub struct CollectionService {
    pub(crate) metadata_reads:
        Arc<std::sync::Mutex<std::collections::BTreeMap<String, (MetadataView, usize)>>>,
    pub(crate) remote_media_grants: Arc<remote_media::RemoteMediaGrants>,
    pub(crate) browser_media_grants: Arc<local_playback::BrowserMediaGrants>,
    pub(crate) reader: Arc<dyn CollectionReadPort>,
    pub(crate) writer: Arc<dyn CollectionWritePort>,
    pub(crate) guided_transitions: Arc<std::sync::Mutex<()>>,
    /// Saved extra-format failures are read again once per process start.
    pub(crate) preparation_failures_checked: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) access: Arc<dyn AccessPort>,
    pub(crate) content: Arc<dyn ContentPort>,
    pub(crate) imports: Arc<dyn ImportPort>,
    pub(crate) provisional_imports: Arc<dyn ProvisionalImportPort>,
    pub(crate) administration: Arc<dyn AdministrationPort>,
    pub(crate) authentication: Arc<dyn AuthenticationPort>,
    pub(crate) enrollments: Arc<dyn EnrollmentPort>,
    pub(crate) idempotency: Arc<dyn IdempotencyPort>,
    pub(crate) jobs: Arc<dyn JobPort>,
    pub(crate) processing: Arc<dyn ProcessingPort>,
    pub(crate) care: Arc<dyn LibraryCarePort>,
    pub(crate) grouping: Arc<dyn AlbumGroupingPort>,
    pub(crate) intake_port: Arc<dyn BulkIntakePort>,
    pub(crate) bulk_port: Arc<dyn BulkLibraryPort>,
    pub(crate) lists: Arc<dyn CollectionListPort>,
    pub(crate) management: Arc<dyn CollectionManagementPort>,
    pub(crate) audio_converter: Option<Arc<dyn AudioConversionPort>>,
    pub(crate) artwork_source: Option<Arc<dyn ArtworkSourcePort>>,
    pub(crate) musicbrainz_edition_lookup: Option<Arc<dyn MusicBrainzEditionLookupPort>>,
    pub(crate) catalog_uploads: Option<Arc<dyn UploadedCatalogPort>>,
    pub(crate) backup_history: Option<Arc<dyn BackupHistoryPort>>,
    pub(crate) purchase_inbox: Option<Arc<dyn PurchaseInboxPort>>,
    pub(crate) mail_provider: Option<Arc<dyn MailProviderPort>>,
    pub(crate) mail_setup: Option<Arc<dyn MailSetupPort>>,
    pub(crate) catalog_inspector: Option<Arc<dyn CatalogUploadInspectionPort>>,
    pub(crate) streaming_providers:
        Arc<std::collections::BTreeMap<String, Arc<dyn StreamingProviderPort>>>,
    pub(crate) acoustid_submitter: Option<Arc<dyn AcoustIdSubmissionPort>>,
    pub(crate) catalog_parsers: Arc<std::collections::BTreeMap<String, Arc<dyn CatalogParserPort>>>,
    pub(crate) modules: Arc<Registry>,
}

#[derive(Clone, Debug)]
pub(crate) struct ContentWriteEligibility {
    pub(crate) binding: CollectionBinding,
    pub(crate) owner: ModuleId,
    pub(crate) schema_version: u32,
}

pub(crate) struct ProcessingHost<'a> {
    pub(crate) port: &'a dyn ProcessingPort,
    pub(crate) access: PackageAccess,
    pub(crate) source_fingerprint: &'a SourceFingerprint,
    pub(crate) frozen_snapshot_id: Option<SnapshotId>,
    pub(crate) catalog_parsers: &'a std::collections::BTreeMap<String, Arc<dyn CatalogParserPort>>,
    pub(crate) cancellation: Arc<ProcessingCancellation>,
    pub(crate) validated_input: bool,
}

pub(crate) struct DurableProcessingContext {
    pub(crate) progress_base: u64,
    pub(crate) frozen: FrozenJobInput,
    pub(crate) jobs: Arc<dyn JobPort>,
    pub(crate) id: JobId,
    pub(crate) claim_token: String,
}

pub(crate) struct JobHeartbeat {
    pub(crate) stop: Option<std::sync::mpsc::Sender<()>>,
    pub(crate) thread: Option<std::thread::JoinHandle<Result<()>>>,
}

impl JobHeartbeat {
    pub(crate) fn stop(mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| Error::Unavailable("job heartbeat worker panicked".into()))??;
        }
        Ok(())
    }
}

impl Drop for JobHeartbeat {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl ProcessingExecutionContext for DurableProcessingContext {
    fn frozen_job(&self) -> &FrozenJobInput {
        &self.frozen
    }

    fn report_progress(
        &mut self,
        phase: &str,
        completed_units: u64,
        total_units: u64,
    ) -> Result<()> {
        if total_units == 0 || completed_units > total_units {
            return Err(Error::Invalid("processing progress is invalid".into()));
        }
        self.jobs.heartbeat_job(
            self.id,
            &self.claim_token,
            phase,
            self.progress_base
                .checked_add(completed_units)
                .ok_or(Error::Conflict)?,
            30,
        )
    }

    fn cancellation_requested(&self) -> Result<bool> {
        self.jobs.cancellation_requested(self.id, &self.claim_token)
    }
}

pub(crate) fn processing_module_error(error: Error) -> ModuleError {
    match error {
        Error::Forbidden => ModuleError::AccessDenied,
        Error::NotFound => ModuleError::Invalid("package source is missing".into()),
        error => ModuleError::HostError(error),
    }
}

pub(crate) struct ProcessingReader {
    pub(crate) reader: Box<dyn RepresentationReader>,
    pub(crate) cancellation: Arc<ProcessingCancellation>,
}

impl std::io::Read for ProcessingReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self
            .cancellation
            .requested()
            .map_err(std::io::Error::other)?
        {
            return Err(std::io::Error::other("processing cancelled"));
        }
        self.reader.read(buffer)
    }
}

impl std::io::Seek for ProcessingReader {
    fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
        self.reader.seek(position)
    }
}

impl ModuleHost for ProcessingHost<'_> {
    fn checkpoint(&self) -> ModuleResult<()> {
        if self
            .cancellation
            .requested()
            .map_err(processing_module_error)?
        {
            return Err(ModuleError::FailedOperation("processing cancelled".into()));
        }
        Ok(())
    }

    fn package_inventory(&self, access: PackageAccess) -> ModuleResult<PackageInventory> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        self.port
            .package_inventory(access.collection_id, access.scope)
            .map_err(processing_module_error)
    }

    fn package_file(
        &self,
        access: PackageAccess,
        id: PackageFileId,
    ) -> ModuleResult<Box<dyn RepresentationReader>> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        (if self.validated_input {
            let file = self
                .source_fingerprint
                .files
                .iter()
                .find(|f| f.id == id)
                .ok_or(ModuleError::AccessDenied)?;
            self.port.validated_fingerprint_file(
                access.collection_id,
                access.scope,
                file,
                &mut || {
                    if self.cancellation.requested()? {
                        Err(Error::JobCancelled)
                    } else {
                        Ok(())
                    }
                },
            )
        } else {
            self.port
                .package_file(access.collection_id, access.scope, id)
        })
        .map(|reader| {
            Box::new(ProcessingReader {
                reader: Box::new(reader),
                cancellation: self.cancellation.clone(),
            }) as Box<dyn RepresentationReader>
        })
        .map_err(processing_module_error)
    }

    fn representation_access(&self, id: RepresentationId) -> ModuleResult<PackageAccess> {
        if self.access.scope == PackageScope::Representation(id) {
            Ok(self.access)
        } else {
            Err(ModuleError::AccessDenied)
        }
    }

    fn source_fingerprint(&self, access: PackageAccess) -> ModuleResult<SourceFingerprint> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        Ok(self.source_fingerprint.clone())
    }

    fn catalog_snapshot(&self, id: SnapshotId) -> ModuleResult<CatalogSnapshotInput> {
        if self.frozen_snapshot_id != Some(id) {
            return Err(ModuleError::Invalid(
                "operation requested a catalog snapshot that was not frozen with its job".into(),
            ));
        }
        let query = SnapshotQuery {
            collection_id: self.access.collection_id,
            snapshot_id: id,
        };
        let record = self.port.snapshot(query).map_err(processing_module_error)?;
        let parser = self
            .catalog_parsers
            .get(&record.provider.0)
            .ok_or_else(|| {
                ModuleError::UnavailableCapability(format!(
                    "catalog parser {} is unavailable",
                    record.provider.0
                ))
            })?;
        let mut reader = self
            .port
            .snapshot_bytes(query)
            .map_err(processing_module_error)?;
        let parsed = parser
            .parse_snapshot(&record, reader.as_mut(), &mut || {
                self.cancellation.requested()
            })
            .map_err(processing_module_error)?;
        parsed.validate().map_err(processing_module_error)?;
        Ok(CatalogSnapshotInput {
            id,
            provider: record.provider,
            digest: record.digest,
            observation: parsed.observation,
            entries: parsed.entries,
        })
    }

    fn submit_job(&self, _request: JobSubmission) -> ModuleResult<JobId> {
        Err(ModuleError::Invalid(
            "import analysis cannot recursively submit jobs".into(),
        ))
    }
}

#[derive(Clone, Copy, Debug, Serialize, utoipa::ToSchema)]
pub struct EffectivePermissions {
    pub role: Role,
    pub can_browse: bool,
    pub can_curate: bool,
    pub can_manage_access: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentAvailabilityStatus {
    Available,
    LegacyUnassigned,
    OwnerUnavailable,
    ItemSchemaUnsupported,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct ContentPermissions {
    pub can_edit: bool,
    pub status: ContentAvailabilityStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub administrator_commands: Vec<String>,
}
impl From<Role> for EffectivePermissions {
    fn from(role: Role) -> Self {
        Self {
            role,
            can_browse: role.allows(Action::Browse),
            can_curate: role.allows(Action::Curate),
            can_manage_access: role.allows(Action::ManageAccess),
        }
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedCollection {
    pub supports_listening: bool,
    pub id: CollectionId,
    pub revision: Revision,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub binding: CollectionBinding,
    pub effective_permissions: EffectivePermissions,
    pub content_permissions: ContentPermissions,
}

/// The module is required so new collections are never `LegacyUnassigned`.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CreateCollectionCommand {
    pub name: String,
    pub module: ModuleId,
}

impl CreateCollectionCommand {
    pub fn validate(&self) -> Result<()> {
        validate_collection_name(&self.name)?;
        self.module.validate()
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedModuleData {
    pub module: ModuleId,
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<serde_json::Value>)]
    pub payload: Option<RawJson>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedSpecimen {
    pub id: SpecimenId,
    pub label: String,
    pub condition: Condition,
    pub ownership: Ownership,
    pub possession: Possession,
    pub components: Vec<Component>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acquisition: Option<Acquisition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loans: Option<Vec<Loan>>,
}

impl PresentedSpecimen {
    pub(crate) fn from_stored(specimen: Specimen, private: bool) -> Self {
        Self {
            id: specimen.id,
            label: specimen.label,
            condition: specimen.condition,
            ownership: specimen.ownership,
            possession: specimen.possession,
            components: specimen.components,
            acquisition: private.then_some(specimen.acquisition).flatten(),
            private_notes: private.then_some(specimen.private_notes).flatten(),
            loans: private.then_some(specimen.loans),
        }
    }
}

/// Where an import's files came from, so the import can be named by its
/// source and date rather than by an id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureSource {
    /// A server folder, by the name it has in the server's settings.
    ServerFolder { folder: Option<String> },
    /// Files sent from a browser.
    Upload,
    /// "Run this import again": the saved originals of an earlier import,
    /// imported again with nothing uploaded. `first` is where those files
    /// first came from, when known.
    SavedOriginals { first: Option<FirstImportSource> },
}

/// Where an import's files first came from, before any re-run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FirstImportSource {
    ServerFolder { folder: Option<String> },
    Upload,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedCapture {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    /// Where the files came from. Absent for viewers, and for files that
    /// arrived without an import record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CaptureSource>,
    pub id: CaptureId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub association: CaptureAssociation,
    pub created_at: DateTime<Utc>,
    pub representations: Vec<PresentedRepresentation>,
}

impl From<Capture> for PresentedCapture {
    fn from(capture: Capture) -> Self {
        Self {
            purchase: capture.purchase,
            origin: None,
            id: capture.id,
            collection_id: capture.collection_id,
            revision: capture.revision,
            association: capture.association,
            created_at: capture.created_at,
            representations: capture
                .representations
                .into_iter()
                .map(|r| PresentedRepresentation {
                    id: r.id,
                    role: r.role,
                    format: r.format,
                    source: r.source,
                    profile: r.profile,
                    files: r
                        .files
                        .into_iter()
                        .enumerate()
                        .map(|(index, file)| PresentedFile {
                            index,
                            visibility: file.visibility,
                            name: file.name,
                            bytes: file.bytes,
                            digest: file.digest,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedFile {
    pub index: usize,
    pub visibility: Visibility,
    pub name: String,
    pub bytes: ByteLength,
    pub digest: Digest,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedRepresentation {
    pub id: RepresentationId,
    pub role: RepresentationRole,
    pub format: String,
    pub source: Option<RepresentationId>,
    pub profile: Option<ConversionProfile>,
    pub files: Vec<PresentedFile>,
}

impl PresentedCapture {
    pub(crate) fn for_role(capture: Capture, role: Role, origin: Option<CaptureSource>) -> Self {
        let mut capture = Self::from(capture);
        capture.origin = origin;
        if role == Role::Viewer {
            capture.purchase = None;
            capture.origin = None;
            for representation in &mut capture.representations {
                representation
                    .files
                    .retain(|file| file.visibility == Visibility::Shared);
            }
        }
        capture
    }
}

/// Recorded checks for visible, currently associated originals.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PresentedAudioCheck {
    pub source_id: RepresentationId,
    pub status: Option<collector_modules::music::AudioVerificationStatus>,
}

/// API view of a release label with its server-computed credit key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PresentedMusicLabel {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person_key: String,
}

/// Structured release details and album-level credits for music entries,
/// resolved from the adopted provider release with fallback to manual fields.
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PresentedMusicDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub musicbrainz_release_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub musicbrainz_release_group_id: Option<String>,
    #[serde(default)]
    pub details_fetched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barcode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<PresentedMusicLabel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<collector_api_types::MusicTrackCredit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_urls: Vec<collector_modules::music::MusicExternalLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discogs_release_id: Option<String>,
    #[serde(default)]
    pub discogs_fetched: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedItem {
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub purchase_orders: Vec<PurchaseOrder>,
    pub import_in_progress: bool,
    pub album_playback: Option<collector_api_types::AlbumPlaybackReadiness>,
    /// When the album can't play as a whole: the ways out of the Review
    /// reason that says so, best first for this entry, so a refused Play
    /// leads with the fix that applies now. The entry's problem strip shows
    /// all of them. Empty when it plays, or when the
    /// type has no such reason. Kept beside `album_playback` because that
    /// is also saved in library rows, which don't need it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub album_playback_ways_out: Vec<ReviewWayOut>,
    /// Set when the entry's files hold nothing to play: a short count of
    /// what they are ("1 text file"). A normal state ("Files only"), not a
    /// problem; Review asks once, as "No audio".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_only: Option<String>,
    /// A game's system as its files suggest (their header or a
    /// system-specific extension), such as "Nintendo - Super Nintendo
    /// Entertainment System". Only when the files point to one system. It
    /// is a detection, not a catalog match: the confirmed system is the
    /// metadata's `platform` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_system: Option<String>,
    pub supports_listening: bool,
    /// Whether a track's FLAC extra format downloads with the album's
    /// names and cover written in (`/items/{id}/music-exports/...`).
    /// Otherwise the download is the plain file.
    pub album_downloads: bool,
    pub digital_audio: bool,
    pub workflow_generation: u64,
    pub merged_into: Option<ItemId>,
    pub merge_group: Option<TransactionId>,
    /// The viewer's own replacement of this entry's files that is still under
    /// way (not swapped in yet and not cancelled).
    pub reimport_import_id: Option<ImportId>,
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub title: String,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_subtitle: Option<String>,
    pub identity_link: ItemIdentityLink,
    pub domain: PresentedModuleData,
    pub identity: IdentityState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accuraterip: Option<Vec<PresentedAudioCheck>>,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub specimens: Vec<PresentedSpecimen>,
    pub wishlist: bool,
    pub captures: Vec<PresentedCapture>,
    pub assets: Vec<PresentedAsset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_artwork: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_details: Option<PresentedMusicDetails>,
    pub effective_metadata: ResolvedMetadataDisplay,
    pub deleted: bool,
    pub updated_at: DateTime<Utc>,
    pub presentation: ModulePresentation,
    pub effective_permissions: EffectivePermissions,
    pub content_permissions: ContentPermissions,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedEvidence {
    pub id: EvidenceId,
    pub item_id: ItemId,
    pub representation_id: RepresentationId,
    pub kind: EvidenceKind,
    pub outcome: EvidenceOutcome,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<Digest>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<CatalogSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub provenance_limitation: Option<String>,
}

/// Editable inventory fields. Revision, timestamps, deletion state, metadata
/// observations, Evidence, Assets, and Capture representations are server-owned.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveItemCommand {
    pub collection_id: CollectionId,
    pub title: String,
    pub subtitle: String,
    pub identity_link: ItemIdentityLink,
    pub domain: ModuleData,
    pub identity: IdentityState,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub wishlist: bool,
}

/// Item form input whose domain changes are applied by the owning module. The
/// client can edit declared scalar fields without replacing preserved raw data.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveItemEditCommand {
    pub collection_id: CollectionId,
    pub title: String,
    pub subtitle: String,
    pub identity_link: ItemIdentityLink,
    pub domain_edit: DomainEdit,
    pub identity: IdentityState,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub wishlist: bool,
}

impl From<Item> for SaveItemCommand {
    fn from(item: Item) -> Self {
        Self {
            collection_id: item.collection_id,
            title: item.title,
            subtitle: item.subtitle,
            identity_link: item.identity_link,
            domain: item.domain,
            identity: item.identity,
            translations: item.translations,
            identifiers: item.identifiers,
            wishlist: item.wishlist,
        }
    }
}

pub use collector_core::{ActiveOwnership, HoldingBefore};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnedPossession {
    Present,
    Elsewhere,
    Unknown,
}

impl From<ReturnedPossession> for Possession {
    fn from(value: ReturnedPossession) -> Self {
        match value {
            ReturnedPossession::Present => Self::Present,
            ReturnedPossession::Elsewhere => Self::Elsewhere,
            ReturnedPossession::Unknown => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecimenDetails {
    pub label: String,
    pub condition: Condition,
    pub ownership: ActiveOwnership,
    pub possession: Possession,
    pub acquisition: Option<Acquisition>,
    pub private_notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CarrierDetails {
    pub label: String,
    pub kind: CarrierKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ComponentDetails {
    pub label: String,
    pub kind: ComponentKind,
    pub position: u16,
    pub carrier: Option<CarrierDetails>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartLoanCommand {
    pub contact: String,
    pub lent_at: chrono::NaiveDate,
    pub due_at: Option<chrono::NaiveDate>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnLoanCommand {
    pub returned_at: chrono::NaiveDate,
    pub possession: ReturnedPossession,
}

/// Corrects a recorded loan in place: who has it and its dates. A returned
/// loan can be made current again (a return recorded by mistake) when the
/// copy has no other current loan; making a loan returned uses the return
/// command, which also records where the copy is now.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectLoanCommand {
    pub contact: String,
    pub lent_at: chrono::NaiveDate,
    pub due_at: Option<chrono::NaiveDate>,
    pub returned_at: Option<chrono::NaiveDate>,
}

/// Undoes a record that a copy is gone. `ownership` and `possession` are
/// read only for a disposal recorded before the copy's earlier state was
/// kept; otherwise the kept state is restored and these are ignored.
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UndoDisposalCommand {
    #[serde(default)]
    pub ownership: Option<ActiveOwnership>,
    #[serde(default)]
    pub possession: Option<ReturnedPossession>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DisposeSpecimenCommand {
    pub date: chrono::NaiveDate,
    pub reason: String,
    pub possession: ReturnedPossession,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAssetCommand {
    pub collection_id: CollectionId,
    pub subject: AssetSubject,
    pub kind: AssetKind,
    pub visibility: Visibility,
    pub alt_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAssetCommand {
    pub visibility: Visibility,
    pub alt_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkCommand {
    pub collection_id: CollectionId,
    pub provisional: bool,
    pub title: String,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
}
impl From<Work> for SaveWorkCommand {
    fn from(work: Work) -> Self {
        Self {
            collection_id: work.collection_id,
            provisional: work.provisional,
            title: work.title,
            translations: work.translations,
            identifiers: work.identifiers,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveEditionCommand {
    pub collection_id: CollectionId,
    pub work_id: Option<WorkId>,
    pub provisional: bool,
    pub title: String,
    pub expected_components: Vec<ExpectedComponent>,
    pub identifiers: Vec<ProviderIdentity>,
}
impl From<Edition> for SaveEditionCommand {
    fn from(edition: Edition) -> Self {
        Self {
            collection_id: edition.collection_id,
            work_id: edition.work_id,
            provisional: edition.provisional,
            title: edition.title,
            expected_components: edition.expected_components,
            identifiers: edition.identifiers,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveCaptureCommand {
    pub collection_id: CollectionId,
    pub association: CaptureAssociation,
}
impl From<Capture> for SaveCaptureCommand {
    fn from(capture: Capture) -> Self {
        Self {
            collection_id: capture.collection_id,
            association: capture.association,
        }
    }
}
