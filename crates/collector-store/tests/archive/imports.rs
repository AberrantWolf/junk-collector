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
fn upload_retries_preserve_bytes_and_evidence_detects_changes() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let bytes = b"independent original payload";
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "disc.bin".into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, &bytes[..8])
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, &bytes[..8])
        .unwrap();
    assert!(matches!(
        service.upload_chunk(&actor, upload.id, 0, 0, b"different"),
        Err(Error::Conflict)
    ));
    service
        .upload_chunk(&actor, upload.id, 0, 8, &bytes[8..])
        .unwrap();
    let commit = command();
    let committed = service.commit_upload(&actor, upload.id, &commit).unwrap();
    let retry = service.commit_upload(&actor, upload.id, &commit).unwrap();
    assert_eq!(retry.revision, committed.revision);
    let resource = service
        .representation(&actor, saved.id, upload.representation_id, 0)
        .unwrap();
    assert_eq!(resource_bytes(resource), bytes);
    assert!(
        store
            .evidence(saved.id)
            .unwrap()
            .iter()
            .all(|e| matches!(e.kind, EvidenceKind::Integrity))
    );
    let path = find_file_with_bytes(&root.path().join("archive"), bytes).unwrap();
    std::fs::write(path, b"changed").unwrap();
    service
        .verify_integrity(&actor, saved.id, &command())
        .unwrap();
    assert_eq!(
        store.evidence(saved.id).unwrap().last().unwrap().outcome,
        EvidenceOutcome::Failed
    );
    let evidence_records = files_named(&root.path().join("archive/collections"), "record.v3.json")
        .into_iter()
        .filter(|path| path.components().any(|part| part.as_os_str() == "evidence"))
        .collect::<Vec<_>>();
    assert_eq!(evidence_records.len(), 2);
    let latest_item_envelope =
        files_named(&root.path().join("archive/collections"), "record.v3.json")
            .into_iter()
            .filter_map(|path| {
                let value: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
                (value["record"]["id"] == saved.id.to_string()).then_some((path, value))
            })
            .max_by_key(|(path, _)| path.clone())
            .unwrap()
            .1;
    assert_eq!(
        latest_item_envelope["evidence"].as_array().unwrap().len(),
        2
    );
    assert!(latest_item_envelope["evidence"][0].get("details").is_none());
}
#[test]
fn cover_upload_retains_original_and_has_bounded_thumbnail() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let expected = saved.revision;
    let image = image::RgbImage::new(900, 450);
    let mut data = std::io::Cursor::new(Vec::new());
    image.write_to(&mut data, image::ImageFormat::Png).unwrap();
    let bytes = data.into_inner();
    let context = command();
    let saved = service
        .publish_cover(
            &actor,
            saved.id,
            expected,
            &bytes,
            "Album cover".into(),
            &context,
        )
        .unwrap();
    let asset = &saved.assets[0];
    let original = service.asset(&actor, saved.id, asset.id, false).unwrap();
    assert_eq!(resource_bytes(original), bytes);
    let thumbnail = service.asset(&actor, saved.id, asset.id, true).unwrap();
    let thumbnail = image::load_from_memory(&resource_bytes(thumbnail)).unwrap();
    assert_eq!((thumbnail.width(), thumbnail.height()), (192, 96));
    let stored = find_file_with_bytes(root.path(), &bytes).unwrap();
    let stored = stored.to_string_lossy();
    assert!(stored.contains(&format!("/assets/{}/payload/", asset.id)));
    assert!(!stored.contains("/items/"));
    let replayed = service
        .publish_cover(
            &actor,
            saved.id,
            expected,
            &bytes,
            "Album cover".into(),
            &context,
        )
        .unwrap();
    assert_eq!(replayed.assets.len(), 1);
    assert_eq!(replayed.assets[0].id, asset.id);
    store.reindex().unwrap();
    assert_eq!(store.item(saved.id).unwrap().assets[0].id, asset.id);
}

#[test]
fn configured_inbox_preserves_sources_and_reuses_import_evidence() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let source = root.path().join("inbox/package");
    std::fs::create_dir_all(source.join("tracks")).unwrap();
    std::fs::write(source.join("disc.cue"), b"REM synthetic package\n").unwrap();
    std::fs::write(source.join("tracks/disc.bin"), b"payload").unwrap();
    let files = Store::inventory_directory(&source).unwrap();
    assert_eq!(files.len(), 2);
    let upload = service
        .create_upload(&actor, saved.id, saved.revision, files, &command())
        .unwrap();
    let result = stage_directory(&service, &actor, upload.id, &source).unwrap();
    assert_eq!(result.captures.len(), 1);
    assert_eq!(
        std::fs::read(source.join("tracks/disc.bin")).unwrap(),
        b"payload"
    );
    assert_eq!(
        store.evidence(saved.id).unwrap()[0].outcome,
        EvidenceOutcome::Passed
    );
}

#[test]
fn top_level_inbox_file_stages_preserves_and_cleans_only_that_file() {
    let (root, store, actor, service, collection) = setup();
    let source = root.path().join("inbox/package");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, b"exact top-level original").unwrap();
    let neighbor = source.with_file_name("neighbor.bin");
    std::fs::write(&neighbor, b"independent media item").unwrap();
    let id = start_cleanup_fixture_import(&service, &actor, collection.id, &source).unwrap();
    service
        .ensure_guided_inbox_staging(id, source.to_str().unwrap())
        .unwrap();
    provider_drain(&service);
    service.resume_guided_ingests().unwrap();
    provider_drain(&service);
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    let saved = store.item(detail.summary.target_item_id.unwrap()).unwrap();
    let rep = &saved.captures[0].representations[0];
    assert_eq!(rep.files[0].name, "package");
    assert_eq!(
        rep.files[0].digest,
        Digest::sha256(b"exact top-level original")
    );
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::BytesStaged,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    request_cleanup(&service, &actor, id, &source);
    provider_drain(&service);
    assert_eq!(
        store.inbox_cleanup_status(id).unwrap().unwrap().state,
        JobState::Failed
    );
    assert!(!source.exists());
    std::fs::write(&source, b"replacement package").unwrap();
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service
        .request_inbox_cleanup(
            &actor,
            id,
            collector_app::CleanupInboxCommand {
                source_is_idle: true,
            },
            &command(),
            |_| panic!("quarantine resume must not resolve the replacement"),
        )
        .unwrap();
    provider_drain(&service);
    assert!(store.inbox_cleanup_status(id).unwrap().unwrap().completed);
    assert_eq!(std::fs::read(&source).unwrap(), b"replacement package");
    assert_eq!(std::fs::read(&neighbor).unwrap(), b"independent media item");
    store.reindex().unwrap();
    let mut media = service.representation(&actor, saved.id, rep.id, 0).unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut media.reader, &mut bytes).unwrap();
    assert_eq!(bytes, b"exact top-level original");
}

#[test]
fn inbox_cleanup_is_explicit_preserves_archive_and_unimported_files_and_replays_safely() {
    let (_root, store, actor, service, id, source) = inbox_cleanup_fixture();
    let original = std::fs::read(source.join("one.bin")).unwrap();
    assert!(store.inbox_cleanup_status(id).unwrap().is_none());
    assert!(
        service
            .request_inbox_cleanup(
                &actor,
                id,
                collector_app::CleanupInboxCommand {
                    source_is_idle: false
                },
                &command(),
                |_| panic!("unconfirmed action resolved a source")
            )
            .is_err()
    );
    std::fs::write(source.join(".DS_Store"), b"unimported housekeeping").unwrap();
    let receipt = command();
    let cleanup = service
        .request_inbox_cleanup(
            &actor,
            id,
            collector_app::CleanupInboxCommand {
                source_is_idle: true,
            },
            &receipt,
            |_| Ok(source.to_str().unwrap().into()),
        )
        .unwrap();
    assert!(source.join("one.bin").is_file());
    assert!(service.run_next_job("remove-inbox").unwrap());
    let status = store.inbox_cleanup_status(id).unwrap().unwrap();
    assert!(status.completed, "{status:?}");
    assert!(status.retained_files);
    assert_eq!(status.removed_bytes, status.total_bytes);
    assert!(!source.exists());
    let recovery = source
        .parent()
        .unwrap()
        .join(format!(".collector-cleanup-{id}/package"));
    assert_eq!(
        std::fs::read(recovery.join(".DS_Store")).unwrap(),
        b"unimported housekeeping"
    );
    assert!(!recovery.join("one.bin").exists());
    let import = store.import_record(id).unwrap();
    let item = store
        .capture(import.view.capture_id)
        .unwrap()
        .association
        .item_id
        .unwrap();
    assert_eq!(
        resource_bytes(
            store
                .representation(item, import.view.representation_id, 1)
                .unwrap()
        ),
        original
    );
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("one.bin"), b"replacement package stays").unwrap();
    assert_eq!(
        service
            .request_inbox_cleanup(
                &actor,
                id,
                collector_app::CleanupInboxCommand {
                    source_is_idle: true
                },
                &receipt,
                |_| panic!("receipt replay resolved mutable source configuration")
            )
            .unwrap(),
        cleanup
    );
    assert_eq!(
        service
            .request_inbox_cleanup(
                &actor,
                id,
                collector_app::CleanupInboxCommand {
                    source_is_idle: true
                },
                &command(),
                |_| panic!("completed cleanup re-resolved a replacement")
            )
            .unwrap(),
        cleanup
    );
    assert_eq!(
        std::fs::read(source.join("one.bin")).unwrap(),
        b"replacement package stays"
    );
}

