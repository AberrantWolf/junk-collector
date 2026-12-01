#![allow(unused_imports)]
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
use crate::helpers::*;

#[test]
fn entity_fault_at_each_publication_phase_recovers_to_pre_or_post_state() {
    use collector_store::PublicationFaultPoint as Point;
    for point in [
        Point::Prepared,
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::RevisionCommitted,
        Point::ProjectionApplied,
        Point::Completed,
    ] {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Store::open(&archive, &state).unwrap();
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let collection = store
            .create_collection(
                user,
                Collection {
                    id: CollectionId::new(),
                    revision: Revision(1),
                    name: "fault fixture".into(),
                    created_at: chrono::Utc::now(),
                    binding: CollectionBinding::Assigned {
                        module: ModuleId("org.junk.music".into()),
                    },
                },
            )
            .unwrap();
        drop(store);

        let store = Store::open_with_publication_fault(
            &archive,
            &state,
            Arc::new(FailPublicationOnce {
                point,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap();
        let candidate = item(collection.id);
        let id = candidate.id;
        assert!(Catalog::save(&store, candidate, Revision(0)).is_err());
        drop(store);

        let reopened = Store::open(&archive, &state).unwrap();
        let committed = matches!(
            point,
            Point::RevisionCommitted | Point::ProjectionApplied | Point::Completed
        );
        if committed {
            assert_eq!(Catalog::item(&reopened, id).unwrap().revision, Revision(1));
        } else {
            assert!(matches!(Catalog::item(&reopened, id), Err(Error::NotFound)));
        }
        assert!(
            std::fs::read_dir(archive.join(".transactions"))
                .unwrap()
                .next()
                .is_none()
        );
    }
}

#[test]
fn targeted_projection_and_full_reindex_are_equivalent() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let before_item = serde_json::to_value(Catalog::item(&*store, saved.id).unwrap()).unwrap();
    let before_evidence =
        serde_json::to_value(Catalog::evidence(&*store, saved.id).unwrap()).unwrap();
    store.reindex().unwrap();
    assert_eq!(
        serde_json::to_value(Catalog::item(&*store, saved.id).unwrap()).unwrap(),
        before_item
    );
    assert_eq!(
        serde_json::to_value(Catalog::evidence(&*store, saved.id).unwrap()).unwrap(),
        before_evidence
    );
}

#[test]
fn upload_fault_at_each_phase_recovers_with_stable_identities() {
    let bytes = b"durable payload fixture";
    for point in publication_points() {
        let (root, store, actor, service, collection) = setup();
        let (saved, upload) = ready_upload(&store, &actor, &service, collection.id, bytes);
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let faulted = Store::open_with_publication_fault(
            &archive,
            &state,
            Arc::new(FailPublicationOnce {
                point,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap();
        assert!(ImportPort::commit_upload(&faulted, upload.id).is_err());
        drop(faulted);

        let recovered = Store::open(&archive, &state)
            .unwrap_or_else(|error| panic!("recovery after {point:?} failed: {error}"));
        let committed = ImportPort::commit_upload(&recovered, upload.id).unwrap();
        assert_eq!(committed.captures.len(), 1);
        assert_eq!(committed.captures[0].id, upload.capture_id);
        assert_eq!(
            committed.captures[0].representations[0].id,
            upload.representation_id
        );
        assert_eq!(Catalog::evidence(&recovered, saved.id).unwrap().len(), 1);
        assert_eq!(
            resource_bytes(
                ContentPort::representation(&recovered, saved.id, upload.representation_id, 0)
                    .unwrap()
            ),
            bytes
        );
        assert!(
            recovered
                .upload(upload.id)
                .unwrap()
                .state
                .eq(&JobState::Completed)
        );
        assert!(
            state
                .join("uploads")
                .join(upload.id.to_string())
                .join("0.part")
                .exists()
        );
    }
}

#[test]
fn sigkill_at_each_upload_publication_phase_recovers() {
    use std::io::BufRead as _;
    let bytes = b"subprocess termination payload";
    for point in publication_points() {
        let (root, store, actor, service, collection) = setup();
        let (saved, upload) = ready_upload(&store, &actor, &service, collection.id, bytes);
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "subprocess_upload_commit_worker", "--nocapture"])
            .env("P01_CHILD_ARCHIVE", &archive)
            .env("P01_CHILD_STATE", &state)
            .env("P01_CHILD_UPLOAD", upload.id.to_string())
            .env("P01_CHILD_POINT", format!("{point:?}"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                output.read_line(&mut line).unwrap(),
                0,
                "child exited before phase marker"
            );
            if line.contains("P01_PHASE:") {
                break;
            }
        }
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success());

        let recovered = Store::open(&archive, &state).unwrap();
        let committed = ImportPort::commit_upload(&recovered, upload.id).unwrap();
        assert_eq!(committed.captures.len(), 1);
        assert_eq!(committed.captures[0].id, upload.capture_id);
        assert_eq!(Catalog::evidence(&recovered, saved.id).unwrap().len(), 1);
        assert_eq!(
            resource_bytes(
                ContentPort::representation(&recovered, saved.id, upload.representation_id, 0)
                    .unwrap()
            ),
            bytes
        );
    }
}

#[test]
fn startup_retains_and_reports_unknown_staging() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    drop(Store::initialize(&archive, &state, None).unwrap());
    std::fs::create_dir_all(archive.join(".staging/operator-copy")).unwrap();
    std::fs::write(
        archive.join(".staging/operator-copy/unrecognized.bin"),
        b"do not delete",
    )
    .unwrap();

    let store = Store::open(&archive, &state).unwrap();
    assert_eq!(
        store.recovery_report().unknown_staging,
        vec!["operator-copy"]
    );
    assert_eq!(
        std::fs::read(archive.join(".staging/operator-copy/unrecognized.bin")).unwrap(),
        b"do not delete"
    );
}

#[test]
fn corrupt_known_publication_blocks_store_open() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    drop(Store::initialize(&archive, &state, None).unwrap());
    let transaction = TransactionId::new();
    std::fs::create_dir_all(archive.join(".transactions")).unwrap();
    std::fs::create_dir_all(archive.join(".staging").join(transaction.to_string())).unwrap();
    std::fs::write(
        archive
            .join(".staging")
            .join(transaction.to_string())
            .join("record.json"),
        b"corrupt",
    )
    .unwrap();
    let journal = serde_json::json!({
        "schema_version": 1,
        "transaction_id": transaction,
        "entity_type": "item",
        "entity_id": ItemId::new().to_string(),
        "expected_revision": 0,
        "target_revision": 1,
        "phase": "bytes_staged",
        "artifacts": [{
            "kind": "revision",
            "staged_path": format!(".staging/{transaction}/record.json"),
            "published_path": format!("collections/fixture/items/revisions/{transaction}/record.json"),
            "sha256": Digest::sha256(b"expected").hex
        }]
    });
    std::fs::write(
        archive
            .join(".transactions")
            .join(format!("{transaction}.json")),
        serde_json::to_vec_pretty(&journal).unwrap(),
    )
    .unwrap();

    let error = match Store::open(&archive, &state) {
        Ok(_) => panic!("corrupt known transaction must fail closed"),
        Err(error) => error,
    };
    assert!(matches!(error, Error::Storage(_)));
}

