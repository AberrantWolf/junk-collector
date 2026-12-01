#![allow(dead_code, unused_imports)]
use collector_app::{
    AccessPort, AcquireAccurateRipCommand, ActiveOwnership, AdministrationPort,
    AuthenticatedPrincipal, CarrierDetails, Catalog, CollectionService,
    CollectionTypeAdministrationService, CollectionTypePort, CommandContext, ComponentDetails,
    ContentPort, CorrectLoanCommand, CreateAssetCommand, CreateCollectionCommand,
    CreateImportCommand, CredentialKind, DisposeSpecimenCommand, FrozenAcquisitionJob,
    FrozenJobInput, FrozenPreparationMember, IdempotencyPort, ImportCandidate,
    ImportCatalogSnapshotCommand, ImportDeclaredFile, ImportIdentityDecision, ImportPhase,
    ImportPort, ImportRecord, ImportReviewDecision, ImportSourceKind, ImportSourceSummary,
    ImportView, IngestEnrichmentPolicy, IngestPackageSelection, JobPort, JobSpec, MediaResource,
    MetadataAuthorityChange, MetadataAuthorityRecord, PlanIngestCommand, PrepareMusicAlbum,
    PrepareMusicTrack, ProcessingExecutionContext, ProcessingPort, ProcessingQuery,
    ProviderArtworkLink, ProviderPort, ProviderRequest, ProviderResponse, ProviderStreamResponse,
    ProvisionalImportPort, PublishProviderArtworkCommand, ReceiptDecision, RefreshMetadataCommand,
    RefreshProviderMetadataCommand, ReturnLoanCommand, ReturnedPossession, ReviewImportCommand,
    SaveItemCommand, SnapshotPort, SnapshotQuery, SnapshotRecord, SpecimenDetails,
    StartIngestCommand, StartLoanCommand, StartProcessingCommand, StreamingProviderPort,
    UndoDisposalCommand, UpdateAssetCommand, UpdateMetadataAuthorityCommand,
};
use collector_core::*;
use collector_modules::*;
use collector_providers::{
    ACCURATERIP_PROVIDER_ID, AccurateRipProvider, CoverArtArchiveProvider, LOCAL_DAT_PROVIDER_ID,
    LocalDatProvider, LocalDatSource, MusicBrainzProvider,
};
use collector_store::{Clock, Store, UploadFile};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{io::Write, net::TcpListener, thread, time::Duration};

use crate::encoders;

pub(crate) struct TestClock {
    pub(crate) seconds: std::sync::atomic::AtomicI64,
    pub(crate) millis: std::sync::atomic::AtomicU64,
}

pub(crate) struct ArtworkSelectingModule {
    pub(crate) selected: AssetId,
}

pub(crate) struct ImportAnalyzingModule;
pub(crate) struct ReaderProcessingModule;
pub(crate) struct UnknownStampsModule;
pub(crate) struct LegacyUnavailableModule;

impl CollectionModule for LegacyUnavailableModule {
    fn descriptor(&self) -> ModuleDescriptor {
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.example.unavailable".into()),
            schema_version: 7,
            display_name: "Temporary legacy fixture".into(),
            collection_type_label: "Legacy fixtures".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![],
        }
    }
    fn validate_current(&self, _data: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn apply_edit(&self, current: &ModuleData, _edit: &RawJson) -> ModuleResult<ModuleData> {
        Ok(current.clone())
    }
    fn validate_metadata_overrides(&self, _overrides: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn validate_operation_result(
        &self,
        _capability: &CapabilityId,
        _result: &RawJson,
    ) -> ModuleResult<()> {
        Ok(())
    }
    fn present(&self, _data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(Default::default())
    }
}

impl CollectionModule for UnknownStampsModule {
    fn descriptor(&self) -> ModuleDescriptor {
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.example.stamps".into()),
            schema_version: 4,
            display_name: "Temporary stamps fixture".into(),
            collection_type_label: "Stamp fixtures".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![],
        }
    }
    fn validate_current(&self, _data: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn apply_edit(&self, current: &ModuleData, _edit: &RawJson) -> ModuleResult<ModuleData> {
        Ok(current.clone())
    }
    fn validate_metadata_overrides(&self, _overrides: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn validate_operation_result(
        &self,
        _capability: &CapabilityId,
        _result: &RawJson,
    ) -> ModuleResult<()> {
        Ok(())
    }
    fn present(&self, _data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(Default::default())
    }
}

impl CollectionModule for ReaderProcessingModule {
    fn scan_inputs(
        &self,
        _operation: &CapabilityId,
        _inventory: &collector_core::PackageInventory,
        input: &RawJson,
    ) -> ModuleResult<collector_modules::scan_inputs::ScanInputs> {
        collector_modules::scan_inputs::ScanInputs::new(input)
    }

    fn descriptor(&self) -> ModuleDescriptor {
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.example.reader".into()),
            schema_version: 1,
            display_name: "Reader processing fixture".into(),
            collection_type_label: "Reader fixtures".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![Capability {
                id: CapabilityId::new("org.example.reader.inspect").unwrap(),
                display_name: "Inspect".into(),
                availability: Availability::Available,
                scope: OperationScope::SharedMedia,
            }],
        }
    }
    fn validate_current(&self, _data: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn apply_edit(&self, current: &ModuleData, _edit: &RawJson) -> ModuleResult<ModuleData> {
        Ok(current.clone())
    }
    fn validate_metadata_overrides(&self, _overrides: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }
    fn validate_operation_result(
        &self,
        _capability: &CapabilityId,
        result: &RawJson,
    ) -> ModuleResult<()> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ResultBody {
            sha256: String,
        }
        let result: ResultBody = result
            .parse()
            .map_err(|error| ModuleError::Invalid(error.to_string()))?;
        Digest::new(HashAlgorithm::Sha256, result.sha256)
            .map(|_| ())
            .map_err(|error| ModuleError::Invalid(error.to_string()))
    }
    fn present(&self, _data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(ModulePresentation::default())
    }
    fn operate(
        &self,
        request: OperationRequest,
        host: &dyn ModuleHost,
    ) -> ModuleResult<OperationOutput> {
        let representation = match request.entity {
            OperationEntity::Representation(id) => id,
            _ => return Err(ModuleError::Invalid("wrong entity".into())),
        };
        let access = host.representation_access(representation)?;
        let inventory = host.package_inventory(access)?;
        for wrong in [
            PackageAccess {
                collection_id: CollectionId::new(),
                ..access
            },
            PackageAccess {
                scope: PackageScope::Representation(RepresentationId::new()),
                ..access
            },
        ] {
            assert!(matches!(
                host.package_inventory(wrong),
                Err(ModuleError::AccessDenied)
            ));
            assert!(matches!(
                host.package_file(wrong, inventory.files[0].id),
                Err(ModuleError::AccessDenied)
            ));
        }
        let mut reader = host.package_file(access, inventory.files[0].id)?;
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|error| ModuleError::FailedOperation(error.to_string()))?;
        Ok(OperationOutput {
            value: RawJson::from_value(serde_json::json!({"sha256":Digest::sha256(&bytes).hex})),
        })
    }
}

pub(crate) struct FixtureStreamingProvider {
    pub(crate) calls: Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) struct FixtureAccurateRipProvider {
    pub(crate) bytes: Vec<u8>,
    pub(crate) unavailable: Arc<AtomicBool>,
    pub(crate) no_data: Arc<AtomicBool>,
}

pub(crate) struct MetadataFixtureServer {
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) origin: String,
    pub(crate) requests: Arc<std::sync::Mutex<Vec<String>>>,
    pub(crate) join: Option<thread::JoinHandle<()>>,
}

impl Drop for MetadataFixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            join.join().unwrap();
        }
    }
}

pub(crate) fn metadata_fixture_server(
    replies: Vec<(&'static str, Vec<u8>)>,
) -> MetadataFixtureServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = requests.clone();
    let join = thread::spawn(move || {
        for (status_and_headers, body) in replies {
            let (mut stream, _) = loop {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                match listener.accept() {
                    Ok(stream) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("fixture accept: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0_u8; 8192];
            let count = stream.read(&mut request).unwrap();
            recorded
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request[..count]).into_owned());
            let length = if status_and_headers.contains("Content-Length:") {
                String::new()
            } else {
                format!("Content-Length: {}\r\n", body.len())
            };
            let response =
                format!("HTTP/1.1 {status_and_headers}\r\n{length}Connection: close\r\n\r\n");
            stream.write_all(response.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    MetadataFixtureServer {
        stop,
        origin: format!("http://{address}"),
        requests,
        join: Some(join),
    }
}

impl ProviderPort for FixtureAccurateRipProvider {
    fn acquire(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderResponse> {
        if execution.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(Error::Unavailable("synthetic provider outage".into()));
        }
        let query: serde_json::Value = request.query.value()?;
        let no_data = self.no_data.load(Ordering::SeqCst);
        let bytes = if no_data {
            Vec::new()
        } else {
            self.bytes.clone()
        };
        let response = ProviderResponse {
            media_type: "application/vnd.accuraterip.dbar".into(),
            digest: Digest::sha256(&bytes),
            bytes,
            parsed_observation: RawJson::from_value(serde_json::json!({
                "schema_version":1,
                "query":query,
                "outcome":if no_data { "no_data" } else { "data" },
                "response_count":if no_data { 0 } else { 1 }
            })),
            limitations: vec![],
        };
        response.validate(request.maximum_response_bytes)?;
        Ok(response)
    }
}

impl StreamingProviderPort for FixtureStreamingProvider {
    fn acquire_stream(
        &self,
        _request: &ProviderRequest,
        _execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ProviderStreamResponse {
            media_type: "application/octet-stream".into(),
            bytes: ByteLength(self.bytes.len() as u64),
            digest: Digest::sha256(&self.bytes),
            parsed_observation: RawJson::from_value(serde_json::json!({"fixture":true})),
            reader: Box::new(std::io::Cursor::new(self.bytes.clone())),
        })
    }
}

impl CollectionModule for ImportAnalyzingModule {
    fn scan_inputs(
        &self,
        _operation: &CapabilityId,
        _inventory: &collector_core::PackageInventory,
        input: &RawJson,
    ) -> ModuleResult<collector_modules::scan_inputs::ScanInputs> {
        collector_modules::scan_inputs::ScanInputs::new(input)
    }

    fn descriptor(&self) -> ModuleDescriptor {
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.junk.music".into()),
            schema_version: 1,
            display_name: "Import analysis fixture".into(),
            collection_type_label: "Import fixtures".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![Capability {
                id: CapabilityId::new("org.junk.music.import-analysis").unwrap(),
                display_name: "Import analysis".into(),
                availability: Availability::Available,
                scope: OperationScope::CollectionDomain,
            }],
        }
    }

    fn validate_current(&self, _data: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }

    fn apply_edit(&self, current: &ModuleData, _edit: &RawJson) -> ModuleResult<ModuleData> {
        Ok(current.clone())
    }

    fn validate_metadata_overrides(&self, _overrides: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }

    fn validate_operation_result(
        &self,
        _capability: &CapabilityId,
        result: &RawJson,
    ) -> ModuleResult<()> {
        let value = result
            .value()
            .map_err(|error| ModuleError::Invalid(error.to_string()))?;
        if value["candidates"].as_array().is_some() && value["limitations"].as_array().is_some() {
            Ok(())
        } else {
            Err(ModuleError::Invalid(
                "invalid import analysis result".into(),
            ))
        }
    }

    fn present(&self, _data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(ModulePresentation::default())
    }

    fn operate(
        &self,
        request: OperationRequest,
        _host: &dyn ModuleHost,
    ) -> ModuleResult<OperationOutput> {
        let input: serde_json::Value = request
            .input
            .parse()
            .map_err(|error| ModuleError::Invalid(error.to_string()))?;
        if input["files"][0]["digest"].is_null() {
            return Err(ModuleError::Invalid(
                "analysis received an unstaged file".into(),
            ));
        }
        Ok(OperationOutput {
            value: RawJson::from_json(
                r#"{"candidates":[{"key":"observed-disc","label":"Observed disc","observation":{"unknown":null,"ordered":[2,1],"number":1e+02}}],"limitations":["Fixture candidate is an observation, not verification"]}"#,
            )
            .unwrap(),
        })
    }
}

impl CollectionModule for ArtworkSelectingModule {
    fn descriptor(&self) -> ModuleDescriptor {
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.junk.music".into()),
            schema_version: 1,
            display_name: "Artwork selection fixture".into(),
            collection_type_label: "Music CDs".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![],
        }
    }

    fn validate_current(&self, _data: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }

    fn apply_edit(&self, current: &ModuleData, _edit: &RawJson) -> ModuleResult<ModuleData> {
        Ok(current.clone())
    }

    fn validate_metadata_overrides(&self, _overrides: &ModuleData) -> ModuleResult<()> {
        Ok(())
    }

    fn validate_operation_result(
        &self,
        capability: &CapabilityId,
        _result: &RawJson,
    ) -> ModuleResult<()> {
        Err(ModuleError::UnknownCapability(capability.as_str().into()))
    }

    fn present(&self, data: &ModuleData) -> ModuleResult<ModulePresentation> {
        Ok(ModulePresentation {
            module_id: data.module.0.clone(),
            schema_version: data.schema_version,
            available: true,
            artwork: vec![ArtworkReference {
                asset_id: self.selected,
                alt_text: "Module selection".into(),
            }],
            ..Default::default()
        })
    }
}

impl TestClock {
    pub(crate) fn new(seconds: i64) -> Self {
        Self {
            seconds: std::sync::atomic::AtomicI64::new(seconds),
            millis: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub(crate) fn advance(&self, seconds: i64) {
        self.seconds.fetch_add(seconds, Ordering::SeqCst);
        self.millis
            .fetch_add((seconds as u64) * 1_000, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp(self.seconds.load(Ordering::SeqCst), 0).unwrap()
    }

    fn monotonic_millis(&self) -> u64 {
        self.millis.load(Ordering::SeqCst)
    }
}

pub(crate) fn command() -> CommandContext {
    CommandContext::new(TransactionId::new().to_string()).unwrap()
}

pub(crate) fn synthetic_redumper_toc(first_lba: i32, leadout_lba: i32) -> Vec<u8> {
    let mut toc = vec![0, 18, 1, 1];
    toc.extend_from_slice(&[0, 0x10, 1, 0]);
    toc.extend_from_slice(&first_lba.to_be_bytes());
    toc.extend_from_slice(&[0, 0x10, 0xaa, 0]);
    toc.extend_from_slice(&leadout_lba.to_be_bytes());
    toc
}

pub(crate) fn typed_collection(name: &str) -> CreateCollectionCommand {
    CreateCollectionCommand {
        name: name.into(),
        module: ModuleId("org.junk.music".into()),
    }
}

pub(crate) fn test_authentication(principal: &Principal) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal {
        principal: principal.clone(),
        credential_kind: CredentialKind::TestLocal,
        authenticated_at: chrono::Utc::now(),
    }
}

pub(crate) fn resource_bytes(mut resource: MediaResource) -> Vec<u8> {
    let mut bytes = Vec::new();
    resource.reader.read_to_end(&mut bytes).unwrap();
    bytes
}

pub(crate) fn find_file_with_bytes(root: &Path, expected: &[u8]) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if let Some(found) = find_file_with_bytes(&path, expected) {
                return Some(found);
            }
        } else if std::fs::read(&path).is_ok_and(|bytes| bytes == expected) {
            return Some(path);
        }
    }
    None
}

pub(crate) fn files_named(root: &Path, name: &str) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            result.extend(files_named(&entry.path(), name));
        } else if entry.file_name() == name {
            result.push(entry.path());
        }
    }
    result
}

pub(crate) fn copy_tree(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            std::fs::copy(entry.path(), destination).unwrap();
        }
    }
}
pub(crate) fn tree_hashes(root: &Path) -> std::collections::BTreeMap<PathBuf, Digest> {
    fn visit(
        root: &Path,
        directory: &Path,
        values: &mut std::collections::BTreeMap<PathBuf, Digest>,
    ) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &entry.path(), values);
            } else {
                values.insert(
                    entry.path().strip_prefix(root).unwrap().to_owned(),
                    Digest::sha256(&std::fs::read(entry.path()).unwrap()),
                );
            }
        }
    }
    let mut values = std::collections::BTreeMap::new();
    visit(root, root, &mut values);
    values
}

pub(crate) struct FailPublicationOnce {
    pub(crate) point: collector_store::PublicationFaultPoint,
    pub(crate) failed: AtomicBool,
}

pub(crate) struct PauseAtRevisionCommit {
    pub(crate) reached: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl collector_store::PublicationFaultInjector for PauseAtRevisionCommit {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == collector_store::PublicationFaultPoint::RevisionCommitted
            && let Some(sender) = self.reached.lock().unwrap().take()
        {
            sender.send(()).unwrap();
            self.resume.lock().unwrap().recv().unwrap();
        }
        Ok(())
    }
}

impl collector_store::PublicationFaultInjector for FailPublicationOnce {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point && !self.failed.swap(true, Ordering::SeqCst) {
            Err(Error::Unavailable(format!(
                "controlled publication failure at {point:?}"
            )))
        } else {
            Ok(())
        }
    }
}

pub(crate) fn publication_points() -> [collector_store::PublicationFaultPoint; 6] {
    use collector_store::PublicationFaultPoint as Point;
    [
        Point::Prepared,
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::RevisionCommitted,
        Point::ProjectionApplied,
        Point::Completed,
    ]
}

pub(crate) fn ready_upload(
    store: &Arc<Store>,
    actor: &Principal,
    service: &CollectionService,
    collection: CollectionId,
    bytes: &[u8],
) -> (Item, collector_app::Upload) {
    let saved = save_inventory(service, actor, item(collection), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "payload.bin".into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &command(),
        )
        .unwrap();
    ImportPort::upload_chunk(&**store, upload.id, 0, 0, bytes).unwrap();
    (saved, upload)
}

pub(crate) struct BlockAtPublicationPoint(pub(crate) collector_store::PublicationFaultPoint);

impl collector_store::PublicationFaultInjector for BlockAtPublicationPoint {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.0 {
            use std::io::Write as _;
            println!("P01_PHASE:{point:?}");
            std::io::stdout().flush().unwrap();
            loop {
                std::thread::park();
            }
        }
        Ok(())
    }
}

