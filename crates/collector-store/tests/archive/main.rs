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

#[path = "../../../../test-support/encoders.rs"]
pub(crate) mod encoders;

mod helpers;
use helpers::*;

mod auth;
mod imports;
mod lifecycle;
mod music;
mod publication;
mod review;

#[test]
fn subprocess_upload_commit_worker() {
    let Ok(archive) = std::env::var("P01_CHILD_ARCHIVE") else {
        return;
    };
    let state = std::env::var("P01_CHILD_STATE").unwrap();
    let upload: JobId = std::env::var("P01_CHILD_UPLOAD").unwrap().parse().unwrap();
    let point = parse_publication_point(&std::env::var("P01_CHILD_POINT").unwrap());
    let store = Store::open_with_publication_fault(
        archive,
        state,
        Arc::new(BlockAtPublicationPoint(point)),
    )
    .unwrap();
    let _ = ImportPort::commit_upload(&store, upload);
    panic!("child publication unexpectedly returned");
}

#[test]
fn subprocess_collection_create_worker() {
    let Ok(archive) = std::env::var("P01_COLLECTION_CHILD_ARCHIVE") else {
        return;
    };
    let state = std::env::var("P01_COLLECTION_CHILD_STATE").unwrap();
    let user: UserId = std::env::var("P01_COLLECTION_CHILD_USER")
        .unwrap()
        .parse()
        .unwrap();
    let point = parse_publication_point(&std::env::var("P01_COLLECTION_CHILD_POINT").unwrap());
    let store = Arc::new(
        Store::open_with_publication_fault(
            archive,
            state,
            Arc::new(BlockAtPublicationPoint(point)),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store, Arc::new(Registry::builtins()));
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let _ = service.create_collection(
        &test_authentication(&actor),
        typed_collection("Terminated collection"),
        &CommandContext::new("terminated-collection-create").unwrap(),
    );
    panic!("child collection creation unexpectedly returned");
}

#[test]
fn subprocess_command_receipt_worker() {
    use collector_app::CommandReceipt;
    let Ok(root) = std::env::var("W2_RECEIPT_ROOT") else {
        return;
    };
    let root = Path::new(&root);
    let operation = std::env::var("W2_RECEIPT_OPERATION").unwrap();
    let fault: Arc<dyn collector_store::PublicationFaultInjector> =
        if std::env::var_os("W2_RECEIPT_EARLY").is_some() {
            Arc::new(BlockAtPublicationPoint(
                collector_store::PublicationFaultPoint::RevisionCommitted,
            ))
        } else {
            Arc::new(collector_store::NoPublicationFault)
        };
    let store = Store::open_with_publication_fault(root.join("archive"), root.join("state"), fault)
        .unwrap();
    let data: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("command.json")).unwrap()).unwrap();
    let user: UserId = serde_json::from_value(data["user"].clone()).unwrap();
    let target: UserId = serde_json::from_value(data["target"].clone()).unwrap();
    let collection: CollectionId = serde_json::from_value(data["collection"].clone()).unwrap();
    let item_id: ItemId = serde_json::from_value(data["item"].clone()).unwrap();
    let upload_id: JobId = serde_json::from_value(data["upload"].clone()).unwrap();
    assert!(matches!(
        store
            .begin_command(user, 1, &operation, "crash-command", "digest")
            .unwrap(),
        ReceiptDecision::Execute
    ));
    let effects = store.command_effects(CommandReceipt {
        user,
        api_major: 1,
        operation: operation.clone(),
        key: "crash-command".into(),
        request_sha256: "digest".into(),
    });
    let result = match operation.as_str() {
        "account.create" => serde_json::to_value(
            effects
                .create_user("created-once", "a sufficiently long password", false)
                .unwrap(),
        )
        .unwrap(),
        "account.update" => serde_json::to_value(
            effects
                .update_account(target, Revision(1), "Changed", true, false)
                .unwrap(),
        )
        .unwrap(),
        "grant.update" => serde_json::to_value(
            effects
                .set_grant(
                    UserId::new(),
                    collection,
                    target,
                    Revision(0),
                    Some(Role::Viewer),
                )
                .unwrap(),
        )
        .unwrap(),
        "activity.save" => {
            effects
                .save_activity(user, item_id, serde_json::json!({"favorite":true}))
                .unwrap();
            serde_json::Value::Null
        }
        "session.revoke" => {
            effects
                .revoke_session(
                    user,
                    serde_json::from_value(data["session"].clone()).unwrap(),
                )
                .unwrap();
            serde_json::Value::Null
        }
        "passkey.revoke" => {
            effects
                .revoke_passkey(
                    user,
                    serde_json::from_value(data["passkey"].clone()).unwrap(),
                    Revision(1),
                )
                .unwrap();
            serde_json::Value::Null
        }
        "native_credential.revoke" => {
            effects
                .revoke_native_device(
                    user,
                    serde_json::from_value(data["native"].clone()).unwrap(),
                    Revision(1),
                )
                .unwrap();
            serde_json::Value::Null
        }
        "account.default.reassign" => {
            effects.reassign_default(target).unwrap();
            serde_json::Value::Null
        }
        "projection.reindex" => {
            effects.reindex().unwrap();
            serde_json::Value::Null
        }
        "item.save" => {
            let mut item = store.item(item_id).unwrap();
            item.title = "Updated once".into();
            serde_json::to_value(effects.save(item, Revision(1)).unwrap()).unwrap()
        }
        "collection.create" => serde_json::to_value(
            effects
                .create_collection(
                    user,
                    Collection {
                        id: CollectionId::new(),
                        revision: Revision(1),
                        name: "New collection".into(),
                        created_at: chrono::Utc::now(),
                        binding: CollectionBinding::Assigned {
                            module: ModuleId("org.junk.music".into()),
                        },
                    },
                )
                .unwrap(),
        )
        .unwrap(),
        "work.save" => serde_json::to_value(
            effects
                .save_work(
                    Work {
                        id: WorkId::new(),
                        collection_id: collection,
                        revision: Revision(0),
                        provisional: true,
                        title: "Work".into(),
                        translations: vec![],
                        identifiers: vec![],
                        migration_provenance: vec![],
                        deleted: false,
                        updated_at: chrono::Utc::now(),
                    },
                    Revision(0),
                )
                .unwrap(),
        )
        .unwrap(),
        "edition.save" => serde_json::to_value(
            effects
                .save_edition(
                    Edition {
                        id: EditionId::new(),
                        collection_id: collection,
                        revision: Revision(0),
                        work_id: None,
                        provisional: true,
                        title: "Edition".into(),
                        expected_components: vec![],
                        identifiers: vec![],
                        migration_provenance: vec![],
                        deleted: false,
                        updated_at: chrono::Utc::now(),
                    },
                    Revision(0),
                )
                .unwrap(),
        )
        .unwrap(),
        "capture.save" => serde_json::to_value(
            effects
                .save_capture(
                    Capture {
                        purchase: None,
                        id: CaptureId::new(),
                        collection_id: collection,
                        revision: Revision(0),
                        association: Default::default(),
                        created_at: chrono::Utc::now(),
                        representations: vec![],
                    },
                    Revision(0),
                )
                .unwrap(),
        )
        .unwrap(),
        "upload.create" => serde_json::to_value(
            effects
                .create_upload(
                    user,
                    item_id,
                    Revision(1),
                    vec![UploadFile {
                        visibility: Default::default(),
                        name: "another.bin".into(),
                        bytes: ByteLength(3),
                        sha256: None,
                    }],
                )
                .unwrap(),
        )
        .unwrap(),
        "upload.cancel" => {
            effects.cancel_upload(upload_id).unwrap();
            serde_json::Value::Null
        }
        "upload.commit" => serde_json::to_value(effects.commit_upload(upload_id).unwrap()).unwrap(),
        "integrity.verify" => {
            // Complete the fixture import outside this command scope.
            store.commit_upload(upload_id).unwrap();
            serde_json::to_value(effects.verify_integrity(item_id).unwrap()).unwrap()
        }
        "asset.create.compat-cover" => {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(2, 2)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            serde_json::to_value(
                effects
                    .create_asset(
                        AssetId::new(),
                        collector_app::CreateAssetCommand {
                            collection_id: collection,
                            subject: AssetSubject::Item { item_id },
                            kind: AssetKind::Cover,
                            visibility: Visibility::Shared,
                            alt_text: "Cover".into(),
                        },
                        png.get_ref(),
                        collector_app::AssetWriteContext::Manual,
                    )
                    .unwrap(),
            )
            .unwrap()
        }
        _ => panic!("unknown operation"),
    };
    // The application has not called complete_command. Terminate at this exact gap.
    println!("W2_EFFECT:{}", serde_json::to_string(&result).unwrap());
    std::io::Write::flush(&mut std::io::stdout()).unwrap();
    loop {
        std::thread::park();
    }
}