#[test]
fn removed_item_is_recoverable_and_keeps_inventory_across_reindex() {
    let (root, store, actor, service, collection) = setup();
    let mut inventory = item(collection.id);
    inventory.specimens.push(Specimen {
        id: SpecimenId::new(),
        label: "Owned copy".into(),
        condition: Condition::Unknown,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        components: vec![],
        loans: vec![],
        private_notes: None,
    });
    let saved = Catalog::save(&*store, inventory, Revision(0)).unwrap();
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let artwork = service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id: saved.id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Preserved cover".into(),
            },
            &encoded.into_inner(),
            &command(),
        )
        .unwrap();
    let saved = Catalog::item(&*store, saved.id).unwrap();
    assert!(Catalog::item(&*store, saved.id).is_ok());
    assert!(service.item_presented(&actor, saved.id).is_ok());
    let pending_plan = service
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
                        package_name: "unfinished replacement".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "disc.bin".into(),
                        bytes: ByteLength(1),
                        sha256: None,
                    }],
                }],
            },
        )
        .unwrap();
    let pending = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: pending_plan,
                analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: Some(collector_app::IngestDestination {
                    item_id: saved.id,
                    expected_revision: saved.revision,
                }),
            },
            &command(),
        )
        .unwrap();
    let pending_id = pending.imports[0].import_id;
    assert_eq!(
        store.import_record(pending_id).unwrap().view.phase,
        ImportPhase::Staging
    );
    let viewer_id = store
        .create_user("removed-viewer", "another long test password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    let queued = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: queued,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(saved.id),
            kind: "catalog_acquisition".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    let removed = service
        .set_item_removed(
            &actor,
            saved.id,
            saved.revision,
            true,
            &CommandContext::new("remove-preserved-item").unwrap(),
        )
        .unwrap();
    assert!(removed.deleted);
    assert_eq!(removed.specimens.len(), 1);
    assert_eq!(
        store.import_record(pending_id).unwrap().view.phase,
        ImportPhase::Cancelled
    );
    assert!(
        store
            .guided_ingest_intent(pending_id)
            .unwrap()
            .unwrap()
            .cancelled
    );
    assert!(matches!(
        service.create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "replacement".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "disc.bin".into(),
                    bytes: ByteLength(1),
                    sha256: None,
                }],
                association: CaptureAssociation {
                    item_id: Some(saved.id),
                    ..Default::default()
                },
                expected_item_revision: Some(removed.revision),
            },
            &CommandContext::new("removed-destination-denied").unwrap(),
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store.job_record(queued, actor.user_id).unwrap().state,
        JobState::Cancelled
    );
    assert!(matches!(
        service.item_presented(&viewer, saved.id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.evidence(&viewer, saved.id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.activity(&viewer, saved.id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.asset_resource(&viewer, collection.id, artwork.id, true, None),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.asset(&viewer, saved.id, artwork.id, true),
        Err(Error::Forbidden)
    ));
    assert!(
        service
            .asset_resource(&actor, collection.id, artwork.id, true, None)
            .is_ok()
    );
    assert!(
        service
            .browse_presented(
                &viewer,
                BrowseQuery {
                    listening_only: false,
                    filter: BrowseFilter::Removed,
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        service
            .browse_presented(&actor, BrowseQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    let removed_page = service
        .browse_presented(
            &actor,
            BrowseQuery {
                listening_only: false,
                filter: BrowseFilter::Removed,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(removed_page.items.len(), 1);
    assert!(removed_page.items[0].deleted);
    assert_eq!(
        service
            .browse_presented(
                &actor,
                BrowseQuery {
                    listening_only: false,
                    filter: BrowseFilter::Removed,
                    search: Some("風の歌".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .len(),
        1
    );
    store.reindex().unwrap();
    assert!(Catalog::item(&*store, saved.id).unwrap().deleted);
    assert_eq!(
        store.import_record(pending_id).unwrap().view.phase,
        ImportPhase::Cancelled
    );
    let restored = service
        .set_item_removed(
            &actor,
            saved.id,
            removed.revision,
            false,
            &CommandContext::new("restore-preserved-item").unwrap(),
        )
        .unwrap();
    assert_eq!(restored.id, saved.id);
    assert_eq!(restored.specimens.len(), 1);
    assert!(!restored.deleted);
    assert_eq!(
        service
            .browse_presented(&actor, BrowseQuery::default())
            .unwrap()
            .items
            .len(),
        1
    );
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert_eq!(
        Catalog::item(&reopened, saved.id).unwrap().specimens.len(),
        1
    );
    assert_eq!(
        reopened.import_record(pending_id).unwrap().view.phase,
        ImportPhase::Cancelled
    );
}

#[test]
fn legacy_assignment_is_journaled_idempotent_and_archive_rebuildable() {
    let (root, user, collection_id, item_id) = legacy_collection_fixture();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let manifest = files_named(&archive, "collection.toml").remove(0);
    let original_manifest = std::fs::read(&manifest).unwrap();
    let item_record = files_named(&archive, "record.v3.json").remove(0);
    let original_item = std::fs::read(&item_record).unwrap();
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    let snapshot = CollectionTypePort::collection_type_snapshot(&*store, collection_id).unwrap();
    assert_eq!(
        snapshot.collection.binding,
        CollectionBinding::LegacyUnassigned
    );
    assert_eq!(snapshot.item_domains.len(), 1);
    let mut rejected = Catalog::item(&*store, item_id).unwrap();
    rejected.title = "must remain unchanged".into();
    assert!(matches!(
        Catalog::save(&*store, rejected, Revision(1)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(std::fs::read(&item_record).unwrap(), original_item);

    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let application = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let presented = application
        .collections(&actor)
        .unwrap()
        .into_iter()
        .find(|collection| collection.id == collection_id)
        .unwrap();
    assert!(!presented.content_permissions.can_edit);
    assert_eq!(
        presented.content_permissions.status,
        collector_app::ContentAvailabilityStatus::LegacyUnassigned
    );
    assert!(
        !presented
            .content_permissions
            .administrator_commands
            .is_empty()
    );

    let service =
        CollectionTypeAdministrationService::new(store.clone(), Arc::new(Registry::builtins()));
    let report = service.inspect(collection_id).unwrap();
    assert_eq!(report.item_domain_counts["org.junk.music"], 1);
    assert_eq!(
        report.eligible_modules,
        vec![ModuleId("org.junk.music".into())]
    );
    assert!(
        service
            .assign(
                collection_id,
                Revision(1),
                ModuleId("org.junk.games".into()),
                chrono::Utc::now(),
            )
            .is_err()
    );
    assert!(
        files_named(&archive, "manifest.v3.toml")
            .into_iter()
            .all(|path| !path.to_string_lossy().contains("collection_metadata"))
    );
    assert_eq!(std::fs::read(&manifest).unwrap(), original_manifest);
    assert_eq!(std::fs::read(&item_record).unwrap(), original_item);
    let assigned = service
        .assign(
            collection_id,
            Revision(1),
            ModuleId("org.junk.music".into()),
            chrono::Utc::now(),
        )
        .unwrap();
    assert_eq!(assigned.revision, Revision(2));
    assert!(
        service
            .assign(
                collection_id,
                Revision(99),
                ModuleId("org.junk.music".into()),
                chrono::Utc::now()
            )
            .is_err()
    );

    assert_eq!(std::fs::read(&manifest).unwrap(), original_manifest);
    assert_eq!(std::fs::read(&item_record).unwrap(), original_item);
    assert_eq!(
        Catalog::role(&*store, user, collection_id).unwrap(),
        Role::Owner
    );
    assert_eq!(
        service
            .assign(
                collection_id,
                Revision(1),
                ModuleId("org.junk.music".into()),
                chrono::Utc::now(),
            )
            .unwrap()
            .revision,
        Revision(2)
    );
    drop(service);
    drop(application);
    drop(store);

    let collection_dir = manifest.parent().unwrap().to_path_buf();
    let renamed = collection_dir
        .parent()
        .unwrap()
        .join(format!("renamed--{collection_id}"));
    std::fs::rename(&collection_dir, &renamed).unwrap();
    let rebuilt_state = root.path().join("rebuilt-state");
    let rebuilt = Store::open(&archive, rebuilt_state).unwrap();
    let rebuilt_snapshot =
        CollectionTypePort::collection_type_snapshot(&rebuilt, collection_id).unwrap();
    assert_eq!(rebuilt_snapshot.collection.revision, Revision(2));
    assert!(matches!(
        rebuilt_snapshot.collection.binding,
        CollectionBinding::Assigned { module } if module == ModuleId("org.junk.music".into())
    ));
    assert!(matches!(
        Catalog::role(&rebuilt, user, collection_id),
        Err(Error::Forbidden)
    ));
}

#[test]
fn corrupt_binding_sidecar_cannot_replace_the_catalog() {
    let (root, _, collection_id, _) = legacy_collection_fixture();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    CollectionTypeAdministrationService::new(store.clone(), Arc::new(Registry::builtins()))
        .assign(
            collection_id,
            Revision(1),
            ModuleId("org.junk.music".into()),
            chrono::Utc::now(),
        )
        .unwrap();
    drop(store);
    let sidecar = files_named(&archive, "record.v3.json")
        .into_iter()
        .find(|path| path.to_string_lossy().contains("collection_metadata"))
        .unwrap();
    let mut bytes = std::fs::read(&sidecar).unwrap();
    bytes[0] ^= 1;
    std::fs::write(sidecar, bytes).unwrap();
    assert!(Store::open(&archive, &state).is_err());
}

#[test]
fn creation_persists_builtin_and_third_module_and_binds_idempotency_to_type() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let mut registry = Registry::builtins();
    registry.register(Box::new(ReaderProcessingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    for module in ["org.junk.games", "org.junk.music", "org.example.reader"] {
        let created = service
            .create_collection(
                &test_authentication(&actor),
                CreateCollectionCommand {
                    name: format!("{module} collection"),
                    module: ModuleId(module.into()),
                },
                &command(),
            )
            .unwrap();
        assert!(matches!(
            created.binding,
            CollectionBinding::Assigned { module: owner } if owner == ModuleId(module.into())
        ));
    }
    let context = CommandContext::new("ct2-type-bound-retry").unwrap();
    let request = CreateCollectionCommand {
        name: "Stable typed collection".into(),
        module: ModuleId("org.junk.games".into()),
    };
    let first = service
        .create_collection(&test_authentication(&actor), request.clone(), &context)
        .unwrap();
    assert_eq!(
        service
            .create_collection(&test_authentication(&actor), request, &context)
            .unwrap()
            .id,
        first.id
    );
    assert!(matches!(
        service.create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Stable typed collection".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &context,
        ),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn concurrent_receipt_claim_has_one_executor_and_replays_completion() {
    let (_root, store, actor, _service, _collection) = setup();
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut threads = Vec::new();
    for _ in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            match store.begin_command(actor.user_id, 1, "test.concurrent", "same-key", "digest") {
                Ok(ReceiptDecision::Execute) => "execute",
                Err(Error::CommandInProgress) => "in_progress",
                _ => "unexpected",
            }
        }));
    }
    barrier.wait();
    let mut outcomes = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["execute", "in_progress"]);

    store
        .complete_command(
            actor.user_id,
            1,
            "test.concurrent",
            "same-key",
            "digest",
            serde_json::json!({"entity":"one"}),
        )
        .unwrap();
    assert!(matches!(
        store
            .begin_command(actor.user_id, 1, "test.concurrent", "same-key", "digest")
            .unwrap(),
        ReceiptDecision::Replay(value) if value == serde_json::json!({"entity":"one"})
    ));
}

#[test]
fn stale_revision_abandons_receipt_without_publishing() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let mut update = SaveItemCommand::from(saved.clone());
    update.title = "accepted after retry".into();
    let context = CommandContext::new("stale-then-corrected").unwrap();
    assert!(matches!(
        service.save_item(&actor, saved.id, update.clone(), Revision(0), &context),
        Err(Error::Conflict)
    ));
    assert_eq!(
        Catalog::item(&*store, saved.id).unwrap().revision,
        Revision(1)
    );
    assert!(
        std::fs::read_dir(root.path().join("archive/.transactions"))
            .unwrap()
            .next()
            .is_none()
    );
    let accepted = service
        .save_item(&actor, saved.id, update, Revision(1), &context)
        .unwrap();
    assert_eq!(accepted.revision, Revision(2));
    assert_eq!(accepted.title, "accepted after retry");
}

#[test]
fn private_migration_pins_the_existing_first_row_default_once() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let private = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
    private.execute_batch("CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, password_hash TEXT NOT NULL, administrator INTEGER NOT NULL); CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT INTO users VALUES ('018f0000-0000-7000-8000-000000000090','first','preserved-hash',1); INSERT INTO users VALUES ('018f0000-0000-7000-8000-000000000091','second','preserved-hash-2',0);").unwrap();
    drop(private);
    let archive = root.path().join("archive");
    std::fs::create_dir_all(archive.join("collections")).unwrap();
    Store::enroll_archive(&archive, &state, None).unwrap();
    let store = Store::open_existing(&archive, &state, None).unwrap();
    assert_eq!(store.default_username().unwrap(), "first");
    store
        .create_user("third", "a sufficiently long password", false)
        .unwrap();
    assert_eq!(store.default_username().unwrap(), "first");
    drop(store);
    let reopened = Store::open(root.path().join("archive"), &state).unwrap();
    assert_eq!(reopened.default_username().unwrap(), "first");
}

#[test]
fn cover_payload_faults_recover_with_one_collection_asset() {
    for point in publication_points() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let actor = Principal {
            user_id: user,
            administrator: true,
            device_id: None,
        };
        let collection = store
            .create_collection(
                user,
                Collection {
                    id: CollectionId::new(),
                    revision: Revision(1),
                    name: "cover fault fixture".into(),
                    created_at: chrono::Utc::now(),
                    binding: CollectionBinding::Assigned {
                        module: ModuleId("org.junk.music".into()),
                    },
                },
            )
            .unwrap();
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        drop(service);
        drop(store);

        let store = Arc::new(
            Store::open_with_publication_fault(
                &archive,
                &state,
                Arc::new(FailPublicationOnce {
                    point,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let mut image = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(2, 2)
            .write_to(&mut image, image::ImageFormat::Png)
            .unwrap();
        let bytes = image.into_inner();
        let context = CommandContext::new("stable-cover-command").unwrap();
        assert!(
            service
                .publish_cover(
                    &actor,
                    saved.id,
                    saved.revision,
                    &bytes,
                    "cover".into(),
                    &context,
                )
                .is_err()
        );
        drop(service);
        drop(store);

        let store = Arc::new(Store::open(&archive, &state).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let recovered = service
            .publish_cover(
                &actor,
                saved.id,
                saved.revision,
                &bytes,
                "cover".into(),
                &context,
            )
            .unwrap();
        assert_eq!(recovered.assets.len(), 1, "fault at {point:?}");
        assert_eq!(
            resource_bytes(
                service
                    .asset(&actor, recovered.id, recovered.assets[0].id, false)
                    .unwrap()
            ),
            bytes
        );
        assert!(
            !state
                .join("asset-publication")
                .join(recovered.assets[0].id.to_string())
                .exists()
        );
    }
}

#[test]
fn configured_inbox_staging_runs_through_the_durable_worker() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let source = root.path().join("inbox/durable-package");
    std::fs::create_dir_all(source.join("tracks")).unwrap();
    std::fs::write(source.join("disc.cue"), b"REM durable package\n").unwrap();
    std::fs::write(source.join("tracks/disc.bin"), b"durable payload").unwrap();
    let files = Store::inventory_directory(&source).unwrap();
    let upload = service
        .create_upload(&actor, saved.id, saved.revision, files, &command())
        .unwrap();
    service
        .enqueue_inbox_upload(&actor, upload.id, source.to_str().unwrap(), &command())
        .unwrap();

    assert!(service.run_next_job("server-a").unwrap());
    assert_eq!(
        service.upload(&actor, upload.id).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        std::fs::read(source.join("tracks/disc.bin")).unwrap(),
        b"durable payload"
    );
    assert_eq!(store.evidence(saved.id).unwrap().len(), 1);
}

#[test]
fn upload_source_staging_is_not_claimable_until_commit_is_enqueued() {
    let (_root, store, actor, service, collection) = setup();
    let (_saved, upload) = ready_upload(&store, &actor, &service, collection.id, b"ready");
    assert!(store.claim_job("server-a", 30).unwrap().is_none());

    assert_eq!(
        service
            .enqueue_upload_commit(&actor, upload.id, &command())
            .unwrap(),
        upload.id
    );
    assert!(service.run_next_job("server-a").unwrap());
    assert_eq!(
        service.upload(&actor, upload.id).unwrap().state,
        JobState::Completed
    );
}

#[test]
fn failed_upload_retry_reuses_job_and_publication_identities() {
    let bytes = b"retry source";
    let (root, store, actor, service, collection) = setup();
    let (_saved, upload) = ready_upload(&store, &actor, &service, collection.id, bytes);
    drop(service);
    drop(store);
    let faulted = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::Prepared,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(faulted.clone(), Arc::new(Registry::builtins()));
    service
        .enqueue_upload_commit(&actor, upload.id, &command())
        .unwrap();
    assert!(service.run_next_job("server-a").unwrap());
    assert_eq!(
        service.upload(&actor, upload.id).unwrap().state,
        JobState::Failed
    );

    assert_eq!(
        service
            .retry_upload_job(&actor, upload.id, &command())
            .unwrap(),
        upload.id
    );
    assert!(service.run_next_job("server-a").unwrap());
    let retried_job = service
        .jobs(&actor)
        .unwrap()
        .into_iter()
        .find(|job| job.id == upload.id)
        .unwrap();
    assert_eq!(
        retried_job.state,
        JobState::Completed,
        "retry failed: {:?}",
        retried_job.error
    );
    let item = faulted.item(upload.item_id).unwrap();
    assert!(
        item.captures
            .iter()
            .any(|capture| capture.id == upload.capture_id)
    );
    assert!(item.captures.iter().any(|capture| {
        capture
            .representations
            .iter()
            .any(|representation| representation.id == upload.representation_id)
    }));
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let (attempt, history): (u32, String) = private
        .query_row(
            "SELECT attempt,result FROM jobs WHERE id=?",
            [upload.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(attempt, 2);
    let history: serde_json::Value = serde_json::from_str(&history).unwrap();
    assert_eq!(history["prior_failures"].as_array().unwrap().len(), 1);
}

#[test]
fn review_capture_update_survives_reindex() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "disc.bin".into(),
                bytes: ByteLength(4),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, b"data")
        .unwrap();
    let uploaded = service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let mut capture = uploaded.captures[0].clone();
    capture.association = CaptureAssociation::default();
    let revised = save_capture_record(&service, &actor, capture.clone(), capture.revision).unwrap();
    assert_eq!(
        service.capture(&actor, capture.id).unwrap().revision,
        revised.revision
    );
    store.reindex().unwrap();
    assert_eq!(
        service.capture(&actor, capture.id).unwrap().revision,
        revised.revision,
        "canonical capture revision regressed"
    );
}

#[test]
fn focused_inventory_commands_preserve_history_and_are_idempotent() {
    let (root, store, actor, service, collection) = setup();
    let base = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    assert!(base.wishlist);

    let specimen_context = CommandContext::new("specimen-one").unwrap();
    let first = service
        .create_specimen(
            &actor,
            base.id,
            base.revision,
            SpecimenDetails {
                label: "Shop copy".into(),
                condition: Condition::Good,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: Some(Acquisition {
                    date: Some(chrono::NaiveDate::from_ymd_opt(2026, 9, 1).unwrap()),
                    cost: None,
                    source: Some("Koenji".into()),
                    coordinates: None,
                }),
                private_notes: Some("Obi retained".into()),
            },
            &specimen_context,
        )
        .unwrap();
    let replay = service
        .create_specimen(
            &actor,
            base.id,
            base.revision,
            SpecimenDetails {
                label: "Shop copy".into(),
                condition: Condition::Good,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: Some(Acquisition {
                    date: Some(chrono::NaiveDate::from_ymd_opt(2026, 9, 1).unwrap()),
                    cost: None,
                    source: Some("Koenji".into()),
                    coordinates: None,
                }),
                private_notes: Some("Obi retained".into()),
            },
            &specimen_context,
        )
        .unwrap();
    assert_eq!(replay.revision, first.revision);
    assert_eq!(replay.specimens.len(), 1);
    let first_specimen = first.specimens[0].id;

    let second = service
        .create_specimen(
            &actor,
            base.id,
            first.revision,
            SpecimenDetails {
                label: "Listening copy".into(),
                condition: Condition::Fair,
                ownership: ActiveOwnership::Borrowed,
                possession: Possession::Elsewhere,
                acquisition: None,
                private_notes: None,
            },
            &CommandContext::new("specimen-two").unwrap(),
        )
        .unwrap();
    assert_ne!(second.specimens[0].id, second.specimens[1].id);
    let second_specimen = second.specimens[1].id;
    let second = service
        .update_specimen(
            &actor,
            base.id,
            second_specimen,
            second.revision,
            SpecimenDetails {
                label: "Listening copy".into(),
                condition: Condition::Poor,
                ownership: ActiveOwnership::Borrowed,
                possession: Possession::Present,
                acquisition: None,
                private_notes: Some("Jewel case cracked".into()),
            },
            &CommandContext::new("update-specimen-two").unwrap(),
        )
        .unwrap();
    assert_eq!(second.specimens[1].possession, Possession::Present);

    let loaned = service
        .start_loan(
            &actor,
            base.id,
            first_specimen,
            second.revision,
            StartLoanCommand {
                contact: "A trusted friend".into(),
                lent_at: chrono::NaiveDate::from_ymd_opt(2026, 9, 2).unwrap(),
                due_at: None,
            },
            &CommandContext::new("loan-one").unwrap(),
        )
        .unwrap();
    assert_eq!(loaned.specimens[0].possession, Possession::Lent);
    let loan_id = loaned.specimens[0].loans[0].id;
    assert!(matches!(
        service.dispose_specimen(
            &actor,
            base.id,
            first_specimen,
            loaned.revision,
            DisposeSpecimenCommand {
                date: chrono::NaiveDate::from_ymd_opt(2026, 9, 3).unwrap(),
                reason: "Cannot dispose while lent".into(),
                possession: ReturnedPossession::Elsewhere,
            },
            &CommandContext::new("reject-active-loan-disposal").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
    let returned = service
        .return_loan(
            &actor,
            (base.id, first_specimen, loan_id),
            loaned.revision,
            ReturnLoanCommand {
                returned_at: chrono::NaiveDate::from_ymd_opt(2026, 9, 4).unwrap(),
                possession: ReturnedPossession::Present,
            },
            &CommandContext::new("return-one").unwrap(),
        )
        .unwrap();
    assert_eq!(returned.specimens[0].possession, Possession::Present);
    assert_eq!(returned.specimens[0].loans.len(), 1);
    assert!(returned.specimens[0].loans[0].returned_at.is_some());

    let mut broad = SaveItemCommand::from(returned.clone());
    broad.title = "Edited without inventory payload".into();
    let edited = service
        .save_item(
            &actor,
            base.id,
            broad,
            returned.revision,
            &CommandContext::new("broad-edit").unwrap(),
        )
        .unwrap();
    assert_eq!(edited.specimens.len(), 2);
    assert_eq!(edited.specimens[0].loans.len(), 1);

    service
        .adapt_wave1_item_save(&actor, edited.id, edited.clone(), edited.revision)
        .unwrap();

    let mut legacy = edited.clone();
    legacy.specimens[0].loans.clear();
    assert!(
        service
            .adapt_wave1_item_save(&actor, edited.id, legacy, edited.revision)
            .is_err(),
        "the Wave 1 envelope erased server-owned loan history"
    );

    save_capture_record(
        &service,
        &actor,
        Capture {
            purchase: None,
            id: CaptureId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            association: CaptureAssociation {
                item_id: Some(base.id),
                specimen_id: Some(first_specimen),
                ..Default::default()
            },
            created_at: chrono::Utc::now(),
            representations: vec![],
        },
        Revision(0),
    )
    .unwrap();
    let current = store.item(base.id).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let with_artwork = service
        .publish_cover(
            &actor,
            base.id,
            current.revision,
            png.get_ref(),
            "Preserved cover".into(),
            &CommandContext::new("lifecycle-cover").unwrap(),
        )
        .unwrap();
    let asset_id = with_artwork.assets[0].id;

    let disposed = service
        .dispose_specimen(
            &actor,
            base.id,
            first_specimen,
            with_artwork.revision,
            DisposeSpecimenCommand {
                date: chrono::NaiveDate::from_ymd_opt(2026, 9, 5).unwrap(),
                reason: "Damaged beyond use".into(),
                possession: ReturnedPossession::Elsewhere,
            },
            &CommandContext::new("dispose-one").unwrap(),
        )
        .unwrap();
    assert!(matches!(
        disposed.specimens[0].ownership,
        Ownership::Disposed { .. }
    ));
    assert_eq!(disposed.specimens[0].loans.len(), 1);
    assert_eq!(disposed.captures.len(), 1);
    assert_eq!(disposed.assets.len(), 1);
    assert_eq!(
        resource_bytes(service.asset(&actor, base.id, asset_id, false).unwrap()),
        *png.get_ref()
    );

    store.reindex().unwrap();
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let durable = reopened.item(base.id).unwrap();
    assert_eq!(durable.specimens.len(), 2);
    assert_eq!(durable.specimens[0].loans.len(), 1);
    assert_eq!(
        durable.specimens[0].loans[0].returned_at,
        Some(chrono::NaiveDate::from_ymd_opt(2026, 9, 4).unwrap())
    );
    assert!(matches!(
        durable.specimens[0].ownership,
        Ownership::Disposed { .. }
    ));
    assert_eq!(durable.specimens[1].label, "Listening copy");
    assert_eq!(durable.specimens[1].possession, Possession::Present);
    assert!(matches!(
        durable.specimens[1].ownership,
        Ownership::Borrowed
    ));
    assert!(durable.specimens[1].loans.is_empty());
}

#[test]
fn sigkill_receipt_effect_gap_replays_every_mutation_family() {
    use std::io::BufRead;
    let operations = [
        "account.create",
        "grant.update",
        "item.save",
        "collection.create",
        "upload.commit",
        "asset.create.compat-cover",
    ];
    for operation in operations {
        for early in [false, true] {
            if early && !matches!(operation, "item.save" | "collection.create") {
                continue;
            }
            let (root, store, actor, service, collection) = setup();
            let saved = store.save(item(collection.id), Revision(0)).unwrap();
            let upload = store
                .create_upload(
                    actor.user_id,
                    saved.id,
                    Revision(1),
                    vec![UploadFile {
                        visibility: Default::default(),
                        name: "raw.bin".into(),
                        bytes: ByteLength(3),
                        sha256: None,
                    }],
                )
                .unwrap();
            store.upload_chunk(upload.id, 0, 0, b"raw").unwrap();
            let target = store
                .create_user("member", "a long test password", false)
                .unwrap();
            let (_, session) = store.issue_session(actor.user_id, "session").unwrap();
            store
                .insert_passkey(
                    actor.user_id,
                    "fixture-key",
                    serde_json::json!({"synthetic":true}),
                )
                .unwrap();
            let passkey = store.passkeys(actor.user_id).unwrap().remove(0).view.id;
            let enrollment = store
                .start_enrollment(Some(actor.user_id), "native", "https://example.test")
                .unwrap();
            store
                .approve_enrollment(actor.user_id, &enrollment.user_code)
                .unwrap();
            let native = store
                .complete_enrollment(enrollment.id, &enrollment.completion_secret)
                .unwrap()
                .device_id;
            std::fs::write(root.path().join("command.json"),serde_json::to_vec(&serde_json::json!({"user":actor.user_id,"target":target,"collection":collection.id,"item":saved.id,"upload":upload.id,"session":session.principal.device_id,"passkey":passkey,"native":native})).unwrap()).unwrap();
            drop(service);
            drop(store);
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "subprocess_command_receipt_worker",
                    "--nocapture",
                ])
                .env("W2_RECEIPT_ROOT", root.path())
                .env("W2_RECEIPT_OPERATION", operation)
                .stdout(std::process::Stdio::piped());
            if early {
                command.env("W2_RECEIPT_EARLY", "1");
            }
            let mut child = command.spawn().unwrap();
            let output = child.stdout.take().unwrap();
            let (sender, receiver) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in std::io::BufReader::new(output).lines() {
                    let line = line.unwrap();
                    if line.starts_with("W2_EFFECT:") || line.starts_with("P01_PHASE:") {
                        sender.send(line).unwrap();
                        return;
                    }
                }
            });
            let marker = receiver.recv_timeout(std::time::Duration::from_secs(30));
            child.kill().unwrap();
            child.wait().unwrap();
            reader.join().unwrap();
            let marker =
                marker.unwrap_or_else(|error| panic!("{operation} early={early}: {error}"));
            let expected: serde_json::Value = if early {
                let private =
                    rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
                let result: String = private
                    .query_row(
                        "SELECT result FROM command_outcomes WHERE operation=?",
                        [operation],
                        |row| row.get(0),
                    )
                    .unwrap();
                serde_json::from_str(&result).unwrap()
            } else {
                serde_json::from_str(marker.strip_prefix("W2_EFFECT:").unwrap()).unwrap()
            };
            let recovered =
                Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
            let ReceiptDecision::Replay(actual) = recovered
                .begin_command(actor.user_id, 1, operation, "crash-command", "digest")
                .unwrap()
            else {
                panic!("{operation} early={early}: committed effect lost its receipt")
            };
            assert_eq!(actual, expected, "{operation} early={early}");
            assert!(matches!(
                recovered.begin_command(actor.user_id, 1, operation, "crash-command", "changed"),
                Err(Error::IdempotencyConflict)
            ));
            if operation == "upload.commit" {
                assert!(matches!(
                    recovered.upload(upload.id).unwrap().state,
                    JobState::Completed
                ));
            }
        }
    }
}

#[test]
fn guided_existing_destination_receipt_replays_before_upload_after_an_item_edit() {
    let (_root, store, actor, service, collection) = setup();
    let existing = store.save(item(collection.id), Revision(0)).unwrap();
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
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
                        package_name: "Replay before upload".into(),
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
                            bytes: ByteLength(2352 * 10),
                            sha256: None,
                        },
                    ],
                }],
            },
        )
        .unwrap();
    let request = StartIngestCommand {
        purchase: None,
        clean_reimport: None,
        plan,
        analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
        enrichment: IngestEnrichmentPolicy::None,
        prepare_music: false,
        audio_preparation: None,
        destination: Some(collector_app::IngestDestination {
            item_id: existing.id,
            expected_revision: existing.revision,
        }),
    };
    let key = command();
    let accepted = service.start_ingest(&actor, request.clone(), &key).unwrap();
    let mut edited = existing.clone();
    edited.title = "Edited while upload is pending".into();
    let edited = store.save(edited, existing.revision).unwrap();
    let replay = service.start_ingest(&actor, request.clone(), &key).unwrap();
    assert_eq!(accepted.imports[0].import_id, replay.imports[0].import_id);
    let fresh_key = command();
    assert!(matches!(
        service.start_ingest(&actor, request, &fresh_key),
        Err(Error::Conflict)
    ));
    assert_eq!(store.item(existing.id).unwrap().revision, edited.revision);
}

#[test]
fn guided_discard_reclaims_only_unpublished_staging_and_denies_other_users() {
    let (root, store, actor, service, collection) = setup();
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
                        package_name: "mistake.bin".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "mistake.bin".into(),
                        bytes: ByteLength(4),
                        sha256: None,
                    }],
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
                enrichment: IngestEnrichmentPolicy::Automatic,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let id = accepted.imports[0].import_id;
    let initial = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(initial.import.phase, ImportPhase::Staging);
    assert_eq!(
        initial.steps[0].state,
        collector_app::IngestStepState::NeedsInput
    );
    let staged = service
        .stage_provisional_import_chunk(&actor, id, 0, 0, b"data")
        .unwrap();
    let other = store
        .create_user("other-ingest", "a long other password", false)
        .unwrap();
    store.grant(collection.id, other, Role::Curator).unwrap();
    let other = Principal {
        user_id: other,
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.ingest_detail(&other, id),
        Err(Error::NotFound)
    ));
    let discarded = service
        .discard_ingest(&actor, id, staged.revision, &command())
        .unwrap();
    assert!(discarded.cleanup_pending);
    assert_eq!(discarded.pending_bytes, ByteLength(4));
    service.resume_guided_ingests().unwrap();
    let cleaned = service.ingest_detail(&actor, id).unwrap().cleanup.unwrap();
    assert_eq!(cleaned.reclaimed_bytes, ByteLength(4));
    assert_eq!(cleaned.pending_bytes, ByteLength(0));
    assert!(
        !root
            .path()
            .join("state/imports")
            .join(id.to_string())
            .exists()
    );
    assert!(matches!(
        service.stage_provisional_import_chunk(&actor, id, 0, 0, b"data"),
        Err(Error::Conflict)
    ));
}

#[test]
fn import_validation_rejects_unsafe_or_incoherent_staging_state() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let user = UserId::new();
    let collection = CollectionId::new();

    let mut path = provisional_import(user, collection);
    path.view.source.package_name = "/private/inbox/disc".into();
    assert!(matches!(store.create_import(path), Err(Error::Invalid(_))));

    let mut collision = provisional_import(user, collection);
    collision.view.files.push(ImportDeclaredFile {
        album_selected: None,
        album_disc_position: None,
        album_display_position: None,
        visibility: Default::default(),
        name: "TRACK01.BIN".into(),
        bytes: ByteLength(4),
        received_bytes: ByteLength(0),
        digest: None,
    });
    assert!(matches!(
        store.create_import(collision),
        Err(Error::Invalid(_))
    ));

    let mut bad_offset = provisional_import(user, collection);
    bad_offset.view.files[0].received_bytes = ByteLength(5);
    assert!(matches!(
        store.create_import(bad_offset),
        Err(Error::Invalid(_))
    ));

    let mut absent_candidate = provisional_import(user, collection);
    absent_candidate.view.phase = ImportPhase::AwaitingReview;
    absent_candidate.view.review = Some(ImportReviewDecision {
        identity: ImportIdentityDecision::Candidate {
            key: "missing".into(),
        },
        association: CaptureAssociation::default(),
    });
    assert!(matches!(
        store.create_import(absent_candidate),
        Err(Error::Invalid(_))
    ));

    let mut incomplete = provisional_import(user, collection);
    incomplete.view.phase = ImportPhase::Publishing;
    incomplete.view.review = Some(ImportReviewDecision {
        identity: ImportIdentityDecision::Unidentified,
        association: CaptureAssociation::default(),
    });
    assert!(matches!(
        store.create_import(incomplete),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn browser_and_inbox_sources_converge_on_the_same_durable_staging_state() {
    let (root, store, actor, service, collection) = setup();
    let declared = vec![UploadFile {
        visibility: Default::default(),
        name: "disc/track01.bin".into(),
        bytes: ByteLength(4),
        sha256: None,
    }];
    let browser = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "browser-disc".into(),
                },
                files: declared.clone(),
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let browser = service
        .stage_provisional_import_chunk(&actor, browser.id, 0, 0, b"data")
        .unwrap();

    let inbox_root = root.path().join("configured-inbox");
    let package = inbox_root.join("inbox-disc");
    std::fs::create_dir_all(package.join("disc")).unwrap();
    std::fs::write(package.join("disc/track01.bin"), b"data").unwrap();
    let inbox = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Inbox,
                    label: Some("Optical shelf".into()),
                    package_name: "inbox-disc".into(),
                },
                files: Store::inventory_directory(&package).unwrap(),
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let job = service
        .enqueue_inbox_import_staging(&actor, inbox.id, package.to_str().unwrap(), &command())
        .unwrap();
    assert!(service.run_next_job("test-worker").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let inbox = service.provisional_import(&actor, inbox.id).unwrap();

    assert_eq!(browser.phase, ImportPhase::Analyzing);
    assert_eq!(inbox.phase, ImportPhase::Analyzing);
    assert_eq!(
        serde_json::to_value(&browser.files).unwrap(),
        serde_json::to_value(&inbox.files).unwrap()
    );
    let job_request: String = rusqlite::Connection::open(root.path().join("state/private.sqlite"))
        .unwrap()
        .query_row(
            "SELECT request FROM jobs WHERE id=?",
            [job.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(job_request.contains(package.to_str().unwrap()));
    assert!(
        !serde_json::to_string(&inbox)
            .unwrap()
            .contains(package.to_str().unwrap())
    );
    drop(store);
}

#[test]
fn changed_inbox_input_fails_the_staging_job_and_retains_resumable_import() {
    let (root, _store, actor, service, collection) = setup();
    let package = root.path().join("configured-inbox/package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("disc.bin"), b"old").unwrap();
    let created = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Inbox,
                    label: Some("Drop zone".into()),
                    package_name: "package".into(),
                },
                files: Store::inventory_directory(&package).unwrap(),
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    std::fs::write(package.join("disc.bin"), b"changed").unwrap();
    let job = service
        .enqueue_inbox_import_staging(&actor, created.id, package.to_str().unwrap(), &command())
        .unwrap();
    assert!(service.run_next_job("test-worker").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Failed);
    let retained = service.provisional_import(&actor, created.id).unwrap();
    assert_eq!(retained.phase, ImportPhase::Staging);
    assert_eq!(retained.files[0].received_bytes, ByteLength(0));
}

#[test]
fn import_observation_rebinds_to_representation_and_rebuilds_without_private_imports() {
    let (root, store, actor, base_service, collection) = setup();
    let mut registry = Registry::default();
    registry.register(Box::new(ImportAnalyzingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let import = staged_import(&service, &actor, collection.id, "portable-analysis");
    let analysis_job = service
        .enqueue_import_analysis(
            &actor,
            import.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    service.run_next_job("analysis-worker").unwrap();
    let analyzed = service.provisional_import(&actor, import.id).unwrap();
    let reviewed = service
        .review_provisional_import(
            &actor,
            import.id,
            ReviewImportCommand {
                expected_revision: analyzed.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let publication_job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.run_next_job("publication-worker").unwrap();

    let portable = store
        .processing_record(ObservationId(analysis_job.0))
        .unwrap();
    let rebinding = portable.import_rebinding.unwrap();
    assert_eq!(
        rebinding.provisional_fingerprint.source,
        PackageScope::Import(import.id)
    );
    assert_eq!(
        rebinding.committed_fingerprint.source,
        PackageScope::Representation(import.representation_id)
    );
    assert_ne!(
        rebinding.provisional_fingerprint.digest,
        rebinding.committed_fingerprint.digest
    );
    assert_eq!(rebinding.files[0].sha256, Digest::sha256(b"data"));
    let completed_publication = service.job(&actor, publication_job).unwrap();
    assert_eq!(
        completed_publication.state,
        JobState::Completed,
        "{:?}",
        completed_publication.error
    );

    drop(service);
    drop(base_service);
    drop(store);
    let collection_root = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let unknown =
        collection_root.join("future_records/opaque/revisions/00000000000000000001/record.v9.json");
    std::fs::create_dir_all(unknown.parent().unwrap()).unwrap();
    let unknown_bytes = br#"{"future":1e+02,"ordered":[3,1],"unknown":null}"#;
    std::fs::write(&unknown, unknown_bytes).unwrap();
    let archive_only = Store::open(
        root.path().join("archive"),
        root.path().join("archive-only-state"),
    )
    .unwrap();
    let rebuilt = archive_only
        .processing_record(ObservationId(analysis_job.0))
        .unwrap();
    assert_eq!(
        rebuilt.observation.source_fingerprint.source,
        PackageScope::Representation(import.representation_id)
    );
    assert_eq!(
        rebuilt.observation.typed_result.payload.get(),
        r#"{"candidates":[{"key":"observed-disc","label":"Observed disc","observation":{"unknown":null,"ordered":[2,1],"number":1e+02}}],"limitations":["Fixture candidate is an observation, not verification"]}"#
    );
    assert_eq!(std::fs::read(unknown).unwrap(), unknown_bytes);
}

#[test]
fn streamed_snapshot_is_hashed_and_survives_archive_only_rebuild() {
    let (root, store, _actor, service, collection) = setup();
    let bytes = b"streamed catalog bytes".to_vec();
    let snapshot = SnapshotRecord {
        acquisition_key: None,
        id: SnapshotId::new(),
        collection_id: collection.id,
        provider: ModuleId("org.example.catalog".into()),
        media_type: "application/octet-stream".into(),
        bytes: ByteLength(bytes.len() as u64),
        digest: Digest::sha256(&bytes),
        parsed_observation: RawJson::from_value(serde_json::json!({"records":1})),
        created_at: chrono::Utc::now(),
    };
    let mut reader = std::io::Cursor::new(bytes.clone());
    store
        .publish_snapshot(
            &snapshot_claim(&store, collection.id),
            snapshot.clone(),
            &mut reader,
            &mut || Ok(false),
        )
        .unwrap();
    drop(service);
    drop(store);
    let archive_only = Store::open(
        root.path().join("archive"),
        root.path().join("snapshot-rebuild-state"),
    )
    .unwrap();
    let query = SnapshotQuery {
        collection_id: collection.id,
        snapshot_id: snapshot.id,
    };
    assert_eq!(
        archive_only.snapshot(query).unwrap().digest,
        snapshot.digest
    );
    let mut restored = Vec::new();
    archive_only
        .snapshot_bytes(query)
        .unwrap()
        .read_to_end(&mut restored)
        .unwrap();
    assert_eq!(restored, bytes);

    let mut corrupt = std::io::Cursor::new(b"wrong".to_vec());
    let mut changed = snapshot;
    changed.id = SnapshotId::new();
    assert!(matches!(
        archive_only.publish_snapshot(
            &snapshot_claim(&archive_only, collection.id),
            changed,
            &mut corrupt,
            &mut || Ok(false)
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn cancelled_processing_publication_cannot_poison_a_later_observation_or_restart() {
    use collector_app::PortableProcessingRecord;
    use collector_store::PublicationFaultPoint as Point;

    for (point, interruption) in [
        (Point::Prepared, None),
        (Point::BytesStaged, None),
        (Point::ProjectionApplied, None),
        (Point::BytesStaged, Some(Error::CatalogBusy)),
        (Point::BytesStaged, Some(Error::CommandInProgress)),
    ] {
        let (root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        let source = store
            .recorded_source(
                collection.id,
                PackageScope::Representation(imported.representation_id),
            )
            .unwrap();
        let captures = std::fs::read_dir(root.path().join("archive/collections"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("captures");
        let originals = tree_hashes(&captures);
        drop(service);
        drop(store);

        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(PausePublicationPhase {
                    point,
                    reached: std::sync::Mutex::new(Some(reached_tx)),
                    resume: std::sync::Mutex::new(resume_rx),
                }),
            )
            .unwrap(),
        );
        let claim = |store: &Store| {
            store
                .enqueue_job(JobSpec {
                    id: JobId::new(),
                    user_id: actor.user_id,
                    collection_id: Some(collection.id),
                    item_id: None,
                    kind: "test.processing".into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({}),
                    frozen_input: None,
                })
                .unwrap();
            store
                .claim_job("processing-publication", 300)
                .unwrap()
                .unwrap()
        };
        let first = claim(&store);
        let record = PortableProcessingRecord {
            inputs: None,
            import_rebinding: None,
            observation: ProcessingObservation {
                id: ObservationId::new(),
                collection_id: collection.id,
                operation: OperationId::new("org.example.reader.inspect").unwrap(),
                operation_version: 1,
                source_fingerprint: source.clone(),
                snapshot_id: None,
                support: OperationSupport::Supported,
                raw_observations: vec![],
                typed_result: ModuleData {
                    module: ModuleId("org.example.reader".into()),
                    schema_version: 1,
                    payload: RawJson::from_value(
                        serde_json::json!({"sha256":Digest::sha256(b"result").hex}),
                    ),
                },
                limitations: vec![],
                created_at: chrono::Utc::now(),
            },
        };
        let publisher = {
            let store = store.clone();
            let first = first.clone();
            let record = record.clone();
            thread::spawn(move || store.publish_processing_record(&first, record))
        };
        // Cancel only after the writer really reaches the selected boundary.
        reached_rx.recv_timeout(Duration::from_secs(15)).unwrap();
        let yielded = interruption.is_some();
        let cancellation = if yielded {
            Ok(())
        } else {
            store.request_job_cancellation(first.id, actor.user_id)
        };
        resume_tx.send(interruption.map_or(Ok(()), Err)).unwrap();
        let outcome = publisher.join().unwrap();
        let mut later = record.clone();
        later.observation.created_at += chrono::Duration::seconds(60);
        if point == Point::ProjectionApplied {
            assert!(matches!(cancellation, Err(Error::CancellationTooLate)));
            outcome.unwrap();
            store
                .complete_job(first.id, &first.claim_token, serde_json::json!({}))
                .unwrap();
        } else {
            cancellation.unwrap();
            if yielded {
                assert!(matches!(
                    outcome,
                    Err(Error::CatalogBusy | Error::CommandInProgress)
                ));
                // An owner may cancel after a yield or lost claim as well.
                store
                    .request_job_cancellation(first.id, actor.user_id)
                    .unwrap();
            } else {
                assert!(matches!(outcome, Err(Error::JobCancelled)), "{point:?}");
            }
            store
                .cancel_claimed_job(first.id, &first.claim_token)
                .unwrap();
            assert_eq!(
                store.job_record(first.id, actor.user_id).unwrap().state,
                JobState::Cancelled
            );
            assert!(matches!(
                store.processing_record(record.observation.id),
                Err(Error::NotFound)
            ));
        }
        // Same immutable ID, a different Job and timestamp, and no restart between
        // the cancelled and successful attempts.
        let second = claim(&store);
        let result = store.publish_processing_record(&second, later.clone());
        let expected = if point == Point::ProjectionApplied {
            assert!(matches!(result, Err(Error::Storage(_))));
            store
                .fail_job(
                    second.id,
                    &second.claim_token,
                    "immutable observation conflict",
                )
                .unwrap();
            record
        } else {
            result.unwrap();
            store
                .complete_job(second.id, &second.claim_token, serde_json::json!({}))
                .unwrap();
            later
        };
        if point == Point::ProjectionApplied {
            // A failed lookup is not absence. A damaged disposable projection
            // must not admit a second publication over the valid archive record.
            let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
            db.execute(
                "UPDATE processing_observations SET record='invalid JSON' WHERE id=?",
                [expected.observation.id.to_string()],
            )
            .unwrap();
            drop(db);
            let third = claim(&store);
            assert!(matches!(
                store.publish_processing_record(&third, expected.clone()),
                Err(Error::Storage(_))
            ));
            store
                .fail_job(third.id, &third.claim_token, "invalid projection")
                .unwrap();
        }
        drop(store);
        let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        reopened.reindex().unwrap();
        assert_eq!(
            serde_json::to_value(reopened.processing_record(expected.observation.id).unwrap())
                .unwrap(),
            serde_json::to_value(expected).unwrap(),
            "{point:?}"
        );
        assert_eq!(tree_hashes(&captures), originals, "{point:?}");
        assert_eq!(
            std::fs::read_dir(root.path().join("archive/.transactions"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            std::fs::read_dir(root.path().join("archive/.staging"))
                .unwrap()
                .count(),
            0
        );
    }
}

#[test]
fn game_dat_workflow_preserves_old_snapshot_evidence_after_refresh_and_reindex() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let dat_path = root.path().join("games.dat");
    let dat = |version: &str, sha1: &str| {
        format!(
            r#"<datafile><header><name>Nintendo - Game Boy</name><version>{version}</version></header><game name="Known Game"><rom name="game.bin" size="4" sha1="{sha1}"/></game></datafile>"#
        )
    };
    std::fs::write(
        &dat_path,
        dat("1", "a17c9aaa61e80a1bf71d0d850af4e5baa9800bbd"),
    )
    .unwrap();
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    let user = store
        .create_user("game-owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let provider = Arc::new(
        LocalDatProvider::new(std::collections::BTreeMap::from([(
            "gb".into(),
            LocalDatSource {
                path: dat_path.clone(),
                system: "gb".into(),
                catalog: "No-Intro".into(),
                byte_domain: "org.junk.game.raw-bytes".into(),
                byte_domain_version: 1,
            },
        )]))
        .unwrap(),
    );
    let provider_id = ModuleId(LOCAL_DAT_PROVIDER_ID.into());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(provider_id.clone(), provider.clone())
        .unwrap()
        .with_catalog_parser(provider_id.clone(), provider)
        .unwrap();
    let collection = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Qualified games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let mut game = item(collection.id);
    game.title = "Unidentified game".into();
    game.subtitle = "NES".into();
    game.domain = ModuleData {
        module: ModuleId("org.junk.games".into()),
        schema_version: 1,
        payload: RawJson::from_value(serde_json::json!({
            "platform":"gb",
            "region":null,
            "publisher":null,
            "release_year":null
        })),
    };
    let game = Catalog::save(&*store, game, Revision(0)).unwrap();

    let import_snapshot = |service: &CollectionService| {
        let job = service
            .import_catalog_snapshot(
                &actor,
                ImportCatalogSnapshotCommand {
                    collection_id: collection.id,
                    provider: provider_id.clone(),
                    source: "gb".into(),
                },
                &command(),
            )
            .unwrap();
        provider_drain(service);
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
        SnapshotId(job.0)
    };
    let first_snapshot = import_snapshot(&service);
    service
        .activate_catalog_snapshot(&actor, collection.id, first_snapshot, &command())
        .unwrap();
    let curator_id = store
        .create_user("game-curator", "another long test password", false)
        .unwrap();
    let viewer_id = store
        .create_user("game-viewer", "a third long test password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, curator_id, Role::Curator).unwrap();
    Catalog::grant(&*store, collection.id, viewer_id, Role::Viewer).unwrap();
    let curator = Principal {
        user_id: curator_id,
        administrator: false,
        device_id: None,
    };
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert_eq!(
        service
            .curation_catalog_snapshots(&curator, collection.id, None, 10)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(matches!(
        service.catalog_snapshots(&curator, collection.id, None, 10),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.curation_catalog_snapshots(&viewer, collection.id, None, 10),
        Err(Error::Forbidden)
    ));

    let import = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "synthetic-game".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "game.bin".into(),
                    bytes: ByteLength(4),
                    sha256: None,
                }],
                association: CaptureAssociation {
                    item_id: Some(game.id),
                    ..Default::default()
                },
                expected_item_revision: Some(game.revision),
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import.id, 0, 0, b"data")
        .unwrap();
    let analysis_job = service
        .enqueue_import_analysis(
            &actor,
            import.id,
            ModuleId("org.junk.games".into()),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let analyzed = service.provisional_import(&actor, import.id).unwrap();
    assert_eq!(analyzed.candidates.len(), 1);
    let reviewed = service
        .review_provisional_import(
            &actor,
            import.id,
            ReviewImportCommand {
                expected_revision: analyzed.revision,
                identity: ImportIdentityDecision::Candidate {
                    key: analyzed.candidates[0].key.clone(),
                },
                association: analyzed.association,
                expected_item_revision: Some(game.revision),
            },
            &command(),
        )
        .unwrap();
    let publication_job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    provider_drain(&service);
    let completed_publication = service.job(&actor, publication_job).unwrap();
    assert_eq!(
        completed_publication.state,
        JobState::Completed,
        "{:?}",
        completed_publication.error
    );
    let published = service.provisional_import(&actor, import.id).unwrap();
    let capture = Catalog::capture(&*store, published.capture_id).unwrap();
    let representation = published.representation_id;

    let mismatched_snapshot_job = service
        .enqueue_processing_operation(
            &actor,
            capture.id,
            StartProcessingCommand {
                operation: OperationId::new("org.junk.games.catalog-verification").unwrap(),
                operation_version: 1,
                representation_id: representation,
                snapshot_id: Some(first_snapshot),
                selection: RawJson::from_value(serde_json::json!({
                    "snapshot_id":SnapshotId::new(),
                    "system":"gb",
                    "input":"raw_files"
                })),
            },
            &command(),
        )
        .unwrap_err();
    assert!(matches!(mismatched_snapshot_job, Error::Invalid(_)));
    assert!(!service.run_next_job("mismatched-snapshot").unwrap());

    let operation = service
        .enqueue_processing_operation(
            &actor,
            capture.id,
            StartProcessingCommand {
                operation: OperationId::new("org.junk.games.catalog-verification").unwrap(),
                operation_version: 1,
                representation_id: representation,
                snapshot_id: Some(first_snapshot),
                selection: RawJson::from_value(serde_json::json!({
                    "snapshot_id":first_snapshot,
                    "system":"gb",
                    "input":"raw_files"
                })),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let completed_operation = service.job(&actor, operation).unwrap();
    assert_eq!(
        completed_operation.state,
        JobState::Completed,
        "{:?}",
        completed_operation.error
    );

    let dat_metadata = service
        .refresh_provider_metadata(
            &actor,
            game.id,
            RefreshProviderMetadataCommand {
                expected_revision: Revision(0),
                snapshot_id: first_snapshot,
                source_observation_id: Some(ObservationId(operation.0)),
                artwork: vec![],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(dat_metadata.observations.len(), 1);
    assert_ne!(dat_metadata.observations[0].id.0, operation.0);
    assert_ne!(dat_metadata.observations[0].id.0, first_snapshot.0);
    assert_eq!(
        dat_metadata.observations[0].candidates[0].title.value,
        "Known Game"
    );
    assert!(dat_metadata.observations[0].candidates[0].complete_identity);
    assert_eq!(
        dat_metadata.observations[0].candidates[0].provider_priority,
        10
    );
    assert_eq!(
        dat_metadata.display.as_ref().unwrap().title.value,
        "Unidentified game",
        "DAT enrichment does not overwrite inventory-derived manual authority"
    );

    std::fs::write(
        &dat_path,
        dat("2", "580393f5a94fb469585f5dd2a6859a4aab899f37"),
    )
    .unwrap();
    let second_snapshot = import_snapshot(&service);
    service
        .activate_catalog_snapshot(&actor, collection.id, second_snapshot, &command())
        .unwrap();
    let statuses = service
        .catalog_snapshots(&actor, collection.id, None, 10)
        .unwrap();
    assert_eq!(statuses.items.len(), 2);
    assert!(
        statuses
            .items
            .iter()
            .any(|value| value.snapshot.id == first_snapshot && !value.active)
    );
    assert!(
        statuses
            .items
            .iter()
            .any(|value| value.snapshot.id == second_snapshot && value.active)
    );
    assert!(matches!(
        service.catalog_snapshots(&actor, collection.id, Some(SnapshotId::new()), 10),
        Err(Error::Invalid(_))
    ));

    let summaries = service
        .capture_processing_summaries(&actor, capture.id, representation, None, 20)
        .unwrap();
    assert!(
        summaries
            .items
            .iter()
            .any(|summary| summary.snapshot_id == Some(first_snapshot)
                && summary.result.get().contains("unique_complete_match"))
    );
    assert!(
        summaries
            .items
            .iter()
            .any(|summary| summary.observation_id == ObservationId(analysis_job.0))
    );

    store.reindex().unwrap();
    assert_eq!(
        store
            .snapshot(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: first_snapshot,
            })
            .unwrap()
            .digest,
        Digest::sha256(dat("1", "a17c9aaa61e80a1bf71d0d850af4e5baa9800bbd").as_bytes())
    );
    assert_eq!(
        store.active_game_snapshots(collection.id).unwrap(),
        vec![second_snapshot]
    );
    let rebuilt_metadata = service.metadata_view(&actor, game.id).unwrap();
    assert_eq!(rebuilt_metadata.candidates.len(), 1);
    assert_eq!(rebuilt_metadata.candidates[0].title.value, "Known Game");
}

#[test]
fn music_cd_workflow_publishes_shared_accuraterip_results_and_survives_reindex() {
    let (root, store, actor, base_service, collection) = setup();
    let frames = 451_u64 * 588;
    let mut pcm = Vec::with_capacity((frames * 4) as usize);
    for _ in 0..frames {
        pcm.extend_from_slice(&[1, 0, 0, 0]);
    }
    let checksum = ((2940_u64 + (frames - 2940)) * (frames - 5879) / 2) as u32;
    let id1 = 451_u32;
    let id2 = 903_u32;
    let cddb = 0x0200_0601_u32;
    let mut dbar = vec![1];
    dbar.extend_from_slice(&id1.to_le_bytes());
    dbar.extend_from_slice(&id2.to_le_bytes());
    dbar.extend_from_slice(&cddb.to_le_bytes());
    dbar.push(17);
    dbar.extend_from_slice(&checksum.to_le_bytes());
    dbar.extend_from_slice(&0_u32.to_le_bytes());
    let unavailable = Arc::new(AtomicBool::new(true));
    let no_data = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(FixtureAccurateRipProvider {
        bytes: dbar,
        unavailable: unavailable.clone(),
        no_data: no_data.clone(),
    });
    let parser = Arc::new(
        AccurateRipProvider::with_test_origin(
            "junk-collector-test/1",
            "http://127.0.0.1:1/",
            std::time::Duration::from_millis(50),
        )
        .unwrap(),
    );
    let provider_id = ModuleId(ACCURATERIP_PROVIDER_ID.into());
    let service = base_service
        .with_streaming_provider(
            provider_id.clone(),
            Arc::new(collector_app::BoundedProviderAdapter(provider)),
        )
        .unwrap()
        .with_catalog_parser(provider_id.clone(), parser)
        .unwrap();
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let created = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "synthetic-bin-cue".into(),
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
        .stage_provisional_import_chunk(&actor, created.id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, created.id, 1, 0, &pcm)
        .unwrap();
    let analysis_job = service
        .enqueue_import_analysis(
            &actor,
            created.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("music-import-analysis").unwrap());
    assert_eq!(
        service.job(&actor, analysis_job).unwrap().state,
        JobState::Completed
    );
    let analyzed = service.provisional_import(&actor, created.id).unwrap();
    assert!(analyzed.candidates.is_empty());
    let reviewed = service
        .review_provisional_import(
            &actor,
            created.id,
            ReviewImportCommand {
                expected_revision: analyzed.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let publication = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    assert!(service.run_next_job("music-publication").unwrap());
    assert_eq!(
        service.job(&actor, publication).unwrap().state,
        JobState::Completed
    );
    let published = service.provisional_import(&actor, created.id).unwrap();
    // Imported structure is enough for response selection. A planning read must
    // not open the audio payload, even when it has become unavailable on disk.
    let payloads = files_named(&root.path().join("archive"), "disc.bin");
    assert!(!payloads.is_empty());
    for path in &payloads {
        std::fs::rename(path, path.with_extension("bin-unavailable")).unwrap();
    }
    let import_plan = service
        .processing_plan(
            &actor,
            published.capture_id,
            StartProcessingCommand {
                operation: OperationId::new(
                    collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                )
                .unwrap(),
                operation_version: 1,
                representation_id: published.representation_id,
                snapshot_id: None,
                selection: RawJson::from_value(serde_json::json!({"maximum_offset":0})),
            },
        )
        .unwrap();
    for path in &payloads {
        std::fs::rename(path.with_extension("bin-unavailable"), path).unwrap();
    }
    assert_eq!(
        import_plan.accuraterip_query.unwrap(),
        collector_modules::music::catalog::DbarQuery {
            track_count: 1,
            accuraterip_id1: id1,
            accuraterip_id2: id2,
            cddb_id: cddb,
        }
    );
    assert_eq!(import_plan.files.len(), 1);
    assert_eq!(
        import_plan.blockers,
        ["Choose an AccurateRip response for this disc before checking."]
    );
    assert_eq!(
        import_plan.accuraterip_structure_observation_id,
        Some(ObservationId(analysis_job.0))
    );
    // Fetch directly from imported layout, without manufacturing a second check.
    unavailable.store(false, Ordering::SeqCst);
    let import_acquisition = service
        .enqueue_accuraterip_acquisition(
            &actor,
            published.capture_id,
            AcquireAccurateRipCommand {
                representation_id: published.representation_id,
                structure_observation_id: import_plan.accuraterip_structure_observation_id.unwrap(),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, import_acquisition).unwrap().state,
        JobState::Completed
    );
    unavailable.store(true, Ordering::SeqCst);
    let structure_job = service
        .enqueue_processing_operation(
            &actor,
            published.capture_id,
            StartProcessingCommand {
                operation: OperationId::new(collector_modules::music::CD_STRUCTURE_OPERATION)
                    .unwrap(),
                operation_version: 1,
                representation_id: published.representation_id,
                snapshot_id: None,
                selection: RawJson::from_value(serde_json::json!({
                    "package_kind":"cue",
                    "anchor_file_index":0
                })),
            },
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("music-structure").unwrap());
    assert_eq!(
        service.job(&actor, structure_job).unwrap().state,
        JobState::Completed
    );

    // Acquisition enforces collection roles before inspecting structural evidence.
    let viewer_id = store
        .create_user("cd-viewer", "viewer password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.enqueue_accuraterip_acquisition(
            &viewer,
            published.capture_id,
            AcquireAccurateRipCommand {
                representation_id: published.representation_id,
                structure_observation_id: ObservationId(structure_job.0)
            },
            &command()
        ),
        Err(Error::Forbidden)
    ));

    let acquire = |service: &CollectionService| {
        service
            .enqueue_accuraterip_acquisition(
                &actor,
                published.capture_id,
                AcquireAccurateRipCommand {
                    representation_id: published.representation_id,
                    structure_observation_id: ObservationId(structure_job.0),
                },
                &command(),
            )
            .unwrap()
    };
    let outage_job = acquire(&service);
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, outage_job).unwrap().state,
        JobState::Failed
    );
    assert!(Catalog::capture(&*store, published.capture_id).is_ok());
    unavailable.store(false, Ordering::SeqCst);
    service.retry_job(&actor, outage_job, &command()).unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, outage_job).unwrap().state,
        JobState::Completed
    );
    let first_snapshot = service
        .curation_catalog_snapshots(&actor, collection.id, None, 10)
        .unwrap()
        .items[0]
        .snapshot
        .id;

    let cancelled_job = acquire(&service);
    service
        .cancel_job(&actor, cancelled_job, &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, cancelled_job).unwrap().state,
        JobState::Cancelled
    );

    let refreshed_job = acquire(&service);
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, refreshed_job).unwrap().state,
        JobState::Completed
    );
    let snapshots = service
        .curation_catalog_snapshots(&actor, collection.id, None, 10)
        .unwrap();
    assert_eq!(
        snapshots.items.len(),
        1,
        "identical AccurateRip responses do not create permanent snapshots"
    );
    let second_snapshot = completed_provider_snapshot(&service, &actor, refreshed_job);
    assert_eq!(second_snapshot, first_snapshot);

    let verification_command = |snapshot_id| StartProcessingCommand {
        operation: OperationId::new(collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION)
            .unwrap(),
        operation_version: 1,
        representation_id: published.representation_id,
        snapshot_id: Some(snapshot_id),
        selection: RawJson::from_value(serde_json::json!({
            "anchor_file_index":0,"snapshot_id":snapshot_id,"maximum_offset":0
        })),
    };
    let matching_plan = service
        .processing_plan(
            &actor,
            published.capture_id,
            verification_command(first_snapshot),
        )
        .unwrap();
    let expected_query = matching_plan.accuraterip_query.unwrap();
    assert!(matching_plan.blockers.is_empty());
    assert_eq!(expected_query.accuraterip_id1, id1);
    assert_eq!(expected_query.accuraterip_id2, id2);
    assert_eq!(expected_query.cddb_id, cddb);
    // Omitting the envelope reference cannot bypass the prerequisite by leaving
    // a valid response ID only inside the module selection.
    let mut unfrozen_reference = verification_command(first_snapshot);
    unfrozen_reference.snapshot_id = None;
    assert!(matches!(
        service
            .processing_plan(&actor, published.capture_id, unfrozen_reference.clone())
            .unwrap()
            .state,
        collector_app::ScanState::Blocked
    ));
    assert!(matches!(
        service.enqueue_processing_operation(
            &actor,
            published.capture_id,
            unfrozen_reference,
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    // Equal track counts alone cannot choose a reference: each disc ID matters.
    for field in [
        "track_count",
        "accuraterip_id1",
        "accuraterip_id2",
        "cddb_id",
    ] {
        let mut query = serde_json::to_value(&expected_query).unwrap();
        query[field] = serde_json::json!(query[field].as_u64().unwrap() + 1);
        let foreign = SnapshotRecord {
            acquisition_key: None,
            id: SnapshotId::new(),
            collection_id: collection.id,
            provider: ModuleId("org.junk.providers.accuraterip".into()),
            media_type: "application/vnd.accuraterip.dbar".into(),
            bytes: ByteLength(0),
            digest: Digest::sha256(&[]),
            parsed_observation: RawJson::from_value(serde_json::json!({
                "schema_version":1,"query":query,"outcome":"no_data","response_count":0
            })),
            created_at: chrono::Utc::now(),
        };
        let claim = snapshot_claim(&store, collection.id);
        store
            .publish_snapshot(
                &claim,
                foreign.clone(),
                &mut std::io::Cursor::new(Vec::<u8>::new()),
                &mut || Ok(false),
            )
            .unwrap();
        store
            .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
            .unwrap();
        let request = verification_command(foreign.id);
        let plan = service
            .processing_plan(&actor, published.capture_id, request.clone())
            .unwrap();
        assert!(
            matches!(plan.state, collector_app::ScanState::Blocked),
            "{field}"
        );
        assert!(!plan.blockers.is_empty(), "{field}");
        assert!(
            matches!(
                service.enqueue_processing_operation(
                    &actor,
                    published.capture_id,
                    request,
                    &command()
                ),
                Err(Error::Invalid(_))
            ),
            "{field}"
        );
    }

    for snapshot_id in [first_snapshot, second_snapshot] {
        let verification = service
            .enqueue_processing_operation(
                &actor,
                published.capture_id,
                StartProcessingCommand {
                    operation: OperationId::new(
                        collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                    )
                    .unwrap(),
                    operation_version: 1,
                    representation_id: published.representation_id,
                    snapshot_id: Some(snapshot_id),
                    selection: RawJson::from_value(serde_json::json!({
                        "package_kind":"cue",
                        "anchor_file_index":0,
                        "snapshot_id":snapshot_id,
                        "maximum_offset":0
                    })),
                },
                &command(),
            )
            .unwrap();
        assert!(service.run_next_job("accuraterip-verification").unwrap());
        let job = service.job(&actor, verification).unwrap();
        assert_eq!(job.state, JobState::Completed, "{:?}", job.error);
    }
    let summaries = service
        .capture_processing_summaries(
            &actor,
            published.capture_id,
            published.representation_id,
            None,
            20,
        )
        .unwrap();
    let verified = summaries.items.iter().filter(|summary| {
        summary.operation.as_str() == collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION
            && summary.result.get().contains("\"status\":\"verified\"")
            && summary.result.get().contains("\"computed_offset\":0")
    });
    let verified = verified.collect::<Vec<_>>();
    assert_eq!(verified.len(), 1); // Identical actual checks share a result.
    assert_eq!(verified[0].occurrences, 2);
    // Equal verified labels with different evaluated offset coverage are not the same result.
    let wider=service.enqueue_processing_operation(&actor,published.capture_id,StartProcessingCommand {
        operation:OperationId::new(collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION).unwrap(),operation_version:1,
        representation_id:published.representation_id,snapshot_id:Some(first_snapshot),
        selection:RawJson::from_value(serde_json::json!({"package_kind":"cue","anchor_file_index":0,"snapshot_id":first_snapshot,"maximum_offset":1})),
    },&command()).unwrap();
    service.run_next_job("wider-coverage").unwrap();
    assert_eq!(
        service.job(&actor, wider).unwrap().state,
        JobState::Completed
    );
    let wider_summary = service
        .capture_processing_summaries(
            &actor,
            published.capture_id,
            published.representation_id,
            None,
            20,
        )
        .unwrap();
    let verified_groups = wider_summary
        .items
        .iter()
        .filter(|s| {
            s.operation.as_str() == collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION
        })
        .collect::<Vec<_>>();
    assert_eq!(verified_groups.len(), 2);
    assert!(
        verified_groups
            .iter()
            .any(|s| s.observation_id == ObservationId(wider.0) && s.occurrences == 1)
    );

    let collection_dir = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let snapshot_payload = collection_dir
        .join("snapshots")
        .join(first_snapshot.to_string())
        .join("payload/source.bin");
    let original_snapshot = std::fs::read(&snapshot_payload).unwrap();
    let mut corrupted_snapshot = original_snapshot.clone();
    corrupted_snapshot[0] ^= 0xff;
    std::fs::write(&snapshot_payload, corrupted_snapshot).unwrap();
    let corrupt_verification = service
        .enqueue_processing_operation(
            &actor,
            published.capture_id,
            StartProcessingCommand {
                operation: OperationId::new(
                    collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                )
                .unwrap(),
                operation_version: 1,
                representation_id: published.representation_id,
                snapshot_id: Some(first_snapshot),
                selection: RawJson::from_value(serde_json::json!({
                    "package_kind":"cue",
                    "anchor_file_index":0,
                    "snapshot_id":first_snapshot,
                    "maximum_offset":0
                })),
            },
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("corrupt-snapshot").unwrap());
    assert_eq!(
        service.job(&actor, corrupt_verification).unwrap().state,
        JobState::Failed
    );
    std::fs::write(&snapshot_payload, original_snapshot).unwrap();
    service
        .retry_job(&actor, corrupt_verification, &command())
        .unwrap();
    assert!(service.run_next_job("restored-snapshot").unwrap());
    assert_eq!(
        service.job(&actor, corrupt_verification).unwrap().state,
        JobState::Completed
    );
    no_data.store(true, Ordering::SeqCst);
    let no_data_acquisition = acquire(&service);
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, no_data_acquisition).unwrap().state,
        JobState::Completed
    );
    let no_data_snapshot = service
        .curation_catalog_snapshots(&actor, collection.id, None, 10)
        .unwrap()
        .items
        .into_iter()
        .find(|value| value.snapshot.parsed_observation.get().contains("no_data"))
        .unwrap()
        .snapshot
        .id;
    let repeated_no_data = acquire(&service);
    provider_drain(&service);
    assert_eq!(
        completed_provider_snapshot(&service, &actor, repeated_no_data),
        no_data_snapshot
    );
    assert_ne!(
        no_data_snapshot, first_snapshot,
        "no-data is distinct from successful data"
    );
    let no_data_verification = service
        .enqueue_processing_operation(
            &actor,
            published.capture_id,
            StartProcessingCommand {
                operation: OperationId::new(
                    collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                )
                .unwrap(),
                operation_version: 1,
                representation_id: published.representation_id,
                snapshot_id: Some(no_data_snapshot),
                selection: RawJson::from_value(serde_json::json!({
                    "package_kind":"cue",
                    "anchor_file_index":0,
                    "snapshot_id":no_data_snapshot,
                    "maximum_offset":0
                })),
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .run_next_job("accuraterip-no-data-verification")
            .unwrap()
    );
    assert_eq!(
        service.job(&actor, no_data_verification).unwrap().state,
        JobState::Completed
    );
    assert!(
        service
            .capture_processing_summaries(
                &actor,
                published.capture_id,
                published.representation_id,
                None,
                20,
            )
            .unwrap()
            .items
            .iter()
            .any(|summary| summary.snapshot_id == Some(no_data_snapshot)
                && summary.result.get().contains("\"status\":\"no_data\""))
    );
    store.reindex().unwrap();
    for snapshot_id in [first_snapshot, second_snapshot] {
        assert!(
            store
                .snapshot(SnapshotQuery {
                    collection_id: collection.id,
                    snapshot_id
                })
                .is_ok()
        );
    }

    // Exercise both an unsupported lead-in and a complete supported raw package.
    for supported in [false, true] {
        let toc = if supported {
            synthetic_redumper_toc(0, 451)
        } else {
            synthetic_redumper_toc(-45_150, -45_149)
        };
        let mut raw = if supported {
            vec![0_u8; 45_150 * 2352]
        } else {
            Vec::new()
        };
        if supported {
            raw.extend_from_slice(&pcm);
        } else {
            raw.resize(2352, 0);
        }
        let sectors = raw.len() / 2352;
        let redumper_files = [
            ("rip.toc", toc),
            ("rip.scram", raw),
            ("rip.state", vec![4_u8; sectors * 588]),
            ("rip.subcode", vec![0_u8; sectors * 96]),
        ];
        let redumper = service
            .create_provisional_import(
                &actor,
                CreateImportCommand {
                    collection_id: collection.id,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "synthetic-redumper".into(),
                    },
                    files: redumper_files
                        .iter()
                        .map(|(name, bytes)| UploadFile {
                            visibility: Default::default(),
                            name: (*name).into(),
                            bytes: ByteLength(bytes.len() as u64),
                            sha256: None,
                        })
                        .collect(),
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                },
                &command(),
            )
            .unwrap();
        for (index, (_, bytes)) in redumper_files.iter().enumerate() {
            for (chunk, bytes) in bytes.chunks(1024 * 1024).enumerate() {
                service
                    .stage_provisional_import_chunk(
                        &actor,
                        redumper.id,
                        index,
                        (chunk * 1024 * 1024) as u64,
                        bytes,
                    )
                    .unwrap();
            }
        }
        let redumper_analysis = service
            .enqueue_import_analysis(
                &actor,
                redumper.id,
                ModuleId("org.junk.music".into()),
                &command(),
            )
            .unwrap();
        assert!(service.run_next_job("redumper-analysis").unwrap());
        assert_eq!(
            service.job(&actor, redumper_analysis).unwrap().state,
            JobState::Completed
        );
        let analyzed = service.provisional_import(&actor, redumper.id).unwrap();
        assert_eq!(
            analyzed
                .limitations
                .iter()
                .any(|value| value.contains("lead-in")),
            !supported
        );
        let reviewed = service
            .review_provisional_import(
                &actor,
                redumper.id,
                ReviewImportCommand {
                    expected_revision: analyzed.revision,
                    identity: ImportIdentityDecision::Unidentified,
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                },
                &command(),
            )
            .unwrap();
        let redumper_publication = service
            .enqueue_import_publication(&actor, reviewed.id, &command())
            .unwrap();
        assert!(service.run_next_job("redumper-publication").unwrap());
        assert_eq!(
            service.job(&actor, redumper_publication).unwrap().state,
            JobState::Completed
        );
        let redumper = service.provisional_import(&actor, redumper.id).unwrap();
        let redumper_structure = service
            .enqueue_processing_operation(
                &actor,
                redumper.capture_id,
                StartProcessingCommand {
                    operation: OperationId::new(collector_modules::music::CD_STRUCTURE_OPERATION)
                        .unwrap(),
                    operation_version: 1,
                    representation_id: redumper.representation_id,
                    snapshot_id: None,
                    selection: RawJson::from_value(serde_json::json!({
                        "package_kind":"redumper",
                        "anchor_file_index":0
                    })),
                },
                &command(),
            )
            .unwrap();
        assert!(service.run_next_job("redumper-structure").unwrap());
        assert_eq!(
            service.job(&actor, redumper_structure).unwrap().state,
            JobState::Completed
        );
        let redumper_verification = service
            .enqueue_processing_operation(
                &actor,
                redumper.capture_id,
                StartProcessingCommand {
                    operation: OperationId::new(
                        collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                    )
                    .unwrap(),
                    operation_version: 1,
                    representation_id: redumper.representation_id,
                    snapshot_id: Some(first_snapshot),
                    selection: RawJson::from_value(serde_json::json!({
                        "package_kind":"redumper",
                        "anchor_file_index":0,
                        "snapshot_id":first_snapshot,
                        "maximum_offset":0
                    })),
                },
                &command(),
            )
            .unwrap();
        assert!(service.run_next_job("redumper-verification").unwrap());
        assert_eq!(
            service.job(&actor, redumper_verification).unwrap().state,
            JobState::Completed
        );
        let redumper_summaries = service
            .capture_processing_summaries(
                &actor,
                redumper.capture_id,
                redumper.representation_id,
                None,
                10,
            )
            .unwrap();
        assert!(redumper_summaries.items.iter().any(|summary| {
            summary.operation.as_str()
                == collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION
                && if supported {
                    matches!(summary.support, OperationSupport::Supported)
                        && summary.result.get().contains("\"status\":\"verified\"")
                } else {
                    matches!(
                        summary.support,
                        OperationSupport::UnavailableDependency { .. }
                    )
                }
        }));
        assert!(Catalog::capture(&*store, redumper.capture_id).is_ok());
        store.reindex().unwrap();
        assert!(
            store
                .processing_record(ObservationId(redumper_structure.0))
                .is_ok()
        );
    }
    drop(service);
    drop(store);
    let restored = Store::open(
        root.path().join("archive"),
        root.path().join("reindexed-state"),
    )
    .unwrap();
    assert!(
        restored
            .processing_record(ObservationId(structure_job.0))
            .is_ok()
    );
}

#[test]
fn metadata_refresh_receipt_recovers_after_revision_commit_before_projection() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    drop(service);
    drop(store);

    let faulted = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::RevisionCommitted,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(faulted.clone(), Arc::new(Registry::builtins()));
    let context = command();
    let request = RefreshMetadataCommand {
        source_import: None,
        expected_revision: Revision(0),
        observation: MetadataRefreshObservation {
            id: ObservationId::new(),
            outcome: MetadataRefreshOutcome::NoMatch,
            candidates: vec![],
            raw_observation: RawJson::from_json(r#"{"outage":false,"extra":null}"#).unwrap(),
            observed_at: chrono::Utc::now(),
        },
    };
    assert!(matches!(
        service.refresh_metadata(&actor, saved.id, request.clone(), &context),
        Err(Error::Unavailable(_))
    ));
    drop(service);
    drop(faulted);

    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    let recovered = service
        .refresh_metadata(&actor, saved.id, request, &context)
        .unwrap();
    assert_eq!(recovered.revision, Revision(1));
    assert_eq!(recovered.observations.len(), 1);
    assert_eq!(
        service.metadata_view(&actor, saved.id).unwrap().revision,
        Revision(1)
    );
}

#[test]
fn unattached_import_publication_commits_preallocated_capture_payload_and_evidence_once() {
    let (root, store, actor, service, collection) = setup();
    let reviewed =
        reviewed_unattached_import(&service, &actor, collection.id, "publish-unattached");
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    assert!(service.run_next_job("publication-worker").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let published = service.provisional_import(&actor, reviewed.id).unwrap();
    assert_eq!(published.phase, ImportPhase::Published);
    let capture = Catalog::capture(&*store, reviewed.capture_id).unwrap();
    assert_eq!(capture.association, CaptureAssociation::default());
    assert_eq!(capture.representations[0].id, reviewed.representation_id);
    assert_eq!(
        capture.representations[0].files[0].digest,
        Digest::sha256(b"data")
    );
    let private = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let evidence: String = private
        .query_row(
            "SELECT record FROM evidence WHERE id=?",
            [EvidenceId(reviewed.id.0).to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let evidence: serde_json::Value = serde_json::from_str(&evidence).unwrap();
    assert!(evidence["item_id"].is_null());
    assert_eq!(
        evidence["representation_ids"][0],
        reviewed.representation_id.to_string()
    );
    let payload = find_file_with_bytes(&root.path().join("archive"), b"data").unwrap();
    assert!(
        payload
            .to_string_lossy()
            .contains(&reviewed.capture_id.to_string())
    );
    drop(private);
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert_eq!(
        Catalog::capture(&reopened, reviewed.capture_id)
            .unwrap()
            .revision,
        Revision(1)
    );
    assert_eq!(
        reopened.import_record(reviewed.id).unwrap().view.phase,
        ImportPhase::Published
    );
}

/// Two publish jobs for one import: the first moves the files into place and
/// then fails before its revision is saved. The second finds the files there.
/// Undoing the first at the next start must not take away files the saved
/// capture uses.
#[test]
fn undoing_a_failed_import_publication_keeps_files_another_publication_reused() {
    let (root, store, actor, service, collection) = setup();
    let reviewed = reviewed_unattached_import(&service, &actor, collection.id, "publish-twice");
    let first = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    let second = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    assert_ne!(first, second);
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::PayloadPublished,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    while service.run_next_job("publication-worker").unwrap() {}
    drop(service);
    drop(store);

    // The next start undoes whatever didn't finish; publishing again after
    // that must leave the capture with its files.
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    if Catalog::capture(&*store, reviewed.capture_id).is_err() {
        service.retry_job(&actor, second, &command()).unwrap();
        while service.run_next_job("publication-worker").unwrap() {}
    }
    let capture = Catalog::capture(&*store, reviewed.capture_id).unwrap();
    assert_eq!(
        capture.representations[0].files[0].digest,
        Digest::sha256(b"data")
    );
    let payload = find_file_with_bytes(&root.path().join("archive"), b"data")
        .expect("the saved capture's original file is still in the archive");
    assert!(
        payload
            .to_string_lossy()
            .contains(&reviewed.capture_id.to_string())
    );
}

#[test]
fn queued_import_publication_cancellation_retains_scratch_without_publishing() {
    let (root, store, actor, service, collection) = setup();
    let reviewed = reviewed_unattached_import(&service, &actor, collection.id, "cancel-publish");
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.cancel_job(&actor, job, &command()).unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Cancelled);
    assert_eq!(
        service
            .provisional_import(&actor, reviewed.id)
            .unwrap()
            .phase,
        ImportPhase::Cancelled
    );
    assert!(matches!(
        Catalog::capture(&*store, reviewed.capture_id),
        Err(Error::NotFound)
    ));
    assert!(
        root.path()
            .join("state/imports")
            .join(reviewed.id.to_string())
            .join("0.part")
            .exists()
    );
}

#[test]
fn import_publication_returns_to_review_when_the_associated_item_changes() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let staged = staged_import(&service, &actor, collection.id, "publication-race");
    let reviewed = service
        .review_provisional_import(
            &actor,
            staged.id,
            ReviewImportCommand {
                expected_revision: staged.revision,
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
    let mut changed = saved.clone();
    changed.title = "Changed during review".into();
    save_inventory(&service, &actor, changed, saved.revision).unwrap();

    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    assert!(service.run_next_job("publication-race-worker").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Failed);
    let preserved = service.provisional_import(&actor, reviewed.id).unwrap();
    assert_eq!(preserved.phase, ImportPhase::AwaitingReview);
    assert_eq!(
        serde_json::to_value(&preserved.review).unwrap(),
        serde_json::to_value(&reviewed.review).unwrap()
    );
    assert_eq!(preserved.association, reviewed.association);
    assert!(matches!(
        Catalog::capture(&*store, reviewed.capture_id),
        Err(Error::NotFound)
    ));
}

#[test]
fn published_import_staging_recovery_retains_bytes_until_archive_is_available() {
    let (root, store, actor, service, collection) = setup();
    let import = reviewed_unattached_import(&service, &actor, collection.id, "staging-recovery");
    service
        .enqueue_import_publication(&actor, import.id, &command())
        .unwrap();
    service.run_next_job("publisher").unwrap();

    let staging = root
        .path()
        .join("state/imports")
        .join(import.id.to_string());
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("0.part"), b"data").unwrap();
    std::fs::write(staging.join("unknown"), b"retain").unwrap();
    let capture = store.capture(import.capture_id).unwrap();
    let archive_collection = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let master = archive_collection
        .join("captures")
        .join(capture.id.to_string())
        .join("payload")
        .join(import.representation_id.to_string())
        .join(&capture.representations[0].files[0].name);
    let held = master.with_extension("held");
    std::fs::rename(&master, &held).unwrap();
    assert!(store.reconcile_guided_cleanup().is_err());
    assert_eq!(std::fs::read(staging.join("0.part")).unwrap(), b"data");
    std::fs::rename(&held, &master).unwrap();
    drop(service);
    drop(store);

    let _reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(!staging.join("0.part").exists());
    assert_eq!(std::fs::read(staging.join("unknown")).unwrap(), b"retain");
    assert_eq!(std::fs::read(master).unwrap(), b"data");
}

#[test]
fn removed_item_finishes_an_already_committed_import_receipt() {
    let (_root, reopened, actor, service, saved, import, job) = import_crashed_after_commit();
    let current = Catalog::item(&*reopened, saved.id).unwrap();
    service
        .set_item_removed(&actor, saved.id, current.revision, true, &command())
        .unwrap();
    assert_ne!(service.job(&actor, job).unwrap().state, JobState::Cancelled);
    service.run_next_job("new-process").unwrap();
    let outcome = service.job(&actor, job).unwrap();
    assert_eq!(outcome.state, JobState::Completed, "{outcome:?}");
    assert_eq!(
        service.provisional_import(&actor, import.id).unwrap().phase,
        ImportPhase::Published
    );
    assert!(Catalog::item(&*reopened, saved.id).unwrap().deleted);
    assert_eq!(Catalog::evidence(&*reopened, saved.id).unwrap().len(), 1);
}

#[test]
fn capture_publication_rechecks_policy_after_staging() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "disc.bin".into(),
                bytes: ByteLength(4),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, b"data")
        .unwrap();
    service
        .enqueue_upload_commit(&actor, upload.id, &command())
        .unwrap();
    let claim = store.claim_job("policy-boundary", 30).unwrap().unwrap();
    let mut checked = false;
    let result = store.commit_upload_for_job(claim.id, &claim.claim_token, &mut || {
        checked = true;
        Err(Error::Forbidden)
    });
    assert!(checked);
    assert!(matches!(result, Err(Error::Forbidden)));
    assert!(store.item(saved.id).unwrap().captures.is_empty());
    // Retained staged bytes can be published on an authorized retry.
    let committed = store
        .commit_upload_for_job(claim.id, &claim.claim_token, &mut || Ok(()))
        .unwrap();
    assert_eq!(committed.captures.len(), 1);
}

#[test]
fn provisional_publication_policy_failure_keeps_staged_bytes() {
    let (_root, store, actor, service, collection) = setup();
    let reviewed = reviewed_unattached_import(&service, &actor, collection.id, "policy-check");
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    let claim = store.claim_job("policy-worker", 30).unwrap().unwrap();
    let mut checked = false;
    assert!(matches!(
        store.publish_import_for_job(reviewed.id, job, &claim.claim_token, &mut || {
            checked = true;
            Err(Error::Forbidden)
        }),
        Err(Error::Forbidden)
    ));
    assert!(checked);
    assert!(matches!(
        Catalog::capture(&*store, reviewed.capture_id),
        Err(Error::NotFound)
    ));
    let published = store
        .publish_import_for_job(reviewed.id, job, &claim.claim_token, &mut || Ok(()))
        .unwrap();
    assert_eq!(published.view.phase, ImportPhase::Published);
}

#[test]
fn domain_patch_receipts_bind_original_request_not_resolved_payload() {
    let (_root, store, actor, service, collection) = setup();
    let id = ItemId::new();
    let edit = |fields: serde_json::Value| -> collector_app::SaveItemEditCommand {
        serde_json::from_value(serde_json::json!({
            "collection_id":collection.id,"title":"Patch replay","subtitle":"",
            "identity_link":{"kind":"none"},"domain_edit":{"module":"org.junk.music","fields":fields},
            "identity":"unidentified","translations":[],"identifiers":[],"wishlist":false
        })).unwrap()
    };
    let first = edit(serde_json::json!({"artist":"A"}));
    let key = command();
    let created = service
        .save_item_edit(&actor, id, first.clone(), Revision(0), &key)
        .unwrap();
    let later = service
        .save_item_edit(
            &actor,
            id,
            edit(serde_json::json!({"release_year":2001})),
            created.revision,
            &command(),
        )
        .unwrap();
    let replayed = service
        .save_item_edit(&actor, id, first, Revision(0), &key)
        .unwrap();
    assert_eq!(replayed.revision, created.revision);
    assert_eq!(store.item(id).unwrap().revision, later.revision);
    assert_eq!(
        store
            .item(id)
            .unwrap()
            .domain
            .payload
            .parse::<serde_json::Value>()
            .unwrap()["release_year"],
        2001
    );
    assert!(matches!(
        service.save_item_edit(
            &actor,
            id,
            edit(serde_json::json!({"artist":"A","release_year":2001})),
            Revision(0),
            &key
        ),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn derivative_jobs_converge_replay_keep_track_ownership_and_survive_item_edits_reindex() {
    let (_root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = Arc::new(service.with_audio_converter(encoder.clone()));
    let key = command();
    let first = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &key,
        )
        .unwrap();
    assert_eq!(
        first,
        service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &key
            )
            .unwrap()
    );
    let duplicate = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    let second = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 2),
            &command(),
        )
        .unwrap();
    std::thread::scope(|scope| {
        for _ in 0..3 {
            let service = &service;
            scope.spawn(move || service.run_next_job("derivative-worker").unwrap());
        }
    });
    while service.run_next_job("derivative-worker").unwrap() {}
    for job in [first, duplicate, second] {
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    }
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 3);
    assert_eq!(capture.revision, Revision(3));
    for representation in &capture.representations[1..] {
        assert_eq!(representation.files.len(), 1);
        let recipe = store.recipe(RecipeId(representation.id.0)).unwrap();
        assert_eq!(recipe.tracks.len(), 1);
        assert_eq!(
            recipe.tracks[0].length.0,
            if recipe.tracks[0].position == 1 {
                3 * 588
            } else {
                2 * 588
            }
        );
        assert_eq!(
            recipe.tracks[0].start.0,
            if recipe.tracks[0].position == 1 {
                0
            } else {
                3 * 588
            }
        );
    }
    let draft = item(collection.id);
    let saved = service
        .save_item(
            &actor,
            draft.id,
            SaveItemCommand::from(draft),
            Revision(0),
            &command(),
        )
        .unwrap();
    let mut associated = capture.clone();
    associated.association.item_id = Some(saved.id);
    Catalog::save_capture(store.as_ref(), associated, capture.revision).unwrap();
    assert_eq!(
        service
            .browse_presented(
                &actor,
                BrowseQuery {
                    listening_only: false,
                    filter: BrowseFilter::Playable,
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .iter()
            .map(|v| v.id)
            .collect::<Vec<_>>(),
        vec![saved.id]
    );

    let mut edit = Catalog::item(store.as_ref(), saved.id).unwrap();
    edit.title = "Manual edit survives".into();
    let rev = edit.revision;
    service
        .save_item(
            &actor,
            edit.id,
            SaveItemCommand::from(edit),
            rev,
            &command(),
        )
        .unwrap();
    store.reindex().unwrap();
    let edited = Catalog::item(store.as_ref(), saved.id).unwrap();
    assert_eq!(edited.title, "Manual edit survives");
    assert_eq!(edited.captures[0].representations.len(), 3);
    for r in &edited.captures[0].representations[1..] {
        assert_eq!(
            resource_bytes(ContentPort::representation(store.as_ref(), saved.id, r.id, 0).unwrap()),
            b"fixture output"
        );
    }
    let disabled = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert_eq!(
        disabled
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &key
            )
            .unwrap(),
        first
    );
    assert!(matches!(
        disabled.prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command()
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 2),
            &key
        ),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn derivative_publication_failures_restart_without_reencoding_committed_output() {
    for (index, point) in derivative_phases().into_iter().enumerate() {
        let (root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        drop(service);
        drop(store);
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(FailPublicationOnce {
                    point,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            .with_audio_converter(encoder.clone());
        let job = service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        let result = service.run_next_job("derivative-fault");
        if index < 3 {
            result.unwrap();
            assert_eq!(service.job(&actor, job).unwrap().state, JobState::Failed);
        } else {
            assert!(result.is_err(), "{point:?}");
        }
        assert_eq!(encoder.calls.load(Ordering::SeqCst), 1);
        drop(service);
        drop(store);
        if index == 3 {
            // Model a returned I/O error after the Capture rename but before the
            // private job checkpoint caught up. Archive bytes remain authoritative.
            let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
            db.execute(
                "UPDATE jobs SET state='failed',phase='failed',claim_token=NULL,worker_instance=NULL,lease_expires=NULL WHERE id=?",
                [job.to_string()],
            )
            .unwrap();
        }
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(
            store.clone(),
            Arc::new(if index < 3 {
                Registry::builtins()
            } else {
                Registry::default()
            }),
        );
        if index < 3 {
            assert_eq!(
                Catalog::capture(store.as_ref(), imported.capture_id)
                    .unwrap()
                    .representations
                    .len(),
                1,
                "{point:?}"
            );
            let service = service.with_audio_converter(encoder.clone());
            service.retry_job(&actor, job, &command()).unwrap();
            service.run_next_job("derivative-retry-fault").unwrap();
            assert_eq!(
                service.job(&actor, job).unwrap().state,
                JobState::Completed,
                "{point:?}"
            );
            assert_eq!(encoder.calls.load(Ordering::SeqCst), 2);
        } else {
            let other = store
                .create_user("other-owner", "a long test password", false)
                .unwrap();
            Catalog::grant(store.as_ref(), collection.id, other, Role::Owner).unwrap();
            Catalog::grant(store.as_ref(), collection.id, actor.user_id, Role::Viewer).unwrap();
            assert!(
                service
                    .run_next_job("derivative-recover-no-tool-no-grant")
                    .unwrap(),
                "{point:?}"
            );
            assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
            assert_eq!(encoder.calls.load(Ordering::SeqCst), 1);
        }
        store.reindex().unwrap();
        assert_eq!(
            Catalog::capture(store.as_ref(), imported.capture_id)
                .unwrap()
                .representations
                .len(),
            2
        );
    }
}

#[test]
fn derivative_cancellation_at_every_publication_phase_is_atomic() {
    for (index, point) in derivative_phases().into_iter().enumerate() {
        let (root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        drop(service);
        drop(store);
        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(PausePublicationPhase {
                    point,
                    reached: std::sync::Mutex::new(Some(reached_tx)),
                    resume: std::sync::Mutex::new(resume_rx),
                }),
            )
            .unwrap(),
        );
        let service = Arc::new(
            CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
                .with_audio_converter(Arc::new(DerivativeFixtureEncoder::new())),
        );
        let job = service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| service.run_next_job("derivative-cancel-phase"));
            reached_rx
                .recv_timeout(std::time::Duration::from_secs(15))
                .unwrap();
            let cancel = store.request_job_cancellation(job, actor.user_id);
            if index < 3 {
                cancel.unwrap();
            } else {
                assert!(matches!(cancel, Err(Error::CancellationTooLate)));
            }
            resume_tx.send(Ok(())).unwrap();
            worker.join().unwrap().unwrap();
        });
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            if index < 3 {
                JobState::Cancelled
            } else {
                JobState::Completed
            },
            "{point:?}"
        );
        drop(service);
        drop(store);
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        assert_eq!(
            Catalog::capture(&store, imported.capture_id)
                .unwrap()
                .representations
                .len(),
            if index < 3 { 1 } else { 2 },
            "{point:?}"
        );
    }
}

#[test]
fn derivative_real_flac_publication_uses_independent_pcm_validation() {
    let Some(flac) = encoders::flac() else {
        return;
    };
    let tool = collector_providers::ConfiguredEncoder::probe(
        collector_providers::EncoderKind::Flac,
        &flac,
    )
    .unwrap();
    let version = tool.version().to_string();
    let converter = collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap();
    let (_root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let service = service.with_audio_converter(Arc::new(converter));
    for position in [1, 2] {
        let mut request = derivative_command(&imported, position);
        request.encoder_version = version.clone();
        let job = service
            .prepare_music_derivative(&actor, imported.capture_id, request, &command())
            .unwrap();
        service.run_next_job("real-flac-publication").unwrap();
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            JobState::Completed,
            "{:?}",
            service.job(&actor, job).unwrap()
        );
    }
    store.reindex().unwrap();
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 3);
    for r in &capture.representations[1..] {
        let recipe = store.recipe(RecipeId(r.id.0)).unwrap();
        assert_eq!(recipe.encoder_version, version);
        let inventory = store
            .package_inventory(collection.id, PackageScope::Representation(r.id))
            .unwrap();
        let mut reader = store
            .package_file(collection.id, inventory.scope, inventory.files[0].id)
            .unwrap();
        let mut magic = [0; 4];
        reader.read_exact(&mut magic).unwrap();
        assert_eq!(&magic, b"fLaC");
    }
}

#[test]
fn derivative_queued_cancellation_changed_encoder_source_bytes_and_corrupt_scratch_fail_closed() {
    for mode in [
        "queued_cancel",
        "missing_encoder",
        "changed_encoder",
        "source_bytes",
        "scratch_bytes",
    ] {
        let (root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let configured = service.with_audio_converter(encoder.clone());
        let job = configured
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        let service = match mode {
            "queued_cancel" => {
                store.request_job_cancellation(job, actor.user_id).unwrap();
                configured
            }
            "missing_encoder" => {
                CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            }
            "changed_encoder" => configured.with_audio_converter(Arc::new(
                collector_providers::ProcessAudioConverter::default(),
            )),
            "source_bytes" => {
                let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                let path = collection_path.join(format!(
                    "captures/{}/payload/{}/disc.bin",
                    imported.capture_id, imported.representation_id
                ));
                let mut data = std::fs::read(&path).unwrap();
                data[0] ^= 1;
                std::fs::write(path, data).unwrap();
                configured
            }
            "scratch_bytes" => configured.with_audio_converter(Arc::new(CorruptDerivativeEncoder)),
            _ => unreachable!(),
        };
        service.run_next_job("derivative-preflight").unwrap();
        assert_eq!(
            Catalog::capture(store.as_ref(), imported.capture_id)
                .unwrap()
                .representations
                .len(),
            1
        );
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            if mode == "queued_cancel" {
                JobState::Cancelled
            } else {
                JobState::Failed
            },
            "{mode}"
        );
        assert_eq!(encoder.calls.load(Ordering::SeqCst), 0, "{mode}");
    }
}

#[test]
fn derivative_reindex_rejects_corrupt_published_bytes_and_preserves_master() {
    let (root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let job = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    service.run_next_job("derivative-corruption").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let master = collection_path.join(format!(
        "captures/{}/payload/{}/disc.bin",
        imported.capture_id, imported.representation_id
    ));
    let preserved = std::fs::read(&master).unwrap();
    let r = &capture.representations[1];
    std::fs::write(
        collection_path.join(format!(
            "captures/{}/payload/{}/{}",
            capture.id, r.id, r.files[0].name
        )),
        b"broken output!",
    )
    .unwrap();
    assert!(store.reindex().is_err());
    assert_eq!(std::fs::read(master).unwrap(), preserved);
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(reopened.catalog_reused_at_startup());
    assert!(reopened.reindex().is_err());
}

#[test]
fn derivative_sigkill_at_each_publication_phase_recovers_original_identity() {
    use std::io::BufRead as _;
    for (index, point) in derivative_phases().into_iter().enumerate() {
        let (root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
        let job = service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        drop(service);
        drop(store);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "subprocess_derivative_worker", "--nocapture"])
            .env("D072_CHILD_ROOT", root.path())
            .env("D072_CHILD_POINT", format!("{point:?}"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        loop {
            let mut line = String::new();
            assert_ne!(
                output.read_line(&mut line).unwrap(),
                0,
                "child exited before {point:?}"
            );
            if line.contains("P01_PHASE:") {
                break;
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let service = if index < 3 {
            service.with_audio_converter(encoder.clone())
        } else {
            service
        };
        service.run_next_job("derivative-parent-recovery").unwrap();
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            JobState::Completed,
            "{point:?}"
        );
        assert_eq!(encoder.calls.load(Ordering::SeqCst), usize::from(index < 3));
        assert_eq!(
            Catalog::capture(store.as_ref(), imported.capture_id)
                .unwrap()
                .representations
                .len(),
            2
        );
    }
}

#[test]
fn derivative_recovery_and_reindex_reject_recipe_presentation_disagreement() {
    for field in ["format", "role", "profile"] {
        let (_root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let service = service.with_audio_converter(encoder.clone());
        service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        service.run_next_job("original-derivative").unwrap();
        let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
        let expected = capture.revision;
        // Simulate a structurally valid but contradictory retained Capture. Its
        // file digest and validation envelope still match the original output.
        match field {
            "format" => capture.representations[1].format = "opus".into(),
            "role" => capture.representations[1].role = RepresentationRole::LossyDerivative,
            "profile" => {
                capture.representations[1].profile =
                    Some(ConversionProfile::Opus { bitrate_kbps: 96 })
            }
            _ => unreachable!(),
        }
        Catalog::save_capture(store.as_ref(), capture, expected).unwrap();
        let retry = service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        service.run_next_job("retained-derivative-check").unwrap();
        assert_eq!(
            service.job(&actor, retry).unwrap().state,
            JobState::Failed,
            "{field}"
        );
        assert_eq!(encoder.calls.load(Ordering::SeqCst), 1);
        let error = store.reindex().unwrap_err();
        assert!(matches!(error, Error::Storage(_)), "{field}: {error}");
    }
}

#[test]
fn browse_keysets_filters_effective_titles_and_creation_order_survive_reindex() {
    let clock = Arc::new(TestClock {
        seconds: std::sync::atomic::AtomicI64::new(1_780_000_000),
        millis: std::sync::atomic::AtomicU64::new(0),
    });
    let (_root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let mut saved = Vec::new();
    for n in 0..105 {
        clock.seconds.fetch_add(1, Ordering::SeqCst);
        let mut value = item(collection.id);
        value.title = format!("Album {:03}", 104 - n);
        value.wishlist = n % 2 == 0;
        value.domain.payload =
            RawJson::from_value(serde_json::json!({"artist":if n%2==0 {"Zebra"} else {"Álvaro"}}));
        saved.push(save_inventory(&service, &actor, value, Revision(0)).unwrap());
    }
    let collect = |sort, filter| {
        let mut cursor = None;
        let mut result = Vec::new();
        loop {
            let page = service
                .browse_presented(
                    &actor,
                    BrowseQuery {
                        listening_only: false,
                        sort,
                        filter,
                        limit: Some(17),
                        cursor,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(page.items.len() <= 17);
            result.extend(page.items.into_iter().map(|v| v.id));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let unique = result.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), result.len());
        result
    };
    let title = collect(BrowseSort::Title, BrowseFilter::All);
    assert_eq!(title, saved.iter().rev().map(|v| v.id).collect::<Vec<_>>());
    assert_eq!(collect(BrowseSort::Title, BrowseFilter::Wishlist).len(), 53);
    assert!(collect(BrowseSort::Title, BrowseFilter::FilesAttached).is_empty());
    assert!(collect(BrowseSort::Title, BrowseFilter::Playable).is_empty());
    let first = service
        .browse_presented(
            &actor,
            BrowseQuery {
                listening_only: false,
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(matches!(
        service.browse_presented(
            &actor,
            BrowseQuery {
                listening_only: false,
                sort: BrowseSort::Artist,
                cursor: first.next_cursor,
                ..Default::default()
            }
        ),
        Err(Error::Invalid(_))
    ));
    let newest = saved.last().unwrap().id;
    let mut edited = saved[0].clone();
    edited.title = "First after edit".into();
    clock.seconds.fetch_add(100, Ordering::SeqCst);
    save_inventory(&service, &actor, edited, saved[0].revision).unwrap();
    assert_eq!(
        collect(BrowseSort::RecentlyAdded, BrowseFilter::All)[0],
        newest
    );
    service
        .update_metadata_authority(
            &actor,
            saved[1].id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "000 effective title".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        collect(BrowseSort::Title, BrowseFilter::All)[0],
        saved[1].id
    );
    assert_eq!(
        service
            .browse_presented(
                &actor,
                BrowseQuery {
                    listening_only: false,
                    search: Some("Zebra".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .len(),
        50
    );
    let expected = collect(BrowseSort::Artist, BrowseFilter::All);
    store.reindex().unwrap();
    assert_eq!(collect(BrowseSort::Artist, BrowseFilter::All), expected);
    assert_eq!(
        collect(BrowseSort::RecentlyAdded, BrowseFilter::All)[0],
        newest
    );
    assert_eq!(
        collect(BrowseSort::Title, BrowseFilter::All)[0],
        saved[1].id
    );
    let stranger = store
        .create_user("browse-stranger", "a long stranger password", true)
        .unwrap();
    assert!(
        store
            .browse(stranger, BrowseQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn concurrent_scans_converge_and_rechecks_survive_archive_rebuild() {
    let clock = Arc::new(TestClock::new(1_900_000_000));
    let (root, store, actor, base, collection) = setup_with_clock(Some(clock.clone()));
    let reviewed = reviewed_unattached_import(&base, &actor, collection.id, "scan-convergence");
    base.enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    base.run_next_job("publish").unwrap();
    let mut registry = Registry::builtins();
    registry.register(Box::new(ReaderProcessingModule)).unwrap();
    let service = Arc::new(CollectionService::new(store.clone(), Arc::new(registry)));
    let request = StartProcessingCommand {
        operation: OperationId::new("org.example.reader.inspect").unwrap(),
        operation_version: 1,
        representation_id: reviewed.representation_id,
        snapshot_id: None,
        selection: RawJson::from_value(serde_json::json!({})),
    };
    assert!(matches!(
        service
            .processing_plan(&actor, reviewed.capture_id, request.clone())
            .unwrap()
            .state,
        collector_app::ScanState::Ready
    ));
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let handles = (0..4)
        .map(|_| {
            let service = service.clone();
            let actor = actor.clone();
            let request = request.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                service
                    .enqueue_processing_operation(&actor, reviewed.capture_id, request, &command())
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    let jobs = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert!(jobs.iter().all(|id| id == &jobs[0]));
    clock.advance(60);
    assert!(matches!(
        service
            .processing_plan(&actor, reviewed.capture_id, request.clone())
            .unwrap()
            .state,
        collector_app::ScanState::Running
    ));
    service.run_next_job("scan").unwrap();
    assert_eq!(
        service.job(&actor, jobs[0]).unwrap().state,
        JobState::Completed
    );
    let first = service
        .processing_plan(&actor, reviewed.capture_id, request.clone())
        .unwrap()
        .result
        .unwrap();
    assert_eq!(first.occurrences, 1);
    clock.advance(120);
    let receipt = command();
    let repeat = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &receipt)
        .unwrap();
    assert_ne!(repeat, jobs[0]);
    service.run_next_job("scan").unwrap();
    let second = service
        .processing_plan(&actor, reviewed.capture_id, request.clone())
        .unwrap()
        .result
        .unwrap();
    assert_eq!(second.occurrences, 2);
    assert_eq!(second.observation_id, first.observation_id);
    assert_eq!(second.created_at, first.created_at);
    assert_eq!(
        second.last_checked_at - first.last_checked_at,
        chrono::Duration::seconds(120)
    );
    clock.advance(300);
    assert_eq!(
        service
            .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &receipt)
            .unwrap(),
        repeat
    );
    assert!(!service.run_next_job("scan").unwrap());
    assert_eq!(
        service
            .processing_plan(&actor, reviewed.capture_id, request.clone())
            .unwrap()
            .result
            .unwrap()
            .last_checked_at,
        second.last_checked_at
    );
    let count_kind = |kind: &str| {
        files_named(&root.path().join("archive"), "record.v4.json")
            .into_iter()
            .filter(|e| e.to_string_lossy().contains(kind))
            .count()
    };
    assert_eq!(count_kind("processing_observations"), 1);
    assert_eq!(count_kind("processing_occurrences"), 1);
    store.reindex().unwrap();
    let rebuilt = service
        .processing_plan(&actor, reviewed.capture_id, request.clone())
        .unwrap()
        .result
        .unwrap();
    assert_eq!(rebuilt.occurrences, 2);
    assert_eq!(rebuilt.last_checked_at, second.last_checked_at);
    let repeated = store.processing_record(ObservationId(repeat.0)).unwrap();
    let original = store.processing_record(ObservationId(jobs[0].0)).unwrap();
    assert_eq!(
        collector_app::processing_result_key(&original).unwrap(),
        collector_app::processing_result_key(&repeated).unwrap()
    );
    let mut distinct = repeated.clone();
    distinct
        .observation
        .limitations
        .push("Partial coverage".into());
    assert_ne!(
        collector_app::processing_result_key(&original).unwrap(),
        collector_app::processing_result_key(&distinct).unwrap()
    );
    let mut distinct = repeated;
    distinct.inputs.as_mut().unwrap().selection = serde_json::json!({"offset":1});
    assert_ne!(
        collector_app::processing_result_key(&original).unwrap(),
        collector_app::processing_result_key(&distinct).unwrap()
    );
    let active = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &command())
        .unwrap();
    let claim = store.claim_job("cancel-gap", 30).unwrap().unwrap();
    assert_eq!(claim.id, active);
    service.cancel_job(&actor, active, &command()).unwrap();
    assert!(matches!(
        service
            .processing_plan(&actor, reviewed.capture_id, request.clone())
            .unwrap()
            .state,
        collector_app::ScanState::Cancelling
    ));
    assert_eq!(
        service
            .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &command())
            .unwrap(),
        active
    );
    store
        .cancel_claimed_job(active, &claim.claim_token)
        .unwrap();
    let failed = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &command())
        .unwrap();
    let claim = store.claim_job("fail-once", 30).unwrap().unwrap();
    store
        .fail_job(failed, &claim.claim_token, "interrupted scan")
        .unwrap();
    let replacement = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &command())
        .unwrap();
    assert_eq!(
        service.retry_job(&actor, failed, &command()).unwrap(),
        replacement
    );
    assert_eq!(service.job(&actor, failed).unwrap().state, JobState::Failed);
    service.run_next_job("replacement").unwrap();
    assert!(!service.run_next_job("no-duplicate").unwrap());
    let archive_copy = tempfile::tempdir().unwrap();
    copy_tree(
        &root.path().join("archive"),
        &archive_copy.path().join("archive"),
    );
    let recovered = Store::open(
        archive_copy.path().join("archive"),
        archive_copy.path().join("fresh-state"),
    )
    .unwrap();
    let recovered_record = recovered
        .processing_record(ObservationId(repeat.0))
        .unwrap();
    assert_eq!(
        collector_app::processing_result_key(&recovered_record).unwrap(),
        collector_app::processing_result_key(&original).unwrap()
    );
    let occurrence = files_named(&archive_copy.path().join("archive"), "record.v4.json")
        .into_iter()
        .find(|p| p.to_string_lossy().contains("processing_occurrences"))
        .unwrap();
    rewrite_record(&occurrence, |v| {
        v["snapshot_id"] = serde_json::json!(SnapshotId::new())
    });
    assert!(
        recovered.reindex().is_err(),
        "a contradictory occurrence must not acquire its reference's successful result"
    );
    let payload = find_file_with_bytes(&root.path().join("archive"), b"data").unwrap();
    std::fs::remove_file(payload).unwrap();
    let admitted = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &command())
        .unwrap();
    assert!(matches!(
        service
            .processing_plan(&actor, reviewed.capture_id, request)
            .unwrap()
            .state,
        collector_app::ScanState::Running
    ));
    service.run_next_job("missing-bytes").unwrap();
    assert_eq!(
        service.job(&actor, admitted).unwrap().state,
        JobState::Failed
    );
}

/// "Run this import again" can be chosen as soon as the entry shows the
/// first import's files, while that import is still being published. Read
/// the entry at every checkpoint of that publication: whenever it shows the
/// files, a re-run started from what it shows must be accepted and must
/// replace them. Then read the entry at every checkpoint of the re-run's
/// publication: it always shows the old files or the new ones, never none.
#[test]
fn clean_reimport_from_an_entry_read_during_publication_replaces_the_files() {
    let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    for target in 1.. {
        let (root, store, actor, service, collection) = setup();
        let original = store.save(item(collection.id), Revision(0)).unwrap();
        let plan = reimport_plan(
            &service,
            &actor,
            collection.id,
            vec![UploadFile {
                visibility: Default::default(),
                name: "03.wav".into(),
                bytes: ByteLength(wav.len() as u64),
                sha256: None,
            }],
        );
        let first = service
            .start_ingest(
                &actor,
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
            .unwrap()
            .imports[0]
            .import_id;
        drop(service);
        drop(store);
        let (reached, paused) = std::sync::mpsc::channel();
        let finished = reached.clone();
        let (resume, resumed) = std::sync::mpsc::channel();
        let pause = Arc::new(PauseAtCheckpoint {
            armed: AtomicBool::new(false),
            target,
            count: Default::default(),
            reached: std::sync::Mutex::new(reached),
            resume: std::sync::Mutex::new(resumed),
        });
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                pause.clone(),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        service
            .stage_provisional_import_chunk(&actor, first, 0, 0, wav)
            .unwrap();
        let during_first = drain_reading_at_pause(
            &service,
            &actor,
            original.id,
            &pause,
            &paused,
            &resume,
            &finished,
        );
        assert_eq!(
            service.ingest_detail(&actor, first).unwrap().import.phase,
            ImportPhase::Published
        );
        let done = service.item_presented(&actor, original.id).unwrap();
        assert_eq!(
            done.captures.len(),
            1,
            "a finished import's files are shown"
        );
        let old = done.captures[0].id;
        // Re-run from what the page showed part-way, or, when it showed no
        // files yet, from the finished entry.
        let seen = during_first
            .clone()
            .filter(|seen| !seen.captures.is_empty())
            .unwrap_or_else(|| done.clone());
        assert_eq!(seen.captures[0].id, old);
        let mut request =
            reimport_retained_command(&service, &actor, &store.item(original.id).unwrap());
        request.destination.as_mut().unwrap().expected_revision = seen.revision;
        let id = service
            .start_ingest(&actor, request, &command())
            .unwrap_or_else(|error| {
                panic!("re-run from the entry read at checkpoint {target} was refused: {error}")
            })
            .imports[0]
            .import_id;
        let during_rerun = drain_reading_at_pause(
            &service,
            &actor,
            original.id,
            &pause,
            &paused,
            &resume,
            &finished,
        );
        assert_eq!(
            service.ingest_detail(&actor, id).unwrap().import.phase,
            ImportPhase::Published,
            "checkpoint {target}"
        );
        let replaced = store.item(original.id).unwrap();
        assert_eq!(replaced.captures.len(), 1);
        let new = replaced.captures[0].id;
        assert_ne!(new, old, "checkpoint {target}");
        if let Some(during) = &during_rerun {
            let shown = during.captures.iter().map(|c| c.id).collect::<Vec<_>>();
            assert!(
                shown == [old] || shown == [new],
                "part-way through the re-run at checkpoint {target} the entry showed {shown:?}, not the old files {old} or the new {new}"
            );
        }
        if during_first.is_none() && during_rerun.is_none() {
            // Every checkpoint of both publications has been tried.
            break;
        }
    }
}

/// A publication that fails after it saved the files, or whose import is
/// then dismissed in Review, hides nothing: the saved files show on the
/// entry. (A Review import, not a guided one, so that Review lets it be
/// dismissed.)
#[test]
fn a_failed_or_dismissed_publication_shows_its_saved_files() {
    use collector_app::{WorkHistoryAction as A, WorkHistoryCommand as C, WorkTarget};
    let mut tried = 0;
    for from in 1..60 {
        let (root, store, actor, service, collection) = setup();
        let original = store.save(item(collection.id), Revision(0)).unwrap();
        let staged = staged_import(&service, &actor, collection.id, "failing");
        let analyzed = service.provisional_import(&actor, staged.id).unwrap();
        let import = service
            .review_provisional_import(
                &actor,
                staged.id,
                ReviewImportCommand {
                    expected_revision: analyzed.revision,
                    identity: ImportIdentityDecision::Unidentified,
                    association: CaptureAssociation {
                        item_id: Some(original.id),
                        ..Default::default()
                    },
                    expected_item_revision: Some(original.revision),
                },
                &command(),
            )
            .unwrap()
            .id;
        drop(service);
        drop(store);
        let fail = Arc::new(FailFromCheckpoint {
            armed: AtomicBool::new(true),
            from,
            count: Default::default(),
        });
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                fail.clone(),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let publication = service
            .enqueue_import_publication(&actor, import, &command())
            .unwrap();
        while service.run_next_job("failing publication").unwrap() {}
        fail.armed.store(false, Ordering::SeqCst);
        let record = service.provisional_import(&actor, import).unwrap();
        if record.phase == ImportPhase::Published {
            // Every checkpoint before this one has been tried.
            break;
        }
        if store.capture(record.capture_id).is_err() {
            // Failed before the files were saved: nothing to show yet.
            continue;
        }
        tried += 1;
        assert_eq!(
            service.job(&actor, publication).unwrap().state,
            JobState::Failed,
            "checkpoint {from}"
        );
        let shown = |when: &str| {
            let entry = service.item_presented(&actor, original.id).unwrap();
            assert_eq!(
                entry.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
                [record.capture_id],
                "checkpoint {from}: the saved files are hidden {when}"
            );
        };
        shown("after the publication failed");
        service
            .change_work_history(
                &actor,
                C {
                    target: WorkTarget::Import(import),
                    action: A::Dismiss,
                },
                &command(),
            )
            .unwrap_or_else(|error| panic!("checkpoint {from}: dismiss refused: {error}"));
        shown("after the import was dismissed");
    }
    assert!(tried > 0, "no checkpoint failed after the files were saved");
}

/// A fault at every step of an import's publication (a first import and a
/// re-run): the next start opens the store and the import finishes, or it
/// shows as failed and Retry finishes it. Retry in the same process works
/// too. Nothing is lost either way.
#[test]
fn a_fault_at_any_publication_step_is_finished_on_restart_or_by_retry() {
    let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    for (rerun, restart) in [(false, true), (true, false)] {
        let mut tried = 0;
        for from in 1.. {
            let (root, store, actor, service, collection) = setup();
            let (entry, old_capture, request) = if rerun {
                let original = reimport_original(&store, &service, &actor, collection.id);
                let request = reimport_retained_command(&service, &actor, &original);
                (original.id, Some(original.captures[0].id), request)
            } else {
                let original = store.save(item(collection.id), Revision(0)).unwrap();
                let plan = reimport_plan(
                    &service,
                    &actor,
                    collection.id,
                    vec![UploadFile {
                        visibility: Default::default(),
                        name: "03.wav".into(),
                        bytes: ByteLength(wav.len() as u64),
                        sha256: None,
                    }],
                );
                let request = StartIngestCommand {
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
                };
                (original.id, None, request)
            };
            let import = service
                .start_ingest(&actor, request, &command())
                .unwrap()
                .imports[0]
                .import_id;
            drop(service);
            drop(store);
            let fail = Arc::new(FailFromCheckpoint {
                armed: AtomicBool::new(true),
                from,
                count: Default::default(),
            });
            let store = Arc::new(
                Store::open_with_publication_fault(
                    root.path().join("archive"),
                    root.path().join("state"),
                    fail.clone(),
                )
                .unwrap(),
            );
            let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
            if !rerun {
                service
                    .stage_provisional_import_chunk(&actor, import, 0, 0, wav)
                    .unwrap();
            }
            drain_tolerating_faults(&service);
            if fail.count.load(Ordering::SeqCst) < from {
                // The publication finished before this step: all tried.
                assert_eq!(
                    service.ingest_detail(&actor, import).unwrap().import.phase,
                    ImportPhase::Published
                );
                break;
            }
            tried += 1;
            let when = format!(
                "{} {} at step {from}",
                if rerun { "re-run" } else { "first import" },
                if restart { "restarted" } else { "retried" }
            );
            if restart {
                // Everything after the fault fails, as after a crash; then
                // the server starts again without the fault.
                drop(service);
                drop(store);
                let store = Arc::new(
                    Store::open(root.path().join("archive"), root.path().join("state"))
                        .unwrap_or_else(|error| panic!("{when}: the store did not open: {error}")),
                );
                // A full rebuild before the import settles works too.
                store.reindex().unwrap_or_else(|error| {
                    panic!("{when}: rebuild before settling refused: {error}")
                });
                let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
                assert_publication_settles(
                    &service,
                    &store,
                    &actor,
                    import,
                    entry,
                    old_capture,
                    &when,
                );
                drop(service);
                drop(store);
                Store::open(root.path().join("archive"), root.path().join("state")).unwrap_or_else(
                    |error| panic!("{when}: the store did not open after settling: {error}"),
                );
            } else {
                fail.armed.store(false, Ordering::SeqCst);
                assert_publication_settles(
                    &service,
                    &store,
                    &actor,
                    import,
                    entry,
                    old_capture,
                    &when,
                );
            }
        }
        assert!(tried > 3, "too few publication steps were faulted");
    }
}

#[test]
fn clean_reimport_admission_receipt_recovers_at_every_item_commit_boundary() {
    use collector_store::PublicationFaultPoint as Point;
    for point in [
        Point::Prepared,
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::RevisionCommitted,
        Point::ProjectionApplied,
        Point::Completed,
    ] {
        let (root, store, actor, service, collection) = setup();
        let original = reimport_original(&store, &service, &actor, collection.id);
        let request = reimport_retained_command(&service, &actor, &original);
        let key = command();
        drop(service);
        drop(store);
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(FailPublicationOnce {
                    point,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        assert!(
            service.start_ingest(&actor, request.clone(), &key).is_err(),
            "{point:?}"
        );
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let accepted = service.start_ingest(&actor, request.clone(), &key).unwrap();
        assert_eq!(
            store.item(original.id).unwrap().lifecycle.generation,
            1,
            "generation advanced twice at {point:?}"
        );
        drain_reimport(&service);
        assert_eq!(
            service
                .ingest_detail(&actor, accepted.imports[0].import_id)
                .unwrap()
                .import
                .phase,
            ImportPhase::Published,
            "{point:?}"
        );
        store.reindex().unwrap();
        assert_eq!(store.item(original.id).unwrap().captures.len(), 1);
        assert_ne!(
            store.item(original.id).unwrap().captures[0].id,
            original.captures[0].id
        );
        assert_eq!(
            service.start_ingest(&actor, request, &key).unwrap().imports[0].import_id,
            accepted.imports[0].import_id
        );
    }
}

#[test]
fn snapshot_publication_rejects_foreign_and_cancelled_claims_without_trusting_callback() {
    let (_root, store, _actor, _service, collection) = setup();
    let claim = snapshot_claim(&store, collection.id);
    let snapshot = SnapshotRecord {
        acquisition_key: None,
        id: SnapshotId::new(),
        collection_id: collection.id,
        provider: ModuleId("org.example.catalog".into()),
        media_type: "application/octet-stream".into(),
        bytes: ByteLength(4),
        digest: Digest::sha256(b"data"),
        parsed_observation: RawJson::from_value(serde_json::json!({})),
        created_at: chrono::Utc::now(),
    };
    let mut wrong = claim.clone();
    wrong.claim_token = "obsolete-claim".into();
    assert!(
        store
            .publish_snapshot(
                &wrong,
                snapshot.clone(),
                &mut std::io::Cursor::new(b"data"),
                &mut || Ok(false)
            )
            .is_err()
    );
    let mut wrong = claim.clone();
    wrong.collection_id = Some(CollectionId::new());
    assert!(matches!(
        store.publish_snapshot(
            &wrong,
            snapshot.clone(),
            &mut std::io::Cursor::new(b"data"),
            &mut || Ok(false)
        ),
        Err(Error::Conflict)
    ));
    let mut wrong = claim.clone();
    wrong.attempt += 1;
    assert!(matches!(
        store.publish_snapshot(
            &wrong,
            snapshot.clone(),
            &mut std::io::Cursor::new(b"data"),
            &mut || Ok(false)
        ),
        Err(Error::Conflict)
    ));
    store
        .request_job_cancellation(claim.id, claim.user_id)
        .unwrap();
    assert!(matches!(
        store.publish_snapshot(
            &claim,
            snapshot.clone(),
            &mut std::io::Cursor::new(b"data"),
            &mut || Ok(false)
        ),
        Err(Error::JobCancelled)
    ));
    assert!(matches!(
        store.snapshot(SnapshotQuery {
            collection_id: collection.id,
            snapshot_id: snapshot.id
        }),
        Err(Error::NotFound)
    ));
}

#[test]
fn derived_asset_publication_requires_its_live_source_and_exact_item() {
    let (_root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let accepted = service
        .start_ingest(
            &actor,
            reimport_retained_command(&service, &actor, &original),
            &command(),
        )
        .unwrap();
    let import = accepted.imports[0].import_id;
    let item = store.item(original.id).unwrap();
    let detail = service.ingest_detail(&actor, import).unwrap();
    service
        .cancel_ingest(&actor, import, detail.import.revision, &command())
        .unwrap();
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    for source in [
        collector_app::ItemEffectSource::GuidedImport(import),
        collector_app::ItemEffectSource::Snapshot(SnapshotId::new()),
    ] {
        let asset = AssetId::new();
        let result = ContentPort::create_asset(
            store.as_ref(),
            asset,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id: item.id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Obsolete source".into(),
            },
            encoded.get_ref(),
            collector_app::AssetWriteContext::Item(collector_app::ItemEffectContext {
                item_id: item.id,
                generation: item.lifecycle.generation,
                source,
            }),
        );
        assert!(
            matches!(result, Err(Error::Conflict)),
            "generation alone admitted {source:?}"
        );
        assert!(matches!(store.asset_state(asset), Err(Error::NotFound)));
    }
    let result = ContentPort::create_asset(
        store.as_ref(),
        AssetId::new(),
        CreateAssetCommand {
            collection_id: collection.id,
            subject: AssetSubject::Item { item_id: item.id },
            kind: AssetKind::Cover,
            visibility: Visibility::Shared,
            alt_text: "Wrong owner".into(),
        },
        encoded.get_ref(),
        collector_app::AssetWriteContext::Item(collector_app::ItemEffectContext {
            item_id: ItemId::new(),
            generation: item.lifecycle.generation,
            source: collector_app::ItemEffectSource::Command,
        }),
    );
    assert!(matches!(result, Err(Error::Conflict)));
}

#[test]
fn checkpoint_reuses_completed_writes_and_rebuilds_mutated_projection() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(reopened.catalog_reused_at_startup());
    let expected = serde_json::to_value(reopened.item(saved.id).unwrap()).unwrap();
    reopened.reindex().unwrap();
    assert_eq!(
        serde_json::to_value(reopened.item(saved.id).unwrap()).unwrap(),
        expected
    );
    drop(reopened);
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    db.execute("DELETE FROM items", []).unwrap();
    drop(db);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(!reopened.catalog_reused_at_startup());
    assert_eq!(
        serde_json::to_value(reopened.item(saved.id).unwrap()).unwrap(),
        expected
    );
}

#[test]
fn checkpoint_missing_malformed_and_incomplete_projection_rebuild_without_losing_access() {
    for damage in [
        "DELETE FROM catalog_checkpoint",
        "UPDATE catalog_checkpoint SET format=999",
        "DROP TABLE entity_owners",
        "DROP TABLE collection_lists",
        "DROP TRIGGER checkpoint_collection_lists_INSERT",
        "DROP TABLE items",
        "DROP TRIGGER references_items_INSERT",
    ] {
        let (root, store, actor, service, collection) = setup();
        let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        drop(service);
        drop(store);
        let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
        db.execute_batch(damage).unwrap();
        drop(db);
        let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        assert!(!reopened.catalog_reused_at_startup(), "{damage}");
        assert_eq!(reopened.item(saved.id).unwrap().title, saved.title);
        let service = CollectionService::new(Arc::new(reopened), Arc::new(Registry::builtins()));
        assert!(service.item_presented(&actor, saved.id).is_ok());
    }
}

#[test]
fn checkpoint_rebuilds_old_music_search_schema_and_repairs_beta1_schema_stamp() {
    use collector_app::MusicSearchQuery;
    // A schema-13 table, or the same seven-column table already stamped 14 by a
    // failed upgrade, must rebuild before any new write.
    for version in [13, 14] {
        let (root, store, actor, service, collection) = setup();
        let mut inventory = item(collection.id);
        inventory.title = "Preserved manual title".into();
        inventory.domain.payload = RawJson::from_value(serde_json::json!({"tracks":[
            {"position":1,"title":"Preserved song","start":0,"length":588}
        ], "unknown_owner_data":{"keep":true}}));
        let saved = save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
        let expected = serde_json::to_value(&saved).unwrap();
        drop(service);
        drop(store);
        let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
        db.execute_batch("DROP TABLE music_search;
            CREATE TABLE music_search(item_id TEXT NOT NULL,collection_id TEXT NOT NULL,disc INTEGER NOT NULL,track INTEGER NOT NULL,title_key TEXT NOT NULL,search_key TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(item_id,disc,track));
            CREATE INDEX music_search_order ON music_search(collection_id,title_key,item_id,disc,track);").unwrap();
        // Keep the old checkpoint and all expected trigger names. Missing-object
        // recovery alone must not conceal the incompatible table shape.
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!("CREATE TRIGGER checkpoint_music_search_{operation} AFTER {operation} ON music_search BEGIN UPDATE catalog_index_state SET epoch=epoch+1 WHERE singleton=1; END;")).unwrap();
        }
        db.pragma_update(None, "user_version", version).unwrap();
        drop(db);
        let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        assert!(!reopened.catalog_reused_at_startup(), "schema {version}");
        assert_eq!(
            serde_json::to_value(reopened.item(saved.id).unwrap()).unwrap(),
            expected
        );
        let service = CollectionService::new(Arc::new(reopened), Arc::new(Registry::builtins()));
        let query = || MusicSearchQuery {
            search: Some("Preserved song".into()),
            cursor: None,
            limit: Some(50),
        };
        assert_eq!(
            service
                .music_search(&actor, collection.id, query())
                .unwrap()
                .items[0]
                .song
                .item_id,
            saved.id
        );
        assert_eq!(
            service.item_presented(&actor, saved.id).unwrap().id,
            saved.id
        );
        let mut edited = saved.clone();
        edited.title = "Updated after upgrade".into();
        let updated = save_inventory(&service, &actor, edited, saved.revision).unwrap();
        assert_eq!(updated.title, "Updated after upgrade");
        assert_eq!(
            service
                .music_search(&actor, collection.id, query())
                .unwrap()
                .items
                .len(),
            1
        );
    }
}

#[test]
fn checkpoint_corrupt_catalog_is_retained_and_private_access_survives() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    drop(service);
    drop(store);
    std::fs::write(
        root.path().join("state/catalog.sqlite"),
        b"damaged projection",
    )
    .unwrap();
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(!reopened.catalog_reused_at_startup());
    assert!(
        std::fs::read_dir(root.path().join("state"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("catalog.sqlite.corrupt-"))
    );
    let service = CollectionService::new(Arc::new(reopened), Arc::new(Registry::builtins()));
    assert!(service.item_presented(&actor, saved.id).is_ok());
}

#[test]
fn checkpoint_detects_restored_archive_and_rejects_changed_metadata() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let old_records = files_named(&root.path().join("archive"), "record.v3.json");
    let old_revision = old_records[0].parent().unwrap().to_path_buf();
    let mut changed = saved.clone();
    changed.title = "Later title".into();
    save_inventory(&service, &actor, changed, saved.revision).unwrap();
    drop(service);
    drop(store);
    let new_record = files_named(&root.path().join("archive"), "record.v3.json")
        .into_iter()
        .find(|path| path.parent().unwrap() != old_revision)
        .unwrap();
    std::fs::remove_dir_all(new_record.parent().unwrap()).unwrap();
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(!reopened.catalog_reused_at_startup());
    assert_eq!(reopened.item(saved.id).unwrap().title, saved.title);
    drop(reopened);
    std::fs::write(old_records[0].clone(), b"changed bytes").unwrap();
    assert!(Store::open(root.path().join("archive"), root.path().join("state")).is_err());
}

#[test]
fn durable_metadata_resolution_preserves_language_receipts_manual_fields_and_reopens() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = store.capture(imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    store.save_capture(capture, revision).unwrap();
    let disc_id = service
        .metadata_review(&actor, saved.id)
        .unwrap()
        .lookup_choices
        .into_iter()
        .find(|choice| choice.kind == collector_app::MetadataLookupKind::DiscId)
        .unwrap()
        .value;
    let group = "11111111-1111-4111-8111-111111111111";
    let body=serde_json::to_vec(&serde_json::json!({"count":2,"releases":[
        {"id":"22222222-2222-4222-8222-222222222222","title":"Album","text-representation":{"language":"eng","script":"Latn"},"release-group":{"id":group,"title":"Group"},"media":[{"id":"00000000-0000-4000-8000-000000000099","track-count":1,"position":1,"discs":[{"id":disc_id,"offset-count":1,"sectors":1000,"offsets":[150]}]}]},
        {"id":"33333333-3333-4333-8333-333333333333","title":"アルバム","text-representation":{"language":"jpn","script":"Jpan"},"release-group":{"id":group,"title":"Group"},"media":[{"id":"00000000-0000-4000-8000-000000000099","track-count":1,"position":1,"discs":[{"id":disc_id,"offset-count":1,"sectors":1000,"offsets":[150]}]}]}
    ]})).unwrap();
    let fixture = metadata_fixture_server(vec![("200 OK\r\nContent-Type: application/json", body)]);
    let provider = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "collector-test/0.1 (test@example.invalid)",
            &fixture.origin,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    let service = service
        .with_streaming_provider(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            Arc::new(collector_app::BoundedProviderAdapter(provider.clone())),
        )
        .unwrap()
        .with_catalog_parser(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            provider.clone(),
        )
        .unwrap();
    assert_eq!(
        service
            .metadata_preferences(&actor)
            .unwrap()
            .language
            .as_str(),
        "en"
    );
    let preference_command = command();
    let change = collector_app::UpdateMetadataPreferences {
        expected_revision: Revision(0),
        language: LanguageTag::new("ja").unwrap(),
    };
    let preferences = service
        .update_metadata_preferences(&actor, change.clone(), &preference_command)
        .unwrap();
    assert_eq!(
        service
            .update_metadata_preferences(&actor, change, &preference_command)
            .unwrap()
            .revision,
        preferences.revision
    );
    assert!(matches!(
        service.update_metadata_preferences(
            &actor,
            collector_app::UpdateMetadataPreferences {
                expected_revision: Revision(0),
                language: LanguageTag::new("fr").unwrap()
            },
            &command()
        ),
        Err(Error::Conflict)
    ));
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::ClearFieldOverride {
                    field: MetadataField::Title,
                },
            },
            &command(),
        )
        .unwrap();
    let request = collector_app::ResolveMetadataCommand {
        lookup: collector_app::AcquireMetadataCommand::MusicBrainzDisc {
            disc_id: disc_id.clone(),
            refresh: true,
        },
        acquire_artwork: true,
    };
    let receipt = command();
    let job = service
        .resolve_metadata(&actor, saved.id, request.clone(), &receipt)
        .unwrap();
    service
        .update_metadata_preferences(
            &actor,
            collector_app::UpdateMetadataPreferences {
                expected_revision: preferences.revision,
                language: LanguageTag::new("en").unwrap(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        service
            .resolve_metadata(&actor, saved.id, request.clone(), &receipt)
            .unwrap(),
        job
    );
    assert!(matches!(
        service.resolve_metadata(
            &actor,
            saved.id,
            collector_app::ResolveMetadataCommand {
                acquire_artwork: false,
                ..request.clone()
            },
            &receipt
        ),
        Err(Error::IdempotencyConflict)
    ));
    let direct = service
        .enqueue_musicbrainz_metadata_acquisition(
            &actor,
            saved.id,
            collector_modules::music::MusicBrainzQuery::DiscId {
                disc_id: disc_id.clone(),
                refresh: false,
            },
            &command(),
        )
        .unwrap();
    assert!(matches!(
        service.job(&actor, direct).unwrap().provider_status,
        Some(collector_app::ProviderResponseStatus::Shared)
    ));
    provider_drain(&service);
    let direct_snapshot = completed_provider_snapshot(&service, &actor, direct);
    assert_eq!(
        service
            .catalog_snapshots(&actor, collection.id, None, 100)
            .unwrap()
            .items
            .len(),
        1
    );

    let resolution = service
        .metadata_resolutions(&actor, saved.id)
        .unwrap()
        .into_iter()
        .find(|value| value.job.id == job)
        .unwrap();
    assert_eq!(resolution.job.state, JobState::Completed);
    assert!(
        resolution.result.unwrap().artwork_error.is_some(),
        "unconfigured artwork must not roll back successful text"
    );
    assert!(resolution.job.retryable);
    let authority = store
        .metadata_authority(collection.id, saved.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        authority.authority.automatic_language.unwrap().as_str(),
        "ja",
        "accepted inputs remain frozen after preference changes"
    );
    assert_eq!(authority.display.as_ref().unwrap().title.value, "アルバム");
    let repeated = service
        .refresh_provider_metadata(
            &actor,
            saved.id,
            RefreshProviderMetadataCommand {
                expected_revision: authority.revision,
                snapshot_id: direct_snapshot,
                source_observation_id: None,
                artwork: vec![],
            },
            &command(),
        )
        .unwrap();
    // Current language preferences changed after admission, so this resolution is meaningful.
    assert!(repeated.revision > authority.revision);
    let unchanged = service
        .refresh_provider_metadata(
            &actor,
            saved.id,
            RefreshProviderMetadataCommand {
                expected_revision: repeated.revision,
                snapshot_id: direct_snapshot,
                source_observation_id: None,
                artwork: vec![],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(unchanged.revision, repeated.revision);
    assert_eq!(unchanged.observations.len(), repeated.observations.len());

    let review = service.metadata_review(&actor, saved.id).unwrap();
    assert_eq!(
        review.display.title.value, "Album",
        "presentation follows the current user's language within the accepted album"
    );
    assert!(
        !review
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::SEVERAL_MATCHES)
    );
    assert!(review.authority.selected_candidate.is_none());
    assert!(review.authority.automatic_candidate.is_some());
    // An album offers no game tools, and its FLAC downloads carry its names.
    assert!(!review.catalog_identification && review.recognized_systems.is_empty());
    assert!(
        service
            .item_presented(&actor, saved.id)
            .unwrap()
            .album_downloads
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_review(&actor, saved.id)
            .unwrap()
            .display
            .title
            .value,
        "Album"
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert_eq!(
        service
            .metadata_preferences(&actor)
            .unwrap()
            .language
            .as_str(),
        "en"
    );
    assert_eq!(
        service.metadata_resolutions(&actor, saved.id).unwrap()[0]
            .job
            .id,
        job
    );
    let stranger = Principal {
        user_id: store
            .create_user("care-stranger", "a long stranger password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.metadata_resolutions(&stranger, saved.id),
        Err(Error::NotFound)
    ));
    let query = collector_app::MetadataCareQuery {
        collection_id: Some(collection.id),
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
        limit: Some(1),
    };
    assert_eq!(
        service
            .metadata_care(&actor, query.clone())
            .unwrap()
            .items
            .len(),
        1
    );
    // List rows and the detail panel share one reason policy, and the Review
    // counts agree with the rows the list returns. The list's reasons known
    // once the tracks are read are saved by the library build; the detail
    // works them out when read, so they agree once the build has run.
    while service.rebuild_next_library_entry().unwrap() {}
    let row = service.metadata_care(&actor, query.clone()).unwrap().items[0].clone();
    let mut listed = row.reasons.clone();
    listed.sort_by_key(|reason| reason.code.key());
    let mut detailed = service
        .metadata_review(&actor, row.id)
        .unwrap()
        .review_reasons;
    detailed.sort_by_key(|reason| reason.code.key());
    assert_eq!(listed, detailed);
    let all = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                limit: Some(200),
                ..query.clone()
            },
        )
        .unwrap()
        .items
        .len() as u64;
    assert_eq!(
        service
            .review_counts(&actor, review_counts_query(collection.id, None))
            .unwrap()
            .needs_you,
        all
    );
    assert!(matches!(
        service.review_counts(&stranger, review_counts_query(collection.id, None)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        service.metadata_care(&stranger, query),
        Err(Error::NotFound)
    ));
}

#[test]
fn album_group_publication_faults_recover_all_members_or_none() {
    use collector_app::{AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PreviewAlbumGroup};
    use collector_store::PublicationFaultPoint as Point;
    for point in publication_points() {
        let (root, store, actor, service, collection) = setup();
        let left = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
        let right = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Arc::new(
            Store::open_with_publication_fault(
                &archive,
                &state,
                Arc::new(FailPublicationOnce {
                    point,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let request = PreviewAlbumGroup {
            destination: left.id,
            entries: vec![
                GroupEntry {
                    item_id: left.id,
                    expected_revision: left.revision,
                },
                GroupEntry {
                    item_id: right.id,
                    expected_revision: right.revision,
                },
            ],
            choices: AlbumGroupChoices::default(),
        };
        let preview = service
            .preview_album_group(&actor, request.clone())
            .unwrap();
        let context = command();
        assert!(
            service
                .confirm_album_group(
                    &actor,
                    ConfirmAlbumGroup {
                        preview: request.clone(),
                        token: preview.token.clone()
                    },
                    &context
                )
                .is_err(),
            "{point:?}"
        );
        let committed = matches!(
            point,
            Point::RevisionCommitted | Point::ProjectionApplied | Point::Completed
        );
        if !committed {
            store.reindex().unwrap();
            assert_eq!(
                Catalog::item(&*store, left.id).unwrap().revision,
                left.revision
            );
            assert!(!Catalog::item(&*store, right.id).unwrap().deleted);
        }
        drop(service);
        drop(store);
        let reopened = Arc::new(Store::open(&archive, &state).unwrap());
        assert_eq!(
            Catalog::item(&*reopened, left.id).unwrap().revision,
            Revision(if committed { 2 } else { 1 }),
            "{point:?}"
        );
        assert_eq!(
            Catalog::item(&*reopened, right.id).unwrap().deleted,
            committed,
            "{point:?}"
        );
        let service = CollectionService::new(reopened.clone(), Arc::new(Registry::builtins()));
        let result = service
            .confirm_album_group(
                &actor,
                ConfirmAlbumGroup {
                    preview: request,
                    token: preview.token,
                },
                &context,
            )
            .unwrap();
        assert!(
            service
                .album_group_undo(&actor, result.group_id)
                .unwrap()
                .can_undo,
            "{point:?}"
        );
        assert!(
            std::fs::read_dir(archive.join(".transactions"))
                .unwrap()
                .next()
                .is_none()
        );
    }
}

#[test]
fn grouped_disc_publication_survives_sibling_evidence_revision() {
    grouped_disc_publication_case(false, false, true, false);
}

#[test]
fn grouped_disc_failed_publication_retries_after_restart_without_duplicate_copies() {
    grouped_disc_publication_case(true, false, true, false);
}

#[test]
fn grouped_disc_publication_keeps_manual_inventory_revision_conflicts() {
    grouped_disc_publication_case(true, true, true, false);
}

#[test]
fn grouped_publication_revision_policy_rejects_unrelated_evidence_and_metadata_changes() {
    use std::collections::{BTreeMap, BTreeSet};
    let previous = item(CollectionId::new());
    let mut current = previous.clone();
    current.revision = Revision(previous.revision.0 + 1);
    let old = EvidenceId::new();
    let sibling = EvidenceId::new();
    let before = BTreeMap::from([(old, Digest::sha256(b"old evidence").hex)]);
    let mut after = before.clone();
    after.insert(sibling, Digest::sha256(b"sibling evidence").hex);
    let owns = BTreeSet::from([sibling]);
    let allowed =
        |current: &Item, after: &BTreeMap<EvidenceId, String>, owns: &BTreeSet<EvidenceId>| {
            collector_app::grouped_publication_revision_is_evidence_only(
                &previous, current, &before, after, owns,
            )
            .unwrap()
        };
    assert!(allowed(&current, &after, &owns));
    assert!(!allowed(&current, &after, &BTreeSet::new()));
    let mut changed_reference = after.clone();
    changed_reference.insert(old, Digest::sha256(b"changed old evidence").hex);
    assert!(!allowed(&current, &changed_reference, &owns));
    current.title = "Curator's title".into();
    assert!(!allowed(&current, &after, &owns));
    current.title = previous.title.clone();
    current.domain.payload = RawJson::from_json(r#"{"unknown_future_field":"keep me"}"#).unwrap();
    assert!(!allowed(&current, &after, &owns));
}
#[test]
fn sigkill_group_publication_recovers_all_members_and_the_same_receipt() {
    use collector_app::{AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PreviewAlbumGroup};
    use collector_store::PublicationFaultPoint as Point;
    use std::io::BufRead as _;
    for point in publication_points() {
        let (root, store, actor, service, collection) = setup();
        let left = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
        let right = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
        let request = PreviewAlbumGroup {
            destination: left.id,
            entries: vec![
                GroupEntry {
                    item_id: left.id,
                    expected_revision: left.revision,
                },
                GroupEntry {
                    item_id: right.id,
                    expected_revision: right.revision,
                },
            ],
            choices: AlbumGroupChoices::default(),
        };
        let preview = service
            .preview_album_group(&actor, request.clone())
            .unwrap();
        let request = ConfirmAlbumGroup {
            preview: request,
            token: preview.token,
        };
        let context = command();
        let input = root.path().join("group-input.json");
        std::fs::write(&input, serde_json::to_vec(&request).unwrap()).unwrap();
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "subprocess_album_group_worker", "--nocapture"])
            .env("BL_CHILD_ARCHIVE", &archive)
            .env("BL_CHILD_STATE", &state)
            .env("BL_CHILD_POINT", format!("{point:?}"))
            .env("BL_CHILD_USER", actor.user_id.to_string())
            .env("BL_CHILD_KEY", context.key())
            .env("BL_CHILD_INPUT", input)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                reader.read_line(&mut line).unwrap(),
                0,
                "child exited before marker"
            );
            if line.contains("P01_PHASE:") {
                break;
            }
        }
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        let committed = matches!(
            point,
            Point::RevisionCommitted | Point::ProjectionApplied | Point::Completed
        );
        assert_eq!(
            Catalog::item(&*store, left.id).unwrap().revision,
            Revision(if committed { 2 } else { 1 }),
            "{point:?}"
        );
        assert_eq!(
            Catalog::item(&*store, right.id).unwrap().deleted,
            committed,
            "{point:?}"
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let result = service
            .confirm_album_group(&actor, request.clone(), &context)
            .unwrap();
        assert_eq!(
            service
                .confirm_album_group(&actor, request, &context)
                .unwrap()
                .group_id,
            result.group_id
        );
        store.reindex().unwrap();
        assert!(Catalog::item(&*store, right.id).unwrap().deleted);
        assert!(
            service
                .album_group_undo(&actor, result.group_id)
                .unwrap()
                .can_undo
        );
    }
}

#[test]
fn collection_lists_track_occurrences_replay_conflict_and_rebuild_without_payload_reads() {
    use collector_app::{
        CollectionListChange as Change, CollectionListPort, CreateCollectionList, ListEntriesQuery,
        UpdateCollectionList,
    };
    let (root, store, actor, service, collection) = setup();
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let expected = capture.revision;
    capture.association.item_id = Some(album.id);
    Catalog::save_capture(store.as_ref(), capture, expected).unwrap();
    let create = command();
    let list = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Evening".into(),
            },
            &create,
        )
        .unwrap();
    assert_eq!(
        service
            .create_collection_list(
                &actor,
                collection.id,
                CreateCollectionList {
                    kind: None,
                    name: "Evening".into()
                },
                &create
            )
            .unwrap()
            .id,
        list.id
    );
    let append = command();
    let update = UpdateCollectionList {
        expected_revision: list.revision,
        change: Change::Append {
            item_id: album.id,
            source_representation_id: None,
            track_position: None,
        },
    };
    let added = service
        .update_collection_list(&actor, collection.id, list.id, update.clone(), &append)
        .unwrap();
    assert_eq!(added.entry_count, 2);
    assert_eq!(
        service
            .update_collection_list(&actor, collection.id, list.id, update.clone(), &append)
            .unwrap()
            .revision,
        added.revision
    );
    assert!(matches!(
        service.update_collection_list(&actor, collection.id, list.id, update, &command()),
        Err(Error::Conflict)
    ));
    let again = service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: added.revision,
                change: Change::Append {
                    item_id: album.id,
                    source_representation_id: Some(imported.representation_id),
                    track_position: Some(1),
                },
            },
            &command(),
        )
        .unwrap();
    let record = store.collection_list(list.id).unwrap();
    assert_eq!(record.entries.len(), 3);
    assert_ne!(record.entries[0].id, record.entries[2].id);
    // Missing bytes must not make list queries or additions turn into an integrity scan.
    let pcm: Vec<u8> = (0..5 * 588)
        .flat_map(|i| [i as u8, 0x80, 0xff, 0x7f])
        .collect();
    let payload = find_file_with_bytes(&root.path().join("archive"), &pcm).unwrap();
    std::fs::remove_file(payload).unwrap();
    let first = service
        .collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: Some(1),
            },
        )
        .unwrap();
    assert_eq!(first.entries.items.len(), 1);
    let cursor = first.entries.next_cursor.unwrap();
    assert!(matches!(
        first.entries.items[0].availability,
        collector_app::ListEntryAvailability::SourceUnavailable
    ));
    let moved = service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: again.revision,
                change: Change::Move {
                    entry_id: record.entries[2].id,
                    before: Some(record.entries[0].id),
                },
            },
            &command(),
        )
        .unwrap();
    assert!(matches!(
        service.collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: Some(cursor),
                limit: None
            }
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store.collection_list(list.id).unwrap().entries[0].id,
        record.entries[2].id
    );
    let removed = service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: moved.revision,
                change: Change::Remove {
                    entry_id: record.entries[2].id,
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(removed.entry_count, 2);
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    assert!(store.catalog_reused_at_startup());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert_eq!(store.collection_list(list.id).unwrap().entries.len(), 2);
    store.reindex().unwrap();
    assert_eq!(store.collection_list(list.id).unwrap().entries.len(), 2);
    let deleted = service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: removed.revision,
                change: Change::Delete,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(deleted.entry_count, 2);
    assert!(matches!(
        service.collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None
            }
        ),
        Err(Error::NotFound)
    ));
    store.reindex().unwrap();
    assert!(store.collection_list(list.id).unwrap().deleted);
}

#[test]
fn collection_lists_recover_each_archive_commit_boundary_and_command_receipt() {
    use collector_app::{CollectionListsQuery, CreateCollectionList};
    for point in derivative_phases() {
        let (root, store, actor, service, collection) = setup();
        drop(service);
        drop(store);
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(FailPublicationOnce {
                    point,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let receipt = command();
        let request = CreateCollectionList {
            kind: None,
            name: "Recovered".into(),
        };
        assert!(
            service
                .create_collection_list(&actor, collection.id, request.clone(), &receipt)
                .is_err()
        );
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let list = service
            .create_collection_list(&actor, collection.id, request.clone(), &receipt)
            .unwrap();
        assert_eq!(
            service
                .create_collection_list(&actor, collection.id, request, &receipt)
                .unwrap()
                .id,
            list.id
        );
        let page = service
            .collection_lists(
                &actor,
                collection.id,
                CollectionListsQuery {
                    search: None,
                    cursor: None,
                    limit: None,
                },
            )
            .unwrap();
        assert_eq!(page.items.len(), 1, "{point:?}");
    }
}

#[test]
fn uploaded_dat_survives_restart_binds_receipts_and_keeps_snapshot_history() {
    use collector_app::{DatUploadMetadata, UploadedCatalogPort};
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let archive = root.path().join("archive");
    let private = root.path().join("state");
    let store = Arc::new(Store::open_with_clock(&archive, &private, clock.clone()).unwrap());
    let user = store
        .create_user("upload-owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let collection = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .create_collection(
            &AuthenticatedPrincipal {
                principal: actor.clone(),
                credential_kind: CredentialKind::TestLocal,
                authenticated_at: clock.now(),
            },
            CreateCollectionCommand {
                name: "Uploaded games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let metadata = DatUploadMetadata {
        system: "Nintendo - Game Boy".into(),
        catalog: "No-Intro".into(),
        byte_domain: "org.junk.game.raw-bytes".into(),
    };
    let bytes = |version| {
        format!(r#"<datafile><header><name>Nintendo - Game Boy</name><author>No-Intro</author><version>{version}</version></header><game name="Known Game"><rom name="game.bin" size="4" sha1="a17c9aaa61e80a1bf71d0d850af4e5baa9800bbd"/></game></datafile>"#).into_bytes()
    };
    let configure = |store: Arc<Store>| {
        let provider = Arc::new(
            LocalDatProvider::new(Default::default())
                .unwrap()
                .with_uploads(store.clone()),
        );
        CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            .with_catalog_uploads(store)
            .with_streaming_provider(ModuleId(LOCAL_DAT_PROVIDER_ID.into()), provider.clone())
            .unwrap()
            .with_catalog_parser(ModuleId(LOCAL_DAT_PROVIDER_ID.into()), provider)
            .unwrap()
    };
    let service = configure(store.clone());
    let receipt = command();
    let job = service
        .upload_dat_catalog(
            &actor,
            collection.id,
            metadata.clone(),
            &bytes("1"),
            &receipt,
        )
        .unwrap();
    drop(service);
    drop(store);
    let store = Arc::new(Store::open_with_clock(&archive, &private, clock.clone()).unwrap());
    let service = configure(store.clone());
    provider_drain(&service);
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let id = SnapshotId(job.0);
    let saved = service
        .catalog_snapshots(&actor, collection.id, None, 10)
        .unwrap();
    assert_eq!(saved.items.len(), 1);
    assert!(!saved.items[0].active);
    let parsed: collector_providers::DatSnapshotObservation =
        saved.items[0].snapshot.parsed_observation.parse().unwrap();
    assert_eq!(parsed.preview_entries[0].label, "Known Game");
    assert_eq!(parsed.preview_entries[0].files, ["game.bin"]);
    service
        .activate_catalog_snapshot(&actor, collection.id, id, &command())
        .unwrap();
    clock.advance(60);
    assert_eq!(
        service
            .upload_dat_catalog(
                &actor,
                collection.id,
                metadata.clone(),
                &bytes("1"),
                &receipt
            )
            .unwrap(),
        job
    );
    assert!(matches!(
        service.upload_dat_catalog(
            &actor,
            collection.id,
            metadata.clone(),
            &bytes("2"),
            &receipt
        ),
        Err(Error::IdempotencyConflict)
    ));
    let second = service
        .upload_dat_catalog(
            &actor,
            collection.id,
            metadata.clone(),
            &bytes("2"),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    service
        .activate_catalog_snapshot(&actor, collection.id, SnapshotId(second.0), &command())
        .unwrap();
    store.reindex().unwrap();
    assert_eq!(
        service
            .catalog_snapshots(&actor, collection.id, None, 10)
            .unwrap()
            .items
            .len(),
        2
    );
    let mut exact = Vec::new();
    SnapshotPort::snapshot_bytes(
        &*store,
        SnapshotQuery {
            collection_id: collection.id,
            snapshot_id: id,
        },
    )
    .unwrap()
    .read_to_end(&mut exact)
    .unwrap();
    assert_eq!(exact, bytes("1"));
    let denied = Principal {
        administrator: false,
        ..actor.clone()
    };
    assert!(
        service
            .upload_dat_catalog(
                &denied,
                collection.id,
                metadata.clone(),
                &bytes("1"),
                &command()
            )
            .is_err()
    );
    let malformed = service
        .upload_dat_catalog(
            &actor,
            collection.id,
            metadata.clone(),
            b"<datafile><game",
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, malformed).unwrap().state,
        JobState::Failed
    );
    assert_eq!(
        service
            .catalog_snapshots(&actor, collection.id, None, 10)
            .unwrap()
            .items
            .len(),
        2
    );
    let changed = service
        .upload_dat_catalog(
            &actor,
            collection.id,
            metadata.clone(),
            &bytes("3"),
            &command(),
        )
        .unwrap();
    let digest = UploadedCatalogPort::stage_uploaded_catalog(&*store, &bytes("3")).unwrap();
    let mut corrupted = bytes("3");
    corrupted[10] ^= 1;
    std::fs::write(private.join("catalog-uploads").join(digest.hex), corrupted).unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, changed).unwrap().state,
        JobState::Failed
    );
    // A new upload of the exact original can repair private staging and retry.
    UploadedCatalogPort::stage_uploaded_catalog(&*store, &bytes("3")).unwrap();
    service.retry_job(&actor, changed, &command()).unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, changed).unwrap().state,
        JobState::Completed
    );
    let cancelled = service
        .upload_dat_catalog(&actor, collection.id, metadata, &bytes("4"), &command())
        .unwrap();
    service.cancel_job(&actor, cancelled, &command()).unwrap();
    let _ = service.run_next_job("cancelled-upload").unwrap();
    assert_eq!(
        service.job(&actor, cancelled).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        service
            .catalog_snapshots(&actor, collection.id, None, 10)
            .unwrap()
            .items
            .len(),
        3
    );
}

#[test]
fn snapshot_duplicate_conversion_preserves_ids_rebuilds_and_requires_verified_backup() {
    snapshot_duplicate_conversion_case(None, ACCURATERIP_PROVIDER_ID);
    snapshot_duplicate_conversion_case(
        None,
        collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
    );
}

#[test]
fn guided_import_freezes_the_reviewed_opus_default_after_settings_change() {
    use collector_app::{OpusImportDefault, OpusImportScope, UpdateCdLibrarySettings};
    let (_root, _store, actor, service, collection) = setup();
    let update = |bitrate_kbps| {
        let current = service.cd_library_settings(&actor, collection.id).unwrap();
        service
            .update_cd_library_settings(
                &actor,
                collection.id,
                UpdateCdLibrarySettings {
                    expected_revision: current.revision,
                    check_accuraterip_on_ingest: false,
                    maximum_offset: current.maximum_offset,
                    opus_import: Some(OpusImportDefault {
                        scope: OpusImportScope::CdAndDigital,
                        bitrate_kbps,
                    }),
                },
                &command(),
            )
            .unwrap();
    };
    update(96);
    let bytes = include_bytes!("../fixtures/digital-audio/01.flac");
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Reviewed album".into(),
                    },
                    anchor_file_index: None,
                    files: vec![UploadFile {
                        name: "01.flac".into(),
                        bytes: ByteLength(bytes.len() as u64),
                        sha256: None,
                        visibility: None,
                    }],
                }],
            },
        )
        .unwrap();
    assert_eq!(plan.opus_import.unwrap().bitrate_kbps, 96);
    update(192);
    let input = StartIngestCommand {
        purchase: None,
        clean_reimport: None,
        plan,
        analysis: collector_app::IngestAnalysisPolicy::Automatic,
        enrichment: IngestEnrichmentPolicy::None,
        prepare_music: false,
        audio_preparation: None,
        destination: None,
    };
    let key = command();
    let admitted = service.start_ingest(&actor, input.clone(), &key).unwrap();
    let id = admitted.imports[0].import_id;
    let profile = Some(ConversionProfile::Opus { bitrate_kbps: 96 });
    assert_eq!(admitted.imports[0].preparation_profile, profile);
    let replayed = service.start_ingest(&actor, input, &key).unwrap();
    assert_eq!(replayed.imports[0].import_id, id);
    assert_eq!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .summary
            .preparation_profile,
        profile
    );
}
#[test]
fn mixed_format_album_preserves_every_original_and_defaults_to_flac_across_reindex() {
    let (_root, store, actor, service, collection) = setup();
    let original_bytes: [&[u8]; 3] = [
        include_bytes!("../fixtures/digital-audio/02.mp3"),
        include_bytes!("../fixtures/digital-audio/03.wav"),
        include_bytes!("../fixtures/digital-audio/01.flac"),
    ];
    let detail = admit_digital_test_package_with_review(
        &service,
        &actor,
        collection.id,
        &["unrelated-name.mp3", "wav-original.wav", "lossless.flac"],
        &original_bytes,
        |name| name.ends_with(".wav").then_some(Visibility::Curators),
        None,
    );
    let item = detail.summary.target_item_id.unwrap();
    let viewer_id = store
        .create_user("alternate-viewer", "long alternate viewer password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    for reindex in [false, true] {
        if reindex {
            store.reindex().unwrap();
        }
        let saved = store.item(item).unwrap();
        assert!(saved.specimens.is_empty());
        let rep = &saved.captures[0].representations[0];
        assert_eq!(rep.files.len(), 3);
        for (index, expected) in original_bytes.iter().enumerate() {
            let mut media = service.representation(&actor, item, rep.id, index).unwrap();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut media.reader, &mut bytes).unwrap();
            assert_eq!(&bytes, expected);
        }
        assert!(matches!(
            service.representation(&viewer, item, rep.id, 1),
            Err(Error::Forbidden)
        ));
        let snapshot = service
            .album_playback_snapshot(&viewer, item, None)
            .unwrap();
        assert_eq!(snapshot.tracks.len(), 1);
        assert_eq!(snapshot.tracks[0].track_position, 3);
        assert_eq!(
            snapshot.tracks[0].audio_format.as_ref().unwrap().codec,
            "flac"
        );
    }
}

#[test]
fn reviewed_album_files_and_manual_numbers_survive_reconciliation_and_reindex() {
    let (_root, store, actor, service, collection) = setup();
    let names = ["All/01.flac", "Expansion/01.mp3", "Expansion/01.wav"];
    let tracks = vec![collector_modules::music::files::MusicImportTrack {
        file_name: names[1].into(),
        disc_position: Some(2),
        display_position: Some(7),
    }];
    let detail = admit_digital_test_package_with_review(
        &service,
        &actor,
        collection.id,
        &names,
        &[
            include_bytes!("../fixtures/digital-audio/01.flac"),
            include_bytes!("../fixtures/digital-audio/02.mp3"),
            include_bytes!("../fixtures/digital-audio/03.wav"),
        ],
        |_| None,
        Some(tracks),
    );
    let item = detail.summary.target_item_id.unwrap();
    service.resume_guided_ingests().unwrap();
    provider_drain(&service);
    store.reindex().unwrap();
    let snapshot = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(snapshot.tracks.len(), 1);
    assert_eq!(snapshot.tracks[0].track_position, 2);
    assert_eq!(snapshot.tracks[0].disc_position, Some(2));
    assert_eq!(snapshot.tracks[0].display_position, Some(7));
    assert_eq!(
        snapshot.tracks[0].audio_format.as_ref().unwrap().codec,
        "mp3"
    );
    assert_eq!(
        store.item(item).unwrap().captures[0].representations[0]
            .files
            .len(),
        3
    );
}

#[test]
fn a_rebuild_between_the_two_steps_of_deleting_a_disc_still_loads() {
    let (root, store, actor, service, collection) = setup();
    let album = admit_one_track(&service, &actor, collection.id);
    let disc = store.item(album).unwrap().captures[0].id;
    // An upload's integrity check is evidence about the disc, listed by the album.
    assert!(!store.evidence(album).unwrap().is_empty());
    let current = store.item(album).unwrap();
    drop(service);
    drop(store);
    // Step one finishes; saving the album's new revision fails, as in a crash.
    let faulty = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::Prepared,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(faulty.clone(), Arc::new(Registry::builtins()));
    // The files are deleted; only saving the album is left to do.
    assert!(
        service
            .purge_item_files(
                &actor,
                album,
                collector_app::PurgeItemFiles {
                    expected_revision: current.revision,
                    captures: vec![disc],
                    remove_copies: false,
                },
            )
            .unwrap()
            .cleanup_pending
    );
    assert!(deletion_saved(&root, album));
    drop(service);
    drop(faulty);
    // A full rebuild must load although the album's last revision lists the deleted evidence.
    std::fs::remove_file(root.path().join("state/catalog.sqlite")).unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(!deletion_saved(&root, album));
    let item = Catalog::item(&store, album).unwrap();
    assert!(item.captures.is_empty());
    assert!(Catalog::evidence(&store, album).unwrap().is_empty());
    store.reindex().unwrap();
    assert!(Catalog::evidence(&store, album).unwrap().is_empty());
}

#[test]
fn purchase_privacy_defaults_do_not_share_receipt_photos_and_review_can_share_booklets() {
    let (_root, _store, actor, service, collection) = setup();
    let selected = IngestPackageSelection {
        album_tracks: None,
        purchase: None,
        source: ImportSourceSummary {
            kind: ImportSourceKind::Browser,
            label: None,
            package_name: "Purchase".into(),
        },
        anchor_file_index: None,
        files: [
            ("01.flac", None),
            ("cover.png", None),
            ("receipt.jpg", None),
            ("booklet.pdf", Some(Visibility::Shared)),
        ]
        .into_iter()
        .map(|(name, visibility)| UploadFile {
            name: name.into(),
            bytes: ByteLength(1),
            sha256: None,
            visibility,
        })
        .collect(),
    };
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![selected],
            },
        )
        .unwrap();
    assert_eq!(
        plan.packages[0]
            .files
            .iter()
            .map(|f| f.visibility.unwrap())
            .collect::<Vec<_>>(),
        vec![
            Visibility::Shared,
            Visibility::Shared,
            Visibility::Curators,
            Visibility::Shared
        ]
    );
}

#[test]
fn game_disc_audio_import_preparation_search_playlists_and_reindex() {
    use collector_app::{
        CollectionListChange, CreateCollectionList, MusicSearchQuery, UpdateCollectionList,
    };
    let (root, store, actor, base, _) = setup();
    let collection = base
        .create_collection(
            &AuthenticatedPrincipal {
                principal: actor.clone(),
                credential_kind: CredentialKind::TestLocal,
                authenticated_at: chrono::Utc::now(),
            },
            CreateCollectionCommand {
                name: "Game audio".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let service = base.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let cue=b"FILE \"disc.bin\" BINARY\n TRACK 01 MODE2/2352\n INDEX 01 00:00:00\n TRACK 02 AUDIO\n INDEX 00 00:00:01\n INDEX 01 00:00:02\n TRACK 03 AUDIO\n INDEX 00 00:00:03\n INDEX 01 00:00:04\n";
    let pcm = vec![0x55; 6 * 2352];
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: Some(0),
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Mixed game".into(),
                    },
                    files: vec![
                        UploadFile {
                            visibility: Default::default(),
                            name: "game.cue".into(),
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
                }],
            },
        )
        .unwrap();
    let started = service
        .start_ingest(
            &actor,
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
    let import = started.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, import, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 1, 0, &pcm)
        .unwrap();
    provider_drain(&service);
    let detail = service.ingest_detail(&actor, import).unwrap();
    let id = detail.summary.target_item_id.expect("Game published");
    let saved = store.item(id).unwrap();
    let capture = &saved.captures[0];
    let source = capture.representations[0].id;
    assert_eq!(saved.domain.module.0, "org.junk.games");
    let tracks = service
        .recorded_music_track_availability(&actor, id)
        .unwrap();
    assert_eq!(
        tracks
            .iter()
            .filter(|v| v.primary_playback())
            .map(|v| v.track_position)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let inventory = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Inventory".into(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(inventory.kind, CollectionListKind::Items);
    let list = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: Some(CollectionListKind::MusicTracks),
                name: "Soundtrack".into(),
            },
            &command(),
        )
        .unwrap();
    let list = service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: list.revision,
                change: CollectionListChange::Append {
                    item_id: id,
                    source_representation_id: Some(source),
                    track_position: None,
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(list.entry_count, 2);
    let review = service.metadata_review(&actor, id).unwrap();
    service.update_metadata_authority(&actor,id,UpdateMetadataAuthorityCommand {expected_revision:review.revision,change:MetadataAuthorityChange::SetDomainOverrides {overrides:ModuleData {module:saved.domain.module.clone(),schema_version:1,payload:RawJson::from_value(serde_json::json!({"track_overrides":[{"source_representation_id":source,"track_position":2,"title":"Game theme","disc_position":1,"display_position":1}]}))}}}, &command()).unwrap();
    let songs = service
        .music_search(
            &actor,
            collection.id,
            MusicSearchQuery {
                search: Some("Game theme".into()),
                cursor: None,
                limit: Some(1),
            },
        )
        .unwrap();
    assert_eq!(songs.items.len(), 1);
    assert_eq!(songs.items[0].song.source_representation_id, Some(source));
    assert!(songs.items[0].sources.iter().all(|v| v.track_position == 2
        && v.source_representation_id == source
        && v.title == "Game theme"));
    // Catalog reads and admission use recorded geometry even when the large
    // master is temporarily offline. Byte validation belongs to the worker.
    let paths = files_named(&root.path().join("archive"), "disc.bin");
    assert_eq!(paths.len(), 1);
    let held = paths[0].with_extension("held");
    std::fs::rename(&paths[0], &held).unwrap();
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, id)
            .unwrap()
            .iter()
            .filter(|v| v.primary_playback())
            .count(),
        2
    );
    let batch = service
        .prepare_music_album(
            &actor,
            id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![source],
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let result = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(result.failed, 2, "{result:?}");
    assert_eq!(result.succeeded, 0);
    assert_eq!(store.capture(capture.id).unwrap().representations.len(), 1);
    std::fs::rename(held, &paths[0]).unwrap();
    service
        .retry_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    provider_drain(&service);
    let result = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(result.succeeded, 2, "{result:?}");
    store.reindex().unwrap();
    let albums = service
        .listening_albums(
            &actor,
            BrowseQuery {
                collection_id: Some(collection.id),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(albums.items.len(), 1);
    assert_eq!(albums.items[0].id, id);
    let snapshot = service
        .album_playback_snapshot(&actor, id, Some(source))
        .unwrap();
    assert_eq!(snapshot.tracks.len(), 2);
    assert_eq!(snapshot.tracks[0].title, "Game theme");
    assert_eq!(snapshot.tracks[0].display_position, Some(1));
    let missing = CollectionService::new(store.clone(), Arc::new(Registry::default()));
    let historical = missing
        .collection_list_view(
            &actor,
            collection.id,
            list.id,
            collector_app::ListEntriesQuery {
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert!(historical.entries.items.iter().all(|entry| matches!(
        entry.availability,
        collector_app::ListEntryAvailability::Available { .. }
    )));

    assert!(snapshot.tracks.iter().all(|v| matches!(
        v.state,
        collector_app::MusicTrackAvailabilityState::Available { .. }
    )));
}

#[test]
fn documents_preserve_bytes_bound_text_and_obey_visibility_reindex_and_archive() {
    let (_root, store, actor, service, collection) = setup();
    let entry = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let viewer = Principal {
        user_id: store
            .create_user("document-viewer", "long viewer password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    Catalog::grant(store.as_ref(), collection.id, viewer.user_id, Role::Viewer).unwrap();
    let input = |visibility, caption: &str| CreateAssetCommand {
        collection_id: collection.id,
        subject: AssetSubject::Item { item_id: entry.id },
        kind: AssetKind::Document,
        visibility,
        alt_text: caption.into(),
    };
    let pdf = include_bytes!("../fixtures/documents/manual.pdf");
    let key = command();
    let shared = service
        .create_asset(&actor, input(Visibility::Shared, "Manual"), pdf, &key)
        .unwrap();
    assert_eq!(
        service
            .create_asset(&actor, input(Visibility::Shared, "Manual"), pdf, &key)
            .unwrap()
            .id,
        shared.id
    );
    assert!(shared.thumbnail.is_none());
    assert_eq!(shared.media_type, "application/pdf");
    assert_eq!(
        service
            .item_presented(&viewer, entry.id)
            .unwrap()
            .primary_artwork,
        None
    );
    assert!(
        service
            .document_text_preview(&viewer, collection.id, shared.id)
            .is_err()
    );
    let text = format!(
        "<script>globalThis.documentExecuted=true</script>\n{}",
        "日本語 repeated text\n".repeat(15000)
    );
    let private = service
        .create_asset(
            &actor,
            input(Visibility::Curators, "Receipt"),
            text.as_bytes(),
            &command(),
        )
        .unwrap();
    assert!(
        !service
            .item_presented(&viewer, entry.id)
            .unwrap()
            .assets
            .iter()
            .any(|v| v.id == private.id)
    );
    assert!(matches!(
        service.document_text_preview(&viewer, collection.id, private.id),
        Err(Error::Forbidden)
    ));
    service
        .update_asset(
            &actor,
            private.id,
            private.revision,
            collector_app::UpdateAssetCommand {
                visibility: Visibility::Shared,
                alt_text: "Shared receipt".into(),
            },
            &command(),
        )
        .unwrap();
    let preview = service
        .document_text_preview(&viewer, collection.id, private.id)
        .unwrap();
    assert!(preview.truncated);
    assert!(preview.text.len() <= 128 * 1024);
    assert!(preview.text.starts_with("<script>"));
    let review = service.metadata_review(&actor, entry.id).unwrap();
    assert!(
        service
            .update_metadata_authority(
                &actor,
                entry.id,
                UpdateMetadataAuthorityCommand {
                    expected_revision: review.revision,
                    change: MetadataAuthorityChange::SetArtworkChoice {
                        asset_id: shared.id
                    }
                },
                &command()
            )
            .is_err()
    );
    store.reindex().unwrap();
    for (id, expected) in [(shared.id, pdf.as_slice()), (private.id, text.as_bytes())] {
        let mut resource = service
            .asset_resource(&viewer, collection.id, id, false, None)
            .unwrap();
        let mut actual = vec![];
        resource.reader.read_to_end(&mut actual).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(resource.digest, Digest::sha256(expected));
    }
    let current = service
        .asset_presented(&actor, collection.id, private.id)
        .unwrap();
    service
        .tombstone_asset(&actor, private.id, current.revision, &command())
        .unwrap();
    store.reindex().unwrap();
    assert!(
        service
            .asset_resource(&viewer, collection.id, private.id, false, None)
            .is_err()
    );
    assert!(
        service
            .item_presented(&viewer, entry.id)
            .unwrap()
            .assets
            .iter()
            .any(|v| v.id == shared.id)
    );
}
#[test]
fn unregistered_disc_uses_selected_release_tracks_and_preserves_manual_titles_after_reindex() {
    let (_root, store, actor, service, collection) = setup();
    let (items, mut release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[6]);
    release.disc_ids.clear();
    release.media[0].disc_ids.clear();
    let choices = automatic_group_metadata_options(&service, &actor, &items[0], &[release.clone()]);
    automatic_group_select(&service, &actor, &items[0], &choices[0]);
    let coverage = service.music_album_coverage(&actor, items[0].id).unwrap();
    let source = coverage.sources[0].source_representation_id;
    assert_eq!(
        coverage.sources[0].musicbrainz_submission_toc.as_deref(),
        Some("1 2 156 150 153")
    );
    assert_eq!(
        coverage.sources[0].match_state,
        collector_app::MusicDiscMatchState::SingleMedium
    );
    let rows = service
        .recorded_music_track_availability(&actor, items[0].id)
        .unwrap();
    assert!(
        rows.iter()
            .any(|row| row.track_position == 1 && row.title == "Opening")
    );
    assert!(
        rows.iter()
            .any(|row| row.track_position == 2 && row.title == "Finale")
    );
    let record = service.metadata_view(&actor, items[0].id).unwrap();
    service.update_metadata_authority(&actor, items[0].id, UpdateMetadataAuthorityCommand {
        expected_revision:record.revision,
        change:MetadataAuthorityChange::SetDomainOverrides {overrides:ModuleData {
            module:ModuleId("org.junk.music".into()),schema_version:1,
            payload:RawJson::from_value(serde_json::json!({"track_overrides":[{
                "source_representation_id":source,"track_position":1,"title":"My opening"
            }]})),
        }},
    }, &command()).unwrap();
    store.reindex().unwrap();
    let rows = service
        .recorded_music_track_availability(&actor, items[0].id)
        .unwrap();
    assert!(
        rows.iter()
            .any(|row| row.track_position == 1 && row.title == "My opening")
    );
    assert!(
        rows.iter()
            .any(|row| row.track_position == 2 && row.title == "Finale")
    );
    let mut refreshed = store
        .metadata_candidates(collection.id, items[0].id)
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.identity == choices[0])
        .unwrap();
    let id = coverage.sources[0].recorded_disc_id.clone().unwrap();
    release.disc_ids.push(id.clone());
    release.media[0].disc_ids.push(id);
    refreshed.observation = RawJson::from_value(serde_json::to_value(&release).unwrap());
    refreshed.identity.provider_record_version =
        Some(Digest::sha256(&serde_json::to_vec(&release).unwrap()).hex);
    let record = service.metadata_view(&actor, items[0].id).unwrap();
    service
        .refresh_metadata(
            &actor,
            items[0].id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: record.revision,
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![refreshed],
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"registered after submission"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .authority
            .selected_candidate,
        Some(choices[0].clone())
    );
    assert!(
        service
            .music_album_coverage(&actor, items[0].id)
            .unwrap()
            .sources[0]
            .musicbrainz_submission_toc
            .is_none()
    );
    store.reindex().unwrap();
    assert!(
        service
            .music_album_coverage(&actor, items[0].id)
            .unwrap()
            .sources[0]
            .musicbrainz_submission_toc
            .is_none()
    );
    assert!(
        service
            .recorded_music_track_availability(&actor, items[0].id)
            .unwrap()
            .iter()
            .any(|row| row.title == "My opening")
    );
    let viewer_id = store
        .create_user(
            "disc-submission-viewer",
            "another long test password",
            false,
        )
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert!(service.music_album_coverage(&viewer, items[0].id).is_ok());
    let outsider = Principal {
        user_id: UserId::new(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.music_album_coverage(&outsider, items[0].id),
        Err(Error::NotFound)
    ));
}

#[test]
fn automatic_disc_grouping_settles_equal_release_versions_before_publication() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7, 8]);
    // Each disc lookup returns its own version of the same release. Give the
    // destination (lowest entry ID) the version that the edition tie-break would
    // not keep, so a grouping that just copied it would be re-picked afterwards.
    let mut versions = (0..4)
        .map(|index| {
            let mut version = release.clone();
            version.disambiguation = Some(format!("lookup {index}"));
            let digest = Digest::sha256(&serde_json::to_vec(&version).unwrap()).hex;
            (digest, version)
        })
        .collect::<Vec<_>>();
    versions.sort_by(|left, right| right.0.cmp(&left.0));
    let mut entries = items.clone();
    entries.sort_by_key(|item| item.id);
    for (inventory, (_, version)) in entries.iter().zip(&versions) {
        automatic_group_metadata(&service, &actor, inventory, version);
    }
    service.reconcile_automatic_album_groups().unwrap();
    let album = automatic_group_live(&store, &items);
    assert_eq!(album.len(), 1);
    assert_eq!(album[0].captures.len(), 4);
    let group = album[0].lifecycle.merge_group.unwrap();
    let grouped = store
        .metadata_authority(collection.id, album[0].id)
        .unwrap()
        .unwrap();
    // The routine metadata pass that follows grouping must find nothing to change.
    service.reconcile_music_metadata().unwrap();
    let settled = store
        .metadata_authority(collection.id, album[0].id)
        .unwrap()
        .unwrap();
    assert_eq!(settled.revision, grouped.revision);
    assert_eq!(
        settled.authority.automatic_candidate,
        grouped.authority.automatic_candidate
    );
    let undo = service.album_group_undo(&actor, group).unwrap();
    assert!(undo.group.automatic && undo.can_undo, "{:?}", undo.reason);
    // Separated entries keep their restored metadata through the next pass too.
    service.undo_album_group(&actor, group, &command()).unwrap();
    let restored = items
        .iter()
        .map(|item| {
            store
                .metadata_authority(collection.id, item.id)
                .unwrap()
                .unwrap()
        })
        .collect::<Vec<_>>();
    service.reconcile_music_metadata().unwrap();
    for record in restored {
        let current = store
            .metadata_authority(collection.id, record.item_id)
            .unwrap()
            .unwrap();
        assert_eq!(current.revision, record.revision);
    }
}

#[test]
fn automatic_disc_grouping_keeps_unresolved_album_options_through_group_reindex_and_undo() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7]);
    let alternative = automatic_group_alternative(&release);
    for item in &items {
        automatic_group_metadata_options(
            &service,
            &actor,
            item,
            &[release.clone(), alternative.clone()],
        );
        assert_eq!(
            service
                .metadata_view(&actor, item.id)
                .unwrap()
                .display
                .resolution,
            MetadataResolutionKind::Tentative
        );
    }
    // A/B is still unresolved, but all three discs fit together under either choice.
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 1);
    let album = &albums[0];
    assert_eq!(album.captures.len(), 3);
    for _ in 0..2 {
        let view = service.metadata_view(&actor, album.id).unwrap();
        assert_eq!(view.display.resolution, MetadataResolutionKind::Tentative);
        assert!(view.authority.selected_candidate.is_none());
        assert!(view.authority.automatic_candidate.is_none());
        assert_eq!(view.current_candidates.len(), 2);
        store.reindex().unwrap();
    }
    let group = album.lifecycle.merge_group.unwrap();
    assert!(service.album_group_undo(&actor, group).unwrap().can_undo);
    service.undo_album_group(&actor, group, &command()).unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 3);
    for item in &items {
        assert_eq!(
            service
                .metadata_view(&actor, item.id)
                .unwrap()
                .display
                .resolution,
            MetadataResolutionKind::Tentative
        );
    }
}

#[test]
fn automatic_disc_grouping_rebuilds_single_identity_catalog_without_resetting_private_work() {
    use collector_app::LibraryCarePort;
    let (root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    let alternative = automatic_group_alternative(&release);
    for item in &items {
        automatic_group_metadata_options(
            &service,
            &actor,
            item,
            &[release.clone(), alternative.clone()],
        );
    }
    let pending = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: pending,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(items[0].id),
            kind: "fixture.busy".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({"retain":"pending"}),
            frozen_input: None,
        })
        .unwrap();
    let originals = items
        .iter()
        .map(|item| serde_json::to_value(item).unwrap())
        .collect::<Vec<_>>();
    drop(service);
    drop(store);
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    db.execute_batch("DROP TABLE album_group_members; CREATE TABLE album_group_members(item_id TEXT PRIMARY KEY,collection_id TEXT NOT NULL,album_id TEXT NOT NULL); PRAGMA user_version=14;").unwrap();
    drop(db);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    assert!(!store.catalog_reused_at_startup());
    for (item, original) in items.iter().zip(originals) {
        assert_eq!(
            serde_json::to_value(store.item(item.id).unwrap()).unwrap(),
            original
        );
    }
    let peers = store
        .album_group_proposals(actor.user_id, items[0].id, None, 10)
        .unwrap();
    assert_eq!(
        peers.items.len(),
        1,
        "Multiple shared options must not duplicate proposal rows"
    );
    assert!(peers.next_cursor.is_none());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert!(service.item_presented(&actor, items[0].id).is_ok());
    // The entry's own review carries the same grouping reason as the list row,
    // because Review opens the grouping choice from it.
    let proposed = |item| {
        service
            .metadata_review(&actor, item)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::GROUPING_PROPOSAL)
    };
    assert!(proposed(items[0].id));
    // "These are separate" is recorded on the entry and silences the
    // proposal for both entries, while grouping by hand stays possible.
    let separate = |change| {
        let revision = service
            .metadata_review(&actor, items[0].id)
            .unwrap()
            .revision;
        service
            .update_metadata_authority(
                &actor,
                items[0].id,
                collector_app::UpdateMetadataAuthorityCommand {
                    expected_revision: revision,
                    change,
                },
                &command(),
            )
            .unwrap();
    };
    separate(collector_app::MetadataAuthorityChange::KeepSeparate {
        item_ids: vec![items[1].id],
    });
    assert!(!proposed(items[0].id));
    assert!(!proposed(items[1].id));
    assert!(
        store
            .album_group_proposals(actor.user_id, items[0].id, None, 10)
            .unwrap()
            .items
            .is_empty(),
        "a dismissed proposal is not shown again"
    );
    store.reindex().unwrap();
    assert!(!proposed(items[1].id), "the choice survives a rebuild");
    let claim = store
        .claim_job("after-catalog-upgrade", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, pending);
    store
        .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
        .unwrap();
    // Automatic grouping never merges entries said to be separate.
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
    separate(collector_app::MetadataAuthorityChange::ClearKeepSeparate {
        item_ids: vec![items[1].id],
    });
    assert!(proposed(items[0].id));
    service.reconcile_automatic_album_groups().unwrap();
    let album = automatic_group_live(&store, &items);
    assert_eq!(album.len(), 1);
    assert!(
        !proposed(album[0].id),
        "a grouped album has no live sibling left to propose"
    );
}