pub(crate) fn parse_publication_point(value: &str) -> collector_store::PublicationFaultPoint {
    use collector_store::PublicationFaultPoint as Point;
    match value {
        "Prepared" => Point::Prepared,
        "BytesStaged" => Point::BytesStaged,
        "PayloadPublished" => Point::PayloadPublished,
        "RevisionCommitted" => Point::RevisionCommitted,
        "ProjectionApplied" => Point::ProjectionApplied,
        "Completed" => Point::Completed,
        _ => panic!("unknown publication point"),
    }
}

pub(crate) fn collection_recovery_points() -> [collector_store::PublicationFaultPoint; 4] {
    use collector_store::PublicationFaultPoint as Point;
    [
        Point::Prepared,
        Point::RevisionCommitted,
        Point::ProjectionApplied,
        Point::Completed,
    ]
}
pub(crate) fn rewrite_record(path: &Path, update: impl FnOnce(&mut serde_json::Value)) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    update(&mut value);
    let bytes = serde_json::to_vec_pretty(&value).unwrap();
    std::fs::write(path, &bytes).unwrap();
    let manifest = path
        .parent()
        .unwrap()
        .join(if path.file_name().unwrap() == "record.v4.json" {
            "manifest.v4.toml"
        } else {
            "manifest.toml"
        });
    let digest = Digest::sha256(&bytes).hex;
    let updated = std::fs::read_to_string(&manifest)
        .unwrap()
        .lines()
        .map(|line| {
            if line.starts_with("record_sha256 =") {
                format!("record_sha256 = \"{digest}\"")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(manifest, updated).unwrap();
}

pub(crate) fn setup() -> (
    tempfile::TempDir,
    Arc<Store>,
    Principal,
    CollectionService,
    Collection,
) {
    setup_with_clock(None)
}

pub(crate) fn setup_with_clock(
    clock: Option<Arc<dyn Clock>>,
) -> (
    tempfile::TempDir,
    Arc<Store>,
    Principal,
    CollectionService,
    Collection,
) {
    let root = tempfile::tempdir().unwrap();
    let authenticated_at = clock
        .as_ref()
        .map(|clock| clock.now())
        .unwrap_or_else(chrono::Utc::now);
    let store = Arc::new(
        match clock {
            Some(clock) => Store::open_with_clock(
                root.path().join("archive"),
                root.path().join("state"),
                clock,
            ),
            None => Store::open(root.path().join("archive"), root.path().join("state")),
        }
        .unwrap(),
    );
    let user = store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let auth = AuthenticatedPrincipal {
        principal: actor.clone(),
        credential_kind: CredentialKind::TestLocal,
        authenticated_at,
    };
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let collection = service
        .create_collection(&auth, typed_collection("日本の音楽"), &command())
        .unwrap();
    (root, store, actor, service, collection)
}
pub(crate) fn item(collection: CollectionId) -> Item {
    Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection,
        revision: Revision(0),
        title: "風の歌".into(),
        subtitle: "Artist · CD".into(),
        identity_link: ItemIdentityLink::None,
        domain: ModuleData {
            module: ModuleId("org.junk.music".into()),
            schema_version: 1,
            payload: RawJson::from_value(serde_json::json!({})),
        },
        identity: IdentityState::Unidentified,
        translations: vec![],
        identifiers: vec![],
        specimens: vec![],
        wishlist: true,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState::default(),
        deleted: false,
        updated_at: chrono::Utc::now(),
    }
}

pub(crate) fn legacy_collection_fixture() -> (tempfile::TempDir, UserId, CollectionId, ItemId) {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let store = Store::open(&archive, &state).unwrap();
    let user = store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let collection = Catalog::create_collection(
        &store,
        user,
        Collection {
            id: CollectionId::new(),
            revision: Revision(1),
            name: "Legacy typed fixture".into(),
            created_at: chrono::Utc::now(),
            binding: CollectionBinding::Assigned {
                module: ModuleId("org.junk.music".into()),
            },
        },
    )
    .unwrap();
    let saved = Catalog::save(&store, item(collection.id), Revision(0)).unwrap();
    drop(store);
    let manifest = files_named(&archive, "collection.toml").remove(0);
    let mut value: toml::Value = std::fs::read_to_string(&manifest).unwrap().parse().unwrap();
    value.as_table_mut().unwrap().remove("binding");
    std::fs::write(&manifest, toml::to_string_pretty(&value).unwrap()).unwrap();
    (root, user, collection.id, saved.id)
}

pub(crate) fn save_inventory(
    service: &CollectionService,
    actor: &Principal,
    item: Item,
    expected: Revision,
) -> Result<Item> {
    let id = item.id;
    service.save_item(actor, id, item.into(), expected, &command())
}

pub(crate) fn save_work_record(
    service: &CollectionService,
    actor: &Principal,
    work: Work,
    expected: Revision,
) -> Result<Work> {
    let id = work.id;
    service.save_work(actor, id, work.into(), expected, &command())
}

pub(crate) fn save_edition_record(
    service: &CollectionService,
    actor: &Principal,
    edition: Edition,
    expected: Revision,
) -> Result<Edition> {
    let id = edition.id;
    service.save_edition(actor, id, edition.into(), expected, &command())
}

pub(crate) fn save_capture_record(
    service: &CollectionService,
    actor: &Principal,
    capture: Capture,
    expected: Revision,
) -> Result<Capture> {
    let id = capture.id;
    service.save_capture(actor, id, capture.into(), expected, &command())
}

pub(crate) fn stage_directory(
    service: &CollectionService,
    actor: &Principal,
    id: JobId,
    source: &Path,
) -> Result<Item> {
    let upload = service.upload(actor, id)?;
    for (index, entry) in upload.files.iter().enumerate() {
        let bytes = std::fs::read(source.join(&entry.name)).unwrap();
        service.upload_chunk(actor, id, index, 0, &bytes)?;
    }
    service.commit_upload(actor, id, &command())
}

pub(crate) fn inbox_cleanup_fixture() -> (
    tempfile::TempDir,
    Arc<Store>,
    Principal,
    CollectionService,
    ImportId,
    PathBuf,
) {
    let (root, store, actor, service, collection) = setup();
    let source = root.path().join("inbox/package");
    std::fs::create_dir_all(source.join("nested")).unwrap();
    std::fs::write(source.join("one.bin"), b"preserved first original").unwrap();
    std::fs::write(source.join("nested/two.bin"), b"preserved second original").unwrap();
    let id = start_cleanup_fixture_import(&service, &actor, collection.id, &source).unwrap();
    service
        .ensure_guided_inbox_staging(id, source.to_str().unwrap())
        .unwrap();
    for _ in 0..12 {
        if !service.run_next_job("cleanup-fixture-import").unwrap() {
            break;
        }
    }
    assert_eq!(
        service.ingest_detail(&actor, id).unwrap().summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    (root, store, actor, service, id, source)
}
pub(crate) fn start_cleanup_fixture_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    source: &Path,
) -> Result<ImportId> {
    let plan = service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Inbox,
                        label: Some("incoming".into()),
                        package_name: "package".into(),
                    },
                    files: Store::inventory_directory(source).unwrap(),
                }],
            },
        )
        .unwrap();
    service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .map(|accepted| accepted.imports[0].import_id)
}
pub(crate) fn request_cleanup(
    service: &CollectionService,
    actor: &Principal,
    id: ImportId,
    source: &Path,
) -> JobId {
    service
        .request_inbox_cleanup(
            actor,
            id,
            collector_app::CleanupInboxCommand {
                source_is_idle: true,
            },
            &command(),
            |_| Ok(source.to_str().unwrap().into()),
        )
        .unwrap()
}

/// A copy, its parts, a returned loan and purchase details, for the copy
/// delete and disposal undo tests.
pub(crate) fn copy_with_history(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    key: &str,
) -> (Item, SpecimenId) {
    let day = |d: u32| chrono::NaiveDate::from_ymd_opt(2026, 9, d).unwrap();
    let base = save_inventory(service, actor, item(collection), Revision(0)).unwrap();
    let mut saved = base;
    for (index, (label, ownership, possession)) in [
        (
            "Keep this copy",
            ActiveOwnership::Owned,
            Possession::Present,
        ),
        (
            "Shop copy",
            ActiveOwnership::Borrowed,
            Possession::Elsewhere,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        saved = service
            .create_specimen(
                actor,
                saved.id,
                saved.revision,
                SpecimenDetails {
                    label: label.into(),
                    condition: Condition::Good,
                    ownership,
                    possession,
                    acquisition: Some(Acquisition {
                        date: Some(day(1)),
                        cost: None,
                        source: Some("A shop".into()),
                        coordinates: None,
                    }),
                    private_notes: Some("Obi kept".into()),
                },
                &CommandContext::new(format!("{key}-copy-{index}")).unwrap(),
            )
            .unwrap();
    }
    let specimen = saved.specimens[1].id;
    saved = service
        .create_component(
            actor,
            saved.id,
            specimen,
            saved.revision,
            ComponentDetails {
                label: "Disc 1".into(),
                kind: ComponentKind::OpticalDisc,
                position: 1,
                carrier: None,
            },
            &CommandContext::new(format!("{key}-part")).unwrap(),
        )
        .unwrap();
    saved = service
        .start_loan(
            actor,
            saved.id,
            specimen,
            saved.revision,
            StartLoanCommand {
                contact: "Sam".into(),
                lent_at: day(2),
                due_at: None,
            },
            &CommandContext::new(format!("{key}-lend")).unwrap(),
        )
        .unwrap();
    let loan = saved.specimens[1].loans[0].id;
    saved = service
        .return_loan(
            actor,
            (saved.id, specimen, loan),
            saved.revision,
            ReturnLoanCommand {
                returned_at: day(3),
                possession: ReturnedPossession::Elsewhere,
            },
            &CommandContext::new(format!("{key}-return")).unwrap(),
        )
        .unwrap();
    (saved, specimen)
}

/// A collection that exists, for import records; the store refuses imports
/// into a collection that doesn't.
pub(crate) fn existing_collection(store: &Store) -> CollectionId {
    Catalog::create_collection(
        store,
        UserId::new(),
        Collection {
            id: CollectionId::new(),
            revision: Revision(1),
            name: "Imports".into(),
            created_at: chrono::Utc::now(),
            binding: CollectionBinding::Assigned {
                module: ModuleId("org.junk.music".into()),
            },
        },
    )
    .unwrap()
    .id
}

pub(crate) fn provisional_import(user_id: UserId, collection_id: CollectionId) -> ImportRecord {
    let timestamp = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    ImportRecord {
        user_id,
        view: ImportView {
            id: ImportId::new(),
            revision: 1,
            collection_id,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Browser,
                label: None,
                package_name: "disc-one".into(),
            },
            files: vec![ImportDeclaredFile {
                album_selected: None,
                album_disc_position: None,
                album_display_position: None,
                visibility: Default::default(),
                name: "track01.bin".into(),
                bytes: ByteLength(4),
                received_bytes: ByteLength(0),
                digest: None,
            }],
            capture_id: CaptureId::new(),
            representation_id: RepresentationId::new(),
            association: CaptureAssociation::default(),
            expected_item_revision: None,
            candidates: vec![],
            limitations: vec![],
            review: None,
            analysis_job_id: None,
            phase: ImportPhase::Staging,
            created_at: timestamp,
            updated_at: timestamp,
        },
    }
}

/// Start a guided import of a two-track cue album that asks for FLAC extra
/// formats, and upload its files.
pub(crate) fn start_two_track_prepared_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    name: &str,
) -> ImportId {
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:00:10\n";
    let pcm = vec![0_u8; 2352 * 20];
    let files = [("disc.cue", &cue[..]), ("disc.bin", &pcm[..])];
    let plan = service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: Some(0),
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: name.into(),
                    },
                    files: files
                        .iter()
                        .map(|(name, bytes)| UploadFile {
                            visibility: Default::default(),
                            name: (*name).into(),
                            bytes: ByteLength(bytes.len() as u64),
                            sha256: None,
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let id = service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: true,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap()
        .imports[0]
        .import_id;
    for (index, (_, bytes)) in files.iter().enumerate() {
        service
            .stage_provisional_import_chunk(actor, id, index, 0, bytes)
            .unwrap();
    }
    id
}

/// Every file under a folder, with its bytes.
pub(crate) fn files_under(folder: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

pub(crate) fn staged_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    package: &str,
) -> ImportView {
    let created = service
        .create_provisional_import(
            actor,
            CreateImportCommand {
                collection_id: collection,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: package.into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "disc.bin".into(),
                    bytes: ByteLength(4),
                    sha256: None,
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(actor, created.id, 0, 0, b"data")
        .unwrap()
}

pub(crate) fn reviewed_unattached_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    package: &str,
) -> ImportView {
    let staged = staged_import(service, actor, collection, package);
    service
        .review_provisional_import(
            actor,
            staged.id,
            ReviewImportCommand {
                expected_revision: staged.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap()
}

pub(crate) struct PanicAtImportCommit;
impl collector_store::PublicationFaultInjector for PanicAtImportCommit {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == collector_store::PublicationFaultPoint::RevisionCommitted {
            panic!("simulate process interruption after durable commit");
        }
        Ok(())
    }
}

/// Reviews an import attached to a saved item, then crashes its publication
/// after the archive commit and reopens the store.
pub(crate) fn import_crashed_after_commit() -> (
    tempfile::TempDir,
    Arc<Store>,
    Principal,
    CollectionService,
    Item,
    ImportView,
    JobId,
) {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let import = staged_import(&service, &actor, collection.id, "commit-restart");
    let reviewed = service
        .review_provisional_import(
            &actor,
            import.id,
            ReviewImportCommand {
                expected_revision: import.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation {
                    item_id: Some(saved.id),
                    ..Default::default()
                },
                expected_item_revision: Some(saved.revision),
            },
            &command(),
        )
        .unwrap();
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    drop(service);
    drop(store);
    let crashing = Store::open_with_publication_fault(
        root.path().join("archive"),
        root.path().join("state"),
        Arc::new(PanicAtImportCommit),
    )
    .unwrap();
    let claim = crashing.claim_job("old-process", 30).unwrap().unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || crashing.publish_import_for_job(import.id, job, &claim.claim_token, &mut || Ok(()))
        ))
        .is_err()
    );
    drop(crashing);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    assert!(Catalog::capture(&*reopened, import.capture_id).is_ok());
    let service = CollectionService::new(reopened.clone(), Arc::new(Registry::builtins()));
    (root, reopened, actor, service, saved, import, job)
}

pub(crate) fn derivative_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
) -> ImportView {
    derivative_import_variant(service, actor, collection, 0)
}

pub(crate) fn derivative_import_variant(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    variant: u8,
) -> ImportView {
    derivative_import_sectors(service, actor, collection, variant, 5, true)
}

pub(crate) fn derivative_import_sectors(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    variant: u8,
    sectors: usize,
    analyze: bool,
) -> ImportView {
    derivative_import_into(service, actor, collection, variant, sectors, analyze, None)
}

/// A CD image import, reviewed into `entry` (an existing entry and its
/// revision) the way a person adds a disc to an entry, or published alone.
pub(crate) fn derivative_import_into(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    variant: u8,
    sectors: usize,
    analyze: bool,
    entry: Option<(ItemId, Revision)>,
) -> ImportView {
    // Track 1 owns stored HTOA plus track 2's stored INDEX 00: 3 sectors.
    // Track 2 owns the final two sectors. No AccurateRip evidence is requested.
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 00 00:00:00\n INDEX 01 00:00:01\n TRACK 02 AUDIO\n INDEX 00 00:00:02\n INDEX 01 00:00:03\n";
    let extended_cue = format!(
        "FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n TRACK 02 AUDIO\n INDEX 01 {:02}:{:02}:{:02}\n",
        sectors / 2 / 4500,
        sectors / 2 / 75 % 60,
        sectors / 2 % 75
    );
    let cue = if sectors == 5 {
        cue.as_slice()
    } else {
        extended_cue.as_bytes()
    };
    let pcm: Vec<u8> = (0..sectors * 588)
        .flat_map(|i| [(i as u8).wrapping_add(variant), 0x80, 0xff, 0x7f])
        .collect();
    let created = service
        .create_provisional_import(
            actor,
            CreateImportCommand {
                collection_id: collection,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: format!("derivative-fixture-{variant}"),
                },
                files: vec![
                    UploadFile {
                        visibility: Default::default(),
                        name: "disc.cue".into(),
                        bytes: ByteLength(cue.len() as u64),
                        sha256: None,
                    },
                    UploadFile {
                        visibility: Default::default(),
                        name: "disc.bin".into(),
                        bytes: ByteLength(pcm.len() as u64),
                        sha256: None,
                    },
                ],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(actor, created.id, 0, 0, cue)
        .unwrap();
    for (index, chunk) in pcm.chunks(1024 * 1024).enumerate() {
        service
            .stage_provisional_import_chunk(
                actor,
                created.id,
                1,
                (index * 1024 * 1024) as u64,
                chunk,
            )
            .unwrap();
    }
    if analyze {
        service
            .enqueue_import_analysis(
                actor,
                created.id,
                ModuleId("org.junk.music".into()),
                &command(),
            )
            .unwrap();
        service.run_next_job("derivative-import-analysis").unwrap();
    }
    let analyzed = service.provisional_import(actor, created.id).unwrap();
    let reviewed = service
        .review_provisional_import(
            actor,
            created.id,
            ReviewImportCommand {
                expected_revision: analyzed.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation {
                    item_id: entry.map(|(item, _)| item),
                    ..Default::default()
                },
                expected_item_revision: entry.map(|(_, revision)| revision),
            },
            &command(),
        )
        .unwrap();
    service
        .enqueue_import_publication(actor, reviewed.id, &command())
        .unwrap();
    service
        .run_next_job("derivative-import-publication")
        .unwrap();
    let published = service.provisional_import(actor, created.id).unwrap();
    assert_eq!(published.phase, ImportPhase::Published);
    published
}

// Explicit test adapter: its bytes are not a real codec. It tests publication,
// never codec qualification; the enabled real-FLAC test below uses the process port.
pub(crate) struct DerivativeFixtureEncoder {
    pub(crate) version: std::sync::Mutex<String>,
    pub(crate) calls: std::sync::atomic::AtomicUsize,
    pub(crate) after_encode: std::sync::Mutex<Option<Box<dyn Fn() + Send>>>,
    pub(crate) broken: AtomicBool,
}
impl DerivativeFixtureEncoder {
    pub(crate) fn new() -> Self {
        Self {
            calls: 0.into(),
            version: std::sync::Mutex::new("fixture encoder 1".into()),
            after_encode: Default::default(),
            broken: AtomicBool::new(false),
        }
    }
}
impl collector_app::AudioConversionPort for DerivativeFixtureEncoder {
    fn configured_availability(
        &self,
        profile: &ConversionProfile,
    ) -> collector_app::EncoderAvailability {
        collector_app::EncoderAvailability::Available {
            encoder: match profile {
                ConversionProfile::Flac => "flac",
                ConversionProfile::Opus { .. } => "opusenc",
            }
            .into(),
            version: self.version.lock().unwrap().clone(),
        }
    }

    fn availability(&self, recipe: &ConversionRecipe) -> collector_app::EncoderAvailability {
        if recipe.encoder_version == *self.version.lock().unwrap() {
            collector_app::EncoderAvailability::Available {
                encoder: recipe.encoder.clone(),
                version: recipe.encoder_version.clone(),
            }
        } else {
            collector_app::EncoderAvailability::Unavailable {
                reason: "fixture encoder version changed".into(),
            }
        }
    }
    fn convert(
        &self,
        recipe: &ConversionRecipe,
        _: &mut dyn junk_libs_pcm::IntegerPcmReader,
        scratch: &mut dyn collector_app::ConversionScratch,
        _: &mut dyn ProcessingExecutionContext,
    ) -> Result<collector_app::ConversionValidation> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let collector_app::EncoderAvailability::Unavailable { reason } =
            self.availability(recipe)
        {
            return Err(Error::Unavailable(reason));
        }
        scratch.write_all(b"fixture output").unwrap();
        if let Some(hook) = self.after_encode.lock().unwrap().take() {
            hook();
        }
        let opus = matches!(recipe.settings, ConversionSettings::Opus { .. });
        Ok(collector_app::ConversionValidation {
            media_type: if opus {
                "audio/ogg; codecs=opus"
            } else {
                "audio/flac"
            }
            .into(),
            bytes: ByteLength(14),
            digest: Digest::sha256(b"fixture output"),
            decoded_format: recipe.output_format.clone(),
            decoded_frames: if opus {
                (recipe.tracks[0].length.0 * 160).div_ceil(147)
            } else {
                recipe.tracks[0].length.0
            },
            lossless_pcm_equal: !opus && !self.broken.load(Ordering::SeqCst),
            encoder_delay_frames: 0,
            end_padding_frames: 0,
        })
    }
}
pub(crate) fn derivative_command(
    import: &ImportView,
    position: u16,
) -> collector_app::PrepareMusicDerivative {
    collector_app::PrepareMusicDerivative {
        representation_id: import.representation_id,
        selection: music::AudioPackageSelection {
            package_kind: music::AudioPackageKind::Cue,
            anchor_file_index: 0,
        },
        track_position: position,
        profile: ConversionProfile::Flac,
        encoder_version: "fixture encoder 1".into(),
    }
}