// Settings → Storage lists finished server-folder imports whose files are
// still in the folder: listed until a removal finishes, hidden while one is
// queued, and listed again when one fails (asking again resumes it).
#[test]
fn imports_with_inbox_files_left_are_listed_until_their_removal_finishes() {
    let (root, store, actor, service, id, source) = inbox_cleanup_fixture();
    let listed = |service: &CollectionService| {
        service
            .ingest_page(
                &actor,
                collector_app::IngestListFilter {
                    collection: None,
                    status: Some(collector_app::IngestListStatus::InboxFiles),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
            .into_iter()
            .map(|summary| summary.import_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&service), vec![id]);
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::BytesStaged,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    request_cleanup(&service, &actor, id, &source);
    assert!(
        listed(&service).is_empty(),
        "a queued removal is not listed"
    );
    assert!(service.run_next_job("interrupted-cleanup").unwrap());
    assert_eq!(
        store.inbox_cleanup_status(id).unwrap().unwrap().state,
        JobState::Failed
    );
    assert_eq!(
        listed(&service),
        vec![id],
        "a failed removal is listed again"
    );
    request_cleanup(&service, &actor, id, &source);
    assert!(service.run_next_job("resumed-cleanup").unwrap());
    assert!(store.inbox_cleanup_status(id).unwrap().unwrap().completed);
    assert!(
        listed(&service).is_empty(),
        "a finished removal is not listed"
    );
    // Another person's imports are never listed: removal is the requester's.
    let other = Principal {
        user_id: UserId::new(),
        ..actor.clone()
    };
    assert!(
        service
            .ingest_page(
                &other,
                collector_app::IngestListFilter {
                    collection: None,
                    status: Some(collector_app::IngestListStatus::InboxFiles),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
            .is_empty()
    );
}

// Files someone removed from the server folder by hand are not listed, and
// asking to remove them queues nothing: the server says they are gone.
#[test]
fn inbox_files_already_gone_are_not_listed_and_removing_them_queues_nothing() {
    let (_root, store, actor, service, id, source) = inbox_cleanup_fixture();
    let present = |_: ImportId, summary: &ImportSourceSummary| {
        source.with_file_name(&summary.package_name).exists()
    };
    let listed = |service: &CollectionService| {
        service
            .inbox_files_page(&actor, None, None, None, 50, present)
            .unwrap()
            .items
            .into_iter()
            .map(|summary| summary.import_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&service), vec![id]);
    // Asking for one batch import's folders leaves out imports from others.
    assert!(
        service
            .inbox_files_page(&actor, None, Some(JobId::new()), None, 50, present)
            .unwrap()
            .items
            .is_empty(),
        "an import from another batch is not listed"
    );
    // ...and the batch's own import is. The fixture imports without a batch,
    // so it is made a member of one here.
    let batch = JobId::new();
    rusqlite::Connection::open(_root.path().join("state/private.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO intake_members(intake_id,position,file_count,import_id,record) VALUES(?,0,2,?,'{}')",
            rusqlite::params![batch.to_string(), id.to_string()],
        )
        .unwrap();
    assert_eq!(
        service
            .inbox_files_page(&actor, None, Some(batch), None, 50, present)
            .unwrap()
            .items
            .into_iter()
            .map(|summary| summary.import_id)
            .collect::<Vec<_>>(),
        vec![id],
        "the batch's own import is listed"
    );
    std::fs::remove_dir_all(&source).unwrap();
    assert!(
        listed(&service).is_empty(),
        "files removed by hand are not listed"
    );
    let refused = service
        .request_inbox_cleanup(
            &actor,
            id,
            collector_app::CleanupInboxCommand {
                source_is_idle: true,
            },
            &command(),
            |summary| {
                if present(id, summary) {
                    Ok(source.to_str().unwrap().into())
                } else {
                    Err(Error::Invalid(collector_app::INBOX_FILES_GONE.into()))
                }
            },
        )
        .unwrap_err();
    assert_eq!(refused.to_string(), collector_app::INBOX_FILES_GONE);
    assert!(store.inbox_cleanup_status(id).unwrap().is_none());
    assert!(!service.run_next_job("nothing-queued").unwrap());
}

#[test]
fn inbox_cleanup_restart_resumes_the_quarantine_and_never_deletes_a_replacement_package() {
    for phase in [
        collector_store::PublicationFaultPoint::PayloadPublished,
        collector_store::PublicationFaultPoint::BytesStaged,
        collector_store::PublicationFaultPoint::RevisionCommitted,
    ] {
        let (root, store, actor, service, id, source) = inbox_cleanup_fixture();
        drop(service);
        drop(store);
        let store = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(FailPublicationOnce {
                    point: phase,
                    failed: AtomicBool::new(false),
                }),
            )
            .unwrap(),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        request_cleanup(&service, &actor, id, &source);
        assert!(service.run_next_job("interrupted-cleanup").unwrap());
        assert_eq!(
            store.inbox_cleanup_status(id).unwrap().unwrap().state,
            JobState::Failed
        );
        assert!(!source.exists());
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("one.bin"), b"new source must survive").unwrap();
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        service
            .request_inbox_cleanup(
                &actor,
                id,
                collector_app::CleanupInboxCommand {
                    source_is_idle: true,
                },
                &command(),
                |_| panic!("quarantine resume resolved a new source"),
            )
            .unwrap();
        assert!(service.run_next_job("resumed-cleanup").unwrap());
        assert!(store.inbox_cleanup_status(id).unwrap().unwrap().completed);
        assert_eq!(
            std::fs::read(source.join("one.bin")).unwrap(),
            b"new source must survive"
        );
    }
}

#[test]
fn inbox_cleanup_unfinished_running_job_recovers_after_cold_open_without_a_new_request() {
    let (root, store, actor, service, id, source) = inbox_cleanup_fixture();
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point: collector_store::PublicationFaultPoint::BytesStaged,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let job = request_cleanup(&service, &actor, id, &source);
    let old = store
        .claim_job("terminated-cleanup-process", 30)
        .unwrap()
        .unwrap();
    assert_eq!(old.id, job);
    assert!(store.clean_inbox_source(id, &old, &mut || Ok(())).is_err());
    assert_eq!(
        store.inbox_cleanup_status(id).unwrap().unwrap().state,
        JobState::Running
    );
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("new.bin"), b"new inputs").unwrap();
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert!(service.run_next_job("restarted-cleanup-process").unwrap());
    assert!(store.inbox_cleanup_status(id).unwrap().unwrap().completed);
    assert_eq!(
        std::fs::read(source.join("new.bin")).unwrap(),
        b"new inputs"
    );
    assert!(store.clean_inbox_source(id, &old, &mut || Ok(())).is_err());
}

#[test]
fn inbox_cleanup_cancellation_inside_validation_retains_the_original_package() {
    let (_root, store, actor, service, id, source) = inbox_cleanup_fixture();
    let job = request_cleanup(&service, &actor, id, &source);
    let claim = store.claim_job("cancellable-cleanup", 30).unwrap().unwrap();
    let mut checkpoints = 0;
    let result = store.clean_inbox_source(id, &claim, &mut || {
        checkpoints += 1;
        if checkpoints == 3 {
            store.request_job_cancellation(job, actor.user_id)?;
        }
        Ok(())
    });
    assert!(matches!(result, Err(Error::JobCancelled)));
    assert!(source.join("one.bin").is_file());
    assert!(source.join("nested/two.bin").is_file());
    store.cancel_claimed_job(job, &claim.claim_token).unwrap();
    assert_eq!(
        service.ingest_detail(&actor, id).unwrap().summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
}
#[test]
fn intake_housekeeping_is_narrow_and_existing_accepted_files_remain_stageable() {
    let (root, store, actor, service, collection) = setup();
    let source = root.path().join("inbox/housekeeping");
    let preserved = [
        "disc.cue",
        "disc.bin",
        ".hidden-notes",
        "notes/@eaDir",
        "#recycle.txt",
    ];
    let ignored = [
        ".DS_Store",
        "nested/.DS_Store",
        "@eaDir/disc.bin/SYNO@EAStream",
        "#recycle/old/disc.cue",
    ];
    for name in preserved.iter().chain(ignored.iter()) {
        let path = source.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, name.as_bytes()).unwrap();
    }
    let files = Store::inventory_directory(&source).unwrap();
    assert_eq!(files.len(), preserved.len());
    for name in preserved {
        assert!(files.iter().any(|file| file.name == name));
    }
    let retained = ignored
        .iter()
        .map(|name| name.to_string())
        .collect::<Vec<_>>();
    let legacy = Store::inventory_directory_retaining(&source, &retained).unwrap();
    assert_eq!(legacy.len(), preserved.len() + ignored.len());
    // Frozen imports from before this policy still stage every declared original.
    let import = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Inbox,
                    label: Some("Shelf".into()),
                    package_name: "housekeeping".into(),
                },
                files: legacy,
                association: Default::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    service
        .enqueue_inbox_import_staging(&actor, import.id, source.to_str().unwrap(), &command())
        .unwrap();
    assert!(service.run_next_job("legacy-housekeeping").unwrap());
    let staged = store.import_record(import.id).unwrap();
    for file in staged.view.files {
        assert_eq!(file.digest, Some(Digest::sha256(file.name.as_bytes())));
    }
    assert_eq!(
        std::fs::read(source.join(".hidden-notes")).unwrap(),
        b".hidden-notes"
    );
}

#[test]
fn browser_intake_filters_housekeeping_before_discovery_and_remaps_explicit_anchors() {
    let (_root, _store, actor, service, collection) = setup();
    let names = [
        "Album/.DS_Store",
        "Album/disc.cue",
        "Album/disc.bin",
        "Album/@eaDir/disc.cue",
        "Album/#recycle/disc.cue",
        "Album/.unknown",
    ];
    let files = names
        .iter()
        .map(|name| UploadFile {
            visibility: Default::default(),
            name: (*name).into(),
            bytes: ByteLength(0),
            sha256: None,
        })
        .collect::<Vec<_>>();
    let discovery = service
        .discover_bulk_intake(
            &actor,
            collector_app::DiscoverIngestCommand {
                directory: None,
                collection_id: collection.id,
                files: files.clone(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(discovery.package_count, 1);
    let page = service
        .intake_discovery_page(&actor, discovery.id, None, None)
        .unwrap();
    assert_eq!(page.packages.items[0].files.len(), 3);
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
                        package_name: "Album".into(),
                    },
                    files,
                    anchor_file_index: Some(1),
                }],
            },
        )
        .unwrap();
    assert_eq!(
        plan.packages[0]
            .anchors
            .iter()
            .find(|anchor| anchor.selected)
            .unwrap()
            .file_index,
        0
    );
    assert!(
        plan.packages[0]
            .files
            .iter()
            .any(|file| file.name == "Album/.unknown")
    );
}

#[cfg(unix)]
#[test]
fn inbox_symlinks_are_rejected() {
    let (root, _, _, _, _) = setup();
    let source = root.path().join("inbox");
    std::fs::create_dir(&source).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", source.join("escape")).unwrap();
    assert!(matches!(
        Store::inventory_directory(&source),
        Err(Error::Invalid(_))
    ));
}
#[test]
fn failed_background_import_is_reported_and_retains_source_chunks() {
    let (_root, _store, actor, service, collection) = setup();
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
        .fail_upload(&actor, upload.id, "Test failure")
        .unwrap();
    let job = service
        .jobs(&actor)
        .unwrap()
        .into_iter()
        .find(|j| j.id == upload.id)
        .unwrap();
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.error.as_deref(), Some("Test failure"));
    assert!(service.commit_upload(&actor, upload.id, &command()).is_ok());
}

#[test]
fn upload_job_shares_the_upload_identity_and_reports_progress() {
    let (_root, _store, actor, service, collection) = setup();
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

    let job = service.job(&actor, upload.id).unwrap();
    assert_eq!(job.state, JobState::Running);
    assert_eq!(job.completed_units, 0);
    assert_eq!(job.total_units, 4);
}

#[test]
fn inbox_copy_and_ready_processing_share_capacity_without_either_monopolizing() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Store::open_with_clock(
        root.path().join("archive"),
        root.path().join("state"),
        clock.clone(),
    )
    .unwrap()
    .with_job_settings(collector_app::JobSettings {
        processing_workers: 2,
        copy_workers: 2,
    })
    .unwrap();
    let enqueue = |kind: &str| {
        let id = JobId::new();
        store
            .enqueue_job(JobSpec {
                id,
                user_id: UserId::new(),
                collection_id: None,
                item_id: None,
                kind: kind.into(),
                phase: "queued".into(),
                total_units: 1,
                request: serde_json::json!({}),
                frozen_input: None,
            })
            .unwrap();
        clock.advance(1);
        id
    };
    // Copies are older than every analysis request, just as in a large inbox batch.
    for _ in 0..5 {
        enqueue("import_staging");
    }
    for _ in 0..5 {
        enqueue("import_analysis");
    }
    let claim = || store.claim_job("same-process", 30).unwrap().unwrap();
    let finish = |job: &collector_app::JobClaim| {
        store
            .complete_job(job.id, &job.claim_token, serde_json::json!({}))
            .unwrap()
    };
    let work = claim();
    assert_eq!(
        work.kind, "import_analysis",
        "ready work must advance ahead of an older copy backlog"
    );
    let copy = claim();
    assert_eq!(copy.kind, "import_staging");
    assert!(store.claim_job("same-process", 30).unwrap().is_none());
    // Keep analysis occupied: another copy can start as soon as copying finishes.
    finish(&copy);
    let next_copy = claim();
    assert_eq!(next_copy.kind, "import_staging");
    // Keep copying occupied: another analysis can start as soon as analysis finishes.
    finish(&work);
    let next_work = claim();
    assert_eq!(next_work.kind, "import_analysis");
    finish(&next_copy);
    finish(&next_work);
    let mut kinds = Vec::new();
    for _ in 0..6 {
        let job = claim();
        kinds.push(job.kind.clone());
        finish(&job);
    }
    for window in kinds.windows(3) {
        assert!(window.iter().any(|kind| kind == "import_staging"));
        assert!(window.iter().any(|kind| kind == "import_analysis"));
    }
}

#[test]
fn queued_and_running_upload_cancellation_retain_source_material() {
    let (root, store, actor, service, collection) = setup();
    let (_saved, queued) = ready_upload(&store, &actor, &service, collection.id, b"queued");
    service
        .enqueue_upload_commit(&actor, queued.id, &command())
        .unwrap();
    service
        .cancel_upload(&actor, queued.id, &command())
        .unwrap();
    assert_eq!(
        service.upload(&actor, queued.id).unwrap().state,
        JobState::Cancelled
    );
    assert!(store.claim_job("server-a", 30).unwrap().is_none());

    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let running = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "running.bin".into(),
                bytes: ByteLength(7),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, running.id, 0, 0, b"running")
        .unwrap();
    service
        .enqueue_upload_commit(&actor, running.id, &command())
        .unwrap();
    let claim = store.claim_job("server-a", 30).unwrap().unwrap();
    service
        .cancel_upload(&actor, running.id, &command())
        .unwrap();
    assert!(
        store
            .cancellation_requested(claim.id, &claim.claim_token)
            .unwrap()
    );
    assert!(matches!(
        store.commit_upload_for_job(claim.id, &claim.claim_token, &mut || Ok(())),
        Err(Error::JobCancelled)
    ));
    store
        .cancel_claimed_job(claim.id, &claim.claim_token)
        .unwrap();
    assert_eq!(
        service.upload(&actor, running.id).unwrap().state,
        JobState::Cancelled
    );
    assert!(find_file_with_bytes(&root.path().join("state"), b"running").is_some());
}

#[test]
fn durable_import_records_survive_reopen() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let store = Store::open(&archive, &state).unwrap();
    let record = provisional_import(UserId::new(), existing_collection(&store));
    let expected = serde_json::to_value(store.create_import(record).unwrap()).unwrap();
    drop(store);

    let reopened = Store::open(&archive, &state).unwrap();
    let id: ImportId = expected["view"]["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        serde_json::to_value(reopened.import_record(id).unwrap()).unwrap(),
        expected
    );
}

#[test]
fn guided_ingest_persists_selected_redumper_anchor_from_signed_plan() {
    let (_root, store, actor, service, collection) = setup();
    let names = [
        "disc.cue",
        "disc.toc",
        "disc.scram",
        "disc.state",
        "disc.subcode",
        "disc.bin",
    ];
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    anchor_file_index: Some(1),
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Redumper album".into(),
                    },
                    files: names
                        .into_iter()
                        .map(|name| UploadFile {
                            visibility: Default::default(),
                            name: name.into(),
                            bytes: ByteLength(1),
                            sha256: None,
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    assert!(plan.packages[0].blockers.is_empty());
    assert_eq!(
        plan.packages[0]
            .anchors
            .iter()
            .find(|anchor| anchor.selected)
            .map(|anchor| anchor.file_index),
        Some(1)
    );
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
            &CommandContext::new("guided-redumper-anchor").unwrap(),
        )
        .unwrap();
    assert_eq!(
        store
            .guided_ingest_intent(accepted.imports[0].import_id)
            .unwrap()
            .unwrap()
            .anchor_file_index,
        Some(1)
    );
}