#[test]
fn automatic_disc_grouping_fences_changed_or_new_competing_neighbors_before_publication() {
    use collector_app::{
        AlbumGroupPublication, AlbumGroupResult, AlbumGroupingPort, GroupedItemRevision,
    };
    for change in ["inventory", "metadata", "new-peer"] {
        let (_root, store, actor, service, collection) = setup();
        let (items, release) =
            automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7]);
        let alternative = automatic_group_alternative(&release);
        for item in &items[..2] {
            automatic_group_metadata(&service, &actor, item, &release);
        }
        if change != "new-peer" {
            automatic_group_metadata_options(
                &service,
                &actor,
                &items[2],
                &[release.clone(), alternative],
            );
        }
        let mut entries = vec![];
        let mut guards = vec![];
        for (index, original) in items.iter().enumerate() {
            let before = store.item(original.id).unwrap();
            let metadata = store.metadata_authority(collection.id, before.id).unwrap();
            if index < 2 || change != "new-peer" {
                guards.push((
                    before.id,
                    Digest::sha256(&serde_json::to_vec(&before).unwrap()),
                    Digest::sha256(&serde_json::to_vec(&metadata).unwrap()),
                ));
            }
            if index < 2 {
                let mut after = before.clone();
                after.revision = Revision(before.revision.0 + 1);
                entries.push(GroupedItemRevision {
                    before,
                    after,
                    metadata_before: metadata,
                    metadata_after: None,
                });
            }
        }
        let publication = AlbumGroupPublication {
            result: AlbumGroupResult {
                group_id: TransactionId::new(),
                destination: items[0].id,
                sources: vec![items[1].id],
                automatic: true,
            },
            entries,
            undo_of: None,
            membership_guards: guards,
            membership_groups: vec![release.release_group_id.clone().unwrap()],
        };
        match change {
            "inventory" => {
                let mut peer = store.item(items[2].id).unwrap();
                let revision = peer.revision;
                peer.title = "Concurrent edit".into();
                Catalog::save(&*store, peer, revision).unwrap();
            }
            "metadata" => {
                let view = service.metadata_view(&actor, items[2].id).unwrap();
                automatic_group_select(&service, &actor, &items[2], &view.candidates[0].identity);
            }
            "new-peer" => automatic_group_metadata(&service, &actor, &items[2], &release),
            _ => unreachable!(),
        }
        assert!(
            matches!(
                store.publish_album_group(actor.user_id, publication),
                Err(Error::Conflict)
            ),
            "{change}"
        );
        for original in &items[..2] {
            assert_eq!(
                store.item(original.id).unwrap().revision,
                original.revision,
                "{change}"
            );
        }
        assert_eq!(automatic_group_live(&store, &items).len(), 3);
    }
}