pub(crate) fn derivative_phases() -> [collector_store::PublicationFaultPoint; 6] {
    use collector_store::PublicationFaultPoint::*;
    [
        Prepared,
        BytesStaged,
        PayloadPublished,
        RevisionCommitted,
        ProjectionApplied,
        Completed,
    ]
}

pub(crate) struct PausePublicationPhase {
    pub(crate) point: collector_store::PublicationFaultPoint,
    pub(crate) reached: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    pub(crate) resume: std::sync::Mutex<std::sync::mpsc::Receiver<Result<()>>>,
}
impl collector_store::PublicationFaultInjector for PausePublicationPhase {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point
            && let Some(sender) = self.reached.lock().unwrap().take()
        {
            sender.send(()).unwrap();
            return self
                .resume
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(15))
                .unwrap();
        }
        Ok(())
    }
}

pub(crate) struct CorruptDerivativeEncoder;
impl collector_app::AudioConversionPort for CorruptDerivativeEncoder {
    fn availability(&self, recipe: &ConversionRecipe) -> collector_app::EncoderAvailability {
        DerivativeFixtureEncoder::new().availability(recipe)
    }
    fn convert(
        &self,
        recipe: &ConversionRecipe,
        source: &mut dyn junk_libs_pcm::IntegerPcmReader,
        scratch: &mut dyn collector_app::ConversionScratch,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<collector_app::ConversionValidation> {
        let validation =
            DerivativeFixtureEncoder::new().convert(recipe, source, scratch, execution)?;
        scratch.rewind().unwrap();
        scratch.write_all(b"bad").unwrap();
        Ok(validation)
    }
}

pub(crate) struct ConcurrentDerivativeEncoder(pub(crate) std::sync::Barrier);
impl collector_app::AudioConversionPort for ConcurrentDerivativeEncoder {
    fn availability(&self, recipe: &ConversionRecipe) -> collector_app::EncoderAvailability {
        DerivativeFixtureEncoder::new().availability(recipe)
    }
    fn convert(
        &self,
        recipe: &ConversionRecipe,
        source: &mut dyn junk_libs_pcm::IntegerPcmReader,
        scratch: &mut dyn collector_app::ConversionScratch,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<collector_app::ConversionValidation> {
        self.0.wait();
        DerivativeFixtureEncoder::new().convert(recipe, source, scratch, execution)
    }
}

pub(crate) fn reimport_plan(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    files: Vec<UploadFile>,
) -> collector_app::IngestPlan {
    service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Replacement".into(),
                    },
                    files,
                    anchor_file_index: None,
                }],
            },
        )
        .unwrap()
}
pub(crate) fn drain_reimport(service: &CollectionService) {
    for _ in 0..20 {
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("reimport").unwrap() {
            return;
        }
    }
    panic!("reimport failed to settle");
}
pub(crate) fn reimport_original(
    store: &Store,
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
) -> Item {
    let original = store.save(item(collection), Revision(0)).unwrap();
    let plan = reimport_plan(
        service,
        actor,
        collection,
        vec![UploadFile {
            visibility: Default::default(),
            name: "disc.bin".into(),
            bytes: ByteLength(4),
            sha256: None,
        }],
    );
    let accepted = service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: Some(collector_app::IngestDestination {
                    item_id: original.id,
                    expected_revision: original.revision,
                }),
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(actor, accepted.imports[0].import_id, 0, 0, b"data")
        .unwrap();
    drain_reimport(service);
    store.item(original.id).unwrap()
}

pub(crate) fn reimport_retained_command(
    service: &CollectionService,
    actor: &Principal,
    item: &Item,
) -> StartIngestCommand {
    let capture = &item.captures[0];
    let representation = &capture.representations[0];
    StartIngestCommand {
        purchase: None,
        plan: reimport_plan(
            service,
            actor,
            item.collection_id,
            representation
                .files
                .iter()
                .map(|file| UploadFile {
                    visibility: Default::default(),
                    name: file.name.clone(),
                    bytes: file.bytes,
                    sha256: Some(file.digest.hex.clone()),
                })
                .collect(),
        ),
        destination: Some(collector_app::IngestDestination {
            item_id: item.id,
            expected_revision: item.revision,
        }),
        clean_reimport: Some(collector_app::CleanReimportOptions {
            replace_captures: vec![capture.id],
            retained_representation: Some(representation.id),
            reset_metadata: false,
            reset_artwork: false,
            expected_metadata_revision: Revision(0),
        }),
        analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
        enrichment: IngestEnrichmentPolicy::None,
        prepare_music: false,
        audio_preparation: None,
    }
}

/// Pauses a publication at its `target`-th checkpoint while armed, so a
/// test can read the entry part-way through an import's publication.
pub(crate) struct PauseAtCheckpoint {
    pub(crate) armed: AtomicBool,
    pub(crate) target: usize,
    pub(crate) count: std::sync::atomic::AtomicUsize,
    /// Sends `true` when paused.
    pub(crate) reached: std::sync::Mutex<std::sync::mpsc::Sender<bool>>,
    pub(crate) resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl PauseAtCheckpoint {
    pub(crate) fn arm(&self, armed: bool) {
        self.count.store(0, Ordering::SeqCst);
        self.armed.store(armed, Ordering::SeqCst);
    }
}

impl collector_store::PublicationFaultInjector for PauseAtCheckpoint {
    fn check(&self, _point: collector_store::PublicationFaultPoint) -> Result<()> {
        if self.armed.load(Ordering::SeqCst)
            && self.count.fetch_add(1, Ordering::SeqCst) + 1 == self.target
        {
            self.reached.lock().unwrap().send(true).unwrap();
            self.resume.lock().unwrap().recv().unwrap();
        }
        Ok(())
    }
}

/// Runs the queued work with `pause` armed and reads the entry as the page
/// does when the work pauses. `None` when the work finished first.
pub(crate) fn drain_reading_at_pause(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
    pause: &PauseAtCheckpoint,
    paused: &std::sync::mpsc::Receiver<bool>,
    resume: &std::sync::mpsc::Sender<()>,
    finished: &std::sync::mpsc::Sender<bool>,
) -> Option<collector_app::PresentedItem> {
    pause.arm(true);
    let seen = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            drain_reimport(service);
            finished.send(false).unwrap();
        });
        let seen = if paused.recv().unwrap() {
            // Some checkpoints are passed while holding a lock the read
            // needs; that read then finishes as soon as the lock is let
            // go, which is still part-way through the publication.
            let (read, entry) = std::sync::mpsc::channel();
            // A read the catalog turns away while it is busy is tried
            // again, as the page does.
            scope.spawn(move || {
                let entry = loop {
                    match service.item_presented(actor, item) {
                        Err(Error::CatalogBusy) => std::thread::yield_now(),
                        entry => break entry.unwrap(),
                    }
                };
                read.send(entry).unwrap()
            });
            let early = entry.recv_timeout(Duration::from_secs(2)).ok();
            resume.send(()).unwrap();
            Some(early.unwrap_or_else(|| entry.recv().unwrap()))
        } else {
            None
        };
        worker.join().unwrap();
        seen
    });
    pause.arm(false);
    // After a pause the worker's "finished" is still queued; take it so the
    // next run starts clean.
    while paused.try_recv().is_ok() {}
    seen
}

/// Fails every publication checkpoint from the `from`-th on while armed.
pub(crate) struct FailFromCheckpoint {
    pub(crate) armed: AtomicBool,
    pub(crate) from: usize,
    pub(crate) count: std::sync::atomic::AtomicUsize,
}

impl collector_store::PublicationFaultInjector for FailFromCheckpoint {
    fn check(&self, _point: collector_store::PublicationFaultPoint) -> Result<()> {
        if self.armed.load(Ordering::SeqCst)
            && self.count.fetch_add(1, Ordering::SeqCst) + 1 >= self.from
        {
            return Err(Error::Storage("injected publication failure".into()));
        }
        Ok(())
    }
}

/// Runs jobs until none is left, tolerating the failures a fault causes.
pub(crate) fn drain_tolerating_faults(service: &CollectionService) {
    for _ in 0..40 {
        let _ = service.resume_guided_ingests();
        match service.run_next_job("faulted") {
            Ok(true) | Err(_) => {}
            Ok(false) => return,
        }
    }
}

/// Retries every failed job of this import's publication or staging.
pub(crate) fn retry_failed_jobs(service: &CollectionService, actor: &Principal) {
    for job in service.jobs(actor).unwrap() {
        if job.state == JobState::Failed {
            service
                .retry_job(actor, job.id, &command())
                .unwrap_or_else(|error| panic!("Retry of {} refused: {error}", job.kind));
        }
    }
}

/// After a crash, or a failure in the same process, the import finishes on
/// its own or after Retry; the entry then shows exactly its new files, and a
/// full rebuild and another start both succeed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn assert_publication_settles(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    import: ImportId,
    entry: ItemId,
    old_capture: Option<CaptureId>,
    when: &str,
) {
    drain_tolerating_faults(service);
    if service.ingest_detail(actor, import).unwrap().import.phase != ImportPhase::Published {
        retry_failed_jobs(service, actor);
        drain_tolerating_faults(service);
    }
    assert_eq!(
        service.ingest_detail(actor, import).unwrap().import.phase,
        ImportPhase::Published,
        "{when}: the import neither finished nor finished after Retry; jobs: {:?}",
        service
            .jobs(actor)
            .unwrap()
            .into_iter()
            .map(|job| (job.kind, job.state, job.error))
            .collect::<Vec<_>>()
    );
    let saved = store.item(entry).unwrap();
    assert_eq!(saved.captures.len(), 1, "{when}");
    assert_ne!(Some(saved.captures[0].id), old_capture, "{when}");
    let presented = service.item_presented(actor, entry).unwrap();
    assert_eq!(
        presented.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
        [saved.captures[0].id],
        "{when}"
    );
    store
        .reindex()
        .unwrap_or_else(|error| panic!("{when}: full rebuild refused: {error}"));
}

/// Fails the next publication step at `point` once, while armed.
pub(crate) struct FailOnceAt {
    pub(crate) armed: AtomicBool,
    pub(crate) point: collector_store::PublicationFaultPoint,
}

impl collector_store::PublicationFaultInjector for FailOnceAt {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point && self.armed.swap(false, Ordering::SeqCst) {
            return Err(Error::Storage("injected publication failure".into()));
        }
        Ok(())
    }
}

/// Fails the `nth` check of `point` (counting from 1), once.
pub(crate) struct FailNthAt {
    pub(crate) remaining: std::sync::atomic::AtomicUsize,
    pub(crate) point: collector_store::PublicationFaultPoint,
}

impl FailNthAt {
    /// Counts down one hit and says whether it was the last one. Written as a
    /// compare-and-swap loop because `fetch_update` is deprecated on newer Rust
    /// and its replacement doesn't exist on older stable releases.
    pub(crate) fn take_one(&self) -> bool {
        let mut left = self.remaining.load(Ordering::SeqCst);
        loop {
            let Some(next) = left.checked_sub(1) else {
                return false;
            };
            match self
                .remaining
                .compare_exchange(left, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return left == 1,
                Err(current) => left = current,
            }
        }
    }
}

impl collector_store::PublicationFaultInjector for FailNthAt {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point && self.take_one() {
            return Err(Error::Storage("injected publication failure".into()));
        }
        Ok(())
    }
}

pub(crate) fn snapshot_claim(store: &Store, collection: CollectionId) -> collector_app::JobClaim {
    store
        .enqueue_job(JobSpec {
            id: JobId::new(),
            user_id: UserId::new(),
            collection_id: Some(collection),
            item_id: None,
            kind: "test.snapshot".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    store.claim_job("snapshot-fixture", 300).unwrap().unwrap()
}

pub(crate) fn grouped_disc_publication_case(
    restart_failed: bool,
    manual_edit: bool,
    manual_title: bool,
    distinct_copies: bool,
) {
    use collector_app::{
        AppendIntake, CreateIntake, IntakeDestination, IntakePackage, StartIntake,
    };
    let (root, store, actor, service, collection) = setup();
    let session = service
        .create_intake(
            &actor,
            CreateIntake {
                collection_id: collection.id,
                expected_packages: 2,
                expected_files: 2,
                automatic_metadata: false,
                analysis: Default::default(),
                prepare_music: false,
                audio_preparation: None,
                reviewed_opus_import: None,
            },
            &command(),
        )
        .unwrap();
    let packages = (0..2)
        .map(|position| IntakePackage {
            package: IngestPackageSelection {
                album_tracks: None,
                purchase: None,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: format!("Disc {position}"),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "original.dat".into(),
                    bytes: ByteLength(1),
                    sha256: None,
                }],
                anchor_file_index: None,
            },
            destination: IntakeDestination::AlbumGroup {
                key: "album".into(),
                title: manual_title.then(|| "Album".into()),
                copy_key: if distinct_copies {
                    format!("copy {position}")
                } else {
                    "my copy".into()
                },
            },
        })
        .collect();
    let session = service
        .append_intake_with_preflight(
            &actor,
            session.id,
            AppendIntake {
                expected_revision: session.revision,
                packages,
            },
            &command(),
            |_| Ok(()),
        )
        .unwrap();
    service
        .start_intake(
            &actor,
            session.id,
            StartIntake {
                expected_revision: session.revision,
            },
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("grouped-admission").unwrap());
    let members = service
        .intake_members(&actor, session.id, None, 32)
        .unwrap()
        .items;
    for (index, member) in members.iter().enumerate() {
        let id = member.import_id.unwrap();
        service
            .stage_provisional_import_chunk(&actor, id, 0, 0, &[member.position as u8])
            .unwrap();
        if distinct_copies && index == 0 {
            let frozen = store
                .import_record(id)
                .unwrap()
                .view
                .expected_item_revision
                .unwrap();
            let target = store
                .guided_ingest_intent(id)
                .unwrap()
                .unwrap()
                .target_item_id;
            let item = store.item(target).unwrap();
            assert_eq!(
                item.specimens.len(),
                2,
                "all reviewed copies precede the first freeze"
            );
            assert_eq!(item.revision, frozen);
        }
    }
    // Both preservation Jobs now hold the same reviewed album revision. Publish
    // one before allowing the other to observe its sibling's Evidence reference.
    assert!(service.run_next_job("first-grouped-publication").unwrap());
    let target = store
        .guided_ingest_intent(members[0].import_id.unwrap())
        .unwrap()
        .unwrap()
        .target_item_id;
    assert_eq!(store.item(target).unwrap().captures.len(), 1);
    if manual_edit {
        let mut item = store.item(target).unwrap();
        let revision = item.revision;
        item.specimens[0].private_notes = Some("Keep this curator's inventory note".into());
        store.save(item, revision).unwrap();
    }
    let (store, service) = if restart_failed {
        // Model an already failed old-build Job without changing its frozen
        // Import or staged bytes, then use the same retry API as the web button.
        let claim = store.claim_job("old-build-conflict", 30).unwrap().unwrap();
        assert_eq!(claim.kind, "import_publication");
        store
            .fail_job(claim.id, &claim.claim_token, "revision conflict")
            .unwrap();
        let failed = members
            .iter()
            .find_map(|member| {
                let id = member.import_id.unwrap();
                let jobs = store.import_job_records(id, actor.user_id).unwrap();
                jobs.iter().any(|job| job.id == claim.id).then_some(id)
            })
            .unwrap();
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        service
            .retry_ingest(
                &actor,
                failed,
                collector_app::RetryIngestCommand {
                    job_id: Some(claim.id),
                },
                &command(),
            )
            .unwrap();
        (store, service)
    } else {
        (store, service)
    };
    for _ in 0..16 {
        if !service.run_next_job("grouped-publication").unwrap() {
            break;
        }
    }
    for member in &members {
        let detail = service
            .ingest_detail(&actor, member.import_id.unwrap())
            .unwrap();
        if manual_edit && detail.import.phase != ImportPhase::Published {
            assert!(
                detail
                    .steps
                    .iter()
                    .any(|step| step.step == "preservation" && step.message.is_some()),
                "{detail:?}"
            );
        } else {
            assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
        }
    }
    let item = store.item(target).unwrap();
    assert_eq!(item.captures.len(), if manual_edit { 1 } else { 2 });
    assert_eq!(item.specimens.len(), if distinct_copies { 2 } else { 1 });
    if manual_edit {
        assert_eq!(
            item.specimens[0].private_notes.as_deref(),
            Some("Keep this curator's inventory note")
        );
    }
    let authority = store
        .metadata_authority(collection.id, target)
        .unwrap()
        .unwrap();
    assert_eq!(
        authority
            .authority
            .field_overrides
            .iter()
            .any(|field| field.field == MetadataField::Title),
        manual_title
    );
    for capture in item.captures {
        assert_eq!(
            capture.representations[0].files[0].digest,
            Digest::sha256(&[members
                .iter()
                .position(|member| store
                    .import_record(member.import_id.unwrap())
                    .unwrap()
                    .view
                    .capture_id
                    == capture.id)
                .unwrap() as u8])
        );
    }
    let mut originals = files_named(&root.path().join("archive"), "original.dat")
        .into_iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect::<Vec<_>>();
    originals.sort();
    if manual_edit {
        assert_eq!(originals.len(), 1);
        assert!(originals[0] == [0] || originals[0] == [1]);
    } else {
        assert_eq!(originals, vec![vec![0], vec![1]]);
    }
    store.reindex().unwrap();
    let rebuilt = store.item(target).unwrap();
    assert_eq!(rebuilt.captures.len(), if manual_edit { 1 } else { 2 });
    assert_eq!(rebuilt.specimens.len(), if distinct_copies { 2 } else { 1 });
    if manual_edit {
        assert_eq!(
            rebuilt.specimens[0].private_notes.as_deref(),
            Some("Keep this curator's inventory note")
        );
    }
}