#[test]
fn guided_ingest_acceptance_replays_stable_outputs_and_publishes_without_browser_chaining() {
    let (root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let pcm = vec![0_u8; 2352 * 10];
    let selection = IngestPackageSelection {
        album_tracks: None,
        purchase: None,
        anchor_file_index: None,
        source: ImportSourceSummary {
            kind: ImportSourceKind::Browser,
            label: None,
            package_name: "Guided_album.cue".into(),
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
    };
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![selection],
            },
        )
        .unwrap();
    assert_eq!(plan.packages[0].anchors.len(), 1);
    assert!(plan.packages[0].anchors[0].selected);
    let mut stale = plan.clone();
    stale.packages[0].files[1].bytes = ByteLength(pcm.len() as u64 + 1);
    assert!(matches!(
        service.start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: stale,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        ),
        Err(Error::Conflict)
    ));
    let key = command();
    let accepted = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: plan.clone(),
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &key,
        )
        .unwrap();
    let replay = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: plan.clone(),
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &key,
        )
        .unwrap();
    let replay_again = service
        .start_ingest_with_preflight(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: plan.clone(),
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &key,
            |_| Err(Error::Unavailable("inbox or provider changed".into())),
        )
        .unwrap();
    assert_eq!(
        accepted.imports[0].import_id,
        replay_again.imports[0].import_id
    );
    assert_eq!(accepted.imports[0].import_id, replay.imports[0].import_id);
    assert_eq!(accepted.imports[0].capture_id, replay.imports[0].capture_id);
    let id = accepted.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, &pcm)
        .unwrap();
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    assert_eq!(
        private
            .execute(
                "DELETE FROM jobs WHERE kind='import_analysis' AND json_extract(request,'$.import_id')=?",
                [id.to_string()],
            )
            .unwrap(),
        1,
        "simulate a restart in the durable transition-to-job crash window"
    );
    drop(private);
    let recovered = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    recovered.resume_guided_ingests().unwrap();
    assert!(recovered.run_next_job("guided-analysis").unwrap());
    use collector_app::JobLane;
    assert!(
        recovered
            .run_next_job_in_lane("guided-prepare", JobLane::Background)
            .unwrap()
    );
    assert!(matches!(
        store.capture(accepted.imports[0].capture_id),
        Err(Error::NotFound)
    ));
    drop(recovered);
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let recovered = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert!(
        recovered
            .run_next_job_in_lane("guided-after-restart", JobLane::Publication)
            .unwrap()
    );
    let detail = recovered.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert_eq!(detail.summary.capture_revision, Some(Revision(1)));
    assert!(matches!(
        recovered.discard_ingest(&actor, id, detail.import.revision, &command()),
        Err(Error::CancellationTooLate)
    ));
    let target = detail.summary.target_item_id.unwrap();
    let current_item = store.item(target).unwrap();
    assert_eq!(current_item.title, "Guided album");
    assert_eq!(current_item.specimens.len(), 1);
    assert!(matches!(
        current_item.specimens[0].ownership,
        Ownership::Owned
    ));
    assert_eq!(current_item.specimens[0].possession, Possession::Present);
    let authority = store
        .metadata_authority(collection.id, target)
        .unwrap()
        .unwrap();
    assert!(
        authority.authority.field_overrides.is_empty(),
        "filename defaults must remain provisional"
    );
    assert_eq!(authority.inventory.unwrap().title, "Guided album");
    let replacement = store.save(item(collection.id), Revision(0)).unwrap();
    let corrected = recovered
        .correct_ingest_association(
            &actor,
            id,
            collector_app::CorrectIngestAssociationCommand {
                expected_capture_revision: Revision(1),
                association: CaptureAssociation {
                    item_id: Some(replacement.id),
                    ..Default::default()
                },
                expected_item_revision: Some(replacement.revision),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(corrected.summary.capture_revision, Some(Revision(2)));
    assert_eq!(corrected.import.association.item_id, Some(replacement.id));
    assert_eq!(corrected.summary.target_item_id, Some(replacement.id));
    assert_eq!(
        store
            .capture(corrected.summary.capture_id)
            .unwrap()
            .association
            .item_id,
        Some(replacement.id)
    );
    assert_eq!(
        store
            .capture(corrected.summary.capture_id)
            .unwrap()
            .representations[0]
            .files[0]
            .digest,
        Digest::sha256(cue)
    );
    assert!(
        store.item(target).unwrap().deleted,
        "unused import placeholder still browses"
    );
    store.reindex().unwrap();
    assert!(
        store.item(target).unwrap().deleted,
        "retirement was not portable"
    );
    assert_eq!(store.item(replacement.id).unwrap().captures.len(), 1);

    // Recreate the crash window: association committed, tombstone not yet written.
    let mut original = store.item(target).unwrap();
    original.deleted = false;
    let revision = original.revision;
    store.save(original, revision).unwrap();
    recovered.resume_guided_ingests().unwrap();
    assert!(store.item(target).unwrap().deleted);

    // Another disc of the same album group still on its way keeps the entry.
    let mut original = store.item(target).unwrap();
    original.deleted = false;
    let revision = original.revision;
    store.save(original, revision).unwrap();
    let sibling = "00000000-0000-4000-8000-0000000000d2";
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute_batch(&format!(
            "CREATE TEMP TABLE sibling AS SELECT * FROM guided_ingest_intents WHERE import_id='{id}';
             UPDATE sibling SET import_id='{sibling}', settled=0, cancelled=0;
             INSERT INTO guided_ingest_intents SELECT * FROM sibling;"
        ))
        .unwrap();
    recovered.resume_guided_ingests().unwrap();
    assert!(
        !store.item(target).unwrap().deleted,
        "retired an album entry another import still targets"
    );
    private
        .execute(
            "UPDATE guided_ingest_intents SET settled=1 WHERE import_id=?",
            [sibling],
        )
        .unwrap();
    recovered.resume_guided_ingests().unwrap();
    assert!(store.item(target).unwrap().deleted);
    private
        .execute(
            "DELETE FROM guided_ingest_intents WHERE import_id=?",
            [sibling],
        )
        .unwrap();
    drop(private);

    // Meaningful inventory is independent of the moved dump.
    let mut original = store.item(target).unwrap();
    original.deleted = false;
    original.wishlist = true;
    let revision = original.revision;
    store.save(original, revision).unwrap();
    recovered.resume_guided_ingests().unwrap();
    assert!(!store.item(target).unwrap().deleted);
    let mut original = store.item(target).unwrap();
    original.wishlist = false;
    original.title = "My inventory title".into();
    let revision = original.revision;
    store.save(original, revision).unwrap();
    recovered.resume_guided_ingests().unwrap();
    assert!(!store.item(target).unwrap().deleted);

    let mut original = store.item(target).unwrap();
    original.title = "Guided album".into();
    let revision = original.revision;
    let snapshot = store.save(original, revision).unwrap();
    let authority = store
        .metadata_authority(collection.id, target)
        .unwrap()
        .unwrap();
    let overridden = recovered
        .update_metadata_authority(
            &actor,
            target,
            UpdateMetadataAuthorityCommand {
                expected_revision: authority.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Subtitle,
                    value: "Keep this note".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    assert!(
        matches!(
            Catalog::retire_item_if_unchanged(&*store, snapshot.clone(), Some(authority.revision)),
            Err(Error::Conflict)
        ),
        "manual authority change lost the retirement race"
    );
    recovered.resume_guided_ingests().unwrap();
    assert!(
        !store.item(target).unwrap().deleted,
        "manual metadata must survive"
    );
    let authority = recovered
        .update_metadata_authority(
            &actor,
            target,
            UpdateMetadataAuthorityCommand {
                expected_revision: overridden.revision,
                change: MetadataAuthorityChange::ClearFieldOverride {
                    field: MetadataField::Subtitle,
                },
            },
            &command(),
        )
        .unwrap();
    let mut other = store.capture(corrected.summary.capture_id).unwrap();
    other.id = CaptureId::new();
    other.revision = Revision(0);
    other.association = CaptureAssociation {
        item_id: Some(target),
        ..Default::default()
    };
    other.representations.clear();
    let _other = store.save_capture(other, Revision(0)).unwrap();
    assert!(
        matches!(
            Catalog::retire_item_if_unchanged(&*store, snapshot, Some(authority.revision)),
            Err(Error::Conflict)
        ),
        "independent capture attachment lost the retirement race"
    );
    recovered.resume_guided_ingests().unwrap();
    assert!(
        !store.item(target).unwrap().deleted,
        "another disc must keep the entry alive"
    );
}

#[test]
fn ingest_activity_distinguishes_upload_wait_queue_claim_and_cancellation() {
    use collector_app::IngestWorkState;
    let (_root, store, actor, service, collection) = setup();
    let target = store.save(item(collection.id), Revision(0)).unwrap();
    // Whether the entry reports anything about playing it as an album.
    let attention = || {
        service
            .item_presented(&actor, target.id)
            .unwrap()
            .album_playback
            .is_some()
    };
    // An entry with no files has no album to play, so nothing to fix.
    assert!(!attention());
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
                        package_name: "Activity package".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "original.bin".into(),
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
                analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: Some(collector_app::IngestDestination {
                    item_id: target.id,
                    expected_revision: target.revision,
                }),
            },
            &command(),
        )
        .unwrap();
    let id = accepted.imports[0].import_id;
    assert!(
        service
            .item_presented(&actor, target.id)
            .unwrap()
            .import_in_progress
    );
    assert!(
        !attention(),
        "An unfinished upload is not an actionable playback failure"
    );
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, b"ab")
        .unwrap();
    let waiting = service.ingest_detail(&actor, id).unwrap();
    assert!(
        waiting.summary.work.is_empty(),
        "An incomplete browser upload must not look like active server work"
    );
    assert!(waiting.summary.permissions.can_resume_upload);
    service
        .stage_provisional_import_chunk(&actor, id, 0, 2, b"cd")
        .unwrap();
    let queued = service.ingest_detail(&actor, id).unwrap();
    assert!(
        queued
            .summary
            .work
            .iter()
            .any(|work| work.kind == "import_publication" && work.state == IngestWorkState::Queued)
    );
    let claim = store.claim_job("activity-worker", 30).unwrap().unwrap();
    store
        .heartbeat_job(claim.id, &claim.claim_token, "verifying_integrity", 0, 30)
        .unwrap();
    let active = service.ingest_detail(&actor, id).unwrap();
    assert!(
        service
            .item_presented(&actor, target.id)
            .unwrap()
            .import_in_progress
    );
    assert!(
        active
            .summary
            .work
            .iter()
            .any(|work| work.state == IngestWorkState::Running
                && work.phase == "verifying_integrity")
    );
    let outsider = Principal {
        user_id: UserId::new(),
        administrator: false,
        device_id: None,
    };
    assert!(service.ingest_detail(&outsider, id).is_err());
    assert!(matches!(
        service.item_presented(&outsider, target.id),
        Err(Error::NotFound)
    ));
    assert!(
        store
            .import_work_records(id, outsider.user_id)
            .unwrap()
            .is_empty()
    );
    store
        .fail_job(claim.id, &claim.claim_token, "Publication failed")
        .unwrap();
    assert!(
        !service
            .item_presented(&actor, target.id)
            .unwrap()
            .import_in_progress
    );
    // The failed import is Review's reason, not a playback problem: the
    // entry still has no files.
    assert!(!attention(), "a failed import left no files to play");
    service
        .retry_ingest(
            &actor,
            id,
            collector_app::RetryIngestCommand {
                job_id: Some(claim.id),
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .item_presented(&actor, target.id)
            .unwrap()
            .import_in_progress
    );
    assert!(!attention());
    let claim = store.claim_job("activity-retry", 30).unwrap().unwrap();
    service
        .cancel_ingest(&actor, id, active.import.revision, &command())
        .unwrap();
    assert!(
        !service
            .item_presented(&actor, target.id)
            .unwrap()
            .import_in_progress
    );
    assert!(!attention());
    assert!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .summary
            .work
            .iter()
            .any(|work| work.state == IngestWorkState::Cancelling)
    );
    store
        .cancel_claimed_job(claim.id, &claim.claim_token)
        .unwrap();
    assert!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .summary
            .work
            .is_empty()
    );
}