#[test]
fn records_saved_before_same_album_covers_still_pass_the_rebuild_check() {
    // beta.35 saved version-4 displays without borrowed covers. Rebuilding the
    // catalog checks each display against its own version, so a later cover
    // rule must not make those records fail and stop startup.
    let (_root, store, actor, service, collection) = setup();
    let entry = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let release = |id: &str, artwork: Option<AssetId>| MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            provider_record_id: id.into(),
            provider_record_version: Some("one".into()),
        },
        title: MetadataText {
            value: "Album".into(),
            language: None,
        },
        subtitle: None,
        artwork,
        complete_identity: true,
        strength: MatchStrength::Identifier,
        provider_priority: 20,
        observation: RawJson::from_value(serde_json::json!({
            "release_id": id, "title": "Album", "disambiguation": null, "language": "eng",
            "script": null, "artist_credit": "Artist", "artist_ids": [],
            "release_group_id": "33333333-3333-3333-3333-333333333333",
            "disc_ids": [], "media": []
        })),
    };
    let chosen = release("11111111-1111-1111-1111-111111111111", None);
    let other = release(
        "22222222-2222-2222-2222-222222222222",
        Some(AssetId(uuid::Uuid::from_u128(0x4444))),
    );
    let authority = MetadataAuthority {
        automatic_candidate: Some(chosen.identity.clone()),
        ..Default::default()
    };
    let candidates = vec![chosen.clone(), other.clone()];
    let mut display =
        collector_app::resolve_metadata_display(&entry, &authority, &candidates, "en").unwrap();
    assert_eq!(
        display.artwork, other.artwork,
        "new records borrow the cover"
    );
    display.artwork = None;
    store
        .publish_metadata_authority(
            TransactionId::new(),
            MetadataAuthorityRecord {
                resolution_policy: 4,
                inventory: Some((&entry).into()),
                collection_id: collection.id,
                item_id: entry.id,
                revision: Revision(1),
                authority,
                current_candidates: Some(vec![chosen.identity.clone(), other.identity.clone()]),
                display: Some(display),
                updated_at: chrono::Utc::now(),
                observations: vec![MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates,
                    raw_observation: RawJson::from_value(serde_json::json!({"fixture":"beta.35"})),
                    observed_at: chrono::Utc::now(),
                }],
            },
            None,
        )
        .unwrap();
    store.reindex().unwrap();
}