pub(crate) fn shared_provider_input(collection: &Collection, input: &str) -> FrozenAcquisitionJob {
    FrozenAcquisitionJob {
        collection_binding: collection.binding.clone(),
        request: ProviderRequest {
            collection_id: collection.id,
            provider: ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            operation: OperationId::new("org.junk.providers.accuraterip.acquire").unwrap(),
            source_fingerprint: None,
            query: RawJson::from_value(serde_json::json!({"disc":input})),
            maximum_response_bytes: 1024,
        },
        item_id: None,
        snapshot_id: SnapshotId::new(),
        created_at: chrono::Utc::now(),
    }
}
pub(crate) fn provider_drain(service: &CollectionService) {
    // Include bounded multi-edition discovery, detail and cover continuations.
    for _ in 0..160 {
        if !service.run_next_job("shared-provider-test").unwrap() {
            return;
        }
    }
    panic!("provider workflows did not settle");
}
pub(crate) fn completed_provider_snapshot(
    service: &CollectionService,
    actor: &Principal,
    job: JobId,
) -> SnapshotId {
    let view = service.job(actor, job).unwrap();
    assert_eq!(view.state, JobState::Completed, "{:?}", view.error);
    match view.result.unwrap() {
        collector_app::JobResultView::CatalogSnapshot { snapshot_id, .. } => snapshot_id,
        _ => panic!("expected catalog result"),
    }
}

pub(crate) struct BlockingSharedProvider {
    pub(crate) started: Arc<AtomicBool>,
    pub(crate) release: Arc<AtomicBool>,
    pub(crate) cancellation_seen: Arc<AtomicBool>,
    pub(crate) acknowledge_cancellation: Arc<AtomicBool>,
}
impl StreamingProviderPort for BlockingSharedProvider {
    fn acquire_stream(
        &self,
        _request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        self.started.store(true, Ordering::SeqCst);
        while !self.release.load(Ordering::SeqCst) {
            if execution.cancellation_requested()? {
                self.cancellation_seen.store(true, Ordering::SeqCst);
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while !self.acknowledge_cancellation.load(Ordering::SeqCst) {
                    if std::time::Instant::now() >= deadline {
                        return Err(Error::Unavailable(
                            "fixture cancellation acknowledgement timed out".into(),
                        ));
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                return Err(Error::JobCancelled);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let bytes = b"owned response".to_vec();
        Ok(ProviderStreamResponse {
            media_type: "application/octet-stream".into(),
            bytes: ByteLength(bytes.len() as u64),
            digest: Digest::sha256(&bytes),
            parsed_observation: RawJson::from_value(serde_json::json!({"outcome":"data"})),
            reader: Box::new(std::io::Cursor::new(bytes)),
        })
    }
}
pub(crate) fn snapshot_duplicate_conversion_case(
    fault: Option<collector_store::PublicationFaultPoint>,
    provider: &str,
) {
    let (root, store, actor, service, collection) = setup();
    let mut ids = Vec::new();
    let payload = b"existing duplicate response";
    for index in 0..2 {
        let id = SnapshotId::new();
        ids.push(id);
        let claim = snapshot_claim(&store, collection.id);
        store
            .publish_snapshot(
                &claim,
                SnapshotRecord {
                    acquisition_key: None,
                    id,
                    collection_id: collection.id,
                    provider: ModuleId(provider.into()),
                    media_type: "application/octet-stream".into(),
                    bytes: ByteLength(payload.len() as u64),
                    digest: Digest::sha256(payload),
                    parsed_observation: RawJson::from_value(
                        serde_json::json!({"outcome":"data","query":"identical"}),
                    ),
                    created_at: chrono::DateTime::from_timestamp(
                        1_800_000_000,
                        if index == 0 { 900_000_000 } else { 100_000_000 },
                    )
                    .unwrap(),
                },
                &mut std::io::Cursor::new(payload),
                &mut || Ok(false),
            )
            .unwrap();
        store
            .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
            .unwrap();
        // Legacy acquisition inputs were private. Establish exact provenance for conversion.
        let frozen = shared_provider_input(&collection, "legacy");
        let mut frozen = frozen;
        frozen.snapshot_id = id;
        frozen.request.provider = ModuleId(provider.into());
        frozen.request.operation = OperationId::new(format!("{provider}.acquire")).unwrap();
        let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
        private
            .execute(
                "INSERT INTO processing_jobs(job_id,frozen_input) VALUES(?,?)",
                rusqlite::params![
                    claim.id.to_string(),
                    serde_json::to_string(&collector_app::FrozenJobInput::Acquisition(frozen))
                        .unwrap()
                ],
            )
            .unwrap();
    }
    if fault.is_none() {
        let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
        let (job, raw): (String, String) = db
            .query_row(
                "SELECT job_id,frozen_input FROM processing_jobs LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let mut unknown: serde_json::Value = serde_json::from_str(&raw).unwrap();
        unknown["input"]["future_semantics"] = serde_json::json!({"keep_original_layout":true});
        db.execute(
            "UPDATE processing_jobs SET frozen_input=? WHERE job_id=?",
            rusqlite::params![unknown.to_string(), job],
        )
        .unwrap();
        let inspected = store.inspect_snapshot_duplicates().unwrap();
        assert_eq!(inspected.skipped.len(), 1);
        assert!(inspected.duplicates.is_empty());
        db.execute(
            "UPDATE processing_jobs SET frozen_input=? WHERE job_id=?",
            rusqlite::params![raw, job],
        )
        .unwrap();
    }
    if fault.is_none() {
        let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let unknown = collection_path
            .join("snapshots")
            .join(ids[0].to_string())
            .join("payload/future-layout.json");
        std::fs::write(&unknown, b"unknown data requires original source.bin").unwrap();
        let inspected = store.inspect_snapshot_duplicates().unwrap();
        assert!(inspected.skipped.contains(&ids[0]));
        assert!(inspected.duplicates.is_empty());
        assert!(unknown.exists());
        std::fs::remove_file(unknown).unwrap();
    }
    let plan = store.inspect_snapshot_duplicates().unwrap();
    assert_eq!(plan.duplicates.len(), 1);
    assert_eq!(
        plan.duplicates[0].canonical, ids[1],
        "fractional timestamps precede ID tie-breaking"
    );
    assert_eq!(plan.saved_bytes, payload.len() as u64);
    assert!(
        store
            .apply_snapshot_duplicates(&plan, &root.path().join("missing-backup"))
            .is_err()
    );
    let config = root.path().join("collector.toml");
    std::fs::write(&config, "fixture configuration").unwrap();
    let backup = root.path().join("backup");
    store.backup(&backup, &config).unwrap();
    if let Some(point) = fault {
        drop(service);
        drop(store);
        let failing = Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap();
        assert!(failing.apply_snapshot_duplicates(&plan, &backup).is_err());
        drop(failing);
        let recovered =
            Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        recovered.apply_snapshot_duplicates(&plan, &backup).unwrap();
        recovered.apply_snapshot_duplicates(&plan, &backup).unwrap();
        for id in &ids {
            let mut bytes = vec![];
            recovered
                .snapshot_bytes(SnapshotQuery {
                    collection_id: collection.id,
                    snapshot_id: *id,
                })
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert_eq!(bytes, payload);
        }
        return;
    }
    let backed_config = std::fs::read(backup.join("collector.toml")).unwrap();
    std::fs::write(backup.join("collector.toml"), b"corrupted backup").unwrap();
    assert!(store.apply_snapshot_duplicates(&plan, &backup).is_err());
    std::fs::write(backup.join("collector.toml"), backed_config).unwrap();
    let extra = root.path().join("state/unbacked-unknown-data");
    std::fs::write(&extra, b"must preserve").unwrap();
    assert!(store.apply_snapshot_duplicates(&plan, &backup).is_err());
    std::fs::remove_file(extra).unwrap();
    store.apply_snapshot_duplicates(&plan, &backup).unwrap();
    store.apply_snapshot_duplicates(&plan, &backup).unwrap();
    let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let reference = collection_path
        .join("snapshots")
        .join(plan.duplicates[0].snapshot.to_string())
        .join("payload/reference.v1.json");
    let saved_reference = std::fs::read(&reference).unwrap();
    let mut corrupt: serde_json::Value = serde_json::from_slice(&saved_reference).unwrap();
    corrupt["checksum"]["hex"] = serde_json::json!("00".repeat(32));
    std::fs::write(&reference, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    assert!(
        store
            .snapshot_bytes(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: plan.duplicates[0].snapshot
            })
            .is_err()
    );
    std::fs::write(reference, saved_reference).unwrap();
    assert_eq!(
        service
            .curation_catalog_snapshots(&actor, collection.id, None, 20)
            .unwrap()
            .items
            .len(),
        2,
        "historical IDs remain"
    );
    for id in &ids {
        let mut bytes = vec![];
        store
            .snapshot_bytes(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: *id,
            })
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, payload);
    }
    assert!(
        store
            .inspect_snapshot_duplicates()
            .unwrap()
            .duplicates
            .is_empty()
    );
    let reuse = |store: &Store| {
        let mut incoming = store
            .snapshot(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: plan.duplicates[0].canonical,
            })
            .unwrap();
        incoming.id = SnapshotId::new();
        incoming.created_at = chrono::Utc::now();
        incoming.acquisition_key = Some(plan.duplicates[0].input_key.clone());
        let claim = snapshot_claim(store, collection.id);
        let retained = store
            .publish_snapshot(
                &claim,
                incoming,
                &mut std::io::Cursor::new(payload),
                &mut || Ok(false),
            )
            .unwrap();
        assert_eq!(
            retained, plan.duplicates[0].canonical,
            "fresh bytes reuse proven legacy canonical content"
        );
        store
            .complete_job(
                claim.id,
                &claim.claim_token,
                serde_json::json!({"snapshot_id":retained}),
            )
            .unwrap();
    };
    reuse(&store);
    drop(service);
    drop(store);
    // Restore the verified pre-conversion backup into empty roots with the
    // original private identity stopped, and prove its accounts and bytes work.
    let restored_archive = root.path().join("restored/archive");
    let restored_state = root.path().join("restored/state");
    copy_tree(&backup.join("archive"), &restored_archive);
    copy_tree(&backup.join("state"), &restored_state);
    assert_eq!(
        tree_hashes(&backup.join("archive")),
        tree_hashes(&restored_archive)
    );
    assert_eq!(
        tree_hashes(&backup.join("state")),
        tree_hashes(&restored_state)
    );
    let restored = Store::open(&restored_archive, &restored_state).unwrap();
    restored
        .login(
            "owner",
            "a long test password",
            "restored conversion backup",
        )
        .unwrap();
    assert_eq!(
        Catalog::role(&restored, actor.user_id, collection.id).unwrap(),
        Role::Owner
    );
    for id in &ids {
        let mut bytes = vec![];
        restored
            .snapshot_bytes(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: *id,
            })
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, payload);
    }
    drop(restored);
    let archive_only = Store::open(
        root.path().join("archive"),
        root.path().join("archive-only"),
    )
    .unwrap();
    reuse(&archive_only);
    for id in ids {
        let mut bytes = vec![];
        archive_only
            .snapshot_bytes(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: id,
            })
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, payload);
    }
}

pub(crate) struct CoverArtReviewFixture {
    pub(crate) root: tempfile::TempDir,
    pub(crate) store: Arc<Store>,
    pub(crate) actor: Principal,
    pub(crate) service: CollectionService,
    pub(crate) collection: Collection,
    pub(crate) item: Item,
    pub(crate) image_command: collector_app::ResolveMetadataCommand,
    pub(crate) clock: Arc<TestClock>,
    pub(crate) _musicbrainz: MetadataFixtureServer,
    pub(crate) artwork: MetadataFixtureServer,
    pub(crate) artwork_provider: Arc<CoverArtArchiveProvider>,
}

impl CoverArtReviewFixture {
    pub(crate) fn reopen(self) -> Self {
        let Self {
            root,
            store,
            actor,
            service,
            collection,
            item,
            image_command,
            clock,
            _musicbrainz,
            artwork,
            artwork_provider,
        } = self;
        drop(service);
        drop(store);
        let store = Arc::new(
            Store::open_with_clock(
                root.path().join("archive"),
                root.path().join("state"),
                clock.clone(),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            .with_streaming_provider(
                ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
                artwork_provider.clone(),
            )
            .unwrap()
            .with_catalog_parser(
                ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
                artwork_provider.clone(),
            )
            .unwrap();
        Self {
            root,
            store,
            actor,
            service,
            collection,
            item,
            image_command,
            clock,
            _musicbrainz,
            artwork,
            artwork_provider,
        }
    }
}

pub(crate) fn review_cover_image() -> Vec<u8> {
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(1024, 1024, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    encoded.into_inner()
}

pub(crate) fn cover_art_review_fixture(
    replies: Vec<(&'static str, Vec<u8>)>,
) -> CoverArtReviewFixture {
    use collector_modules::music::{COVER_ART_ARCHIVE_PROVIDER_ID, MUSICBRAINZ_PROVIDER_ID};
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let musicbrainz = metadata_fixture_server(vec![(
        "200 OK\r\nContent-Type: application/json",
        br#"{"releases":[{"id":"22222222-2222-4222-8222-222222222222","title":"Retained album"}]}"#
            .to_vec(),
    )]);
    let mb = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "collector-test/0.1 (test@example.invalid)",
            &musicbrainz.origin,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    let artwork = metadata_fixture_server(replies);
    let caa = Arc::new(
        CoverArtArchiveProvider::with_test_origins(
            "collector-test/0.1 (test@example.invalid)",
            &artwork.origin,
            &[artwork.origin.as_str()],
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let service = service
        .with_streaming_provider(
            ModuleId(MUSICBRAINZ_PROVIDER_ID.into()),
            Arc::new(collector_app::BoundedProviderAdapter(mb.clone())),
        )
        .unwrap()
        .with_catalog_parser(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), mb)
        .unwrap()
        .with_streaming_provider(ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()), caa.clone())
        .unwrap()
        .with_catalog_parser(ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()), caa.clone())
        .unwrap();
    let text = service
        .resolve_metadata(
            &actor,
            saved.id,
            collector_app::ResolveMetadataCommand {
                lookup: collector_app::AcquireMetadataCommand::MusicBrainzSearch {
                    query: "retained album".into(),
                    refresh: false,
                },
                acquire_artwork: false,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, text).unwrap().state,
        JobState::Completed
    );
    let candidate = service.metadata_view(&actor, saved.id).unwrap().candidates[0]
        .identity
        .clone();
    CoverArtReviewFixture {
        root,
        store,
        actor,
        service,
        collection,
        item: saved,
        image_command: collector_app::ResolveMetadataCommand {
            lookup: collector_app::AcquireMetadataCommand::CoverArtImage {
                candidate,
                image_id: "9001".into(),
            },
            acquire_artwork: false,
        },
        clock,
        _musicbrainz: musicbrainz,
        artwork,
        artwork_provider: caa,
    }
}

// These fixtures intentionally use different formats for distinct songs. The
// import review must explicitly include both instead of relying on format guesses.
pub(crate) fn reviewed_test_tracks(
    names: &[&str],
) -> Vec<collector_modules::music::files::MusicImportTrack> {
    names
        .iter()
        .map(|name| collector_modules::music::files::MusicImportTrack {
            file_name: (*name).into(),
            disc_position: None,
            display_position: None,
        })
        .collect()
}
pub(crate) fn admit_reviewed_digital_test_package(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    names: &[&str],
    bytes: &[&[u8]],
) -> collector_app::IngestDetail {
    admit_digital_test_package_with_review(
        service,
        actor,
        collection,
        names,
        bytes,
        |_| None,
        Some(reviewed_test_tracks(names)),
    )
}

pub(crate) fn admit_digital_test_package(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    names: &[&str],
    bytes: &[&[u8]],
) -> collector_app::IngestDetail {
    admit_digital_test_package_with_visibility(service, actor, collection, names, bytes, None)
}
pub(crate) fn admit_digital_test_package_with_visibility(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    names: &[&str],
    bytes: &[&[u8]],
    visibility: Option<Visibility>,
) -> collector_app::IngestDetail {
    admit_digital_test_package_with_review(
        service,
        actor,
        collection,
        names,
        bytes,
        |_| visibility,
        None,
    )
}
pub(crate) fn admit_digital_test_package_with_review(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    names: &[&str],
    bytes: &[&[u8]],
    visibility: impl Fn(&str) -> Option<Visibility>,
    album_tracks: Option<Vec<collector_modules::music::files::MusicImportTrack>>,
) -> collector_app::IngestDetail {
    let plan = service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks,
                    purchase: Some(DigitalPurchase {
                        store: Some("Independent purchase".into()),
                        ..Default::default()
                    }),
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "File purchase".into(),
                    },
                    anchor_file_index: None,
                    files: names
                        .iter()
                        .zip(bytes)
                        .map(|(name, data)| UploadFile {
                            name: (*name).into(),
                            bytes: ByteLength(data.len() as u64),
                            sha256: None,
                            visibility: visibility(name),
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let accepted = service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::Automatic,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import = accepted.imports[0].import_id;
    for (index, data) in bytes.iter().enumerate() {
        service
            .stage_provisional_import_chunk(actor, import, index, 0, data)
            .unwrap();
    }
    provider_drain(service);
    service.resume_guided_ingests().unwrap();
    service.ingest_detail(actor, import).unwrap()
}
/// Rows anywhere in the catalog or private database that still mention `id`.
pub(crate) fn rows_mentioning(root: &std::path::Path, id: &str) -> Vec<String> {
    let mut found = Vec::new();
    for name in ["catalog.sqlite", "private.sqlite"] {
        let db = rusqlite::Connection::open(root.join("state").join(name)).unwrap();
        let tables = db
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'search_%'")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        for table in tables {
            // The deletion's own records (kept so a retry can find
            // leftovers) and command receipts name the entry on purpose.
            if [
                "purged_items",
                "purged_captures",
                "command_receipts",
                "command_outcomes",
            ]
            .contains(&table.as_str())
            {
                continue;
            }
            let columns = db
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            for column in columns {
                let count: i64 = db
                    .query_row(
                        &format!("SELECT count(*) FROM \"{table}\" WHERE instr(CAST(\"{column}\" AS TEXT),?1)>0"),
                        [id],
                        |row| row.get(0),
                    )
                    .unwrap();
                if count > 0 {
                    found.push(format!("{name}:{table}.{column} ({count})"));
                }
            }
        }
    }
    found
}

/// Like `rows_mentioning`, for an id whose entry survives in part. A surviving
/// album's metadata lookup history records which files or entries its lookups
/// came from; those are ids in archived history, not the deleted data.
pub(crate) fn rows_mentioning_outside_lookup_history(
    root: &std::path::Path,
    id: &str,
) -> Vec<String> {
    rows_mentioning(root, id)
        .into_iter()
        .filter(|row| {
            ![
                "metadata_authorities.",
                "metadata_refreshes.",
                "metadata_candidates.",
            ]
            .iter()
            .any(|table| row.contains(table))
        })
        .collect()
}

pub(crate) fn archive_paths_mentioning(root: &std::path::Path, id: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.join("archive")];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.to_string_lossy().contains(id) {
                found.push(path.display().to_string());
            } else if path.is_dir() {
                pending.push(path);
            }
        }
    }
    found
}