#[test]
fn durable_import_updates_preserve_identity_and_raw_review_observations() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Store::open_with_clock(
        root.path().join("archive"),
        root.path().join("state"),
        clock.clone(),
    )
    .unwrap();
    let mut record = store
        .create_import(provisional_import(
            UserId::new(),
            existing_collection(&store),
        ))
        .unwrap();
    let capture_id = record.view.capture_id;
    let representation_id = record.view.representation_id;
    let raw = r#"{"ordered":[3,2,1],"unknown":null,"number":1e+02}"#;
    record.view.files[0].received_bytes = ByteLength(4);
    record.view.files[0].digest = Some(Digest::sha256(b"data"));
    record.view.candidates.push(ImportCandidate {
        key: "candidate-one".into(),
        module: ModuleId("org.junk.music".into()),
        label: "Observed disc".into(),
        observation: RawJson::from_json(raw).unwrap(),
    });
    record.view.limitations = vec!["No built-in music analyzer is available".into()];
    record.view.analysis_job_id = Some(JobId::new());
    record.view.phase = ImportPhase::AwaitingReview;
    record.view.review = Some(ImportReviewDecision {
        identity: ImportIdentityDecision::Candidate {
            key: "candidate-one".into(),
        },
        association: CaptureAssociation::default(),
    });
    clock.advance(5);
    let saved = store.save_import(record, 1).unwrap();
    assert_eq!(saved.view.revision, 2);
    assert_eq!(saved.view.capture_id, capture_id);
    assert_eq!(saved.view.representation_id, representation_id);
    assert_eq!(saved.view.updated_at.timestamp(), 1_800_000_005);
    assert_eq!(saved.view.candidates[0].observation.get(), raw);

    let mut stale = saved.clone();
    stale.view.revision = 1;
    assert!(matches!(store.save_import(stale, 1), Err(Error::Conflict)));

    let mut changed_identity = saved.clone();
    changed_identity.view.source.package_name = "other-package".into();
    assert!(matches!(
        store.save_import(changed_identity, 2),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn durable_import_allows_published_unidentified_unattached_capture_identity() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let mut record = provisional_import(UserId::new(), existing_collection(&store));
    record.view.files[0].received_bytes = ByteLength(4);
    record.view.files[0].digest = Some(Digest::sha256(b"data"));
    record.view.review = Some(ImportReviewDecision {
        identity: ImportIdentityDecision::Unidentified,
        association: CaptureAssociation::default(),
    });
    record.view.phase = ImportPhase::Published;
    let stored = store.create_import(record).unwrap();
    assert_eq!(stored.view.association, CaptureAssociation::default());
    assert!(stored.view.expected_item_revision.is_none());
    assert!(matches!(
        stored.view.review.unwrap().identity,
        ImportIdentityDecision::Unidentified
    ));
}

#[test]
fn zero_byte_import_files_are_complete_without_a_synthetic_chunk() {
    let (_root, _store, actor, service, collection) = setup();
    let empty = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "empty-file".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "empty.bin".into(),
                    bytes: ByteLength(0),
                    sha256: None,
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(empty.phase, ImportPhase::Analyzing);
    assert_eq!(empty.files[0].received_bytes, ByteLength(0));
    assert_eq!(empty.files[0].digest, Some(Digest::sha256(b"")));

    assert!(matches!(
        service.create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "bad-empty-file".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "empty.bin".into(),
                    bytes: ByteLength(0),
                    sha256: Some(Digest::sha256(b"not empty").hex),
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn browser_import_resumes_from_durable_offsets_after_restart() {
    let (root, store, actor, service, collection) = setup();
    let create_key = command();
    let source = ImportSourceSummary {
        kind: ImportSourceKind::Browser,
        label: None,
        package_name: "restart-disc".into(),
    };
    let files = vec![UploadFile {
        visibility: Default::default(),
        name: "track.bin".into(),
        bytes: ByteLength(4),
        sha256: Some(Digest::sha256(b"data").hex),
    }];
    let created = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: source.clone(),
                files: files.clone(),
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &create_key,
        )
        .unwrap();
    let replay = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source,
                files,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &create_key,
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&replay).unwrap(),
        serde_json::to_value(&created).unwrap()
    );
    let partial = service
        .stage_provisional_import_chunk(&actor, created.id, 0, 0, b"da")
        .unwrap();
    assert_eq!(partial.files[0].received_bytes, ByteLength(2));
    drop(service);
    drop(store);

    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    let restored = service.provisional_import(&actor, created.id).unwrap();
    assert_eq!(restored.files[0].received_bytes, ByteLength(2));
    assert!(matches!(
        service.stage_provisional_import_chunk(&actor, created.id, 0, 3, b"a"),
        Err(Error::Conflict)
    ));
    let completed = service
        .stage_provisional_import_chunk(&actor, created.id, 0, 2, b"ta")
        .unwrap();
    assert_eq!(completed.phase, ImportPhase::Analyzing);
    assert_eq!(completed.files[0].digest, Some(Digest::sha256(b"data")));
}

#[test]
fn optional_import_analysis_persists_candidates_or_honest_unavailability() {
    let (_root, store, actor, base_service, collection) = setup();
    let mut registry = Registry::default();
    registry.register(Box::new(ImportAnalyzingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let import = staged_import(&service, &actor, collection.id, "analyzed");
    let job = service
        .enqueue_import_analysis(
            &actor,
            import.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    assert!(service.run_next_job("analysis-worker").unwrap());
    let completed = service.job(&actor, job).unwrap();
    assert_eq!(
        completed.state,
        JobState::Completed,
        "{:?}",
        completed.error
    );
    let analyzed = service.provisional_import(&actor, import.id).unwrap();
    assert_eq!(analyzed.phase, ImportPhase::AwaitingReview);
    assert_eq!(analyzed.analysis_job_id, Some(job));
    assert_eq!(analyzed.candidates[0].key, "observed-disc");
    assert_eq!(
        analyzed.candidates[0].observation.get(),
        r#"{"unknown":null,"ordered":[2,1],"number":1e+02}"#
    );
    assert!(!analyzed.limitations.is_empty());

    let unavailable = staged_import(&base_service, &actor, collection.id, "unavailable");
    let job = base_service
        .enqueue_import_analysis(
            &actor,
            unavailable.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    assert!(base_service.run_next_job("analysis-worker").unwrap());
    assert_eq!(
        base_service.job(&actor, job).unwrap().state,
        JobState::Completed
    );
    let unavailable = base_service
        .provisional_import(&actor, unavailable.id)
        .unwrap();
    assert_eq!(unavailable.phase, ImportPhase::AwaitingReview);
    assert!(unavailable.candidates.is_empty());
    assert!(!unavailable.limitations.is_empty());
}

#[test]
fn import_review_preserves_selection_on_stale_item_and_supports_unattached_review() {
    let (_root, _store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let import = staged_import(&service, &actor, collection.id, "stale-review");
    let mut changed = saved.clone();
    changed.title = "Concurrent title".into();
    let changed = save_inventory(&service, &actor, changed, saved.revision).unwrap();
    let command_input = ReviewImportCommand {
        expected_revision: import.revision,
        identity: ImportIdentityDecision::Unidentified,
        association: CaptureAssociation {
            item_id: Some(saved.id),
            ..Default::default()
        },
        expected_item_revision: Some(saved.revision),
    };
    assert!(matches!(
        service.review_provisional_import(&actor, import.id, command_input, &command()),
        Err(Error::Conflict)
    ));
    let preserved = service.provisional_import(&actor, import.id).unwrap();
    assert_eq!(preserved.phase, ImportPhase::AwaitingReview);
    assert_eq!(preserved.expected_item_revision, Some(saved.revision));
    assert_eq!(
        preserved.association,
        CaptureAssociation {
            item_id: Some(saved.id),
            ..Default::default()
        }
    );
    assert_eq!(changed.revision, Revision(saved.revision.0 + 1));
    assert!(matches!(
        preserved.review.unwrap().identity,
        ImportIdentityDecision::Unidentified
    ));

    let unattached = staged_import(&service, &actor, collection.id, "unattached-review");
    let reviewed = service
        .review_provisional_import(
            &actor,
            unattached.id,
            ReviewImportCommand {
                expected_revision: unattached.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(reviewed.association, CaptureAssociation::default());
    assert!(!reviewed.limitations.is_empty());
}

#[test]
fn import_cancellation_is_too_late_after_capture_revision_commit_and_finishes_once() {
    let (root, store, actor, service, collection) = setup();
    let reviewed = reviewed_unattached_import(&service, &actor, collection.id, "commit-boundary");
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    drop(service);
    drop(store);

    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(PauseAtRevisionCommit {
                reached: std::sync::Mutex::new(Some(reached_tx)),
                resume: std::sync::Mutex::new(resume_rx),
            }),
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let worker = {
        let service = service.clone();
        std::thread::spawn(move || service.run_next_job("commit-boundary-worker"))
    };
    reached_rx.recv().unwrap();
    assert!(matches!(
        service.cancel_job(&actor, job, &command()),
        Err(Error::CancellationTooLate)
    ));
    resume_tx.send(()).unwrap();
    assert!(worker.join().unwrap().unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    assert_eq!(
        service
            .provisional_import(&actor, reviewed.id)
            .unwrap()
            .phase,
        ImportPhase::Published
    );
    assert_eq!(
        Catalog::capture(&*store, reviewed.capture_id)
            .unwrap()
            .revision,
        Revision(1)
    );
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM evidence WHERE id=?",
            [EvidenceId(reviewed.id.0).to_string()],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        1
    );
}

#[test]
fn published_import_reconciles_a_crash_before_job_completion() {
    let (root, store, actor, service, collection) = setup();
    let reviewed = reviewed_unattached_import(&service, &actor, collection.id, "job-gap");
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    let claim = store
        .claim_job("crashed-publication-worker", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, job);
    store
        .publish_import_for_job(reviewed.id, job, &claim.claim_token, &mut || Ok(()))
        .unwrap();
    assert_eq!(
        service
            .provisional_import(&actor, reviewed.id)
            .unwrap()
            .phase,
        ImportPhase::Published
    );
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Running);
    drop(service);
    drop(store);

    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened.clone(), Arc::new(Registry::builtins()));
    assert!(
        service
            .run_next_job("replacement-publication-worker")
            .unwrap()
    );
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    assert_eq!(
        service
            .provisional_import(&actor, reviewed.id)
            .unwrap()
            .phase,
        ImportPhase::Published
    );
    assert_eq!(
        Catalog::capture(&*reopened, reviewed.capture_id)
            .unwrap()
            .revision,
        Revision(1)
    );
}

#[test]
fn committed_import_after_item_edit() {
    let (_root, reopened, actor, service, saved, import, job) = import_crashed_after_commit();
    let mut edited = Catalog::item(&*reopened, saved.id).unwrap();
    let revision = edited.revision;
    edited.title = "Updated title after restart".into();
    save_inventory(&service, &actor, edited, revision).unwrap();
    service.run_next_job("new-process").unwrap();
    assert_eq!(
        service.provisional_import(&actor, import.id).unwrap().phase,
        ImportPhase::Published
    );
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    assert_eq!(Catalog::evidence(&*reopened, saved.id).unwrap().len(), 1);
    assert!(!service.run_next_job("new-process").unwrap());
    assert_eq!(
        Catalog::item(&*reopened, saved.id).unwrap().title,
        "Updated title after restart"
    );
}

#[test]
fn legacy_upload_can_be_cancelled_without_its_owner_module() {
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
    let unavailable = CollectionService::new(store.clone(), Arc::new(Registry::default()));
    unavailable
        .cancel_upload(&actor, upload.id, &command())
        .unwrap();
    assert!(unavailable.upload(&actor, upload.id).is_ok());
    assert!(matches!(
        unavailable.upload_chunk(&actor, upload.id, 0, 0, b"data"),
        Err(Error::Unavailable(_))
    ));
}

#[test]
fn clean_reimport_failed_replacement_keeps_original_and_explicit_reset_is_portable() {
    let (_root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let old = original.captures[0].id;
    let authority = service
        .update_metadata_authority(
            &actor,
            original.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Override to reset".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    let plan = reimport_plan(
        &service,
        &actor,
        collection.id,
        vec![UploadFile {
            visibility: Default::default(),
            name: "replacement.bin".into(),
            bytes: ByteLength(4),
            sha256: Some(Digest::sha256(b"good").hex),
        }],
    );
    let accepted = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: Some(collector_app::CleanReimportOptions {
                    replace_captures: vec![old],
                    retained_representation: None,
                    reset_metadata: true,
                    reset_artwork: true,
                    expected_metadata_revision: authority.revision,
                }),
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
    let id = accepted.imports[0].import_id;
    assert!(
        service
            .stage_provisional_import_chunk(&actor, id, 0, 0, b"evil")
            .is_err()
    );
    assert_eq!(store.item(original.id).unwrap().captures[0].id, old);
    assert_eq!(
        service
            .metadata_view(&actor, original.id)
            .unwrap()
            .display
            .title
            .value,
        original.title
    );
    store.reindex().unwrap();
    assert_eq!(store.item(original.id).unwrap().captures[0].id, old);
    assert_eq!(
        service
            .metadata_view(&actor, original.id)
            .unwrap()
            .display
            .title
            .value,
        original.title
    );
    // Cancelling a failed replacement leaves the old usable state intact.
    let detail = service.ingest_detail(&actor, id).unwrap();
    service
        .cancel_ingest(&actor, id, detail.import.revision, &command())
        .unwrap();
    drain_reimport(&service);
    assert_eq!(store.item(original.id).unwrap().captures[0].id, old);
}

#[test]
fn clean_reimport_fences_old_jobs_but_keeps_direct_scan_owners_and_later_manual_edits() {
    let (_root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
    let pcm = vec![0; 2352 * 10];
    let plan = reimport_plan(
        &service,
        &actor,
        collection.id,
        vec![
            UploadFile {
                visibility: Default::default(),
                name: "disc.bin".into(),
                bytes: ByteLength(pcm.len() as u64),
                sha256: None,
            },
            UploadFile {
                visibility: Default::default(),
                name: "disc.cue".into(),
                bytes: ByteLength(cue.len() as u64),
                sha256: None,
            },
        ],
    );
    let earlier = service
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
    service
        .stage_provisional_import_chunk(&actor, earlier, 0, 0, &pcm)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, earlier, 1, 0, cue)
        .unwrap();
    service.resume_guided_ingests().unwrap();
    let direct = service
        .enqueue_import_analysis(
            &actor,
            earlier,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    let obsolete = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: obsolete,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(original.id),
            kind: "import_staging".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({"import_id":earlier}),
            frozen_input: None,
        })
        .unwrap();
    let old = &original.captures[0];
    let rep = &old.representations[0];
    let plan = reimport_plan(
        &service,
        &actor,
        collection.id,
        rep.files
            .iter()
            .map(|file| UploadFile {
                visibility: Default::default(),
                name: file.name.clone(),
                bytes: file.bytes,
                sha256: Some(file.digest.hex.clone()),
            })
            .collect(),
    );
    let accepted = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: Some(collector_app::CleanReimportOptions {
                    replace_captures: vec![old.id],
                    retained_representation: Some(rep.id),
                    reset_metadata: false,
                    reset_artwork: false,
                    expected_metadata_revision: Revision(0),
                }),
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
    assert_eq!(
        service.job(&actor, obsolete).unwrap().state,
        JobState::Cancelled
    );
    assert!(service.retry_job(&actor, obsolete, &command()).is_err());
    assert_eq!(service.job(&actor, direct).unwrap().state, JobState::Queued);
    let mut edited = store.item(original.id).unwrap();
    let revision = edited.revision;
    edited.subtitle = "Changed while replacing".into();
    store.save(edited, revision).unwrap();
    drain_reimport(&service);
    assert_eq!(
        service.job(&actor, direct).unwrap().state,
        JobState::Completed
    );
    let replaced = store.item(original.id).unwrap();
    assert_eq!(replaced.subtitle, "Changed while replacing");
    assert_eq!(replaced.captures.len(), 1);
    assert_eq!(
        service
            .ingest_detail(&actor, accepted.imports[0].import_id)
            .unwrap()
            .import
            .phase,
        ImportPhase::Published
    );
    assert_eq!(
        service
            .ingest_detail(&actor, earlier)
            .unwrap()
            .summary
            .outcome,
        collector_app::IngestStepState::Cancelled
    );
}

#[test]
fn clean_reimport_checks_retained_bytes_and_retries_after_repair() {
    let (root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let request = reimport_retained_command(&service, &actor, &original);
    let accepted = service.start_ingest(&actor, request, &command()).unwrap();
    let id = accepted.imports[0].import_id;
    let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let capture = &original.captures[0];
    let path = collection_path.join(format!(
        "captures/{}/payload/{}/disc.bin",
        capture.id, capture.representations[0].id
    ));
    std::fs::write(&path, b"evil").unwrap();
    drain_reimport(&service);
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Staging);
    assert!(
        !detail.summary.permissions.can_resume_upload,
        "retained bytes must not ask for a browser upload"
    );
    assert_eq!(store.item(original.id).unwrap().captures[0].id, capture.id);
    let failed = service
        .jobs(&actor)
        .unwrap()
        .into_iter()
        .find(|job| job.kind == "import_staging" && job.state == JobState::Failed)
        .unwrap();
    assert!(failed.error.is_some());
    std::fs::write(&path, b"data").unwrap();
    service.retry_job(&actor, failed.id, &command()).unwrap();
    drain_reimport(&service);
    assert_eq!(
        service.ingest_detail(&actor, id).unwrap().import.phase,
        ImportPhase::Published
    );
    assert_ne!(store.item(original.id).unwrap().captures[0].id, capture.id);
}

#[test]
fn clean_reimport_replacement_recovers_at_every_capture_commit_boundary() {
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
        let accepted = service
            .start_ingest(
                &actor,
                reimport_retained_command(&service, &actor, &original),
                &command(),
            )
            .unwrap();
        let id = accepted.imports[0].import_id;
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
        for _ in 0..6 {
            service.resume_guided_ingests().unwrap();
            let _ = service.run_next_job("fx05-interrupted");
            if service
                .jobs(&actor)
                .unwrap()
                .iter()
                .any(|job| job.state == JobState::Failed)
            {
                break;
            }
        }
        let interrupted = store.item(original.id).unwrap();
        assert_eq!(
            interrupted.captures.len(),
            1,
            "partial association at {point:?}"
        );
        if interrupted.captures[0].id != original.captures[0].id {
            // Recovery can finish within a later coordinator sweep in this loop.
            // The replacement is visible only with its committed lifecycle switch.
            assert!(
                interrupted.lifecycle.reimport.as_ref().unwrap().completed,
                "premature replacement at {point:?}"
            );
            assert_eq!(
                service.ingest_detail(&actor, id).unwrap().import.phase,
                ImportPhase::Published
            );
        }
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        for job in service.jobs(&actor).unwrap() {
            if job.state == JobState::Failed {
                service.retry_job(&actor, job.id, &command()).unwrap();
            }
        }
        drain_reimport(&service);
        assert_eq!(
            service.ingest_detail(&actor, id).unwrap().import.phase,
            ImportPhase::Published,
            "{point:?}"
        );
        let replaced = store.item(original.id).unwrap();
        assert_eq!(replaced.captures.len(), 1);
        assert_ne!(replaced.captures[0].id, original.captures[0].id);
        store.reindex().unwrap();
        assert_eq!(
            store.item(original.id).unwrap().captures[0].id,
            replaced.captures[0].id
        );
    }
}

#[test]
fn clean_reimport_rejects_prior_generation_snapshot_completion() {
    let (_root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let id = JobId::new();
    let snapshot = SnapshotId::new();
    store
        .enqueue_job(JobSpec {
            id,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(original.id),
            kind: "provider_acquisition".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    let claim = store.claim_job("provider-fixture", 30).unwrap().unwrap();
    assert_eq!(claim.id, id);
    store
        .complete_job(
            id,
            &claim.claim_token,
            serde_json::json!({"completion":{"snapshot_id":snapshot}}),
        )
        .unwrap();
    store
        .ensure_snapshot_current(original.id, snapshot)
        .unwrap();
    service
        .start_ingest(
            &actor,
            reimport_retained_command(&service, &actor, &original),
            &command(),
        )
        .unwrap();
    assert!(matches!(
        store.ensure_snapshot_current(original.id, snapshot),
        Err(Error::Conflict)
    ));
    store.reindex().unwrap();
    assert!(matches!(
        store.ensure_snapshot_current(original.id, snapshot),
        Err(Error::Conflict)
    ));
    // Settle the reimport's real queued work before admitting the independent
    // binding fixture; its ordering is not part of this freshness assertion.
    drain_reimport(&service);
    // The same retained response may be consumed by a current generation. Older
    // bindings remain evidence and must not veto the new requester.
    let current_job = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: current_job,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(original.id),
            kind: "test.snapshot_binding".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    let current_claim = store.claim_job("provider-fixture", 30).unwrap().unwrap();
    assert_eq!(current_claim.id, current_job);
    store
        .complete_job(
            current_job,
            &current_claim.claim_token,
            serde_json::json!({"snapshot_id":snapshot}),
        )
        .unwrap();
    store
        .ensure_snapshot_current(original.id, snapshot)
        .unwrap();
    store.reindex().unwrap();
    store
        .ensure_snapshot_current(original.id, snapshot)
        .unwrap();
}

#[test]
fn clean_reimport_supersedes_a_partially_committed_replacement_without_resurrection() {
    let (root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let first = service
        .start_ingest(
            &actor,
            reimport_retained_command(&service, &actor, &original),
            &command(),
        )
        .unwrap()
        .imports[0]
        .clone();
    service.run_next_job("stage-first").unwrap();
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(PanicAtImportCommit),
        )
        .unwrap(),
    );
    let claim = store.claim_job("interrupted-process", 30).unwrap().unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.publish_import_for_job(first.import_id, claim.id, &claim.claim_token, &mut || {
                Ok(())
            })
        }))
        .is_err()
    );
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let pending = store.item(original.id).unwrap();
    assert!(!pending.lifecycle.reimport.as_ref().unwrap().completed);
    assert_eq!(pending.captures[0].id, original.captures[0].id);
    let second = service
        .start_ingest(
            &actor,
            reimport_retained_command(&service, &actor, &pending),
            &command(),
        )
        .unwrap()
        .imports[0]
        .clone();
    let during = store.item(original.id).unwrap();
    assert_eq!(during.captures.len(), 1);
    assert_eq!(during.captures[0].id, original.captures[0].id);
    drain_reimport(&service);
    store.reindex().unwrap();
    let finished = store.item(original.id).unwrap();
    assert_eq!(finished.captures.len(), 1);
    assert_eq!(finished.captures[0].id, second.capture_id);
    assert_ne!(finished.captures[0].id, first.capture_id);
    assert!(
        service
            .representation(
                &actor,
                original.id,
                original.captures[0].representations[0].id,
                0
            )
            .is_ok()
    );
}

#[test]
fn saved_intakes_page_by_creation_time_with_a_stable_tie_breaker() {
    use collector_app::{BulkIntakePort, IntakeSession, IntakeState, PrivateIntake};

    let (_root, store, actor, service, collection) = setup();
    let save = |id: &str, created_at: &str| {
        let id = id.parse().unwrap();
        store
            .create_intake(PrivateIntake {
                user_id: actor.user_id,
                binding: collection.binding.clone(),
                session: IntakeSession {
                    id,
                    collection_id: collection.id,
                    revision: Revision(1),
                    state: IntakeState::Draft,
                    package_count: 0,
                    file_count: 0,
                    expected_packages: 1,
                    expected_files: 1,
                    admitted: 0,
                    rejected: 0,
                    preserved: 0,
                    needs_attention: 0,
                    automatic_metadata: true,
                    analysis: Default::default(),
                    prepare_music: false,
                    audio_preparation: None,
                    opus_import: None,
                    created_at: created_at.parse().unwrap(),
                    updated_at: "2026-11-07T00:00:30Z".parse().unwrap(),
                },
            })
            .unwrap();
        id
    };
    let whole_second = save(
        "ffffffff-ffff-4fff-afff-ffffffffffff",
        "2026-11-07T00:00:00Z",
    );
    let tied_first = save(
        "22222222-2222-4222-a222-222222222222",
        "2026-11-07T00:00:00.000000001Z",
    );
    let tied_second = save(
        "11111111-1111-4111-a111-111111111111",
        "2026-11-07T00:00:00.000000001Z",
    );
    let latest = save(
        "00000000-0000-4000-a000-000000000000",
        "2026-11-07T00:00:00.001Z",
    );

    let first = service
        .intake_sessions(&actor, Some(collection.id), None, 2)
        .unwrap();
    assert_eq!(
        first.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![latest, tied_first]
    );

    // A newer import created while the browser is paging does not shift the cursor.
    save(
        "33333333-3333-4333-a333-333333333333",
        "2026-11-07T00:00:01Z",
    );
    let next = service
        .intake_sessions(
            &actor,
            Some(collection.id),
            first.next_cursor.map(|v| v.parse().unwrap()),
            2,
        )
        .unwrap();
    assert_eq!(
        next.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![tied_second, whole_second]
    );
    assert!(next.next_cursor.is_none());
}

#[test]
fn bulk_intake_is_paged_durable_and_preconfirmed_groups_share_one_album() {
    use collector_app::{
        AppendIntake, CreateIntake, IntakeDestination, IntakePackage, StartIntake,
    };
    let (root, store, actor, service, collection) = setup();
    let mut session = service
        .create_intake(
            &actor,
            CreateIntake {
                collection_id: collection.id,
                expected_packages: 70,
                expected_files: 70,
                automatic_metadata: false,
                analysis: Default::default(),
                prepare_music: false,
                audio_preparation: None,
                reviewed_opus_import: None,
            },
            &command(),
        )
        .unwrap();
    let packages = (0..70)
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
                    name: "original.bin".into(),
                    bytes: ByteLength(0),
                    sha256: None,
                }],
                anchor_file_index: None,
            },
            destination: if position < 66 {
                IntakeDestination::AlbumGroup {
                    key: "two-disc-album".into(),
                    title: Some("A confirmed album".into()),
                    copy_key: if position == 65 {
                        "second set".into()
                    } else {
                        "one set".into()
                    },
                }
            } else {
                IntakeDestination::Separate
            },
        })
        .collect::<Vec<_>>();
    for page in packages.chunks(35) {
        session = service
            .append_intake_with_preflight(
                &actor,
                session.id,
                AppendIntake {
                    expected_revision: session.revision,
                    packages: page.to_vec(),
                },
                &command(),
                |_| Ok(()),
            )
            .unwrap();
    }
    assert_eq!(session.package_count, 70);
    assert_eq!(session.file_count, 70);
    let page = service
        .intake_members(&actor, session.id, None, 30)
        .unwrap();
    assert_eq!(page.items.len(), 30);
    assert!(page.next_cursor.is_some());
    let context = command();
    let start = StartIntake {
        expected_revision: session.revision,
    };
    session = service
        .start_intake(&actor, session.id, start.clone(), &context)
        .unwrap();
    assert_eq!(
        service
            .start_intake(&actor, session.id, start, &context)
            .unwrap()
            .id,
        session.id
    );
    assert!(service.run_next_job("bulk-intake-admission").unwrap());
    assert_eq!(service.intake(&actor, session.id).unwrap().admitted, 70);
    service.resume_guided_ingests().unwrap();
    let members = service
        .intake_members(&actor, session.id, None, 100)
        .unwrap();
    assert_eq!(members.items.len(), 70);
    let first = store
        .guided_ingest_intent(members.items[0].import_id.unwrap())
        .unwrap()
        .unwrap();
    let second = store
        .guided_ingest_intent(members.items[1].import_id.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(first.target_item_id, second.target_item_id);
    assert_eq!(
        first.bulk_context.as_ref().unwrap().copy_id,
        second.bulk_context.as_ref().unwrap().copy_id
    );
    assert_eq!(
        Catalog::item(&*store, first.target_item_id)
            .unwrap()
            .specimens
            .len(),
        2
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert_eq!(
        service
            .intake_members(&actor, session.id, Some(59), 30)
            .unwrap()
            .items
            .len(),
        10
    );
    assert_eq!(service.intake(&actor, session.id).unwrap().admitted, 70);
    let stranger = Principal {
        user_id: UserId::new(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.intake(&stranger, session.id),
        Err(Error::NotFound)
    ));
    service
        .cancel_intake(&actor, session.id, &command())
        .unwrap();
    service.resume_bulk_intakes().unwrap();
    assert!(matches!(
        service.intake(&actor, session.id).unwrap().state,
        collector_app::IntakeState::Cancelled
    ));
    for member in members.items {
        assert_eq!(
            store
                .import_record(member.import_id.unwrap())
                .unwrap()
                .view
                .phase,
            ImportPhase::Cancelled
        );
    }
}

#[test]
fn interrupted_intake_manifest_cannot_start_a_partial_batch() {
    use collector_app::{
        AppendIntake, CreateIntake, IntakeDestination, IntakePackage, StartIntake,
    };
    let (_root, store, actor, service, collection) = setup();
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
    let package = IntakePackage {
        package: IngestPackageSelection {
            album_tracks: None,
            purchase: None,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Browser,
                label: None,
                package_name: "Unknown original".into(),
            },
            files: vec![UploadFile {
                visibility: Default::default(),
                name: "original.bin".into(),
                bytes: ByteLength(0),
                sha256: None,
            }],
            anchor_file_index: None,
        },
        destination: IntakeDestination::Separate,
    };
    let receipt = command();
    let request = AppendIntake {
        expected_revision: session.revision,
        packages: vec![package.clone()],
    };
    let session = service
        .append_intake_with_preflight(&actor, session.id, request.clone(), &receipt, |_| Ok(()))
        .unwrap();
    assert_eq!(
        service
            .append_intake_with_preflight(&actor, session.id, request, &receipt, |_| panic!(
                "receipt must bypass preflight"
            ))
            .unwrap()
            .package_count,
        1
    );
    assert!(matches!(
        service.start_intake(
            &actor,
            session.id,
            StartIntake {
                expected_revision: session.revision
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.job_record(session.id, actor.user_id),
        Err(Error::NotFound)
    ));
    let session = service
        .append_intake_with_preflight(
            &actor,
            session.id,
            AppendIntake {
                expected_revision: session.revision,
                packages: vec![package],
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
    service.run_next_job("complete-manifest").unwrap();
    assert_eq!(service.intake(&actor, session.id).unwrap().admitted, 2);
}

#[test]
fn intake_destination_conflict_is_revisitable_and_does_not_stop_other_packages() {
    use collector_app::{
        AppendIntake, CreateIntake, IntakeDestination, IntakePackage, RepairIntakeDestination,
        StartIntake,
    };
    let (_root, store, actor, service, collection) = setup();
    let destination = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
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
        .map(|i| IntakePackage {
            package: IngestPackageSelection {
                album_tracks: None,
                purchase: None,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: format!("Pending {i}"),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "original.bin".into(),
                    bytes: ByteLength(0),
                    sha256: None,
                }],
                anchor_file_index: None,
            },
            destination: if i == 0 {
                IntakeDestination::Existing {
                    item_id: destination.id,
                    expected_revision: destination.revision,
                    copy_key: "Original copy".into(),
                }
            } else {
                IntakeDestination::Separate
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
    let mut changed = destination.clone();
    changed.title = "Changed after manifest review".into();
    Catalog::save(&*store, changed, destination.revision).unwrap();
    service.run_next_job("destination-conflict").unwrap();
    let session = service.intake(&actor, session.id).unwrap();
    assert_eq!(session.admitted, 1);
    assert_eq!(session.rejected, 1);
    let members = service
        .intake_members(&actor, session.id, None, 32)
        .unwrap();
    assert!(members.items[0].error.is_some());
    assert!(members.items[0].import_id.is_none());
    assert!(members.items[1].import_id.is_some());
    // The problems view lists only the refused member.
    let problems = service
        .intake_member_page(&actor, session.id, None, 32, true)
        .unwrap();
    assert_eq!(
        problems
            .items
            .iter()
            .map(|m| m.position)
            .collect::<Vec<_>>(),
        vec![0]
    );
    let receipt = command();
    let repair = RepairIntakeDestination {
        expected_revision: session.revision,
        destination: IntakeDestination::Separate,
    };
    service
        .repair_intake_destination(&actor, session.id, 0, repair.clone(), &receipt)
        .unwrap();
    service.run_next_job("repaired-destination").unwrap();
    assert_eq!(service.intake(&actor, session.id).unwrap().admitted, 2);
    assert_eq!(service.intake(&actor, session.id).unwrap().rejected, 0);
    assert!(
        service
            .intake_member_page(&actor, session.id, None, 32, true)
            .unwrap()
            .items
            .iter()
            .all(|m| m.error.is_none())
    );
    assert_eq!(
        service
            .repair_intake_destination(&actor, session.id, 0, repair, &receipt)
            .unwrap()
            .id,
        session.id
    );
    service.cancel_job(&actor, session.id, &command()).unwrap();
    assert!(matches!(
        service.intake(&actor, session.id).unwrap().state,
        collector_app::IntakeState::Cancelling
    ));
    service.resume_bulk_intakes().unwrap();
    assert!(matches!(
        service.intake(&actor, session.id).unwrap().state,
        collector_app::IntakeState::Cancelled
    ));
}

#[test]
fn automatic_disc_grouping_waits_for_the_rest_of_an_import_batch() {
    // The last unadmitted package stops holding the batch either when it is
    // rejected or when the batch's admission job stops.
    for reject in [true, false] {
        automatic_disc_grouping_batch_case(reject);
    }
}

#[test]
fn float_wav_import_keeps_playback_coordinates_when_an_alternate_fails() {
    use collector_app::{MusicStreamRequest, StreamCodec, StreamCoordinate, StreamInput};

    let (_root, store, actor, service, collection) = setup();
    let mut wav = b"RIFF\x30\0\0\0WAVEfmt \x10\0\0\0\x03\0\x01\0".to_vec();
    wav.extend(48_000u32.to_le_bytes());
    wav.extend(192_000u32.to_le_bytes());
    wav.extend(b"\x04\0\x20\0data\x0c\0\0\0");
    for sample in [-0.5f32, 0.25, 1.25] {
        wav.extend(sample.to_le_bytes());
    }
    let names = ["MP3/01.mp3", "WAV/01.wav"];
    let detail = admit_digital_test_package_with_review(
        &service,
        &actor,
        collection.id,
        &names,
        &[b"invalid alternate MP3", &wav],
        |_| None,
        Some(vec![collector_modules::music::files::MusicImportTrack {
            file_name: names[1].into(),
            disc_position: None,
            display_position: None,
        }]),
    );
    let item = detail.summary.target_item_id.unwrap();
    let capture = &store.item(item).unwrap().captures[0];
    let source = capture.representations[0].id;
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap();
    let row = rows.iter().find(|row| row.primary_playback()).unwrap();
    assert_eq!(row.audio_format.as_ref().unwrap().bits_per_sample, Some(32));
    assert!(!row.can_prepare);
    assert!(row.can_stream_original);
    let (input, _) = service
        .music_stream(
            &actor,
            item,
            source,
            MusicStreamRequest {
                coordinate: StreamCoordinate::Track(row.track_position),
                codec: StreamCodec::Flac,
                start_ms: 0,
            },
            &|| Ok(()),
        )
        .unwrap();
    let StreamInput::Pcm(mut pcm, 3) = input else {
        panic!("expected three frames of playback PCM")
    };
    assert_eq!(pcm.format().bits, 24);
    let mut decoded = [0; 9];
    assert_eq!(pcm.read_pcm(&mut decoded).unwrap(), 3);
    assert_eq!(decoded, [0, 0, 0xc0, 0, 0, 0x20, 0xff, 0xff, 0x7f]);
    assert_eq!(pcm.read_pcm(&mut decoded).unwrap(), 0);

    let alternate = capture.representations[0]
        .files
        .iter()
        .position(|f| f.name == names[0])
        .unwrap();
    let original = capture.representations[0]
        .files
        .iter()
        .position(|f| f.name == names[1])
        .unwrap();
    assert_eq!(row.track_position, (original + 1) as u16);
    assert_eq!(
        resource_bytes(
            service
                .representation(&actor, item, source, original)
                .unwrap()
        ),
        wav
    );
    assert_eq!(
        resource_bytes(
            service
                .representation(&actor, item, source, alternate)
                .unwrap()
        ),
        b"invalid alternate MP3"
    );
    let summaries = service
        .capture_processing_summaries(&actor, capture.id, source, None, 20)
        .unwrap();
    assert!(
        summaries
            .items
            .iter()
            .flat_map(|summary| &summary.limitations)
            .any(|warning| warning.contains(names[0]))
    );
}

/// A folder whose album is all 32-bit float WAV (an MP3 copy beside it left
/// out), imported with FLAC asked for: FLAC can't hold float samples, so the
/// folder is imported with its originals only, and the import says why
/// instead of reporting a failure.
#[test]
fn importing_an_all_float_wav_album_with_flac_says_why_there_is_no_flac() {
    let (_root, store, actor, service, collection) = setup();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let tracks = [float_wav(&[-0.5, 0.25, 1.25]), float_wav(&[0.5, -0.25])];
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let names = [
        "WAV/01 Song 1.wav",
        "WAV/02 Song 2.wav",
        "MP3/01 Song 1.mp3",
    ];
    let bytes: [&[u8]; 3] = [&tracks[0], &tracks[1], mp3];
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: Some(
                        names[..2]
                            .iter()
                            .enumerate()
                            .map(|(index, name)| {
                                collector_modules::music::files::MusicImportTrack {
                                    file_name: (*name).into(),
                                    disc_position: None,
                                    display_position: Some(index as u16 + 1),
                                }
                            })
                            .collect(),
                    ),
                    purchase: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Mixed Formats".into(),
                    },
                    anchor_file_index: None,
                    files: names
                        .iter()
                        .zip(bytes)
                        .map(|(name, data)| UploadFile {
                            name: (*name).into(),
                            bytes: ByteLength(data.len() as u64),
                            sha256: None,
                            visibility: Default::default(),
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let import = service
        .start_ingest(
            &actor,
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
    for (index, data) in bytes.iter().enumerate() {
        service
            .stage_provisional_import_chunk(&actor, import, index, 0, data)
            .unwrap();
    }
    for _ in 0..30 {
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("all-float").unwrap() {
            break;
        }
    }
    service.resume_guided_ingests().unwrap();
    let detail = service.ingest_detail(&actor, import).unwrap();
    let step = detail
        .steps
        .iter()
        .find(|step| step.step == "preparation")
        .unwrap()
        .clone();
    assert_ne!(
        step.state,
        collector_app::IngestStepState::Failed,
        "{step:?}"
    );
    assert!(
        step.message
            .as_deref()
            .is_some_and(|message| message.contains("float") && message.contains("FLAC")),
        "{step:?}"
    );
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded,
        "{detail:?}"
    );
    // The originals are all kept.
    let item = store.item(detail.summary.target_item_id.unwrap()).unwrap();
    assert_eq!(item.captures.len(), 1);
    assert_eq!(item.captures[0].representations[0].files.len(), 3);
}

#[test]
fn preparing_flac_after_import_leaves_float_wav_tracks_to_live_playback() {
    let (root, _store, actor, service, collection) = setup();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let mut float = b"RIFF\x30\0\0\0WAVEfmt \x10\0\0\0\x03\0\x01\0".to_vec();
    float.extend(48_000u32.to_le_bytes());
    float.extend(192_000u32.to_le_bytes());
    float.extend(b"\x04\0\x20\0data\x0c\0\0\0");
    for sample in [-0.5f32, 0.25, 1.25] {
        float.extend(sample.to_le_bytes());
    }
    let integer = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    let names = ["01 integer.wav", "02 float.wav"];
    let bytes: [&[u8]; 2] = [integer, &float];
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: Some(
                        names
                            .iter()
                            .enumerate()
                            .map(|(index, name)| {
                                collector_modules::music::files::MusicImportTrack {
                                    file_name: (*name).into(),
                                    disc_position: None,
                                    display_position: Some(index as u16 + 1),
                                }
                            })
                            .collect(),
                    ),
                    purchase: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Float album".into(),
                    },
                    anchor_file_index: None,
                    files: names
                        .iter()
                        .zip(bytes)
                        .map(|(name, data)| UploadFile {
                            name: (*name).into(),
                            bytes: ByteLength(data.len() as u64),
                            sha256: None,
                            visibility: Default::default(),
                        })
                        .collect(),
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
                prepare_music: true,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import = accepted.imports[0].import_id;
    for (index, data) in bytes.iter().enumerate() {
        service
            .stage_provisional_import_chunk(&actor, import, index, 0, data)
            .unwrap();
    }
    for _ in 0..20 {
        if !service.run_next_job("float-preparation").unwrap() {
            break;
        }
    }
    service.resume_guided_ingests().unwrap();
    let preparation = |detail: &collector_app::IngestDetail| {
        detail
            .steps
            .iter()
            .find(|step| step.step == "preparation")
            .unwrap()
            .clone()
    };
    let detail = service.ingest_detail(&actor, import).unwrap();
    let step = preparation(&detail);
    // The integer WAV gets a saved FLAC; the float one plays live and is no failure.
    assert_eq!(
        step.state,
        collector_app::IngestStepState::Succeeded,
        "{step:?}"
    );
    assert!(
        step.message
            .as_deref()
            .unwrap()
            .contains("1 32-bit float WAV track")
    );
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );

    // A batch saved before the float WAV reason was reworded keeps the old
    // text; the import still reads as succeeded, and shows today's words.
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let rewritten = db
        .execute(
            "UPDATE processing_jobs SET frozen_input=replace(frozen_input,?1,?2)
             WHERE job_id IN (SELECT id FROM jobs WHERE kind='music_derivative_batch')
               AND instr(frozen_input,?1)>0",
            [
                "This is a 32-bit float WAV, and FLAC stores only whole-number samples, so it gets no FLAC extra format. It plays with High Bandwidth or Low Bandwidth, and an Opus extra format can be made.",
                "Choose live FLAC or Opus, or prepare a saved Opus copy of this float WAV.",
            ],
        )
        .unwrap();
    assert_eq!(rewritten, 1);
    let detail = service.ingest_detail(&actor, import).unwrap();
    let step = preparation(&detail);
    assert_eq!(
        step.state,
        collector_app::IngestStepState::Succeeded,
        "{step:?}"
    );
    assert!(
        step.message
            .as_deref()
            .unwrap()
            .contains("1 32-bit float WAV track")
    );
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );

    // An import saved before this rule kept the float track as its failure.
    // Retrying the step clears it.
    db.execute(
        "UPDATE guided_ingest_intents SET preparation_error=?1 WHERE import_id=?2",
        [
            "Choose live FLAC or Opus, or prepare a saved Opus copy of this float WAV.",
            &import.to_string(),
        ],
    )
    .unwrap();
    let stuck = preparation(&service.ingest_detail(&actor, import).unwrap());
    assert_eq!(stuck.state, collector_app::IngestStepState::Failed);
    assert!(stuck.retryable);
    let retried = service
        .retry_ingest(
            &actor,
            import,
            collector_app::RetryIngestCommand {
                job_id: stuck.job_id,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        preparation(&retried).state,
        collector_app::IngestStepState::Succeeded,
        "{retried:?}"
    );
}

#[test]
fn a_finished_inbox_copy_is_not_reported_failed_or_repeated_after_a_lost_claim() {
    let (root, store, actor, service, id) = {
        let (root, store, actor, service, id, _source) = inbox_cleanup_fixture();
        (root, store, actor, service, id)
    };
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published);
    let staging = detail
        .steps
        .iter()
        .find(|step| step.step == "staging")
        .unwrap()
        .job_id
        .unwrap();
    // The copy finished, but its job lost the claim before recording that and a
    // later attempt failed. Meanwhile the inbox copy was cleaned up.
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "UPDATE jobs SET state='failed',phase='failed',error='inbox package changed while staging' WHERE id=?",
            [staging.to_string()],
        )
        .unwrap();
    drop(private);
    let _ = std::fs::remove_dir_all(root.path().join("inbox/package"));

    let step = |service: &CollectionService| {
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .steps
            .into_iter()
            .find(|step| step.step == "staging")
            .unwrap()
    };
    let shown = step(&service);
    assert_eq!(shown.state, collector_app::IngestStepState::Succeeded);
    assert!(!shown.retryable, "a finished copy offers no retry");
    // Review's list and row agree with the detail: nothing here needs the curator.
    let listed = |status| {
        service
            .ingest_page(
                &actor,
                collector_app::IngestListFilter {
                    collection: None,
                    status: Some(status),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
            .into_iter()
            .map(|summary| summary.import_id)
            .collect::<Vec<_>>()
    };
    assert!(!listed(collector_app::IngestListStatus::Attention).contains(&id));
    assert!(listed(collector_app::IngestListStatus::Added).contains(&id));
    assert_ne!(
        service.ingest_detail(&actor, id).unwrap().summary.outcome,
        collector_app::IngestStepState::Failed
    );

    // A retry already queued by an older release must finish without the inbox.
    store.retry_failed_job(staging, actor.user_id).unwrap();
    for _ in 0..8 {
        if !service.run_next_job("finished-copy").unwrap() {
            break;
        }
    }
    assert_eq!(
        store.job_record(staging, actor.user_id).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        step(&service).state,
        collector_app::IngestStepState::Succeeded
    );
    assert_eq!(
        store.import_record(id).unwrap().view.phase,
        ImportPhase::Published
    );
}

/// While an import of the album still works, the album's own sentence about
/// playing as a whole is left out when a reason already says the same thing:
/// here, the discs that need numbers.
#[test]
fn a_working_import_does_not_repeat_the_disc_numbers_reason_as_a_note() {
    let (root, store, actor, service, collection) = setup();
    let (_intake, items, _imports) = import_folders(
        &service,
        &store,
        &actor,
        collection.id,
        &[
            ("Night Songs CD1", &[("01 - Track 1.wav", WAV)]),
            ("Night Songs (CD1)", &[("01 - Track 1.wav", WAV)]),
        ],
        true,
    );
    let item = items[0];
    // As if one of the album's imports were still working.
    let changed = rusqlite::Connection::open(root.path().join("state/private.sqlite"))
        .unwrap()
        .execute(
            "UPDATE guided_ingest_intents SET settled=0 WHERE target_item_id=?1",
            [item.to_string()],
        )
        .unwrap();
    assert!(changed > 0);
    let review = service.metadata_review(&actor, item).unwrap();
    assert!(review.track_reasons_pending, "an import still works");
    assert!(
        review
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::DISCS_NEED_NUMBERS),
        "the reason is shown"
    );
    assert_eq!(review.album_playback_note, None, "not said twice");
}

#[test]
fn a_title_the_importer_suggested_is_not_a_typed_name_but_one_the_person_typed_is() {
    let (_root, store, actor, service, collection) = setup();
    let folders: [Folder<'_>; 2] = [
        ("Night Songs (Disc 1)", &[("01 - Track 1.wav", WAV)]),
        ("Night Songs (Disc 2)", &[("01 - Track 1.wav", WAV)]),
    ];
    // The importer's own suggestion names the group "Night Songs".
    let (_, suggested, _) = import_folders_titled(
        &service,
        &store,
        &actor,
        collection.id,
        &folders,
        true,
        Some("Night Songs"),
    );
    assert_eq!(typed_title(&store, collection.id, suggested[0]), None);
    assert_eq!(store.item(suggested[0]).unwrap().title, "Night Songs");
    // A title the person typed stays theirs.
    let (root2, store2, actor2, service2, collection2) = setup();
    let (_, typed, _) = import_folders_titled(
        &service2,
        &store2,
        &actor2,
        collection2.id,
        &folders,
        true,
        Some("My night songs"),
    );
    assert_eq!(
        typed_title(&store2, collection2.id, typed[0]).as_deref(),
        Some("My night songs")
    );
    drop(root2);

    // An entry made before the fix: the intake recorded the suggested title
    // as typed and the entry carries it as a typed name. Proven to come from
    // the suggestion, it is released; a different typed name is left alone.
    let mut private =
        rusqlite::Connection::open(_root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "UPDATE guided_ingest_intents SET bulk_context=json_remove(json_set(bulk_context,'$.manual_title','Night Songs'),'$.title_release_checked') WHERE target_item_id=?",
            [suggested[0].to_string()],
        )
        .unwrap();
    let set = |service: &CollectionService,
               store: &Store,
               collection: CollectionId,
               item,
               value: &str| {
        let revision = store
            .metadata_authority(collection, item)
            .unwrap()
            .map_or(Revision(0), |record| record.revision);
        service
            .update_metadata_authority(
                &actor,
                item,
                UpdateMetadataAuthorityCommand {
                    expected_revision: revision,
                    change: MetadataAuthorityChange::SetFieldOverride {
                        field: MetadataField::Title,
                        value: value.into(),
                        language: None,
                    },
                },
                &command(),
            )
            .unwrap();
    };
    set(&service, &store, collection.id, suggested[0], "Night Songs");
    let pass = service.release_suggested_album_titles().unwrap();
    assert_eq!((pass.released, pass.failed.len()), (1, 0));
    assert_eq!(typed_title(&store, collection.id, suggested[0]), None);
    // The person types the same name back by hand: the release ran once, so
    // later passes leave their title alone.
    set(&service, &store, collection.id, suggested[0], "Night Songs");
    for _ in 0..2 {
        let pass = service.release_suggested_album_titles().unwrap();
        assert_eq!((pass.released, pass.failed.len()), (0, 0));
    }
    assert_eq!(
        typed_title(&store, collection.id, suggested[0]).as_deref(),
        Some("Night Songs")
    );
    drop(private.transaction().unwrap());
}

/// A batch import waiting for a choice is a reason on its entry when the
/// entry exists, and its own row (with the same reason) when it does not;
/// making the choice clears it.
#[test]
fn a_waiting_import_is_a_reason_with_and_without_its_entry() {
    use collector_app::{IngestListFilter, IngestListStatus};
    let (_root, store, actor, service, collection) = setup();
    let (_, items, imports) = import_folders(
        &service,
        &store,
        &actor,
        collection.id,
        &[
            ("Linked", &[("01 - Track 1.wav", WAV)]),
            ("Unlinked", &[("01 - Track 1.wav", WAV)]),
        ],
        false,
    );
    let wait = |import: ImportId| {
        let mut record = store.import_record(import).unwrap();
        let revision = record.view.revision;
        record.view.phase = ImportPhase::AwaitingReview;
        record.view.review = None;
        store.save_import(record, revision).unwrap();
    };
    // The linked import: its entry carries the reason.
    wait(imports[0]);
    let reason = service
        .metadata_review(&actor, items[0])
        .unwrap()
        .review_reasons
        .into_iter()
        .find(|reason| reason.code == collector_app::review_reasons::IMPORT_WAITING)
        .expect("a waiting import is a reason on its entry");
    assert_eq!(
        reason.sentence,
        "The import of “Linked” is waiting for a choice."
    );
    assert_eq!(reason.import_id, Some(imports[0]));
    assert_eq!(
        reason.ways_out[0].action,
        collector_modules::review::actions::OPEN_IMPORT
    );
    assert_views_agree(&service, &actor, collection.id, items[0]);
    // An import that never became an entry: nothing of it is saved yet.
    let unlinked = service
        .start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: service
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
                                    package_name: "Unlinked".into(),
                                },
                                files: vec![UploadFile {
                                    visibility: Default::default(),
                                    name: "01 - Track 1.wav".into(),
                                    bytes: ByteLength(WAV.len() as u64),
                                    sha256: None,
                                }],
                            }],
                        },
                    )
                    .unwrap(),
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap()
        .imports[0]
        .import_id;
    let imports = vec![imports[0], unlinked];
    let attention = |status| {
        service
            .ingest_page(
                &actor,
                IngestListFilter {
                    collection: Some(collection.id),
                    status: Some(status),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
    };
    wait(imports[1]);
    // A guided import that is still working passes through this phase on
    // its own (the server fills in the choice and queues the save), so it
    // is working, not waiting for a person, on Review and on Activity.
    let listed = |status| {
        attention(status)
            .iter()
            .any(|row| row.import_id == imports[1])
    };
    assert!(!listed(IngestListStatus::Attention));
    assert!(listed(IngestListStatus::Active));
    assert!(
        attention(IngestListStatus::Active)
            .iter()
            .find(|row| row.import_id == imports[1])
            .unwrap()
            .reasons
            .is_empty(),
        "a working import lists no reason"
    );
    let activity_status = || {
        service
            .work_history_entry(&actor, &collector_app::WorkTarget::Import(imports[1]))
            .unwrap()
            .status
    };
    assert_eq!(activity_status(), "active");
    // Once it stopped working, the same state waits for a person.
    let mut intent = store.guided_ingest_intent(imports[1]).unwrap().unwrap();
    intent.settled = true;
    store.save_guided_ingest_intent(intent).unwrap();
    assert!(!listed(IngestListStatus::Active));
    assert_eq!(activity_status(), "needs_input");
    let rows = attention(IngestListStatus::Attention);
    assert!(
        rows.iter().all(|row| row.import_id != imports[0]),
        "the linked import is not listed twice"
    );
    let lone = rows
        .iter()
        .find(|row| row.import_id == imports[1])
        .expect("an import without its entry is listed alone");
    assert_eq!(lone.reasons.len(), 1);
    assert_eq!(
        lone.reasons[0].code,
        collector_app::review_reasons::IMPORT_WAITING
    );
    assert_eq!(
        lone.reasons[0].sentence,
        "The import of “Unlinked” is waiting for a choice."
    );
    let counts = service
        .review_counts(&actor, review_counts_query(collection.id, None))
        .unwrap();
    assert!(counts.needs_you_imports >= 1, "{counts:?}");
    // Review's search and reason filters narrow the import without an entry
    // as they narrow entries: by its folder name and its own reason. Each
    // count equals the rows listed under the same filter.
    use collector_app::review_reasons as R;
    for (search, reason, lone_listed) in [
        ("", Some(R::IMPORT_WAITING), true),
        ("unlinked", None, true),
        ("Unlinked", Some(R::IMPORT_WAITING), true),
        ("", Some(R::IMPORT_FAILED), false),
        ("", Some(R::MISSING_ARTWORK), false),
        ("no-such-folder", None, false),
    ] {
        let filter = collector_app::ReviewCountsQuery {
            search: search.into(),
            reason,
            ..review_counts_query(collection.id, None)
        };
        let counts = service.review_counts(&actor, filter.clone()).unwrap();
        let import_rows = service
            .ingest_page(
                &actor,
                IngestListFilter {
                    collection: Some(collection.id),
                    status: Some(IngestListStatus::Attention),
                    search: search.into(),
                    reason,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items;
        assert_eq!(
            import_rows.iter().any(|row| row.import_id == imports[1]),
            lone_listed,
            "{filter:?}"
        );
        assert_eq!(
            counts.needs_you_imports,
            import_rows.len() as u64,
            "{filter:?}"
        );
        let entry_rows = service
            .metadata_care(
                &actor,
                collector_app::MetadataCareQuery {
                    search: filter.search.clone(),
                    reason: filter.reason,
                    ..review_query(collection.id)
                },
            )
            .unwrap()
            .items
            .len() as u64;
        assert_eq!(counts.needs_you_entries, entry_rows, "{filter:?}");
        assert_eq!(
            counts.needs_you,
            entry_rows + import_rows.len() as u64,
            "{filter:?}"
        );
    }
    // A catalog wait is about entries only.
    let counts = service
        .review_counts(
            &actor,
            collector_app::ReviewCountsQuery {
                setup_system: Some("gb".into()),
                ..review_counts_query(collection.id, None)
            },
        )
        .unwrap();
    assert_eq!(counts.needs_you_imports, 0);
    // With nice-to-haves shown, entries that need you come first, even when
    // a nice-to-have sorts before them by name.
    let mut polish = item(collection.id);
    polish.title = "Aaa cover still missing".into();
    polish.subtitle = "Example Band".into();
    polish.wishlist = false;
    polish.identity = IdentityState::Tentative;
    let polish_id = polish.id;
    service
        .save_item(
            &actor,
            polish_id,
            SaveItemCommand::from(polish),
            Revision(0),
            &command(),
        )
        .unwrap();
    let rows = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                include_polish: true,
                ..review_query(collection.id)
            },
        )
        .unwrap()
        .items;
    let nice_only = rows
        .iter()
        .map(|row| {
            row.reasons
                .iter()
                .all(|reason| reason.level == collector_app::ReviewLevel::Polish)
        })
        .collect::<Vec<_>>();
    assert!(
        nice_only.contains(&true) && nice_only.contains(&false),
        "{nice_only:?}"
    );
    assert!(
        nice_only.windows(2).all(|pair| !pair[0] || pair[1]),
        "a nice-to-have came before an entry that needs you: {:?}",
        rows.iter().map(|row| &row.title).collect::<Vec<_>>()
    );
    // Making the choice clears both.
    for import in &imports {
        let record = store.import_record(*import).unwrap();
        let expected_item_revision = record
            .view
            .association
            .item_id
            .map(|item| store.item(item).unwrap().revision);
        service
            .review_provisional_import(
                &actor,
                *import,
                ReviewImportCommand {
                    expected_revision: record.view.revision,
                    identity: ImportIdentityDecision::Unidentified,
                    association: record.view.association,
                    expected_item_revision,
                },
                &command(),
            )
            .unwrap();
    }
    assert!(
        !service
            .metadata_review(&actor, items[0])
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::IMPORT_WAITING)
    );
    assert!(
        attention(IngestListStatus::Attention)
            .iter()
            .all(|row| row.import_id != imports[1])
    );
}