#[test]
fn subprocess_derivative_worker() {
    let Ok(root) = std::env::var("D072_CHILD_ROOT") else {
        return;
    };
    let point = parse_publication_point(&std::env::var("D072_CHILD_POINT").unwrap());
    let store = Arc::new(
        Store::open_with_publication_fault(
            Path::new(&root).join("archive"),
            Path::new(&root).join("state"),
            Arc::new(BlockAtPublicationPoint(point)),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store, Arc::new(Registry::builtins()))
        .with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let _ = service.run_next_job("derivative-child");
    panic!("child derivative unexpectedly returned");
}

#[test]
fn subprocess_album_group_worker() {
    let Ok(archive) = std::env::var("BL_CHILD_ARCHIVE") else {
        return;
    };
    let state = std::env::var("BL_CHILD_STATE").unwrap();
    let point = parse_publication_point(&std::env::var("BL_CHILD_POINT").unwrap());
    let store = Arc::new(
        Store::open_with_publication_fault(
            &archive,
            &state,
            Arc::new(BlockAtPublicationPoint(point)),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store, Arc::new(Registry::builtins()));
    let actor = Principal {
        user_id: std::env::var("BL_CHILD_USER").unwrap().parse().unwrap(),
        administrator: false,
        device_id: None,
    };
    let request: collector_app::ConfirmAlbumGroup =
        serde_json::from_slice(&std::fs::read(std::env::var("BL_CHILD_INPUT").unwrap()).unwrap())
            .unwrap();
    let context = CommandContext::new(std::env::var("BL_CHILD_KEY").unwrap()).unwrap();
    service
        .confirm_album_group(&actor, request, &context)
        .unwrap();
    panic!("The fault worker must wait at its phase marker.");
}