pub(crate) fn admit_one_track(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
) -> ItemId {
    admit_digital_test_package(
        service,
        actor,
        collection,
        &["01.flac"],
        &[include_bytes!("../fixtures/digital-audio/01.flac")],
    )
    .summary
    .target_item_id
    .unwrap()
}

pub(crate) fn combine(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    destination: ItemId,
    other: ItemId,
) -> TransactionId {
    use collector_app::{AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PreviewAlbumGroup};
    let request = PreviewAlbumGroup {
        destination,
        entries: [destination, other]
            .map(|id| GroupEntry {
                item_id: id,
                expected_revision: store.item(id).unwrap().revision,
            })
            .to_vec(),
        choices: AlbumGroupChoices {
            title_from: Some(destination),
            subtitle_from: Some(destination),
            ..Default::default()
        },
    };
    let preview = service.preview_album_group(actor, request.clone()).unwrap();
    assert!(preview.can_confirm, "{:?}", preview.conflicts);
    service
        .confirm_album_group(
            actor,
            ConfirmAlbumGroup {
                preview: request,
                token: preview.token,
            },
            &command(),
        )
        .unwrap()
        .group_id
}

pub(crate) fn remove_and_purge(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    id: ItemId,
) {
    let current = store.item(id).unwrap();
    let removed = service
        .set_item_removed(actor, id, current.revision, true, &command())
        .unwrap();
    assert!(
        service
            .purge_item(actor, id, removed.revision)
            .unwrap()
            .freed_bytes
            > 0
    );
}

pub(crate) fn reopen_and_rebuild(root: &tempfile::TempDir) -> Store {
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(store.catalog_reused_at_startup());
    store.reindex().unwrap();
    store
}

// Actual preserved CUE sources, with accepted offline MusicBrainz observations.
pub(crate) fn automatic_group_sources(
    store: &Store,
    actor: &Principal,
    service: &CollectionService,
    collection: CollectionId,
    sectors: &[usize],
) -> (
    Vec<Item>,
    collector_modules::music::MusicBrainzReleaseObservation,
) {
    let mut items = Vec::new();
    let mut media = Vec::new();
    for (index, sectors) in sectors.iter().enumerate() {
        let imported =
            derivative_import_sectors(service, actor, collection, index as u8, *sectors, true);
        let mut inventory = item(collection);
        inventory.title = format!("Provisional folder {index}");
        inventory.wishlist = false;
        inventory.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: format!("Physical copy {index}"),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            components: vec![],
            acquisition: None,
            private_notes: Some(format!("Retain note {index}")),
            loans: vec![],
        });
        let saved = Catalog::save(store, inventory, Revision(0)).unwrap();
        let mut capture = Catalog::capture(store, imported.capture_id).unwrap();
        let revision = capture.revision;
        capture.association.item_id = Some(saved.id);
        Catalog::save_capture(store, capture, revision).unwrap();
        let inventory = Catalog::item(store, saved.id).unwrap();
        let disc = service
            .music_album_coverage(actor, saved.id)
            .unwrap()
            .sources[0]
            .recorded_disc_id
            .clone()
            .unwrap();
        media.push(collector_modules::music::MusicBrainzMediumObservation {
            position: index as u16 + 1,
            disc_ids: vec![disc],
            tracks: vec![
                collector_modules::music::MusicBrainzTrackObservation {
                    position: 1,
                    title: "Opening".into(),
                    length_ms: None,
                },
                collector_modules::music::MusicBrainzTrackObservation {
                    position: 2,
                    title: "Finale".into(),
                    length_ms: None,
                },
            ],
        });
        items.push(inventory);
    }
    (
        items,
        collector_modules::music::MusicBrainzReleaseObservation {
            release_id: "11111111-1111-4111-8111-111111111111".into(),
            release_group_id: Some("55555555-5555-4555-8555-555555555555".into()),
            title: "Multidisc soundtrack".into(),
            disambiguation: None,
            language: Some("en".into()),
            script: None,
            artist_credit: Some("Ensemble".into()),
            artist_ids: vec![],
            disc_ids: media
                .iter()
                .flat_map(|medium| medium.disc_ids.clone())
                .collect(),
            media,
        },
    )
}
pub(crate) fn automatic_group_metadata(
    service: &CollectionService,
    actor: &Principal,
    item: &Item,
    release: &collector_modules::music::MusicBrainzReleaseObservation,
) {
    automatic_group_metadata_options(service, actor, item, std::slice::from_ref(release));
}
pub(crate) fn automatic_group_metadata_options(
    service: &CollectionService,
    actor: &Principal,
    item: &Item,
    releases: &[collector_modules::music::MusicBrainzReleaseObservation],
) -> Vec<MetadataCandidateIdentity> {
    let candidates = releases
        .iter()
        .map(|release| MetadataCandidateObservation {
            identity: MetadataCandidateIdentity {
                provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
                provider_record_id: release.release_id.clone(),
                provider_record_version: Some(
                    Digest::sha256(&serde_json::to_vec(release).unwrap()).hex,
                ),
            },
            title: MetadataText {
                value: release.title.clone(),
                language: Some(LanguageTag::new("en").unwrap()),
            },
            subtitle: None,
            artwork: None,
            complete_identity: true,
            strength: MatchStrength::Identifier,
            provider_priority: 1,
            observation: RawJson::from_value(serde_json::to_value(release).unwrap()),
        })
        .collect::<Vec<_>>();
    let identities = candidates
        .iter()
        .map(|candidate| candidate.identity.clone())
        .collect();
    let mut record = service
        .refresh_metadata(
            actor,
            item.id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(0),
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates,
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"accepted MusicBrainz"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    for field in [MetadataField::Title, MetadataField::Subtitle] {
        record = service
            .update_metadata_authority(
                actor,
                item.id,
                UpdateMetadataAuthorityCommand {
                    expected_revision: record.revision,
                    change: MetadataAuthorityChange::ClearFieldOverride { field },
                },
                &command(),
            )
            .unwrap();
    }
    identities
}

pub(crate) fn automatic_disc_grouping_batch_case(reject: bool) {
    let (root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    for inventory in &items {
        automatic_group_metadata(&service, &actor, inventory, &release);
    }
    // The entries' own package is done, while another package from the same
    // batch is still being imported and looked up, and one is not yet admitted.
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let intake = JobId::new().to_string();
    let own = JobId::new().to_string();
    let sibling = JobId::new().to_string();
    private
        .execute(
            "INSERT INTO intake_sessions VALUES(?1,?2,?3,'accepted','{}')",
            rusqlite::params![intake, actor.user_id.to_string(), collection.id.to_string()],
        )
        .unwrap();
    private
        .execute(
            "INSERT INTO jobs(id,user_id,collection_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
             VALUES(?1,?2,?3,'bulk_intake','queued','queued',0,3,1,0,0,'{}',0)",
            rusqlite::params![intake, actor.user_id.to_string(), collection.id.to_string()],
        )
        .unwrap();
    for (import, item, phase, position, settled) in [
        (&own, Some(items[1].id.to_string()), "published", 0, 1),
        (&sibling, None, "analyzing", 1, 0),
    ] {
        private
            .execute(
                "INSERT INTO imports(id,user_id,revision,collection_id,source_kind,package_name,files,capture_id,representation_id,item_id,candidates,limitations,phase,created_at,updated_at)
                 VALUES(?1,?2,1,?3,'inbox','Disc','[]',?4,?5,?6,'[]','[]',?7,0,0)",
                rusqlite::params![
                    import,
                    actor.user_id.to_string(),
                    collection.id.to_string(),
                    CaptureId::new().to_string(),
                    RepresentationId::new().to_string(),
                    item,
                    phase
                ],
            )
            .unwrap();
        private
            .execute(
                "INSERT INTO guided_ingest_intents(import_id,user_id,plan_token,target_item_id,default_title,enrichment,created_at,updated_at,settled)
                 VALUES(?1,?2,'plan',?3,'Disc','automatic',0,0,?4)",
                rusqlite::params![
                    import,
                    actor.user_id.to_string(),
                    ItemId::new().to_string(),
                    settled
                ],
            )
            .unwrap();
        private
            .execute(
                "INSERT INTO intake_members VALUES(?1,?2,1,?3,'{}')",
                rusqlite::params![intake, position, import],
            )
            .unwrap();
    }
    private
        .execute(
            "INSERT INTO intake_members VALUES(?1,2,1,NULL,'{}')",
            [&intake],
        )
        .unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
    // A package that now waits for the user no longer holds the batch, but the
    // package still waiting to be admitted does.
    private
        .execute(
            "UPDATE guided_ingest_intents SET enrichment_error='Lookup failed' WHERE import_id=?",
            [&sibling],
        )
        .unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
    // Once nothing in the batch is still moving on its own, grouping goes ahead
    // although the batch itself never completes.
    if reject {
        private
            .execute(
                "UPDATE intake_members SET record='{\"error\":\"Rejected\"}' WHERE intake_id=? AND position=2",
                [&intake],
            )
            .unwrap();
    } else {
        private
            .execute("UPDATE jobs SET state='failed' WHERE id=?", [&intake])
            .unwrap();
    }
    service.reconcile_automatic_album_groups().unwrap();
    let album = automatic_group_live(&store, &items);
    assert_eq!(album.len(), 1);
    assert_eq!(album[0].captures.len(), 2);
}

pub(crate) fn automatic_group_select(
    service: &CollectionService,
    actor: &Principal,
    item: &Item,
    candidate: &MetadataCandidateIdentity,
) {
    let record = service.metadata_view(actor, item.id).unwrap();
    service
        .update_metadata_authority(
            actor,
            item.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: candidate.clone(),
                },
            },
            &command(),
        )
        .unwrap();
}
pub(crate) fn automatic_group_live(store: &Store, items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .map(|item| store.item(item.id).unwrap())
        .filter(|item| !item.deleted)
        .collect()
}
pub(crate) fn automatic_group_alternative(
    release: &collector_modules::music::MusicBrainzReleaseObservation,
) -> collector_modules::music::MusicBrainzReleaseObservation {
    let mut other = release.clone();
    other.release_id = "22222222-2222-4222-8222-222222222222".into();
    other.release_group_id = Some("66666666-6666-4666-8666-666666666666".into());
    other.title = "Another possible album".into();
    other
}

// These small preservation/metadata/encoder fixtures intentionally have no AR provider.
// The complete automatic CD workflow has its own independent, supported PCM fixture.
pub(crate) fn disable_automatic_cd_checks(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
) {
    let settings = service.cd_library_settings(actor, collection).unwrap();
    service
        .update_cd_library_settings(
            actor,
            collection,
            collector_app::UpdateCdLibrarySettings {
                opus_import: None,
                expected_revision: settings.revision,
                check_accuraterip_on_ingest: false,
                maximum_offset: settings.maximum_offset,
            },
            &command(),
        )
        .unwrap();
}