/// A browser upload nothing has arrived for is a reason on its import row
/// ("Resume upload" or "Discard"); sending the rest clears it.
#[test]
fn an_interrupted_upload_is_a_reason_until_the_files_arrive() {
    use collector_app::{IngestListFilter, IngestListStatus};
    use collector_modules::review::actions;
    let (root, _store, actor, service, collection) = setup();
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
                        package_name: "Half sent".into(),
                    },
                    files: vec![
                        UploadFile {
                            visibility: Default::default(),
                            name: "01.wav".into(),
                            bytes: ByteLength(WAV.len() as u64),
                            sha256: None,
                        },
                        UploadFile {
                            visibility: Default::default(),
                            name: "02.wav".into(),
                            bytes: ByteLength(WAV.len() as u64),
                            sha256: None,
                        },
                    ],
                }],
            },
        )
        .unwrap();
    let import = service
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
        .unwrap()
        .imports[0]
        .import_id;
    service
        .stage_provisional_import_chunk(&actor, import, 0, 0, WAV)
        .unwrap();
    let listed = || {
        service
            .ingest_page(
                &actor,
                IngestListFilter {
                    collection: Some(collection.id),
                    status: Some(IngestListStatus::Attention),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
            .into_iter()
            .find(|row| row.import_id == import)
    };
    assert!(listed().is_none(), "an upload still arriving needs nobody");
    // The summary says it is arriving, not stopped, though it may be
    // resumed; Activity calls it working by the same rule.
    let summary = || service.ingest_detail(&actor, import).unwrap().summary;
    let activity = || {
        service
            .work_history_entry(&actor, &collector_app::WorkTarget::Import(import))
            .unwrap()
            .status
    };
    assert!(!summary().upload_stopped);
    assert!(summary().permissions.can_resume_upload);
    assert_eq!(activity(), "active");
    // An import made by hand follows the same rule on Activity: working
    // while its upload arrives, needing the person once it stopped.
    let manual = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "Half sent by hand".into(),
                },
                files: vec![
                    UploadFile {
                        visibility: Default::default(),
                        name: "01.wav".into(),
                        bytes: ByteLength(WAV.len() as u64),
                        sha256: None,
                    },
                    UploadFile {
                        visibility: Default::default(),
                        name: "02.wav".into(),
                        bytes: ByteLength(WAV.len() as u64),
                        sha256: None,
                    },
                ],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap()
        .id;
    service
        .stage_provisional_import_chunk(&actor, manual, 0, 0, WAV)
        .unwrap();
    let manual_activity = || {
        service
            .work_history_entry(&actor, &collector_app::WorkTarget::Import(manual))
            .unwrap()
            .status
    };
    assert_eq!(
        manual_activity(),
        "active",
        "a manual upload still arriving"
    );
    // Ten minutes pass with nothing arriving.
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "UPDATE imports SET updated_at=updated_at-601 WHERE id IN (?,?)",
            [import.to_string(), manual.to_string()],
        )
        .unwrap();
    assert_eq!(
        manual_activity(),
        "needs_input",
        "a manual upload that stopped"
    );
    let row = listed().expect("an interrupted upload is listed");
    assert!(summary().upload_stopped);
    assert!(summary().permissions.can_resume_upload);
    assert_eq!(activity(), "needs_input");
    assert_eq!(row.reasons.len(), 1, "{:?}", row.reasons);
    let reason = &row.reasons[0];
    assert_eq!(
        reason.code,
        collector_app::review_reasons::UPLOAD_INTERRUPTED
    );
    assert_eq!(
        reason.sentence,
        "The upload of “Half sent” stopped before all files arrived. Choose the same files again to finish it."
    );
    assert_eq!(
        reason
            .ways_out
            .iter()
            .map(|way| way.action)
            .collect::<Vec<_>>(),
        [actions::RESUME_UPLOAD, actions::DISCARD_IMPORT]
    );
    // Resuming: the rest arrives, and the upload needs nobody.
    service
        .stage_provisional_import_chunk(&actor, import, 1, 0, WAV)
        .unwrap();
    drain_imports_and_library(&service);
    assert!(listed().is_none());
}