#[test]
fn provider_cover_above_upload_limit_retains_original_thumbnail_and_reindex_identity() {
    use image::ImageEncoder;
    let mut image = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut image,
        image::codecs::png::CompressionType::Uncompressed,
        image::codecs::png::FilterType::NoFilter,
    )
    .write_image(
        &vec![71; 2700 * 2700 * 3],
        2700,
        2700,
        image::ExtendedColorType::Rgb8,
    )
    .unwrap();
    assert!(image.len() > collector_app::MAX_ASSET_BYTES);
    let fixture =
        cover_art_review_fixture(vec![("200 OK\r\nContent-Type: image/png", image.clone())]);
    let job = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    let finished = fixture.service.job(&fixture.actor, job).unwrap();
    assert_eq!(finished.state, JobState::Completed, "{:?}", finished.error);
    let artwork = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap()
        .authority
        .artwork_choice
        .unwrap();
    assert_eq!(
        resource_bytes(
            fixture
                .service
                .asset(&fixture.actor, fixture.item.id, artwork, false)
                .unwrap()
        ),
        image
    );
    let thumbnail = image::load_from_memory(&resource_bytes(
        fixture
            .service
            .asset(&fixture.actor, fixture.item.id, artwork, true)
            .unwrap(),
    ))
    .unwrap();
    assert_eq!((thumbnail.width(), thumbnail.height()), (192, 192));
    let current = fixture.store.item(fixture.item.id).unwrap();
    assert!(matches!(
        fixture.service.publish_cover(
            &fixture.actor,
            current.id,
            current.revision,
            &image,
            "Manual upload".into(),
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    fixture.store.reindex().unwrap();
    assert_eq!(
        resource_bytes(
            fixture
                .service
                .asset(&fixture.actor, fixture.item.id, artwork, false)
                .unwrap()
        ),
        image
    );
    assert_eq!(
        fixture
            .service
            .metadata_view(&fixture.actor, fixture.item.id)
            .unwrap()
            .authority
            .artwork_choice,
        Some(artwork)
    );
}

#[test]
fn cd_check_defaults_and_workers_are_scoped_revisioned_and_persisted() {
    use collector_app::{JobSettings, UpdateCdLibrarySettings, UpdateWorkerSettings};
    let (root, store, actor, service, collection) = setup();
    let defaults = service.cd_library_settings(&actor, collection.id).unwrap();
    assert!(defaults.check_accuraterip_on_ingest);
    let update = UpdateCdLibrarySettings {
        opus_import: None,
        expected_revision: defaults.revision,
        check_accuraterip_on_ingest: false,
        maximum_offset: 0,
    };
    let receipt = command();
    let saved = service
        .update_cd_library_settings(&actor, collection.id, update.clone(), &receipt)
        .unwrap();
    assert_eq!(
        service
            .update_cd_library_settings(&actor, collection.id, update.clone(), &receipt)
            .unwrap()
            .revision,
        saved.revision
    );
    assert!(matches!(
        service.update_cd_library_settings(&actor, collection.id, update, &command()),
        Err(Error::Conflict)
    ));
    let viewer_id = store
        .create_user("cd-settings-viewer", "long test password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.cd_library_settings(&viewer, collection.id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.worker_settings(&viewer),
        Err(Error::Forbidden)
    ));
    let before = service.worker_settings(&actor).unwrap();
    let worker = UpdateWorkerSettings {
        expected_revision: before.revision,
        jobs: JobSettings {
            processing_workers: 2,
            copy_workers: 1,
        },
    };
    service
        .update_worker_settings(&actor, worker, &command())
        .unwrap();
    assert_eq!(service.job_settings().unwrap().processing_workers, 2);
    for _ in 0..3 {
        store
            .enqueue_job(JobSpec {
                id: JobId::new(),
                user_id: actor.user_id,
                collection_id: Some(collection.id),
                item_id: None,
                kind: "worker-budget-fixture".into(),
                phase: "queued".into(),
                total_units: 1,
                request: serde_json::json!({}),
                frozen_input: None,
            })
            .unwrap();
    }
    let first = store.claim_job("live-worker-limits", 30).unwrap().unwrap();
    let second = store.claim_job("live-worker-limits", 30).unwrap().unwrap();
    assert!(store.claim_job("live-worker-limits", 30).unwrap().is_none());
    service
        .update_worker_settings(
            &actor,
            UpdateWorkerSettings {
                expected_revision: Revision(1),
                jobs: JobSettings {
                    processing_workers: 1,
                    copy_workers: 1,
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        store.job_record(first.id, actor.user_id).unwrap().state,
        JobState::Running,
        "reducing limits leaves admitted work running"
    );
    store
        .complete_job(first.id, &first.claim_token, serde_json::json!({}))
        .unwrap();
    assert!(store.claim_job("live-worker-limits", 30).unwrap().is_none());
    store
        .complete_job(second.id, &second.claim_token, serde_json::json!({}))
        .unwrap();
    let third = store.claim_job("live-worker-limits", 30).unwrap().unwrap();
    store
        .complete_job(third.id, &third.claim_token, serde_json::json!({}))
        .unwrap();
    service
        .update_worker_settings(
            &actor,
            UpdateWorkerSettings {
                expected_revision: Revision(2),
                jobs: JobSettings {
                    processing_workers: 2,
                    copy_workers: 1,
                },
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .update_worker_settings(
                &actor,
                UpdateWorkerSettings {
                    expected_revision: Revision(1),
                    jobs: JobSettings {
                        processing_workers: 1,
                        copy_workers: 2
                    }
                },
                &command()
            )
            .is_err()
    );
    service
        .reindex(&test_authentication(&actor), &command())
        .unwrap();
    assert_eq!(
        service
            .cd_library_settings(&actor, collection.id)
            .unwrap()
            .maximum_offset,
        0
    );
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open(root.path().join("archive"), root.path().join("state"))
            .unwrap()
            .with_job_settings(JobSettings {
                processing_workers: 8,
                copy_workers: 4,
            })
            .unwrap(),
    );
    let service = CollectionService::new(store, Arc::new(Registry::builtins()));
    assert_eq!(
        service.job_settings().unwrap().processing_workers,
        2,
        "saved override survives config defaults and restart"
    );
    assert!(
        !service
            .cd_library_settings(&actor, collection.id)
            .unwrap()
            .check_accuraterip_on_ingest
    );
}
#[test]
fn digital_source_override_is_independent_validated_revision_fenced_and_reindexed() {
    use collector_app::{MetadataAuthorityChange, UpdateMetadataAuthorityCommand};
    let (_root, store, actor, service, collection) = setup();
    let bytes = include_bytes!("../fixtures/digital-matching/01.flac");
    let detail =
        admit_digital_test_package(&service, &actor, collection.id, &["01.flac"], &[bytes]);
    let id = detail.summary.target_item_id.unwrap();
    let before = service.metadata_review(&actor, id).unwrap();
    assert!(before.digital_source_eligible);
    let change = |revision, source| UpdateMetadataAuthorityCommand {
        expected_revision: revision,
        change: MetadataAuthorityChange::SetDomainOverrides {
            overrides: ModuleData {
                module: ModuleId("org.junk.music".into()),
                schema_version: 1,
                payload: RawJson::from_value(serde_json::json!({"digital_source": source})),
            },
        },
    };
    let album_overrides = |revision, source: &str, artist| UpdateMetadataAuthorityCommand {
        expected_revision: revision,
        change: MetadataAuthorityChange::SetAlbumOverrides {
            title: None,
            artist,
            digital_source: Some(source.into()),
        },
    };
    for invalid in ["", " Steam", "Steam\n"] {
        assert!(matches!(
            service.update_metadata_authority(
                &actor,
                id,
                change(before.revision, Some(invalid)),
                &command()
            ),
            Err(Error::Invalid(_))
        ));
    }
    service
        .update_metadata_authority(
            &actor,
            id,
            album_overrides(before.revision, "Steam", None),
            &command(),
        )
        .unwrap();
    assert!(matches!(
        service.update_metadata_authority(
            &actor,
            id,
            album_overrides(before.revision, "GOG", None),
            &command()
        ),
        Err(Error::Conflict)
    ));
    store.reindex().unwrap();
    let after = service.metadata_review(&actor, id).unwrap();
    assert_eq!(after.display.title, before.display.title);
    assert_eq!(after.display.subtitle, before.display.subtitle);
    assert_eq!(after.display.candidate, before.display.candidate);
    assert_eq!(after.display.artwork, before.display.artwork);
    assert_eq!(after.display.domain_fields["digital_source"].value, "Steam");
    assert!(matches!(
        after.display.domain_fields["digital_source"].source,
        MetadataValueSource::Manual
    ));
    service
        .update_metadata_authority(&actor, id, change(after.revision, None::<&str>), &command())
        .unwrap();
    assert!(
        !service
            .metadata_review(&actor, id)
            .unwrap()
            .display
            .domain_fields
            .contains_key("digital_source")
    );
    let physical = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let review = service.metadata_review(&actor, physical.id).unwrap();
    assert!(!review.digital_source_eligible);
    assert!(matches!(
        service.update_metadata_authority(
            &actor,
            physical.id,
            album_overrides(review.revision, "Steam", Some("Replacement".into())),
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    let unchanged = service.metadata_review(&actor, physical.id).unwrap();
    assert_eq!(unchanged.revision, review.revision);
    assert_eq!(unchanged.display.subtitle, review.display.subtitle);
}

#[test]
fn archive_loss_after_encoding_retains_master_and_durable_request_for_restart() {
    let clock = Arc::new(TestClock::new(1_900_000_000));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let imported = derivative_import(&service, &actor, collection.id);
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let marker = archive.join(".archive-identity");
    let retained_marker = archive.join("fixture-disconnected-identity");
    let from = marker.clone();
    let to = retained_marker.clone();
    *encoder.after_encode.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&from, &to).unwrap();
    }));
    let service = service.with_audio_converter(encoder.clone());
    let master_before = Catalog::capture(store.as_ref(), imported.capture_id)
        .unwrap()
        .representations[0]
        .clone();
    let job = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("disconnected-encoder").is_err());
    assert_eq!(encoder.calls.load(Ordering::SeqCst), 1);
    drop(service);
    drop(store);
    // Startup cannot clean scratch or reconcile the Job against absent authority.
    assert!(Store::open_existing(&archive, &state, None).is_err());
    std::fs::rename(retained_marker, marker).unwrap();
    clock.advance(120);
    let store = Arc::new(Store::open_with_clock(&archive, &state, clock).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_audio_converter(encoder.clone());
    assert_ne!(service.job(&actor, job).unwrap().state, JobState::Completed);
    assert!(service.run_next_job("reconnected-encoder").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 2);
    assert_eq!(
        serde_json::to_value(&capture.representations[0]).unwrap(),
        serde_json::to_value(master_before).unwrap()
    );
    store.reindex().unwrap();
}

#[test]
fn guided_publication_waits_out_an_overdue_archive_check() {
    use collector_app::JobLane;
    let (root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let pcm = vec![0_u8; 2352 * 10];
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
                        package_name: "Slow_archive.cue".into(),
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
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let id = accepted.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, &pcm)
        .unwrap();
    drop(service);
    drop(store);

    // The archive probe falls behind once, exactly when the disc is saved.
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(ArchiveCheckOverdueOnce {
                point: collector_store::PublicationFaultPoint::Prepared,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service.resume_guided_ingests().unwrap();
    let mut published = false;
    for _ in 0..16 {
        let detail = service.ingest_detail(&actor, id).unwrap();
        if detail.import.phase == ImportPhase::Published {
            published = true;
            break;
        }
        for lane in [JobLane::Publication, JobLane::Background] {
            service.run_next_job_in_lane("slow-archive", lane).unwrap();
        }
    }
    let jobs = store.job_records(actor.user_id, None, 100).unwrap().items;
    assert!(
        jobs.iter().all(|job| job.state != JobState::Failed),
        "an overdue archive check must requeue the save, not fail it: {jobs:?}"
    );
    assert!(published, "the save finishes once the archive is confirmed");
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert!(store.capture(detail.summary.capture_id).is_ok());
}

/// A journal the previous build left behind, in its format 1 shape: an
/// artwork save that found the picture already in place, dropped its staged
/// copy and stopped before its revision move. Format 1 had no record of that
/// reuse. Startup must convert it, undo the save and keep the picture the
/// saved revision lists. The same journal in format 2 without a reuse record
/// (as if the steps had run out of order) must keep the picture too.
#[test]
fn an_unfinished_artwork_save_from_the_previous_build_keeps_its_shared_picture() {
    for schema_version in [1, 2] {
        let (root, store, actor, service, collection) = setup();
        let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let picture = encoded.into_inner();
        service
            .create_asset(
                &actor,
                CreateAssetCommand {
                    collection_id: collection.id,
                    subject: AssetSubject::Item { item_id: saved.id },
                    kind: AssetKind::Cover,
                    visibility: Visibility::Shared,
                    alt_text: "Shared cover".into(),
                },
                &picture,
                &command(),
            )
            .unwrap();
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let revision_one = files_named(&archive.join("collections"), "record.v3.json")
            .into_iter()
            .find(|path| path.components().any(|part| part.as_os_str() == "assets"))
            .unwrap();
        let asset_dir = revision_one
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let asset_id = asset_dir.file_name().unwrap().to_str().unwrap().to_owned();
        let picture_path = asset_dir.join("payload/original.png");
        assert_eq!(std::fs::read(&picture_path).unwrap(), picture);
        let relative = |path: &Path| {
            path.strip_prefix(&archive)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };

        let transaction = TransactionId::new();
        let stage = archive.join(".staging").join(transaction.to_string());
        std::fs::create_dir_all(&stage).unwrap();
        // The staged picture is gone: the previous build dropped it on reuse.
        let (record, manifest) = (
            b"revision 2 record".as_slice(),
            b"revision 2 manifest".as_slice(),
        );
        std::fs::write(stage.join("record.v3.json"), record).unwrap();
        std::fs::write(stage.join("manifest.v3.toml"), manifest).unwrap();
        let revision_two = asset_dir.join("revisions").join(format!("{:020}", 2));
        let journal = serde_json::json!({
            "schema_version": schema_version,
            "transaction_id": transaction.to_string(),
            "entity_type": "asset",
            "entity_id": asset_id,
            "collection_id": collection.id.to_string(),
            "expected_revision": 1,
            "target_revision": 2,
            "phase": "payload_published",
            "artifacts": [
                {
                    "kind": "payload",
                    "staged_path": format!(".staging/{transaction}/payloads/0"),
                    "published_path": relative(&picture_path),
                    "sha256": Digest::sha256(&picture).hex,
                },
                {
                    "kind": "revision",
                    "staged_path": format!(".staging/{transaction}/record.v3.json"),
                    "published_path": relative(&revision_two.join("record.v3.json")),
                    "sha256": Digest::sha256(record).hex,
                },
                {
                    "kind": "revision",
                    "staged_path": format!(".staging/{transaction}/manifest.v3.toml"),
                    "published_path": relative(&revision_two.join("manifest.v3.toml")),
                    "sha256": Digest::sha256(manifest).hex,
                },
            ],
        });
        std::fs::write(
            archive
                .join(".transactions")
                .join(format!("{transaction}.json")),
            serde_json::to_vec_pretty(&journal).unwrap(),
        )
        .unwrap();

        let reopened = Store::open(&archive, root.path().join("state"))
            .unwrap_or_else(|error| panic!("format {schema_version}: reopen refused: {error:?}"));
        assert_eq!(
            std::fs::read(&picture_path).unwrap(),
            picture,
            "format {schema_version}"
        );
        assert!(!stage.exists(), "format {schema_version}");
        assert!(
            std::fs::read_dir(archive.join(".transactions"))
                .unwrap()
                .next()
                .is_none(),
            "format {schema_version}"
        );
        AdministrationPort::reindex(&reopened).unwrap();
    }
}