pub(crate) fn rebuild_library_summaries(service: &CollectionService) {
    for _ in 0..1000 {
        if !service.rebuild_next_library_entry().unwrap() {
            return;
        }
    }
    panic!("Library summaries did not settle");
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DigitalDiscoveryScenario {
    #[default]
    Normal,
    MisleadingSeed,
    EditionFailure,
    EditionDetailFailure,
    OversizedEdition,
    ManyEditions,
}
pub(crate) fn digital_fixture_release(release: &str, bonus: bool) -> serde_json::Value {
    let id = |n: usize| format!("00000000-0000-4000-8000-{n:012}");
    let mut value = serde_json::json!({"id":release,"title":"Matched album","release-group":{"id":id(80),"title":"Album"},"artist-credit":[{"name":"Matched artist","artist":{"id":id(99),"name":"Matched artist"}}],"media":[{"id":id(98),"position":1,"format":"Digital Media","track-count":2,"tracks":[{"id":id(97),"position":1,"number":"1","title":"Matched first","length":12000,"recording":{"id":id(1),"title":"Matched first","length":12000}},{"id":id(96),"position":2,"number":"2","title":"Matched second","length":12000,"recording":{"id":id(2),"title":"Matched second","length":12000}}]}]});
    if bonus {
        value["media"][0]["track-count"] = serde_json::json!(3);
        value["media"][0]["tracks"].as_array_mut().unwrap().push(serde_json::json!({"id":id(95),"position":3,"number":"3","title":"Bonus track","length":12000,"recording":{"id":id(3),"title":"Bonus track","length":12000}}));
    }
    value
}
pub(crate) struct DigitalMatchingFixtureProvider {
    pub(crate) fail_lookup: std::sync::atomic::AtomicBool,
    pub(crate) partial: bool,
    pub(crate) covers: std::sync::Mutex<Vec<String>>,
    pub(crate) fingerprints: std::sync::Mutex<std::collections::BTreeMap<String, usize>>,
    pub(crate) calls: std::sync::atomic::AtomicUsize,
    pub(crate) musicbrainz_requests:
        std::sync::Mutex<Vec<collector_modules::music::MusicBrainzQuery>>,
    pub(crate) scenario: DigitalDiscoveryScenario,
}
impl StreamingProviderPort for DigitalMatchingFixtureProvider {
    fn acquire_stream(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        use collector_modules::music::*;
        if execution.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let release = "00000000-0000-4000-8000-000000000090";
        let recording = |n: usize| format!("00000000-0000-4000-8000-{n:012}");
        let (body, observation) = if request.provider.0 == COVER_ART_ARCHIVE_PROVIDER_ID {
            let query: CoverArtArchiveQuery = request.query.parse()?;
            let CoverArtArchiveQuery::Listing { release_id } = &query else {
                return Err(Error::Conflict);
            };
            self.covers.lock().unwrap().push(release_id.clone());
            (
                serde_json::json!({"release":format!("https://musicbrainz.org/release/{release_id}"),"images":[]}),
                serde_json::json!({"schema_version":1,"http_status":200,"query":query,"outcome":"no_match","image_count":0,"media_type":null}),
            )
        } else if request.provider.0 == ACOUSTID_PROVIDER_ID {
            let query: AcoustIdQuery = request.query.parse()?;
            query.validate()?;
            if self.fail_lookup.swap(false, Ordering::SeqCst) {
                return Err(Error::Unavailable(
                    "transient fingerprint fixture refusal".into(),
                ));
            }
            // Identity comes from independent known vectors, never request arrival order.
            let n = match Digest::sha256(query.fingerprint.as_bytes()).hex.as_str() {
                "67aa4ec8404218920890087a3b40dd3dc7d878c9665614801bc77f2ef87d48df" => 1,
                "ea75c59f8406db544ce308fdb1d25089af8352429ad5b6c483d1d9325c2172e8" => 2,
                _ => return Err(Error::Invalid("unexpected fingerprint fixture".into())),
            };
            self.fingerprints
                .lock()
                .unwrap()
                .insert(query.fingerprint.clone(), n);
            (
                if self.partial && n == 2 {
                    serde_json::json!({"status":"ok","results":[]})
                } else {
                    serde_json::json!({"status":"ok","results":[{"score":0.99,"recordings":[{"id":recording(n)}]}]})
                },
                serde_json::json!({"schema_version":1,"query":query}),
            )
        } else {
            let query: MusicBrainzQuery = request.query.parse()?;
            self.musicbrainz_requests
                .lock()
                .unwrap()
                .push(query.clone());
            let (body, count) = match &query {
                MusicBrainzQuery::ReleaseGroupReleases {
                    release_group_id,
                    offset,
                    ..
                } => {
                    if self.scenario == DigitalDiscoveryScenario::EditionFailure {
                        return Err(Error::Unavailable("edition fixture refusal".into()));
                    }
                    assert_eq!(release_group_id, &recording(80));
                    assert_eq!(
                        *offset, 0,
                        "do not request another page while this one supplies the detail budget"
                    );
                    let ids: Vec<_> = if self.scenario == DigitalDiscoveryScenario::ManyEditions {
                        [90, 92, 93, 94, 95, 96, 97, 98]
                            .into_iter()
                            .map(recording)
                            .collect()
                    } else if matches!(
                        self.scenario,
                        DigitalDiscoveryScenario::EditionDetailFailure
                            | DigitalDiscoveryScenario::OversizedEdition
                    ) {
                        vec![release.to_owned(), recording(92), recording(93)]
                    } else {
                        vec![release.to_owned()]
                    };
                    let releases: Vec<_> = ids.iter().map(|id| serde_json::json!({"id":id,"title":"Matched album","release-group":{"id":recording(80),"title":"Album"}})).collect();
                    (
                        serde_json::json!({"releases":releases,"release-count":if self.scenario == DigitalDiscoveryScenario::ManyEditions {200} else {ids.len()},"release-offset":0}),
                        ids.len(),
                    )
                }
                MusicBrainzQuery::RecordingReleases { .. }
                    if self.scenario == DigitalDiscoveryScenario::MisleadingSeed
                        && self
                            .musicbrainz_requests
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|query| {
                                matches!(query, MusicBrainzQuery::RecordingReleases { .. })
                            })
                            .count()
                            == 1 =>
                {
                    (
                        serde_json::json!({"releases":[{"id":recording(91),"title":"Wrong seed album"}],"release-count":1,"release-offset":0}),
                        1,
                    )
                }
                MusicBrainzQuery::RecordingReleases { .. } => (
                    serde_json::json!({"releases":[{"id":release,"title":"Matched album"}],"release-count":1,"release-offset":0}),
                    1,
                ),
                MusicBrainzQuery::ReleaseId { release_id, .. }
                    if self.scenario == DigitalDiscoveryScenario::EditionDetailFailure
                        && [recording(92), recording(93)].contains(release_id) =>
                {
                    return Err(Error::Unavailable("edition detail fixture refusal".into()));
                }
                MusicBrainzQuery::ReleaseId { release_id, .. }
                    if self.scenario == DigitalDiscoveryScenario::OversizedEdition
                        && [recording(92), recording(93)].contains(release_id) =>
                {
                    let mut edition = digital_fixture_release(release_id, false);
                    let tracks: Vec<_> = (1..=257).map(|n| serde_json::json!({"id":recording(1000+n),"position":n,"number":n.to_string(),"title":format!("Track {n}"),"length":12000,"recording":{"id":recording(n),"title":format!("Track {n}"),"length":12000}})).collect();
                    edition["media"][0]["track-count"] = serde_json::json!(tracks.len());
                    edition["media"][0]["tracks"] = serde_json::json!(tracks);
                    (edition, 1)
                }
                MusicBrainzQuery::ReleaseId { release_id, .. }
                    if release_id.ends_with("000000000091") =>
                {
                    (
                        serde_json::json!({"id":release_id,"title":"Previous album","media":[]}),
                        1,
                    )
                }
                MusicBrainzQuery::ReleaseId { release_id, .. }
                    if release_id == release
                        || self.scenario == DigitalDiscoveryScenario::ManyEditions
                            && [92, 93, 94, 95, 96, 97, 98]
                                .iter()
                                .any(|n| release_id == &recording(*n)) =>
                {
                    (
                        digital_fixture_release(release_id, release_id == &recording(93)),
                        1,
                    )
                }
                _ => return Err(Error::Invalid("unexpected fixture query".into())),
            };
            (
                body,
                serde_json::json!({"schema_version":2,"http_status":200,"query":query,"outcome":"candidates","release_count":count}),
            )
        };
        let bytes = serde_json::to_vec(&body).unwrap();
        Ok(ProviderStreamResponse {
            media_type: "application/json".into(),
            bytes: ByteLength(bytes.len() as u64),
            digest: Digest::sha256(&bytes),
            parsed_observation: RawJson::from_value(observation),
            reader: Box::new(std::io::Cursor::new(bytes)),
        })
    }
}
pub(crate) fn digital_matching_full_workflow(
    wav: bool,
    manual: bool,
    scenario: DigitalDiscoveryScenario,
) {
    use collector_app::{AcquireMetadataCommand, FindDigitalAlbums, ResolveMetadataCommand};
    use collector_modules::music::*;
    let (root, store, actor, base, collection) = setup();
    let flac = include_bytes!("../fixtures/digital-matching/01.flac");
    let decoded;
    let (first_name, first_bytes) = if wav {
        let flac = encoders::flac().expect("only called when flac is present");
        let output = std::process::Command::new(flac)
            .args(["--decode", "--stdout", "--silent"])
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/digital-matching/01.flac"
            ))
            .output()
            .unwrap();
        assert!(output.status.success());
        decoded = output.stdout;
        ("01.wav", decoded.as_slice())
    } else {
        ("01.flac", flac.as_slice())
    };
    let mp3 = include_bytes!("../fixtures/digital-matching/02.mp3");
    let detail = admit_reviewed_digital_test_package(
        &base,
        &actor,
        collection.id,
        &[first_name, "02.mp3"],
        &[first_bytes, mp3],
    );
    let item = detail.summary.target_item_id.unwrap();
    let saved = store.item(item).unwrap();
    let provider = Arc::new(DigitalMatchingFixtureProvider {
        fail_lookup: true.into(),
        partial: manual,
        covers: Default::default(),
        fingerprints: Default::default(),
        calls: 0.into(),
        musicbrainz_requests: Default::default(),
        scenario,
    });
    let parser = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "MatchingTests/1 (test@example.invalid)",
            "http://127.0.0.1:1",
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    drop(base);
    let cover_parser = Arc::new(
        CoverArtArchiveProvider::with_test_origins(
            "MatchingTests/1 (test@example.invalid)",
            "http://127.0.0.1:1",
            &["http://127.0.0.1:1"],
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let configure = |store: Arc<Store>| {
        CollectionService::new(store, Arc::new(Registry::builtins()))
            .with_streaming_provider(ModuleId(ACOUSTID_PROVIDER_ID.into()), provider.clone())
            .unwrap()
            .with_streaming_provider(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), provider.clone())
            .unwrap()
            .with_streaming_provider(
                ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()),
                provider.clone(),
            )
            .unwrap()
            .with_catalog_parser(
                ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()),
                cover_parser.clone(),
            )
            .unwrap()
            .with_catalog_parser(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), parser.clone())
            .unwrap()
    };
    let service = configure(store.clone());
    let prior = service
        .resolve_metadata(
            &actor,
            item,
            ResolveMetadataCommand {
                lookup: AcquireMetadataCommand::MusicBrainzRelease {
                    release_id: "00000000-0000-4000-8000-000000000091".into(),
                    refresh: false,
                },
                acquire_artwork: false,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, prior).unwrap().state,
        JobState::Completed
    );
    let metadata = service.metadata_view(&actor, item).unwrap();
    let previous = metadata
        .candidates
        .iter()
        .find(|candidate| {
            candidate
                .identity
                .provider_record_id
                .ends_with("000000000091")
        })
        .unwrap()
        .identity
        .clone();
    service
        .update_metadata_authority(
            &actor,
            item,
            collector_app::UpdateMetadataAuthorityCommand {
                expected_revision: metadata.revision,
                change: collector_app::MetadataAuthorityChange::SelectCandidate {
                    candidate: previous,
                },
            },
            &command(),
        )
        .unwrap();
    let context = command();
    let input = FindDigitalAlbums {
        refresh: false,
        extended: false,
        expected_revision: saved.revision,
    };
    let job = service
        .find_digital_albums(&actor, item, input.clone(), &context)
        .unwrap();
    assert_eq!(
        service
            .find_digital_albums(&actor, item, input, &context)
            .unwrap(),
        job
    );
    assert!(matches!(
        service.find_digital_albums(
            &actor,
            item,
            FindDigitalAlbums {
                refresh: false,
                extended: false,
                expected_revision: saved.revision
            },
            &command()
        ),
        Err(Error::Conflict)
    ));
    service.run_next_job("matching-first-step").unwrap();
    let created = service.job(&actor, job).unwrap().created_at;
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = configure(store.clone());
    assert_eq!(service.job(&actor, job).unwrap().created_at, created);
    provider_drain(&service);
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Failed);
    assert!(
        service
            .digital_album_matches(&actor, item, None)
            .unwrap()
            .jobs
            .iter()
            .find(|view| view.job.id == job)
            .unwrap()
            .job
            .retryable
    );
    assert_eq!(service.retry_job(&actor, job, &command()).unwrap(), job);
    provider_drain(&service);
    assert_eq!(service.job(&actor, job).unwrap().created_at, created);
    let status = service.digital_album_matches(&actor, item, None).unwrap();
    let view = status.jobs.iter().find(|v| v.job.id == job).unwrap();
    assert_eq!(view.job.state, JobState::Completed, "{:?}", view.job.error);
    assert!(!view.stale);
    let result: collector_app::DigitalMatchingResult =
        serde_json::from_value(view.result.clone().unwrap()).unwrap();
    let discovery = provider.musicbrainz_requests.lock().unwrap().clone();
    let membership: Vec<_> = discovery
        .iter()
        .filter(|query| matches!(query, MusicBrainzQuery::RecordingReleases { .. }))
        .collect();
    assert_eq!(
        membership.len(),
        if scenario == DigitalDiscoveryScenario::MisleadingSeed {
            2
        } else {
            1
        },
        "a complete candidate must stop per-track album discovery: {discovery:?}"
    );
    assert_eq!(
        discovery
            .iter()
            .filter(|query| matches!(query, MusicBrainzQuery::ReleaseGroupReleases { .. }))
            .count(),
        usize::from(!manual)
    );
    assert_eq!(
        result.edition_error.is_some(),
        matches!(
            scenario,
            DigitalDiscoveryScenario::EditionFailure
                | DigitalDiscoveryScenario::EditionDetailFailure
        ) && !manual
    );
    assert_eq!(
        result.matches.len(),
        if scenario == DigitalDiscoveryScenario::ManyEditions {
            8
        } else {
            1
        }
    );
    if scenario == DigitalDiscoveryScenario::OversizedEdition {
        assert!(result.truncated);
    }
    if scenario == DigitalDiscoveryScenario::EditionDetailFailure {
        assert_eq!(discovery.iter().filter(|query| matches!(query, MusicBrainzQuery::ReleaseId { release_id, .. } if [92,93].iter().any(|n| release_id.ends_with(&format!("{n:012}"))))).count(), 1);
    }
    if scenario == DigitalDiscoveryScenario::ManyEditions {
        assert!(result.truncated && result.can_expand);
        let bonus = result
            .matches
            .iter()
            .find(|candidate| candidate.release.id.ends_with("000000000093"))
            .unwrap();
        assert_eq!(bonus.release_tracks, 3);
        assert_eq!(bonus.mappings.len(), 2);
        assert!(
            service
                .resolve_metadata(
                    &actor,
                    item,
                    ResolveMetadataCommand {
                        lookup: AcquireMetadataCommand::DigitalAlbumChoice {
                            job_id: job,
                            release_id: bonus.release.id.clone(),
                            assignments: None
                        },
                        acquire_artwork: false,
                    },
                    &command()
                )
                .is_err(),
            "release-group membership cannot make a bonus-track edition a complete local album"
        );
    }
    assert_eq!(result.matches[0].mappings.len(), if manual { 1 } else { 2 });
    assert!(!result.matches[0].ambiguous_mapping);
    assert!(result.matches[0].complete_tracklist);
    assert_eq!(
        provider.fingerprints.lock().unwrap().len(),
        2,
        "distinct audio gets distinct lookups"
    );
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()[0]
            .title,
        first_name,
        "discovery cannot apply metadata"
    );
    let assignments = manual.then(|| {
        result
            .tracks
            .iter()
            .map(|t| collector_app::DigitalTrackAssignment {
                key: format!("{}:{}", t.source, t.file),
                medium: 1,
                position: t.source_position,
            })
            .collect::<Vec<_>>()
    });
    if let Some(valid) = &assignments {
        let mut duplicate_slot = valid.clone();
        duplicate_slot[1].position = duplicate_slot[0].position;
        let mut duplicate_file = valid.clone();
        duplicate_file[1].key = duplicate_file[0].key.clone();
        let mut unknown_file = valid.clone();
        unknown_file[1].key = "other-source:file".into();
        let mut unknown_track = valid.clone();
        unknown_track[1].position = 99;
        let mut unknown_medium = valid.clone();
        unknown_medium[1].medium = 2;
        for invalid in [
            None,
            Some(vec![]),
            Some(valid[..1].to_vec()),
            Some(duplicate_slot),
            Some(duplicate_file),
            Some(unknown_file),
            Some(unknown_track),
            Some(unknown_medium),
        ] {
            assert!(
                service
                    .resolve_metadata(
                        &actor,
                        item,
                        ResolveMetadataCommand {
                            lookup: AcquireMetadataCommand::DigitalAlbumChoice {
                                job_id: job,
                                release_id: result.matches[0].release.id.clone(),
                                assignments: invalid,
                            },
                            acquire_artwork: false,
                        },
                        &command()
                    )
                    .is_err(),
                "partial or invalid mapping must not be admitted"
            );
        }
        assert_eq!(
            service
                .recorded_music_track_availability(&actor, item)
                .unwrap()[0]
                .title,
            first_name
        );
    }
    let selection = service
        .resolve_metadata(
            &actor,
            item,
            ResolveMetadataCommand {
                lookup: AcquireMetadataCommand::DigitalAlbumChoice {
                    assignments: assignments.clone(),
                    job_id: job,
                    release_id: result.matches[0].release.id.clone(),
                },
                acquire_artwork: true,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, selection).unwrap().state,
        JobState::Completed,
        "{:?}",
        service.job(&actor, selection).unwrap().error
    );
    assert!(
        service
            .digital_album_matches(&actor, item, None)
            .unwrap()
            .jobs
            .iter()
            .find(|view| view.job.id == job)
            .unwrap()
            .stale
    );
    let covers = provider.covers.lock().unwrap().clone();
    assert!(!covers.is_empty());
    assert!(
        covers
            .iter()
            .all(|id| id == "00000000-0000-4000-8000-000000000090"
                || scenario == DigitalDiscoveryScenario::ManyEditions
                    && [92, 93, 94, 95, 96, 97, 98]
                        .iter()
                        .any(|n| id.ends_with(&format!("{n:012}")))),
        "artwork must follow the newly reviewed release: {covers:?}"
    );
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap()
        .into_iter()
        .filter(|row| row.primary_playback())
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["Matched first", "Matched second"]
    );
    let capture = store.item(item).unwrap().captures[0].clone();
    for (index, expected) in [first_bytes, mp3.as_slice()].into_iter().enumerate() {
        assert_eq!(
            resource_bytes(
                service
                    .representation(&actor, item, capture.representations[0].id, index)
                    .unwrap()
            ),
            expected
        );
    }
    let reused = service
        .find_digital_albums(
            &actor,
            item,
            FindDigitalAlbums {
                refresh: false,
                extended: false,
                expected_revision: saved.revision,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, reused).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        service
            .digital_album_matches(&actor, item, None)
            .unwrap()
            .jobs[0]
            .result
            .as_ref()
            .unwrap()["fingerprints"],
        serde_json::to_value(&result.fingerprints).unwrap()
    );
    let pending_apply = service
        .resolve_metadata(
            &actor,
            item,
            ResolveMetadataCommand {
                lookup: AcquireMetadataCommand::DigitalAlbumChoice {
                    assignments: assignments.clone(),
                    job_id: reused,
                    release_id: result.matches[0].release.id.clone(),
                },
                acquire_artwork: false,
            },
            &command(),
        )
        .unwrap();
    let metadata = service.metadata_view(&actor, item).unwrap();
    let mut overrides = metadata
        .authority
        .domain_overrides
        .as_ref()
        .unwrap()
        .payload
        .parse::<MusicMetadataOverrides>()
        .unwrap();
    overrides.track_overrides[0].album_selected = Some(false);
    let changed = service
        .update_metadata_authority(
            &actor,
            item,
            collector_app::UpdateMetadataAuthorityCommand {
                expected_revision: metadata.revision,
                change: collector_app::MetadataAuthorityChange::SetDomainOverrides {
                    overrides: ModuleData {
                        module: saved.domain.module.clone(),
                        schema_version: saved.domain.schema_version,
                        payload: RawJson::from_value(serde_json::to_value(&overrides).unwrap()),
                    },
                },
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, pending_apply).unwrap().state,
        JobState::Failed,
        "a later selection edit fences queued application"
    );
    overrides.track_overrides[0].album_selected = Some(true);
    service
        .update_metadata_authority(
            &actor,
            item,
            collector_app::UpdateMetadataAuthorityCommand {
                expected_revision: changed.revision,
                change: collector_app::MetadataAuthorityChange::SetDomainOverrides {
                    overrides: ModuleData {
                        module: saved.domain.module.clone(),
                        schema_version: saved.domain.schema_version,
                        payload: RawJson::from_value(serde_json::to_value(&overrides).unwrap()),
                    },
                },
            },
            &command(),
        )
        .unwrap();
    // A later metadata edit invalidates even a complete frozen mapping.
    let stale_discovery = service
        .find_digital_albums(
            &actor,
            item,
            FindDigitalAlbums {
                refresh: false,
                extended: false,
                expected_revision: saved.revision,
            },
            &command(),
        )
        .unwrap();
    let metadata = service.metadata_view(&actor, item).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item,
            collector_app::UpdateMetadataAuthorityCommand {
                expected_revision: metadata.revision,
                change: collector_app::MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Subtitle,
                    value: "A later manual edit".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    assert!(matches!(
        service.resolve_metadata(
            &actor,
            item,
            ResolveMetadataCommand {
                lookup: AcquireMetadataCommand::DigitalAlbumChoice {
                    assignments: assignments.clone(),
                    job_id: reused,
                    release_id: result.matches[0].release.id.clone()
                },
                acquire_artwork: false,
            },
            &command()
        ),
        Err(Error::Conflict)
    ));
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, stale_discovery).unwrap().state,
        JobState::Failed
    );
    assert!(
        service
            .digital_album_matches(&actor, item, None)
            .unwrap()
            .jobs
            .iter()
            .find(|view| view.job.id == stale_discovery)
            .unwrap()
            .stale
    );
    assert!(matches!(
        service.retry_job(&actor, stale_discovery, &command()),
        Err(Error::Conflict)
    ));
    // Cancelling an admitted discovery leaves all previously accepted metadata intact.
    let cancelled = service
        .find_digital_albums(
            &actor,
            item,
            FindDigitalAlbums {
                refresh: false,
                extended: false,
                expected_revision: saved.revision,
            },
            &command(),
        )
        .unwrap();
    service.cancel_job(&actor, cancelled, &command()).unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, cancelled).unwrap().state,
        JobState::Cancelled
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .filter(|row| row.primary_playback())
            .nth(1)
            .unwrap()
            .title,
        "Matched second"
    );
    drop(service);
    drop(store);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()[0]
            .title,
        "Matched first"
    );
}