/// A wishlist album, or a CD typed in by hand with only its physical copy,
/// has nothing to play, and that needs nobody in Review. (Library's album
/// playback filter still lists it, as before this change.)
#[test]
fn an_entry_with_no_imported_files_is_not_blocked() {
    let (_root, _store, actor, service, collection) = setup();
    for wishlist in [true, false] {
        let mut inventory = item(collection.id);
        inventory.title = "On the shelf".into();
        inventory.wishlist = wishlist;
        let saved = save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
        drain_imports_and_library(&service);
        let review = service.metadata_review(&actor, saved.id).unwrap();
        assert!(
            review
                .review_reasons
                .iter()
                .all(|reason| reason.level != collector_app::ReviewLevel::Blocked),
            "{:?}",
            review.review_reasons
        );
        assert_views_agree(&service, &actor, collection.id, saved.id);
    }
}

/// The browser uploads a batch's folders one after another: a folder
/// waiting its turn is not interrupted while another one is arriving.
#[test]
fn a_folder_waiting_its_turn_in_a_batch_upload_is_not_interrupted() {
    use collector_app::{
        AppendIntake, CreateIntake, IngestListFilter, IngestListStatus, IntakeDestination,
        IntakePackage, StartIntake,
    };
    let (root, _store, actor, service, collection) = setup();
    let folders = ["First folder", "Second folder"];
    let session = service
        .create_intake(
            &actor,
            CreateIntake {
                collection_id: collection.id,
                expected_packages: 2,
                expected_files: 4,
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
        .map(|name| IntakePackage {
            package: IngestPackageSelection {
                album_tracks: None,
                purchase: None,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: (*name).into(),
                },
                files: ["01.wav", "02.wav"]
                    .map(|file| UploadFile {
                        visibility: Default::default(),
                        name: file.into(),
                        bytes: ByteLength(WAV.len() as u64),
                        sha256: None,
                    })
                    .into(),
                anchor_file_index: None,
            },
            destination: IntakeDestination::Separate,
        })
        .collect::<Vec<_>>();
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
    assert!(service.run_next_job("bulk-intake-admission").unwrap());
    service.resume_guided_ingests().unwrap();
    let imports = service
        .intake_members(&actor, session.id, None, 64)
        .unwrap()
        .items
        .iter()
        .map(|member| member.import_id.unwrap())
        .collect::<Vec<_>>();
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let ten_minutes_pass = || {
        private
            .execute("UPDATE imports SET updated_at=updated_at-601", [])
            .unwrap();
    };
    let interrupted = |import: ImportId| {
        service
            .ingest_page(
                &actor,
                IngestListFilter {
                    collection: Some(collection.id),
                    status: Some(IngestListStatus::Attention),
                    intake: None,
                    ..Default::default()
                },
                None,
                50,
            )
            .unwrap()
            .items
            .into_iter()
            .find(|row| row.import_id == import)
            .is_some_and(|row| {
                row.reasons
                    .iter()
                    .any(|reason| reason.code == collector_app::review_reasons::UPLOAD_INTERRUPTED)
            })
    };
    // A long upload: the first folder is still arriving after ten minutes.
    ten_minutes_pass();
    service
        .stage_provisional_import_chunk(&actor, imports[0], 0, 0, WAV)
        .unwrap();
    assert!(!interrupted(imports[0]));
    assert!(
        !interrupted(imports[1]),
        "waiting its turn, not interrupted"
    );
    // Then nothing arrives for ten minutes: both are interrupted.
    ten_minutes_pass();
    assert!(interrupted(imports[0]));
    assert!(interrupted(imports[1]));
}