pub(crate) struct LoseArchiveIdentityOnce {
    pub(crate) archive: PathBuf,
    pub(crate) point: collector_store::PublicationFaultPoint,
    pub(crate) lost: AtomicBool,
}
impl collector_store::PublicationFaultInjector for LoseArchiveIdentityOnce {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point && !self.lost.swap(true, Ordering::SeqCst) {
            std::fs::rename(
                self.archive.join(".archive-identity"),
                self.archive.join("fixture-disconnected-identity"),
            )
            .unwrap();
        }
        // The real storage guard must detect the loss; this hook returns success.
        Ok(())
    }
}
pub(crate) fn junk_libs_audio_for_export_test(bytes: Vec<u8>) -> junk_libs_audio::FileAudioInfo {
    junk_libs_audio::inspect_file_audio(
        junk_libs_audio::ByteSource::new(
            std::io::Cursor::new(bytes),
            junk_libs_audio::MediaHint::new(None, Some("flac"), None),
        ),
        &mut || Ok(()),
    )
    .unwrap()
}

pub(crate) fn preserved_file_analysis_retry(corrupt: bool, prepare: bool) {
    let (root, store, actor, service, collection) = setup();
    let clean_wav = include_bytes!("../fixtures/digital-audio/03.wav");
    let mut wav = clean_wav.to_vec();
    wav.extend(b"ID3\xffuninterpreted trailer\xff");
    let bytes: &[u8] = if prepare {
        &wav
    } else {
        include_bytes!("../fixtures/digital-audio/embedded.flac")
    };
    let source_name = if prepare { "track.wav" } else { "track.flac" };
    let converter = prepare.then(|| {
        let tool = collector_providers::ConfiguredEncoder::probe(
            collector_providers::EncoderKind::Flac,
            encoders::flac().expect("only called when flac is present"),
        )
        .unwrap();
        Arc::new(collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap())
    });
    let service = match &converter {
        Some(converter) => service.with_audio_converter(converter.clone()),
        None => service,
    };
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Retried purchase".into(),
                    },
                    files: vec![
                        UploadFile {
                            name: "receipt.txt".into(),
                            bytes: ByteLength(7),
                            sha256: None,
                            visibility: Some(Visibility::Curators),
                        },
                        UploadFile {
                            name: source_name.into(),
                            bytes: ByteLength(bytes.len() as u64),
                            sha256: None,
                            visibility: Some(Visibility::Shared),
                        },
                    ],
                }],
            },
        )
        .unwrap();
    let accepted = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: prepare,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let id = accepted.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, b"receipt")
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, bytes)
        .unwrap();
    // Model an old decoder's terminal failure with its actual durable Job, then
    // let the ordinary workflow preserve the originals before upgrading/retrying.
    let old = store.claim_job("old-decoder", 30).unwrap().unwrap();
    assert_eq!(old.kind, "import_analysis");
    store
        .fail_job(
            old.id,
            &old.claim_token,
            "old decoder compatibility failure",
        )
        .unwrap();
    service.resume_guided_ingests().unwrap();
    for _ in 0..8 {
        if !service.run_next_job("preserve-failed-analysis").unwrap() {
            break;
        }
    }
    let failed = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(failed.import.phase, ImportPhase::Published);
    assert!(
        failed
            .steps
            .iter()
            .any(|s| s.step == "identification" && s.retryable)
    );
    let item_id = failed.summary.target_item_id.unwrap();
    let review = service.metadata_review(&actor, item_id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item_id,
            UpdateMetadataAuthorityCommand {
                expected_revision: review.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "My accepted album".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    let before = store.item(item_id).unwrap();
    let capture = store.capture(failed.summary.capture_id).unwrap();
    let representation = capture.representations[0].clone();
    if corrupt {
        let path = files_named(&root.path().join("archive"), source_name)
            .pop()
            .unwrap();
        let mut changed = bytes.to_vec();
        *changed.last_mut().unwrap() ^= 1;
        std::fs::write(path, changed).unwrap();
    }
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let service = match &converter {
        Some(converter) => service.with_audio_converter(converter.clone()),
        None => service,
    };
    if prepare {
        let intent = store.guided_ingest_intent(id).unwrap().unwrap();
        assert!(intent.preparation_error.is_some());
        assert!(intent.preparation_batch_id.is_none());
        // The summary says the extra format failed, not that it was made.
        assert_eq!(
            service
                .ingest_detail(&actor, id)
                .unwrap()
                .summary
                .preparation,
            Some(collector_app::IngestStepState::Failed)
        );
    }
    let retry = command();
    for _ in 0..2 {
        service
            .retry_ingest(
                &actor,
                id,
                collector_app::RetryIngestCommand {
                    job_id: Some(old.id),
                },
                &retry,
            )
            .unwrap();
    }
    service.resume_guided_ingests().unwrap();
    if prepare {
        let intent = store.guided_ingest_intent(id).unwrap().unwrap();
        assert!(intent.preparation_error.is_none());
        assert!(
            intent.preparation_batch_id.is_none(),
            "preparation preceded identification"
        );
    }
    assert!(service.run_next_job("retry-preserved-analysis").unwrap());
    for _ in 0..16 {
        // The server's periodic coordinator settles imports after child track
        // Jobs, which deliberately do not own the whole ingest request.
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("finish-retried-workflow").unwrap() {
            break;
        }
    }
    service.resume_guided_ingests().unwrap();
    let detail = service.ingest_detail(&actor, id).unwrap();
    if corrupt {
        assert!(
            detail
                .steps
                .iter()
                .any(|s| s.step == "identification"
                    && s.state == collector_app::IngestStepState::Failed),
            "{detail:?}"
        );
        assert!(
            service
                .recorded_music_track_availability(&actor, item_id)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.capture(capture.id).unwrap().representations.len(), 1);
        return;
    }
    assert!(
        detail
            .steps
            .iter()
            .any(|s| s.step == "identification"
                && s.state == collector_app::IngestStepState::Succeeded),
        "{detail:?}"
    );
    assert_eq!(
        store.job_record(old.id, actor.user_id).unwrap().attempt,
        old.attempt + 1
    );
    assert_eq!(
        store.item(item_id).unwrap().captures.len(),
        before.captures.len()
    );
    let after = store.capture(capture.id).unwrap();
    assert_eq!(after.representations.len(), if prepare { 2 } else { 1 });
    // Made only once the copy exists; nothing said when none was asked for.
    assert_eq!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .summary
            .preparation,
        prepare.then_some(collector_app::IngestStepState::Succeeded)
    );
    assert_eq!(
        serde_json::to_value(&after.representations[0].files).unwrap(),
        serde_json::to_value(&representation.files).unwrap()
    );
    let rows = service
        .recorded_music_track_availability(&actor, item_id)
        .unwrap()
        .into_iter()
        .filter(|row| row.primary_playback())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    // Availability describes the playable prepared FLAC. The exact WAV master
    // is checked separately through its preserved file record and download.
    assert_eq!(rows[0].audio_format.as_ref().unwrap().codec, "flac");
    assert!(matches!(
        rows[0].state,
        collector_app::MusicTrackAvailabilityState::Available { .. }
    ));
    if prepare {
        assert_eq!(detail.import.limitations.len(), 1);
        let collector_app::MusicTrackAvailabilityState::Available {
            representation_id,
            file_index,
            ..
        } = &rows[0].state
        else {
            unreachable!()
        };
        let encoded = resource_bytes(
            service
                .representation(&actor, item_id, *representation_id, *file_index)
                .unwrap(),
        );
        let mut source =
            junk_libs_pcm::WavReader::open(std::io::Cursor::new(clean_wav), &mut || Ok(()))
                .unwrap();
        junk_libs_pcm::validate_flac(
            &[(0, 96000)],
            &mut source,
            &mut std::io::Cursor::new(encoded),
            96000,
            &mut || Ok(()),
        )
        .unwrap();
    }
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    assert_eq!(
        service.item_presented(&actor, item_id).unwrap().title,
        "My accepted album"
    );
    assert_eq!(
        resource_bytes(
            service
                .representation(&actor, item_id, representation.id, 0)
                .unwrap()
        ),
        b"receipt"
    );
    let mut original = service
        .representation(&actor, item_id, representation.id, 1)
        .unwrap();
    let mut downloaded = Vec::new();
    original.reader.read_to_end(&mut downloaded).unwrap();
    assert_eq!(downloaded, bytes);
    if !prepare {
        assert!(
            service
                .metadata_view(&actor, item_id)
                .unwrap()
                .display
                .artwork
                .is_some()
        );
    }
    store.reindex().unwrap();
    assert_eq!(
        service.item_presented(&actor, item_id).unwrap().title,
        "My accepted album"
    );
    let reindexed = service
        .recorded_music_track_availability(&actor, item_id)
        .unwrap();
    if prepare {
        assert_eq!(
            service
                .ingest_detail(&actor, id)
                .unwrap()
                .import
                .limitations
                .len(),
            1
        );
    }
    assert!(matches!(
        reindexed[0].state,
        collector_app::MusicTrackAvailabilityState::Available { file_index, .. }
            if file_index == if prepare { 0 } else { 1 }
    ));
    assert!(
        detail
            .attempts
            .iter()
            .any(|a| a.job_id == old.id && a.state == JobState::Failed)
    );
}
pub(crate) fn digital_multiple_album_fixture(cancel_first: bool) {
    use collector_app::{FindDigitalAlbums, JobSettings, UpdateWorkerSettings};
    use collector_modules::music::*;
    let clock = Arc::new(TestClock::new(1_700_000_000));
    let (root, store, actor, base, collection) = setup_with_clock(Some(clock.clone()));
    let mut items = Vec::new();
    for _ in 0..3 {
        items.push(
            admit_reviewed_digital_test_package(
                &base,
                &actor,
                collection.id,
                &["01.flac", "02.mp3"],
                &[
                    include_bytes!("../fixtures/digital-matching/01.flac"),
                    include_bytes!("../fixtures/digital-matching/02.mp3"),
                ],
            )
            .summary
            .target_item_id
            .unwrap(),
        );
    }
    assert_eq!(
        items
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    let provider = Arc::new(DigitalMatchingFixtureProvider {
        fail_lookup: false.into(),
        partial: false,
        covers: Default::default(),
        fingerprints: Default::default(),
        calls: 0.into(),
        musicbrainz_requests: Default::default(),
        scenario: DigitalDiscoveryScenario::Normal,
    });
    let configure = |store: Arc<Store>| {
        CollectionService::new(store, Arc::new(Registry::builtins()))
            .with_streaming_provider(ModuleId(ACOUSTID_PROVIDER_ID.into()), provider.clone())
            .unwrap()
            .with_streaming_provider(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), provider.clone())
            .unwrap()
    };
    provider_drain(&base);
    drop(base);
    let service = configure(store.clone());
    let settings = service.worker_settings(&actor).unwrap();
    service
        .update_worker_settings(
            &actor,
            UpdateWorkerSettings {
                expected_revision: settings.revision,
                jobs: JobSettings {
                    processing_workers: 1,
                    copy_workers: 1,
                },
            },
            &command(),
        )
        .unwrap();
    let jobs: Vec<_> = items
        .iter()
        .map(|item| {
            let job = service
                .find_digital_albums(
                    &actor,
                    *item,
                    FindDigitalAlbums {
                        refresh: false,
                        expected_revision: store.item(*item).unwrap().revision,
                        extended: false,
                    },
                    &command(),
                )
                .unwrap();
            clock.advance(1);
            job
        })
        .collect();
    for _ in 0..3 {
        assert!(service.run_next_job("multiple-albums").unwrap());
    }
    for job in &jobs {
        assert_eq!(service.job(&actor, *job).unwrap().state, JobState::Queued);
    }
    let settings = service.worker_settings(&actor).unwrap();
    service
        .update_worker_settings(
            &actor,
            UpdateWorkerSettings {
                expected_revision: settings.revision,
                jobs: JobSettings {
                    processing_workers: 4,
                    copy_workers: 1,
                },
            },
            &command(),
        )
        .unwrap();
    // Two real track computations can occupy separate worker slots simultaneously.
    let a = store.claim_job("multiple-albums", 30).unwrap().unwrap();
    let b = store.claim_job("multiple-albums", 30).unwrap().unwrap();
    assert_eq!(
        (&*a.kind, &*b.kind),
        ("processing_operation", "processing_operation")
    );
    assert_ne!(a.id, b.id);
    if cancel_first {
        service.cancel_job(&actor, jobs[0], &command()).unwrap();
    }
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock.clone(),
        )
        .unwrap(),
    );
    let service = configure(store.clone());
    for _ in 0..256 {
        if !service.run_next_job("multiple-albums-restarted").unwrap() {
            break;
        }
    }
    for (index, (item, job)) in items.iter().zip(&jobs).enumerate() {
        let view = service.job(&actor, *job).unwrap();
        if cancel_first && index == 0 {
            assert_eq!(view.state, JobState::Cancelled);
            continue;
        }
        assert_eq!(view.state, JobState::Completed, "{:?}", view.error);
        let status = service.digital_album_matches(&actor, *item, None).unwrap();
        let result = status.jobs[0].result.as_ref().unwrap();
        assert_eq!(
            result["matches"][0]["mappings"].as_array().unwrap().len(),
            2
        );
        let revision = status.jobs[0].result_revision.as_deref().unwrap();
        let unchanged = service
            .digital_album_matches(&actor, *item, Some(revision))
            .unwrap();
        assert!(unchanged.jobs[0].result.is_none());
        assert_eq!(unchanged.jobs[0].result_revision.as_deref(), Some(revision));
    }
    if !cancel_first {
        let before = provider.calls.load(Ordering::SeqCst);
        clock.advance(1);
        let fresh = service
            .find_digital_albums(
                &actor,
                items[0],
                FindDigitalAlbums {
                    expected_revision: store.item(items[0]).unwrap().revision,
                    extended: false,
                    refresh: true,
                },
                &command(),
            )
            .unwrap();
        for _ in 0..128 {
            if !service.run_next_job("explicit-refresh").unwrap() {
                break;
            }
        }
        assert_eq!(
            service.job(&actor, fresh).unwrap().state,
            JobState::Completed
        );
        assert!(
            provider.calls.load(Ordering::SeqCst) > before,
            "explicit refresh must bypass the persisted provider cache"
        );
    }
    assert_eq!(
        provider.fingerprints.lock().unwrap().len(),
        2,
        "byte-identical files retain recognition identity across albums"
    );
}

pub(crate) struct GatedIndependentProvider {
    pub(crate) entered: std::sync::mpsc::Sender<String>,
    pub(crate) release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
impl StreamingProviderPort for GatedIndependentProvider {
    fn acquire_stream(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        self.entered.send(request.provider.0.clone()).unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| Error::Unavailable("provider concurrency fixture timed out".into()))?;
        FixtureStreamingProvider {
            calls: Arc::new(0.into()),
            bytes: b"independent fixture response".to_vec(),
        }
        .acquire_stream(request, execution)
    }
}

pub(crate) struct BusyOnceProvider(pub(crate) AtomicBool);
impl StreamingProviderPort for BusyOnceProvider {
    fn acquire_stream(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        if self.0.swap(false, Ordering::SeqCst) {
            return Err(Error::CatalogBusy);
        }
        FixtureStreamingProvider {
            calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            bytes: b"resumed provider response".to_vec(),
        }
        .acquire_stream(request, execution)
    }
}

pub(crate) fn float_wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 4) as u32;
    let mut float = b"RIFF".to_vec();
    float.extend((36 + data).to_le_bytes());
    float.extend(b"WAVEfmt \x10\0\0\0\x03\0\x01\0");
    float.extend(48_000u32.to_le_bytes());
    float.extend(192_000u32.to_le_bytes());
    float.extend(b"\x04\0\x20\0data");
    float.extend(data.to_le_bytes());
    for sample in samples {
        float.extend(sample.to_le_bytes());
    }
    float
}

pub(crate) struct ArchiveCheckOverdueOnce {
    pub(crate) point: collector_store::PublicationFaultPoint,
    pub(crate) failed: AtomicBool,
}

impl collector_store::PublicationFaultInjector for ArchiveCheckOverdueOnce {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == self.point && !self.failed.swap(true, Ordering::SeqCst) {
            Err(Error::ArchiveCheckOverdue)
        } else {
            Ok(())
        }
    }
}

pub(crate) fn payload_of_id(
    root: &tempfile::TempDir,
    id: RepresentationId,
) -> Option<std::path::PathBuf> {
    walkdir_find(&root.path().join("archive"), &id.to_string())
}

/// Find a payload folder by representation id.
pub(crate) fn walkdir_find(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == name)
                && path.parent().is_some_and(|p| p.ends_with("payload"))
            {
                return Some(path);
            }
            if let Some(found) = walkdir_find(&path, name) {
                return Some(found);
            }
        }
    }
    None
}

/// Import one browser package into a games collection and identify it.
pub(crate) fn import_identified_game(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    name: &str,
    files: &[(&str, &[u8])],
) -> ItemId {
    let plan = service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: name.into(),
                    },
                    files: files
                        .iter()
                        .map(|(file, bytes)| UploadFile {
                            visibility: Default::default(),
                            name: (*file).into(),
                            bytes: ByteLength(bytes.len() as u64),
                            sha256: None,
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let accepted = service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import_id = accepted.imports[0].import_id;
    for (index, (_, bytes)) in files.iter().enumerate() {
        service
            .stage_provisional_import_chunk(actor, import_id, index, 0, bytes)
            .unwrap();
    }
    provider_drain(service);
    let detail = service.ingest_detail(actor, import_id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    let item = detail.summary.target_item_id.unwrap();
    service
        .identify_game_entry(actor, item, &command())
        .unwrap();
    provider_drain(service);
    item
}

/// Whether a permanent deletion of this entry is saved, part way.
pub(crate) fn deletion_saved(root: &tempfile::TempDir, item: ItemId) -> bool {
    rusqlite::Connection::open(root.path().join("state/private.sqlite"))
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM item_purge_runs WHERE item_id=?)",
            [item.to_string()],
            |row| row.get(0),
        )
        .unwrap()
}

/// Runs queued work and guided import steps until nothing is left, then
/// builds every pending library summary.
pub(crate) fn drain_imports_and_library(service: &CollectionService) {
    for _ in 0..400 {
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("review-reasons").unwrap() {
            break;
        }
    }
    service.resume_guided_ingests().unwrap();
    while service.rebuild_next_library_entry().unwrap() {}
}

/// A folder to import: its name and its files with their bytes.
pub(crate) type Folder<'a> = (&'a str, &'a [(&'a str, &'a [u8])]);

/// Import folders through a batch import: as one album group (the importer's
/// own "these look like discs of one album" suggestion) or each separately.
pub(crate) fn import_folders(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    collection: CollectionId,
    folders: &[Folder<'_>],
    grouped: bool,
) -> (JobId, Vec<ItemId>, Vec<ImportId>) {
    import_folders_titled(service, store, actor, collection, folders, grouped, None)
}

pub(crate) fn import_folders_titled(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    collection: CollectionId,
    folders: &[Folder<'_>],
    grouped: bool,
    title: Option<&str>,
) -> (JobId, Vec<ItemId>, Vec<ImportId>) {
    use collector_app::{
        AppendIntake, CreateIntake, IntakeDestination, IntakePackage, StartIntake,
    };
    let session = service
        .create_intake(
            actor,
            CreateIntake {
                collection_id: collection,
                expected_packages: folders.len() as u32,
                expected_files: folders.iter().map(|(_, files)| files.len() as u32).sum(),
                automatic_metadata: false,
                analysis: Default::default(),
                prepare_music: false,
                audio_preparation: None,
                reviewed_opus_import: None,
            },
            &command(),
        )
        .unwrap();
    let packages = folders
        .iter()
        .map(|(name, files)| IntakePackage {
            package: IngestPackageSelection {
                album_tracks: None,
                purchase: None,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: (*name).into(),
                },
                files: files
                    .iter()
                    .map(|(file, bytes)| UploadFile {
                        visibility: Default::default(),
                        name: (*file).into(),
                        bytes: ByteLength(bytes.len() as u64),
                        sha256: None,
                    })
                    .collect(),
                anchor_file_index: None,
            },
            destination: if grouped {
                IntakeDestination::AlbumGroup {
                    key: "night songs".into(),
                    title: title.map(String::from),
                    copy_key: "Copy 1".into(),
                }
            } else {
                IntakeDestination::Separate
            },
        })
        .collect::<Vec<_>>();
    let session = service
        .append_intake_with_preflight(
            actor,
            session.id,
            AppendIntake {
                expected_revision: session.revision,
                packages,
            },
            &command(),
            |_| Ok(()),
        )
        .unwrap();
    service
        .start_intake(
            actor,
            session.id,
            StartIntake {
                expected_revision: session.revision,
            },
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("bulk-intake-admission").unwrap());
    service.resume_guided_ingests().unwrap();
    let members = service.intake_members(actor, session.id, None, 64).unwrap();
    let imports = members
        .items
        .iter()
        .map(|member| member.import_id.unwrap())
        .collect::<Vec<_>>();
    for (import, (_, files)) in imports.iter().zip(folders) {
        for (index, (_, bytes)) in files.iter().enumerate() {
            service
                .stage_provisional_import_chunk(actor, *import, index, 0, bytes)
                .unwrap();
        }
    }
    drain_imports_and_library(service);
    let mut items = imports
        .iter()
        .map(|import| {
            store
                .guided_ingest_intent(*import)
                .unwrap()
                .unwrap()
                .target_item_id
        })
        .collect::<Vec<_>>();
    items.dedup();
    (session.id, items, imports)
}

pub(crate) const WAV: &[u8] = include_bytes!("../fixtures/digital-audio/03.wav");

pub(crate) fn review_counts_query(
    collection: CollectionId,
    intake: Option<JobId>,
) -> collector_app::ReviewCountsQuery {
    collector_app::ReviewCountsQuery {
        collection_id: Some(collection),
        intake_id: intake,
        ..Default::default()
    }
}

pub(crate) fn review_query(collection: CollectionId) -> collector_app::MetadataCareQuery {
    collector_app::MetadataCareQuery {
        collection_id: Some(collection),
        search: String::new(),
        reason: None,
        level: None,
        needs_attention: true,
        setup_system: None,
        intake_id: None,
        include_polish: false,
        module: None,
        item_id: None,
        cursor: None,
        limit: None,
    }
}

/// The Review row of an entry and its own review say the same things.
pub(crate) fn assert_views_agree(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    item: ItemId,
) {
    let row = service
        .metadata_care(
            actor,
            collector_app::MetadataCareQuery {
                needs_attention: false,
                ..review_query(collection)
            },
        )
        .unwrap()
        .items
        .into_iter()
        .find(|row| row.id == item)
        .expect("the entry is listed");
    let own = service.metadata_review(actor, item).unwrap().review_reasons;
    let words = |reasons: &[collector_app::ReviewReasonView]| {
        reasons
            .iter()
            .map(|reason| {
                (
                    reason.code,
                    reason.sentence.clone(),
                    reason.ways_out.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(words(&row.reasons), words(&own), "row and entry disagree");
    // Review's reason filter finds the entry under each reason it carries,
    // and under no other reason its type offers.
    for option in service
        .review_reason_options(actor, Some(collection))
        .unwrap()
        .into_iter()
        .flat_map(|group| group.reasons)
    {
        let listed = service
            .metadata_care(
                actor,
                collector_app::MetadataCareQuery {
                    needs_attention: false,
                    reason: Some(option.code),
                    ..review_query(collection)
                },
            )
            .unwrap()
            .items
            .iter()
            .any(|row| row.id == item);
        assert_eq!(
            listed,
            own.iter().any(|reason| reason.code == option.code),
            "the {:?} filter disagrees with the entry",
            option.code
        );
    }
}

pub(crate) fn typed_title(store: &Store, collection: CollectionId, item: ItemId) -> Option<String> {
    store
        .metadata_authority(collection, item)
        .unwrap()
        .and_then(|record| {
            record
                .authority
                .field_overrides
                .into_iter()
                .find(|field| field.field == MetadataField::Title)
                .map(|field| field.value)
        })
}

/// One folder imported the guided way with the given analysis policy:
/// returns the import and its entry.
pub(crate) fn guided_folder_import(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    name: &str,
    files: &[(&str, &[u8])],
    (analysis, enrichment): (collector_app::IngestAnalysisPolicy, IngestEnrichmentPolicy),
    destination: Option<collector_app::IngestDestination>,
) -> (ImportId, ItemId) {
    let plan = service
        .plan_ingest(
            actor,
            PlanIngestCommand {
                collection_id: collection,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: name.into(),
                    },
                    files: files
                        .iter()
                        .map(|(name, bytes)| UploadFile {
                            name: (*name).into(),
                            bytes: ByteLength(bytes.len() as u64),
                            sha256: None,
                            visibility: None,
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let id = service
        .start_ingest(
            actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis,
                enrichment,
                prepare_music: false,
                audio_preparation: None,
                destination,
            },
            &command(),
        )
        .unwrap()
        .imports[0]
        .import_id;
    for (index, (_, bytes)) in files.iter().enumerate() {
        service
            .stage_provisional_import_chunk(actor, id, index, 0, bytes)
            .unwrap();
    }
    drain_imports_and_library(service);
    let item = service
        .ingest_detail(actor, id)
        .unwrap()
        .summary
        .target_item_id
        .expect("the import made its entry");
    (id, item)
}

/// A games collection whose Game Boy catalog lists one game, "Known Game",
/// whose only file holds the bytes `data`. A Game Gear catalog is available
/// to load but not loaded.
pub(crate) fn game_catalog_setup() -> (
    tempfile::TempDir,
    Arc<Store>,
    Principal,
    CollectionService,
    Collection,
) {
    let root = tempfile::tempdir().unwrap();
    let dat_path = root.path().join("games.dat");
    std::fs::write(
        &dat_path,
        r#"<datafile><header><name>Nintendo - Game Boy</name><version>1</version></header><game name="Known Game"><rom name="game.gb" size="4" sha1="a17c9aaa61e80a1bf71d0d850af4e5baa9800bbd"/></game></datafile>"#,
    )
    .unwrap();
    let gg_path = root.path().join("gg.dat");
    std::fs::write(
        &gg_path,
        r#"<datafile><header><name>Sega - Game Gear</name><version>1</version></header><game name="Known Game Gear Game"><rom name="thing.gg" size="4" sha1="76272dc4faf660733711f58c736830d27159fb55"/></game></datafile>"#,
    )
    .unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = store
        .create_user("game-owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let provider = Arc::new(
        LocalDatProvider::new(std::collections::BTreeMap::from([
            (
                "gb".into(),
                LocalDatSource {
                    path: dat_path,
                    system: "gb".into(),
                    catalog: "No-Intro".into(),
                    byte_domain: "org.junk.game.raw-bytes".into(),
                    byte_domain_version: 1,
                },
            ),
            (
                "gg".into(),
                LocalDatSource {
                    path: gg_path,
                    system: "gg".into(),
                    catalog: "No-Intro".into(),
                    byte_domain: "org.junk.game.raw-bytes".into(),
                    byte_domain_version: 1,
                },
            ),
        ]))
        .unwrap(),
    );
    let provider_id = ModuleId(LOCAL_DAT_PROVIDER_ID.into());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(provider_id.clone(), provider.clone())
        .unwrap()
        .with_catalog_parser(provider_id, provider)
        .unwrap();
    let collection = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    load_game_catalog(&service, &actor, collection.id, "gb");
    (root, store, actor, service, collection)
}

pub(crate) fn load_game_catalog(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    source: &str,
) {
    let job = service
        .import_catalog_snapshot(
            actor,
            ImportCatalogSnapshotCommand {
                collection_id: collection,
                provider: ModuleId(LOCAL_DAT_PROVIDER_ID.into()),
                source: source.into(),
            },
            &command(),
        )
        .unwrap();
    provider_drain(service);
    service
        .activate_catalog_snapshot(actor, collection, SnapshotId(job.0), &command())
        .unwrap();
}

/// The entry's reason with this code, if it has one.
pub(crate) fn reason_on(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
    code: collector_modules::review::ReviewReason,
) -> Option<collector_app::ReviewReasonView> {
    service
        .metadata_review(actor, item)
        .unwrap()
        .review_reasons
        .into_iter()
        .find(|reason| reason.code == code)
}

pub(crate) fn ways(
    reason: &collector_app::ReviewReasonView,
) -> Vec<collector_modules::review::ReviewAction> {
    reason.ways_out.iter().map(|way| way.action).collect()
}

/// Library's album playback words for the entry and the issue behind them;
/// Library and Review must say the same thing.
pub(crate) fn library_playback_agrees(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
    reason: &collector_app::ReviewReasonView,
) -> collector_app::AlbumPlaybackIssue {
    match service.item_presented(actor, item).unwrap().album_playback {
        Some(collector_app::AlbumPlaybackReadiness::NeedsAttention {
            issue, sentence, ..
        }) => {
            assert_eq!(sentence, reason.sentence, "Library and Review disagree");
            issue
        }
        other => panic!("Library shows {other:?}"),
    }
}

pub(crate) fn plays_as_a_whole(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
) -> bool {
    service.item_presented(actor, item).unwrap().album_playback
        == Some(collector_app::AlbumPlaybackReadiness::Ready)
}

/// An entry the person made, with one CD import reviewed into it per
/// variant; returns it with each CD's original and disc ID.
pub(crate) fn cd_entry(
    service: &CollectionService,
    store: &Store,
    actor: &Principal,
    collection: CollectionId,
    variants: &[u8],
) -> (ItemId, Vec<(RepresentationId, String)>) {
    let mut inventory = item(collection);
    inventory.title = "Boxed set".into();
    inventory.wishlist = false;
    let saved = save_inventory(service, actor, inventory, Revision(0)).unwrap();
    for variant in variants {
        let revision = store.item(saved.id).unwrap().revision;
        derivative_import_into(
            service,
            actor,
            collection,
            *variant,
            6 + usize::from(*variant),
            true,
            Some((saved.id, revision)),
        );
    }
    drain_imports_and_library(service);
    let discs = service
        .music_album_coverage(actor, saved.id)
        .unwrap()
        .sources
        .into_iter()
        .map(|source| {
            (
                source.source_representation_id,
                source.recorded_disc_id.unwrap(),
            )
        })
        .collect();
    (saved.id, discs)
}

pub(crate) const BOXED_RELEASE: &str = "33333333-3333-4333-8333-333333333333";

/// A release with one medium per entry, each listing the disc IDs given and
/// two tracks, the same as each fixture CD.
pub(crate) fn boxed_release(
    media: &[&[&str]],
    version: &str,
) -> collector_modules::music::MusicBrainzReleaseObservation {
    let media = media
        .iter()
        .enumerate()
        .map(
            |(index, ids)| collector_modules::music::MusicBrainzMediumObservation {
                position: index as u16 + 1,
                disc_ids: ids.iter().map(|id| (*id).into()).collect(),
                tracks: [1, 2]
                    .map(
                        |position| collector_modules::music::MusicBrainzTrackObservation {
                            position,
                            title: format!("Track {position}"),
                            length_ms: None,
                        },
                    )
                    .into(),
            },
        )
        .collect::<Vec<_>>();
    collector_modules::music::MusicBrainzReleaseObservation {
        release_id: BOXED_RELEASE.into(),
        release_group_id: Some("44444444-4444-4444-8444-444444444444".into()),
        title: format!("Boxed set {version}"),
        disambiguation: None,
        language: Some("en".into()),
        script: None,
        artist_credit: Some("Ensemble".into()),
        artist_ids: vec![],
        disc_ids: media
            .iter()
            .flat_map(|medium| medium.disc_ids.clone())
            .collect(),
        media,
    }
}

/// A lookup finds the release and the person chooses it.
pub(crate) fn choose_release(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
    release: &collector_modules::music::MusicBrainzReleaseObservation,
) {
    let identity = MetadataCandidateIdentity {
        provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
        provider_record_id: release.release_id.clone(),
        provider_record_version: Some(Digest::sha256(&serde_json::to_vec(release).unwrap()).hex),
    };
    service
        .refresh_metadata(
            actor,
            item,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: service.metadata_view(actor, item).unwrap().revision,
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![MetadataCandidateObservation {
                        identity: identity.clone(),
                        title: MetadataText {
                            value: release.title.clone(),
                            language: Some(LanguageTag::new("en").unwrap()),
                        },
                        subtitle: None,
                        artwork: None,
                        complete_identity: true,
                        strength: MatchStrength::Identifier,
                        provider_priority: 1,
                        observation: RawJson::from_value(serde_json::to_value(release).unwrap()),
                    }],
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"MusicBrainz lookup"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    let record = service.metadata_view(actor, item).unwrap();
    service
        .update_metadata_authority(
            actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: identity,
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(service);
}

/// "Choose the disc": the person says which disc of the release each CD is.
pub(crate) fn place_discs(
    service: &CollectionService,
    actor: &Principal,
    item: ItemId,
    discs: &[(RepresentationId, u16)],
) {
    let record = service.metadata_view(actor, item).unwrap();
    service
        .update_metadata_authority(
            actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SetDomainOverrides {
                    overrides: ModuleData {
                        module: ModuleId("org.junk.music".into()),
                        schema_version: 1,
                        payload: RawJson::from_value(serde_json::json!({
                            "disc_assignments": discs
                                .iter()
                                .map(|(source, medium)| serde_json::json!({
                                    "source_representation_id": source,
                                    "release_id": BOXED_RELEASE,
                                    "medium_position": medium,
                                }))
                                .collect::<Vec<_>>()
                        })),
                    },
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(service);
}

/// Checks a disc-match reason on a one-CD entry, then places the disc as
/// the way out and checks the reason is gone.
pub(crate) fn disc_match_reason_clears_when_placed(
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    item: ItemId,
    source: RepresentationId,
    expected: collector_app::MusicDiscMatchState,
    medium: u16,
) {
    use collector_modules::review::actions;
    assert_eq!(
        service.music_album_coverage(actor, item).unwrap().sources[0].match_state,
        expected
    );
    let reason = reason_on(
        service,
        actor,
        item,
        collector_modules::music::DISC_MATCH_ISSUE,
    )
    .unwrap_or_else(|| panic!("{expected:?} is a reason"));
    assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
    assert_eq!(ways(&reason), [actions::CHOOSE_MATCH, actions::EDIT_TRACKS]);
    assert_views_agree(service, actor, collection, item);
    place_discs(service, actor, item, &[(source, medium)]);
    assert_eq!(
        service.music_album_coverage(actor, item).unwrap().sources[0].match_state,
        collector_app::MusicDiscMatchState::CuratorAssigned
    );
    assert!(
        reason_on(
            service,
            actor,
            item,
            collector_modules::music::DISC_MATCH_ISSUE
        )
        .is_none()
    );
}

/// Fails at each listed point once, in order: the first entry on the first
/// save, the next on the save after it.
pub(crate) struct FailInOrder(
    pub(crate) std::sync::Mutex<std::collections::VecDeque<collector_store::PublicationFaultPoint>>,
);

impl collector_store::PublicationFaultInjector for FailInOrder {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        let mut queue = self.0.lock().unwrap();
        if queue.front() == Some(&point) {
            queue.pop_front();
            return Err(Error::Unavailable(format!(
                "controlled publication failure at {point:?}"
            )));
        }
        Ok(())
    }
}
