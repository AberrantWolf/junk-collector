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
fn interrupted_acoustid_submission_replays_without_sending_again() {
    let (root, store, actor, service, _) = setup();
    let operation = collector_app::ACOUSTID_SUBMISSION_COMMAND;
    let key = "interrupted-acoustid-submission";
    let digest = Digest::sha256(b"reviewed mapping").hex;
    assert!(matches!(
        store.begin_command(actor.user_id, 1, operation, key, &digest),
        Ok(ReceiptDecision::Execute)
    ));
    drop(service);
    drop(store);

    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(matches!(
        store.begin_command(actor.user_id, 1, operation, key, &digest),
        Ok(ReceiptDecision::Replay(value)) if value == serde_json::json!({"status":"unknown"})
    ));
    assert!(matches!(
        store.begin_command(actor.user_id, 1, operation, key, "changed mapping"),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn tampered_metadata_blocks_recovery_instead_of_silently_downgrading_revision() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    drop(service);
    drop(store);
    fn corrupt(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                corrupt(&path);
            } else if matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("record.json" | "record.v3.json")
            ) {
                std::fs::write(path, b"{}").unwrap();
            }
        }
    }
    corrupt(&root.path().join("archive/collections"));
    assert!(matches!(
        Store::open(root.path().join("archive"), root.path().join("state")),
        Err(Error::Storage(_))
    ));
    assert_eq!(saved.revision, Revision(1));
}

#[test]
fn successful_command_replay_is_not_revalidated_against_later_revisions() {
    let (_root, store, actor, service, collection) = setup();
    let viewer = store
        .create_user("viewer", "a long viewer password", false)
        .unwrap();
    let grant_key = command();
    for _ in 0..2 {
        service
            .grant(
                &test_authentication(&actor),
                collection.id,
                viewer,
                Role::Viewer,
                &grant_key,
            )
            .unwrap();
    }
    assert_eq!(
        store
            .grant_for_user(collection.id, viewer)
            .unwrap()
            .unwrap()
            .revision,
        Revision(1)
    );
    let saved = store.save(item(collection.id), Revision(0)).unwrap();
    let upload_key = command();
    let files = vec![UploadFile {
        visibility: Default::default(),
        name: "raw.bin".into(),
        bytes: ByteLength(3),
        sha256: None,
    }];
    let original = service
        .create_upload(&actor, saved.id, Revision(1), files.clone(), &upload_key)
        .unwrap();
    let mut changed = saved.clone();
    changed.title = "Later edit".into();
    store.save(changed, Revision(1)).unwrap();
    let replay = service
        .create_upload(&actor, saved.id, Revision(1), files, &upload_key)
        .unwrap();
    assert_eq!(
        serde_json::to_value(original).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
}

#[test]
fn guided_game_analysis_does_not_receive_the_music_anchor_extension() {
    let (_root, _store, actor, service, _collection) = setup();
    let collection = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Guided games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let rom = b"owned fixture";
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
                        package_name: "fixture.rom".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "fixture.rom".into(),
                        bytes: ByteLength(rom.len() as u64),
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
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import_id = accepted.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, import_id, 0, 0, rom)
        .unwrap();

    provider_drain(&service);
    let detail = service.ingest_detail(&actor, import_id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert!(detail.import.analysis_job_id.is_none());
    let ids = service
        .identify_game_entry(&actor, detail.summary.target_item_id.unwrap(), &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, ids[0]).unwrap().state,
        JobState::Completed
    );
    let review = service
        .metadata_review(&actor, detail.summary.target_item_id.unwrap())
        .unwrap();
    assert!(matches!(
        review.identification.unwrap().status,
        collector_modules::games::GameDetectionStatus::Unrecognized
    ));
}

#[test]
fn guided_album_cancel_recovers_a_missing_intent_pointer_and_fences_retry() {
    let (root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let pcm = vec![0; 2352 * 10];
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
                        package_name: "album.cue".into(),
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
                prepare_music: true,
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
    for phase in ["analysis", "publication", "album-admission"] {
        assert!(service.run_next_job(phase).unwrap());
    }
    let detail = service.ingest_detail(&actor, id).unwrap();
    let batch = detail
        .steps
        .iter()
        .find(|step| step.step == "preparation")
        .unwrap()
        .job_id
        .unwrap();
    let view = service.music_preparation_batch(&actor, batch).unwrap();
    assert_eq!(view.queued, 1);
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    db.execute(
        "UPDATE guided_ingest_intents SET preparation_batch_id=NULL WHERE import_id=?",
        [id.to_string()],
    )
    .unwrap();
    service
        .cancel_ingest(&actor, id, detail.import.revision, &command())
        .unwrap();
    assert_eq!(
        store
            .job_record(view.members[0].job_id.unwrap(), actor.user_id)
            .unwrap()
            .state,
        JobState::Cancelled
    );
    assert!(matches!(
        service.retry_music_preparation_batch(&actor, batch, &command()),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store
            .capture(detail.summary.capture_id)
            .unwrap()
            .representations
            .len(),
        1
    );
}

#[test]
fn skipping_keeps_copies_a_later_album_request_made_or_reused() {
    let (_root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let id = start_two_track_prepared_import(&service, &actor, collection.id, "Later.cue");
    for phase in [
        "analysis",
        "publication",
        "album-admission",
        "track-success",
    ] {
        assert!(service.run_next_job(phase).unwrap());
    }
    encoder.broken.store(true, Ordering::SeqCst);
    assert!(service.run_next_job("track-failure").unwrap());
    encoder.broken.store(false, Ordering::SeqCst);
    service.resume_guided_ingests().unwrap();
    let failed = service.ingest_detail(&actor, id).unwrap();
    let capture_id = failed.summary.capture_id;
    let original = store
        .capture(capture_id)
        .unwrap()
        .representations
        .into_iter()
        .find(|r| r.role == RepresentationRole::PreservationMaster)
        .unwrap();
    // Before anyone skips, the album page asks for the same format: it
    // reuses track 1's copy and makes track 2's, with the identity the
    // failed track would have had.
    service
        .prepare_music_album(
            &actor,
            failed.summary.target_item_id.unwrap(),
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![original.id],
            },
            &command(),
        )
        .unwrap();
    while service.run_next_job("album-page").unwrap() {}
    let made = store.capture(capture_id).unwrap().representations;
    assert_eq!(made.len(), 3, "both tracks now have a copy");
    let skipped = service
        .skip_ingest_step(
            &actor,
            id,
            collector_app::SkipIngestStepCommand {
                step: "preparation".into(),
            },
            &command(),
        )
        .unwrap();
    assert!(
        skipped.steps.iter().any(|step| step.step == "preparation"
            && step.state == collector_app::IngestStepState::Skipped)
    );
    for _ in 0..2 {
        service.resume_guided_ingests().unwrap();
    }
    // Both copies belong to the album page's request now, so both stay.
    let after = store.capture(capture_id).unwrap().representations;
    assert_eq!(
        after.iter().map(|r| r.id).collect::<Vec<_>>(),
        made.iter().map(|r| r.id).collect::<Vec<_>>()
    );
}

#[test]
fn guided_cancel_stops_unpublished_work_without_discarding_retained_bytes() {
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
                        package_name: "paused.bin".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "paused.bin".into(),
                        bytes: ByteLength(8),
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
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let id = accepted.imports[0].import_id;
    let staged = service
        .stage_provisional_import_chunk(&actor, id, 0, 0, b"half")
        .unwrap();
    let cancelled = service
        .cancel_ingest(&actor, id, staged.revision, &command())
        .unwrap();
    assert_eq!(cancelled.import.phase, ImportPhase::Cancelled);
    assert!(matches!(
        service.retry_ingest(
            &actor,
            id,
            collector_app::RetryIngestCommand { job_id: None },
            &command()
        ),
        Err(Error::Conflict)
    ));
    assert!(
        matches!(
            store.enqueue_job(JobSpec {
                id: JobId::new(),
                user_id: actor.user_id,
                collection_id: Some(collection.id),
                item_id: None,
                kind: "import_analysis".into(),
                phase: "queued".into(),
                total_units: 0,
                request: serde_json::json!({"import_id": id}),
                frozen_input: None,
            }),
            Err(Error::Conflict)
        ),
        "cancelled imports cannot admit new jobs"
    );
    assert_eq!(
        std::fs::read(
            root.path()
                .join("state/imports")
                .join(id.to_string())
                .join("0.part")
        )
        .unwrap(),
        b"half",
        "cancellation retains staged bytes until explicit safe discard"
    );
    let discarded = service
        .discard_ingest(&actor, id, cancelled.import.revision, &command())
        .unwrap();
    assert!(discarded.cleanup_pending);
    service.resume_guided_ingests().unwrap();
    assert_eq!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .cleanup
            .unwrap()
            .reclaimed_bytes,
        ByteLength(4)
    );
}

#[test]
fn snapshot_envelope_mismatch_does_not_partially_replace_catalog() {
    let (root, store, _actor, _service, collection) = setup();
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
    store
        .publish_snapshot(
            &snapshot_claim(&store, collection.id),
            snapshot.clone(),
            &mut std::io::Cursor::new(b"data"),
            &mut || Ok(false),
        )
        .unwrap();
    let record_path = files_named(&root.path().join("archive"), "record.v4.json").remove(0);
    let mut changed = snapshot.clone();
    changed.collection_id = CollectionId::new();
    let bytes = serde_json::to_vec_pretty(&changed).unwrap();
    std::fs::write(&record_path, &bytes).unwrap();
    let manifest_path = record_path.with_file_name("manifest.v4.toml");
    let mut manifest: toml::Value =
        toml::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["record_sha256"] = toml::Value::String(Digest::sha256(&bytes).hex);
    std::fs::write(manifest_path, toml::to_string(&manifest).unwrap()).unwrap();
    // Change a valid base record too: failed processing rebuild must roll it back.
    let collection_path = files_named(&root.path().join("archive"), "collection.toml").remove(0);
    let mut changed_collection = collection.clone();
    changed_collection.name = "must not reach catalog".into();
    std::fs::write(
        collection_path,
        toml::to_string(&changed_collection).unwrap(),
    )
    .unwrap();
    assert!(AdministrationPort::reindex(&*store).is_err());
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let old: String = db
        .query_row(
            "SELECT record FROM collections WHERE id=?",
            [collection.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Collection>(&old).unwrap().name,
        collection.name
    );
    assert_eq!(
        store
            .snapshot(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id: snapshot.id
            })
            .unwrap()
            .digest,
        snapshot.digest
    );
}

#[test]
fn preparation_readiness_requires_recorded_coverage_for_a_partially_prepared_cd() {
    let (_root, store, actor, service, collection) = setup();
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import_sectors(&service, &actor, collection.id, 0, 5, false);
    let mut capture = store.capture(imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(album.id);
    store.save_capture(capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let profile = ConversionProfile::Opus { bitrate_kbps: 128 };
    let prepare = |position| {
        let mut request = derivative_command(&imported, position);
        request.profile = profile.clone();
        let job = service
            .prepare_music_derivative(&actor, imported.capture_id, request, &command())
            .unwrap();
        provider_drain(&service);
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
        rebuild_library_summaries(&service);
    };
    let missing = || {
        service
            .preparation_care(
                &actor,
                collector_app::MetadataCareQuery {
                    collection_id: Some(collection.id),
                    search: String::new(),
                    reason: None,
                    level: None,
                    needs_attention: true,
                    setup_system: None,
                    intake_id: None,
                    include_polish: false,
                    metadata_status: None,
                    module: None,
                    item_id: None,
                    cursor: None,
                    limit: Some(1),
                },
                &profile,
            )
            .unwrap()
            .items
    };

    prepare(1);
    let partial = missing();
    assert_eq!(partial[0].item.id, album.id);
    let readiness = partial[0].readiness.as_ref().unwrap();
    assert!(readiness.incomplete_coverage);
    assert_eq!((readiness.tracks, readiness.ready), (1, 1));
    let plan = service
        .music_album_preparation_plan(&actor, album.id, &profile)
        .unwrap();
    assert_eq!(plan.total_tracks, 2);
    assert_eq!(plan.discs[0].sources[0].eligible, 1);

    let inspection = service
        .enqueue_processing_operation(
            &actor,
            imported.capture_id,
            StartProcessingCommand {
                operation: OperationId::new(music::CD_STRUCTURE_OPERATION).unwrap(),
                operation_version: 1,
                representation_id: imported.representation_id,
                snapshot_id: None,
                selection: RawJson::from_value(
                    serde_json::json!({"package_kind":"cue","anchor_file_index":0}),
                ),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, inspection).unwrap().state,
        JobState::Completed
    );
    rebuild_library_summaries(&service);
    let inspected = missing();
    let readiness = inspected[0].readiness.as_ref().unwrap();
    assert!(!readiness.incomplete_coverage);
    assert_eq!((readiness.tracks, readiness.ready), (2, 1));
    prepare(2);
    assert!(missing().is_empty());
}

#[test]
fn album_admission_uses_recorded_identity_but_workers_reject_changed_payloads() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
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
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(path, bytes).unwrap();
    // Browsing/admission describe the recorded package; they do not attest to
    // current payload integrity. Background validation must still fail closed.
    let plan = service
        .music_album_preparation_plan(&actor, saved.id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert_eq!(plan.total_tracks, 2);
    let batch = service
        .prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![imported.representation_id],
            },
            &command(),
        )
        .unwrap();
    while service.run_next_job("changed-album-source").unwrap() {}
    let batch = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(batch.failed, 2);
    assert_eq!(batch.succeeded, 0);
    assert_eq!(encoder.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        Catalog::capture(store.as_ref(), imported.capture_id)
            .unwrap()
            .representations
            .len(),
        1
    );
}

#[test]
fn album_cancellation_respects_later_direct_requests_and_last_shared_request() {
    let clock = Arc::new(TestClock::new(chrono::Utc::now().timestamp()));
    let (_root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let request = PrepareMusicAlbum {
        profile: collector_core::ConversionProfile::Flac,
        source_representation_ids: vec![imported.representation_id],
    };
    let first = service
        .prepare_music_album(&actor, saved.id, request.clone(), &command())
        .unwrap();
    clock.advance(2);
    let second = service
        .prepare_music_album(&actor, saved.id, request, &command())
        .unwrap();
    clock.advance(2);
    service.run_next_job("first-batch").unwrap();
    service.run_next_job("second-batch").unwrap();
    clock.advance(8);
    let direct = service
        .prepare_configured_music_track(
            &actor,
            saved.id,
            imported.capture_id,
            PrepareMusicTrack {
                source_representation_id: imported.representation_id,
                profile: ConversionProfile::Flac,
            },
            first.members[0].track_position,
            &command(),
        )
        .unwrap();
    assert_eq!(Some(direct), first.members[0].job_id);
    service
        .cancel_music_preparation_batch(&actor, first.batch_id, &command())
        .unwrap();
    assert_eq!(
        store
            .job_record(first.members[1].job_id.unwrap(), actor.user_id)
            .unwrap()
            .state,
        JobState::Queued
    );
    service
        .cancel_music_preparation_batch(&actor, second.batch_id, &command())
        .unwrap();
    assert_eq!(
        store
            .job_record(first.members[1].job_id.unwrap(), actor.user_id)
            .unwrap()
            .state,
        JobState::Cancelled
    );
    assert_eq!(
        store.job_record(direct, actor.user_id).unwrap().state,
        JobState::Queued
    );
    service.cancel_job(&actor, direct, &command()).unwrap();
    let fresh = service
        .prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![imported.representation_id],
            },
            &command(),
        )
        .unwrap();
    service
        .run_next_job("fresh-batch-after-direct-cancel")
        .unwrap();
    service
        .cancel_music_preparation_batch(&actor, fresh.batch_id, &command())
        .unwrap();
    assert_eq!(
        store.job_record(direct, actor.user_id).unwrap().state,
        JobState::Cancelled,
        "an explicitly cancelled direct request cannot pin future batch work"
    );
}

#[test]
fn album_failed_admission_is_visible_retryable_and_cancel_fences_late_children() {
    let clock = Arc::new(TestClock::new(chrono::Utc::now().timestamp()));
    let (_root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let batch = service
        .prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![imported.representation_id],
            },
            &command(),
        )
        .unwrap();
    let claim = store
        .claim_job("interrupted-admission", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, batch.batch_id);
    store
        .fail_job(claim.id, &claim.claim_token, "injected admission failure")
        .unwrap();
    let failed = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(failed.failed, 2);
    assert_eq!(failed.queued, 0);
    assert!(failed.can_retry);
    service
        .retry_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    let claim = store.claim_job("retried-admission", 30).unwrap().unwrap();
    let Some(FrozenJobInput::DerivativeBatch(frozen)) = &claim.frozen_input else {
        panic!("batch");
    };
    let FrozenPreparationMember::Prepare { job_id, input, .. } = &frozen.members[0] else {
        panic!("member");
    };
    let cancelling = service
        .cancel_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    assert_eq!(cancelling.admission_state, JobState::CancelRequested);
    assert!(!cancelling.can_retry);
    let late = store.enqueue_preparation_member(claim.id, &claim.claim_token, JobSpec {
        id: *job_id, user_id: actor.user_id, collection_id: Some(collection.id), item_id: None,
        kind: "music_derivative".into(), phase: "queued".into(), total_units: 1,
        request: serde_json::json!({"capture_id": input.capture_id, "representation_id": input.representation_id}),
        frozen_input: Some(FrozenJobInput::Derivative(input.as_ref().clone())),
    });
    assert!(matches!(late, Err(Error::JobCancelled)));
    assert!(matches!(
        store.job_record(*job_id, actor.user_id),
        Err(Error::NotFound)
    ));

    // Cancellation can win after admission finishes but before the worker commits its outcome.
    store
        .complete_job(
            claim.id,
            &claim.claim_token,
            serde_json::json!({"admitted": 0}),
        )
        .unwrap();
    let settled = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(settled.admission_state, JobState::Cancelled);
    assert!(settled.can_retry);

    service
        .retry_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    service.run_next_job("preparation-worker").unwrap();
    let track = store.claim_job("preparation-worker", 30).unwrap().unwrap();
    assert_eq!(track.kind, "music_derivative");
    let cancelling = service
        .cancel_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    assert_eq!(cancelling.running, 1);
    assert_eq!(cancelling.cancelled, 1);
    assert!(!cancelling.can_retry);
    store
        .fail_job(track.id, &track.claim_token, "late worker error")
        .unwrap();
    assert_eq!(
        store.job_record(track.id, actor.user_id).unwrap().state,
        JobState::Cancelled
    );

    service
        .retry_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    let lost = store.claim_job("preparation-worker", 30).unwrap().unwrap();
    service
        .cancel_music_preparation_batch(&actor, batch.batch_id, &command())
        .unwrap();
    assert!(store.claim_job("preparation-worker", 30).unwrap().is_none());
    clock.advance(31);
    assert!(store.claim_job("preparation-worker", 30).unwrap().is_none());
    assert_eq!(
        store.job_record(lost.id, actor.user_id).unwrap().state,
        JobState::Cancelled
    );
    assert!(
        service
            .music_preparation_batch(&actor, batch.batch_id)
            .unwrap()
            .can_retry
    );
}

#[test]
fn album_plan_keeps_discs_separate_requires_ambiguous_source_choice_and_reports_missing_encoder() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let first = derivative_import(&service, &actor, collection.id);
    let second = derivative_import(&service, &actor, collection.id);
    for imported in [&first, &second] {
        let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
        let revision = capture.revision;
        capture.association.item_id = Some(saved.id);
        Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    }
    let unavailable = service
        .music_album_preparation_plan(&actor, saved.id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert_eq!(unavailable.discs.len(), 2);
    assert!(!unavailable.can_submit);
    assert_eq!(unavailable.maximum_members, 256);
    assert!(
        unavailable
            .blockers
            .iter()
            .any(|reason| reason.contains("encoder"))
    );
    assert!(matches!(
        service.prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![first.representation_id, second.representation_id],
            },
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));

    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder);
    let plan = service
        .music_album_preparation_plan(&actor, saved.id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert_eq!(plan.discs.len(), 2);
    let first_disc = plan
        .discs
        .iter()
        .find(|disc| disc.capture_id == first.capture_id)
        .unwrap();
    assert!(!first_disc.ambiguous);
    assert!(first_disc.sources[0].default_selected);
    let unambiguous = plan
        .discs
        .iter()
        .find(|disc| disc.capture_id == second.capture_id)
        .unwrap();
    assert!(!unambiguous.ambiguous);
    assert!(unambiguous.sources[0].default_selected);

    let selected = service
        .prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![first.representation_id, second.representation_id],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(selected.members.len(), 4);
    assert_eq!(
        selected
            .members
            .iter()
            .map(|member| member.capture_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );
    assert!(matches!(
        service.prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![first.representation_id, first.representation_id],
            },
            &command(),
        ),
        Err(Error::Invalid(_))
    ));
    // Distinct captures of one known carrier are alternatives, not extra discs.
    let inventory = service
        .create_specimen(
            &actor,
            saved.id,
            saved.revision,
            SpecimenDetails {
                label: "copy".into(),
                condition: Condition::Unknown,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: None,
                private_notes: None,
            },
            &command(),
        )
        .unwrap();
    let specimen_id = inventory.specimens[0].id;
    let inventory = service
        .create_component(
            &actor,
            saved.id,
            specimen_id,
            inventory.revision,
            ComponentDetails {
                label: "disc".into(),
                position: 1,
                kind: ComponentKind::OpticalDisc,
                carrier: Some(CarrierDetails {
                    label: "disc".into(),
                    kind: CarrierKind::OpticalDisc,
                }),
            },
            &command(),
        )
        .unwrap();
    let component_id = inventory.specimens[0].components[0].id;
    let carrier_id = inventory.specimens[0].components[0]
        .carrier
        .as_ref()
        .unwrap()
        .id;
    for id in [first.capture_id, second.capture_id] {
        let mut capture = Catalog::capture(store.as_ref(), id).unwrap();
        let revision = capture.revision;
        capture.association = CaptureAssociation {
            item_id: Some(saved.id),
            specimen_id: Some(specimen_id),
            component_id: Some(component_id),
            carrier_id: Some(carrier_id),
        };
        Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    }
    let plan = service
        .music_album_preparation_plan(&actor, saved.id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert_eq!(plan.discs.len(), 1);
    assert!(plan.discs[0].ambiguous);
    assert!(
        plan.discs[0]
            .sources
            .iter()
            .all(|source| !source.default_selected)
    );
    assert!(matches!(
        service.prepare_music_album(
            &actor,
            saved.id,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![first.representation_id, second.representation_id],
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn derivative_simultaneous_encoders_converge_on_one_output_and_recipe() {
    let (_root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let user = store
        .create_user("second-curator", "a long test password", false)
        .unwrap();
    Catalog::grant(store.as_ref(), collection.id, user, Role::Curator).unwrap();
    let other = Principal {
        user_id: user,
        administrator: false,
        device_id: None,
    };
    let service = Arc::new(
        service.with_audio_converter(Arc::new(ConcurrentDerivativeEncoder(
            std::sync::Barrier::new(2),
        ))),
    );
    let first = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    let second = service
        .prepare_music_derivative(
            &other,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let service = &service;
            scope.spawn(move || service.run_next_job("same-server-instance").unwrap());
        }
    });
    assert_eq!(
        service.job(&actor, first).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        service.job(&other, second).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        Catalog::capture(store.as_ref(), imported.capture_id)
            .unwrap()
            .representations
            .len(),
        2
    );
    store.reindex().unwrap();
}

#[test]
fn derivative_encoder_version_changes_require_a_new_recipe_and_frozen_jobs_do_not_upgrade() {
    let (_root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let old = service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    *encoder.version.lock().unwrap() = "fixture encoder 2".into();
    service.run_next_job("changed-encoder").unwrap();
    assert_eq!(service.job(&actor, old).unwrap().state, JobState::Failed);
    assert_eq!(
        Catalog::capture(store.as_ref(), imported.capture_id)
            .unwrap()
            .representations
            .len(),
        1
    );
    let mut next = derivative_command(&imported, 1);
    next.encoder_version = "fixture encoder 2".into();
    let new = service
        .prepare_music_derivative(&actor, imported.capture_id, next, &command())
        .unwrap();
    service.run_next_job("new-encoder-recipe").unwrap();
    assert_eq!(service.job(&actor, new).unwrap().state, JobState::Completed);
    *encoder.version.lock().unwrap() = "fixture encoder 1".into();
    service.retry_job(&actor, old, &command()).unwrap();
    service.run_next_job("original-encoder-retry").unwrap();
    assert_eq!(service.job(&actor, old).unwrap().state, JobState::Completed);
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 3);
    assert_ne!(capture.representations[1].id, capture.representations[2].id);
    assert_ne!(
        store
            .recipe(RecipeId(capture.representations[1].id.0))
            .unwrap()
            .digest,
        store
            .recipe(RecipeId(capture.representations[2].id.0))
            .unwrap()
            .digest
    );
}

#[test]
fn metadata_inventory_edits_and_observation_identity_are_preserved() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let observation = MetadataRefreshObservation {
        id: ObservationId::new(),
        outcome: MetadataRefreshOutcome::NoMatch,
        candidates: vec![],
        raw_observation: RawJson::from_json("{}").unwrap(),
        observed_at: chrono::Utc::now(),
    };
    let first = service
        .refresh_metadata(
            &actor,
            saved.id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(0),
                observation: observation.clone(),
            },
            &command(),
        )
        .unwrap();
    let mut forged = first.clone();
    forged.revision = Revision(2);
    forged.display.as_mut().unwrap().title.value = "Forged display".into();
    assert!(matches!(
        store.publish_metadata_authority(TransactionId::new(), forged, None),
        Err(Error::Invalid(_))
    ));
    let mut changed = observation.clone();
    changed.raw_observation = RawJson::from_json("{\"changed\":true}").unwrap();
    assert!(matches!(
        service.refresh_metadata(
            &actor,
            saved.id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(1),
                observation: changed
            },
            &command()
        ),
        Err(Error::Conflict)
    ));
    let mut edited = saved.clone();
    edited.title = "Later manual correction".into();
    edited.subtitle = "New subtitle".into();
    save_inventory(&service, &actor, edited, saved.revision).unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, saved.id)
            .unwrap()
            .display
            .title
            .value,
        "Later manual correction"
    );
    let mut stale = first;
    stale.revision = Revision(2);
    assert!(matches!(
        store.publish_metadata_authority(TransactionId::new(), stale, None),
        Err(Error::Conflict)
    ));
    let refreshed = service
        .refresh_metadata(
            &actor,
            saved.id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(1),
                observation,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        refreshed.display.unwrap().title.value,
        "Later manual correction"
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, saved.id)
            .unwrap()
            .display
            .subtitle
            .unwrap()
            .value,
        "New subtitle"
    );
}

#[test]
fn metadata_refresh_replaces_versions_and_preserves_unmatched_choice() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let mut candidate = MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId("org.example.metadata".into()),
            provider_record_id: "release".into(),
            provider_record_version: Some("a-old".into()),
        },
        title: MetadataText {
            value: "Old title".into(),
            language: None,
        },
        subtitle: None,
        artwork: None,
        complete_identity: false,
        strength: MatchStrength::Name,
        provider_priority: 10,
        observation: RawJson::from_json(r#"{"a":1,"b":2}"#).unwrap(),
    };
    let original = candidate.identity.clone();
    let old_candidate = candidate.clone();
    let refresh = |expected_revision, candidate| RefreshMetadataCommand {
        source_import: None,
        expected_revision: Revision(expected_revision),
        observation: MetadataRefreshObservation {
            id: ObservationId::new(),
            outcome: MetadataRefreshOutcome::Candidates,
            candidates: vec![candidate],
            raw_observation: RawJson::from_json("{}").unwrap(),
            observed_at: chrono::Utc::now(),
        },
    };
    service
        .refresh_metadata(&actor, saved.id, refresh(0, candidate.clone()), &command())
        .unwrap();
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(1),
                change: MetadataAuthorityChange::ClearFieldOverride {
                    field: MetadataField::Title,
                },
            },
            &command(),
        )
        .unwrap();
    // Name-only observations are suggestions; selection is an explicit decision,
    // not a side effect of a later refresh.
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(2),
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: original.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    candidate.identity.provider_record_version = Some("z-new".into());
    candidate.title.value = "New title".into();
    let new = service
        .refresh_metadata(&actor, saved.id, refresh(3, candidate), &command())
        .unwrap();
    assert_eq!(
        new.display.unwrap().title.value,
        "Old title",
        "the displayed candidate must survive a non-equivalent refresh"
    );
    store.reindex().unwrap();
    let historical = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(historical.display.title.value, "Old title");
    assert_eq!(historical.candidates.len(), 2);
    assert_eq!(
        historical.authority.selected_candidate,
        Some(original.clone())
    );
    let mut equivalent = old_candidate;
    equivalent.identity.provider_record_version = Some("equivalent-new".into());
    equivalent.observation = RawJson::from_json(r#"{"b":2,"a":1}"#).unwrap();
    service
        .refresh_metadata(&actor, saved.id, refresh(4, equivalent.clone()), &command())
        .unwrap();
    let matched = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(
        matched.candidates.len(),
        1,
        "Superseded older versions of the same release are pruned once a newer version is current."
    );
    assert_eq!(
        matched.authority.selected_candidate,
        Some(equivalent.identity.clone())
    );
    assert_eq!(matched.display.title.value, "Old title");
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, saved.id)
            .unwrap()
            .candidates
            .len(),
        1
    );
    assert_eq!(
        store
            .metadata_candidates(collection.id, saved.id)
            .unwrap()
            .len(),
        1,
        "Superseded older versions of the same release are pruned from metadata_candidates."
    );
    let mut reused_identity = equivalent.clone();
    reused_identity.title.value = "Conflicting reuse".into();
    assert!(matches!(
        service.refresh_metadata(&actor, saved.id, refresh(5, reused_identity), &command()),
        Err(Error::Conflict)
    ));
    service
        .publish_cover(
            &actor,
            saved.id,
            saved.revision,
            &review_cover_image(),
            "Provider cover fixture".into(),
            &command(),
        )
        .unwrap();
    let cover = store.asset_states_for_item(saved.id).unwrap()[0].asset.id;
    let mut enriched = equivalent;
    enriched.identity.provider_record_version = Some("with-cover".into());
    enriched.artwork = Some(cover);
    service
        .refresh_metadata(&actor, saved.id, refresh(5, enriched.clone()), &command())
        .unwrap();
    let with_cover = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(
        with_cover.authority.selected_candidate,
        Some(enriched.identity.clone())
    );
    assert_eq!(with_cover.display.artwork, Some(cover));
    assert!(with_cover.authority.artwork_choice.is_none());
    assert_eq!(
        store
            .metadata_candidates(collection.id, saved.id)
            .unwrap()
            .len(),
        1,
        "enrichment replaces the earlier superseded version of the same release"
    );
    // A distinct manual cover keeps authority while the selected source gains artwork.
    service
        .publish_cover(
            &actor,
            saved.id,
            saved.revision,
            &review_cover_image(),
            "Manual cover fixture".into(),
            &command(),
        )
        .unwrap();
    let manual_cover = store
        .asset_states_for_item(saved.id)
        .unwrap()
        .iter()
        .find(|s| s.asset.id != cover)
        .unwrap()
        .asset
        .id;
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: with_cover.revision,
                change: MetadataAuthorityChange::SetArtworkChoice {
                    asset_id: manual_cover,
                },
            },
            &command(),
        )
        .unwrap();
    enriched.identity.provider_record_version = Some("with-cover-again".into());
    let revision = service.metadata_view(&actor, saved.id).unwrap().revision;
    service
        .refresh_metadata(
            &actor,
            saved.id,
            refresh(revision.0, enriched.clone()),
            &command(),
        )
        .unwrap();
    let retained_manual = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(
        retained_manual.authority.selected_candidate,
        Some(enriched.identity.clone())
    );
    assert_eq!(retained_manual.display.artwork, Some(manual_cover));
    let mut changed = enriched.clone();
    changed.identity.provider_record_version = Some("changed-title-and-cover".into());
    changed.title.value = "Another title".into();
    let revision = service.metadata_view(&actor, saved.id).unwrap().revision;
    service
        .refresh_metadata(&actor, saved.id, refresh(revision.0, changed), &command())
        .unwrap();
    store.reindex().unwrap();
    let retained = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(
        retained.authority.selected_candidate,
        Some(enriched.identity)
    );
    assert_eq!(retained.display.title.value, "Old title");
    assert_eq!(retained.authority.artwork_choice, Some(manual_cover));
    assert_eq!(retained.display.artwork, Some(manual_cover));
}

#[test]
fn attached_audio_filters_read_committed_records_without_payload_reads() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    // A tiny valid PCM WAVE master is playable directly, without preparation.
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend(40u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(44100u32.to_le_bytes());
    wav.extend(88200u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(4u32.to_le_bytes());
    wav.extend([0u8; 4]);
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "tiny.wav".into(),
                bytes: ByteLength(wav.len() as u64),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    service.upload_chunk(&actor, upload.id, 0, 0, &wav).unwrap();
    let _published = service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    for filter in [BrowseFilter::FilesAttached, BrowseFilter::Playable] {
        let page = service
            .browse_presented(
                &actor,
                BrowseQuery {
                    listening_only: false,
                    filter,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            page.items.iter().map(|v| v.id).collect::<Vec<_>>(),
            vec![saved.id]
        );
    }
    // Missing physical bytes must not turn an inventory query into a full read.
    // Accessing the actual media still reports the missing file independently.
    store.reindex().unwrap();
    let paths = files_named(&root.path().join("archive"), "tiny.wav");
    assert!(!paths.is_empty());
    for path in paths {
        std::fs::remove_file(path).unwrap();
    }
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
            .len(),
        1
    );
}

#[test]
fn bulk_preparation_freezes_filter_membership_reuses_outputs_and_retries_only_failed_albums() {
    use collector_app::{
        BulkLibraryKind, BulkLibraryState, LibrarySelection, MetadataCareQuery, PreviewBulkLibrary,
    };
    let (root, store, actor, service, collection) = setup();
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let mut albums = Vec::new();
    let mut imports = Vec::new();
    for title in ["Bulk healthy", "Bulk damaged"] {
        let mut inventory = item(collection.id);
        inventory.title = title.into();
        let saved = save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
        let imported = derivative_import(&service, &actor, collection.id);
        let mut capture = store.capture(imported.capture_id).unwrap();
        let rev = capture.revision;
        capture.association.item_id = Some(saved.id);
        store.save_capture(capture, rev).unwrap();
        albums.push(saved);
        imports.push(imported);
    }
    let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let damaged = collection_path.join(format!(
        "captures/{}/payload/{}/disc.bin",
        imports[1].capture_id, imports[1].representation_id
    ));
    let original = std::fs::read(&damaged).unwrap();
    let mut changed = original.clone();
    changed[0] ^= 1;
    std::fs::write(&damaged, changed).unwrap();
    let query = MetadataCareQuery {
        collection_id: Some(collection.id),
        search: "Bulk".into(),
        reason: None,
        level: None,
        needs_attention: true,
        setup_system: None,
        intake_id: None,
        include_polish: false,
        metadata_status: None,
        module: None,
        item_id: None,
        cursor: None,
        limit: Some(1),
    };
    while service.rebuild_next_library_entry().unwrap() {}
    assert_eq!(
        service
            .preparation_care(
                &actor,
                query.clone(),
                &collector_core::ConversionProfile::Flac
            )
            .unwrap()
            .items
            .len(),
        1
    );
    let receipt = command();
    let input = PreviewBulkLibrary {
        profile: collector_core::ConversionProfile::Flac,
        kind: BulkLibraryKind::MusicPreparation,
        metadata_mode: collector_app::MetadataBatchMode::Lookup,
        acquire_artwork: None,
        selection: LibrarySelection::AllMatching {
            query,
            exclusions: vec![],
        },
        sources: Default::default(),
    };
    let preview = service
        .preview_bulk_library(&actor, input.clone(), &receipt)
        .unwrap();
    assert_eq!(preview.selected, 2);
    assert_eq!(preview.tracks, 4);
    assert_eq!(preview.excluded, 0);
    assert_eq!(
        service
            .preview_bulk_library(&actor, input, &receipt)
            .unwrap()
            .id,
        preview.id
    );
    let mut added = item(collection.id);
    added.title = "Bulk added after selection".into();
    save_inventory(&service, &actor, added, Revision(0)).unwrap();
    let start_receipt = command();
    service
        .start_bulk_library(&actor, preview.id, &start_receipt)
        .unwrap();
    assert_eq!(
        service
            .active_bulk_libraries(&actor, Some(collection.id), 50)
            .unwrap()
            .iter()
            .map(|batch| batch.id)
            .collect::<Vec<_>>(),
        vec![preview.id],
        "a started batch is reported as running"
    );
    for _ in 0..40 {
        while service.run_next_job("bulk-care").unwrap() {}
        service.resume_bulk_library().unwrap();
        if service.bulk_library(&actor, preview.id).unwrap().state == BulkLibraryState::Completed {
            break;
        }
    }
    let result = service.bulk_library(&actor, preview.id).unwrap();
    assert_eq!(result.state, BulkLibraryState::Completed);
    assert!(
        service
            .active_bulk_libraries(&actor, None, 50)
            .unwrap()
            .is_empty(),
        "a finished batch is no longer reported as running"
    );
    assert_eq!(result.succeeded, 1);
    assert_eq!(result.failed, 1);
    assert_eq!(encoder.calls.load(Ordering::SeqCst), 2);
    let first = service
        .bulk_library_members(&actor, preview.id, None, 1)
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert!(first.next_cursor.is_some());
    let next = first.next_cursor.unwrap().parse().unwrap();
    assert_eq!(
        service
            .bulk_library_members(&actor, preview.id, Some(next), 1)
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        service
            .start_bulk_library(&actor, preview.id, &start_receipt)
            .unwrap()
            .id,
        preview.id
    );
    std::fs::write(damaged, original).unwrap();
    let retry = service
        .change_bulk_library(&actor, preview.id, false, &command())
        .unwrap();
    assert_eq!(retry.pending, 1);
    assert_eq!(retry.succeeded, 1);
    let retry_members = service
        .bulk_library_members(&actor, preview.id, None, 20)
        .unwrap();
    let waiting = retry_members
        .items
        .iter()
        .find(|member| member.state == collector_app::BulkMemberState::Ready)
        .unwrap();
    assert_eq!(waiting.item_id, albums[1].id);
    assert!(
        waiting.job_id.is_some(),
        "Retry must reuse the original album job"
    );
    for _ in 0..40 {
        while service.run_next_job("bulk-retry").unwrap() {}
        service.resume_bulk_library().unwrap();
        if service.bulk_library(&actor, preview.id).unwrap().state == BulkLibraryState::Completed {
            break;
        }
    }
    let result = service.bulk_library(&actor, preview.id).unwrap();
    assert_eq!(result.succeeded, 2);
    assert_eq!(result.failed, 0);
    assert_eq!(
        encoder.calls.load(Ordering::SeqCst),
        4,
        "Successful albums were not encoded again."
    );
    store.reindex().unwrap();
    while service.rebuild_next_library_entry().unwrap() {}
    assert!(
        service
            .preparation_care(
                &actor,
                MetadataCareQuery {
                    collection_id: Some(collection.id),
                    search: "Bulk healthy".into(),
                    reason: None,
                    level: None,
                    needs_attention: true,
                    setup_system: None,
                    intake_id: None,
                    include_polish: false,
                    metadata_status: None,
                    module: None,
                    item_id: None,
                    cursor: None,
                    limit: None
                },
                &collector_core::ConversionProfile::Flac,
            )
            .unwrap()
            .items
            .is_empty()
    );
    drop(service);
    drop(store);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    assert_eq!(
        service.bulk_library(&actor, preview.id).unwrap().succeeded,
        2
    );
}

#[test]
fn bulk_preparation_parent_claim_cancellation_revoked_access_and_changed_inventory_are_fenced() {
    use collector_app::{BulkLibraryState, LibrarySelection, StartLibraryPreparation};
    let (_root, store, actor, service, collection) = setup();
    let inventory = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = store.capture(imported.capture_id).unwrap();
    let rev = capture.revision;
    capture.association.item_id = Some(inventory.id);
    store.save_capture(capture, rev).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let preview = service
        .start_library_preparation(
            &actor,
            StartLibraryPreparation {
                profile: collector_core::ConversionProfile::Flac,
                selection: LibrarySelection::Explicit {
                    items: vec![inventory.id],
                },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    service
        .change_bulk_library(&actor, preview.id, true, &command())
        .unwrap();
    assert!(!service.run_next_job("cancelled-bulk-parent").unwrap());
    service.resume_bulk_library().unwrap();
    assert_eq!(
        service.bulk_library(&actor, preview.id).unwrap().state,
        BulkLibraryState::Cancelled
    );
    assert!(matches!(
        service.retry_job(&actor, preview.id, &command()),
        Err(Error::Conflict) | Err(Error::Invalid(_))
    ));
    let next = service
        .start_library_preparation(
            &actor,
            StartLibraryPreparation {
                profile: collector_core::ConversionProfile::Flac,
                selection: LibrarySelection::Explicit {
                    items: vec![inventory.id],
                },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    let mut edited = store.item(inventory.id).unwrap();
    let rev = edited.revision;
    edited.title = "Changed after submission".into();
    save_inventory(&service, &actor, edited, rev).unwrap();
    assert!(service.run_next_job("changed-frozen-inventory").unwrap());
    service.resume_bulk_library().unwrap();
    assert_eq!(service.bulk_library(&actor, next.id).unwrap().failed, 1);
    assert!(
        service
            .bulk_library_members(&actor, next.id, None, 20)
            .unwrap()
            .items[0]
            .job_id
            .is_none()
    );
}

#[test]
fn bulk_discovery_preserves_nested_members_and_paginates_more_than_one_guided_page() {
    let (_root, _store, actor, service, collection) = setup();
    let mut files = Vec::new();
    for position in 0..130 {
        for suffix in ["disc.cue", "tracks/audio.bin"] {
            files.push(UploadFile {
                visibility: Default::default(),
                name: format!("Albums/{position:04}/{suffix}"),
                bytes: ByteLength(0),
                sha256: None,
            });
        }
    }
    files.push(UploadFile {
        visibility: Default::default(),
        name: "Albums/readme.txt".into(),
        bytes: ByteLength(10),
        sha256: None,
    });
    let request = collector_app::DiscoverIngestCommand {
        directory: None,
        collection_id: collection.id,
        files,
    };
    let receipt = command();
    let discovery = service
        .discover_bulk_intake(&actor, request.clone(), &receipt)
        .unwrap();
    assert_eq!(
        service
            .discover_bulk_intake(&actor, request, &receipt)
            .unwrap()
            .id,
        discovery.id
    );
    assert_eq!(discovery.package_count, 130);
    assert_eq!(discovery.unassigned_count, 1);
    let mut cursor = None;
    let mut count = 0;
    loop {
        let page = service
            .intake_discovery_page(&actor, discovery.id, cursor, None)
            .unwrap();
        assert!(page.packages.items.len() <= 64);
        for p in &page.packages.items {
            assert_eq!(p.files.len(), 2);
            assert!(p.files.iter().any(|f| f.name.ends_with("tracks/audio.bin")));
        }
        count += page.packages.items.len();
        assert_eq!(page.unassigned_files.items, ["Albums/readme.txt"]);
        let Some(next) = page.packages.next_cursor else {
            break;
        };
        cursor = Some(next.parse().unwrap());
    }
    assert_eq!(count, 130);
}

#[test]
fn same_user_parallel_tracks_publish_without_losing_capture_outputs() {
    let (_root, store, actor, service, collection) = setup();
    let imported = derivative_import(&service, &actor, collection.id);
    let service = Arc::new(
        service.with_audio_converter(Arc::new(ConcurrentDerivativeEncoder(
            std::sync::Barrier::new(2),
        ))),
    );
    let jobs: [JobId; 2] = [1, 2].map(|position| {
        service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, position),
                &command(),
            )
            .unwrap()
    });
    thread::scope(|scope| {
        for _ in 0..2 {
            let service = &service;
            scope.spawn(move || service.run_next_job("parallel-tracks").unwrap());
        }
    });
    for job in jobs {
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    }
    let capture = store.capture(imported.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 3);
    store.reindex().unwrap();
    assert_eq!(
        store
            .capture(imported.capture_id)
            .unwrap()
            .representations
            .len(),
        3
    );
}

#[test]
fn automatic_game_scan_recovers_later_pages_and_retains_direct_owners_and_manual_fields() {
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let (root, store, actor, base, _) = setup_with_clock(Some(clock.clone()));
    let collection = base
        .create_collection(
            &AuthenticatedPrincipal {
                principal: actor.clone(),
                credential_kind: CredentialKind::TestLocal,
                authenticated_at: clock.now(),
            },
            CreateCollectionCommand {
                name: "Automatic games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let configure = |store: Arc<Store>| {
        let provider = Arc::new(
            LocalDatProvider::new(Default::default())
                .unwrap()
                .with_uploads(store.clone()),
        );
        CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            .with_catalog_uploads(store)
            .with_catalog_inspection(Arc::new(collector_providers::StandardCatalogInspector))
            .with_streaming_provider(ModuleId(LOCAL_DAT_PROVIDER_ID.into()), provider.clone())
            .unwrap()
            .with_catalog_parser(ModuleId(LOCAL_DAT_PROVIDER_ID.into()), provider)
            .unwrap()
    };
    let service = configure(store.clone());
    let rom = b"abc";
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
                        package_name: "disc.bin".into(),
                    },
                    files: vec![UploadFile {
                        visibility: Default::default(),
                        name: "disc.bin".into(),
                        bytes: ByteLength(3),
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
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import = accepted.imports[0].import_id;
    service
        .stage_provisional_import_chunk(&actor, import, 0, 0, rom)
        .unwrap();
    provider_drain(&service);
    let game = service
        .ingest_detail(&actor, import)
        .unwrap()
        .summary
        .target_item_id
        .unwrap();
    assert_eq!(
        service
            .metadata_review(&actor, game)
            .unwrap()
            .display
            .title
            .source,
        MetadataValueSource::Provisional
    );
    for number in 1..=101 {
        let mut empty = item(collection.id);
        empty.id = ItemId(uuid::Uuid::from_u128(number));
        empty.domain = ModuleData {
            module: ModuleId("org.junk.games".into()),
            schema_version: 1,
            payload: RawJson::from_value(serde_json::json!({})),
        };
        Catalog::save(&*store, empty, Revision(0)).unwrap();
    }
    let dat = |version: &str| {
        format!(r#"<datafile><header><name>Game Boy</name><author>No-Intro</author><version>{version}</version></header><game name="Known game"><rom name="game.gb" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/></game></datafile>"#).into_bytes()
    };
    let preview = service
        .inspect_catalog_batch(
            &actor,
            collection.id,
            vec![("fixture.dat".into(), dat("1"))],
        )
        .unwrap();
    let upload = preview.entries[0].upload.clone().unwrap();
    let job = service
        .import_uploaded_catalog(&actor, collection.id, upload, &command())
        .unwrap();
    provider_drain(&service);
    let activation = service
        .activate_catalog_snapshot(&actor, collection.id, SnapshotId(job.0), &command())
        .unwrap();
    let parent = activation.identification_job_id.unwrap();
    assert!(service.run_next_job("first-page").unwrap());
    let record = store.job_record(parent, actor.user_id).unwrap();
    assert_eq!(record.state, JobState::Queued);
    assert!(record.result.unwrap().get("cursor").is_some());
    drop(service);
    drop(base);
    drop(store);
    clock.advance(60);
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock.clone(),
        )
        .unwrap(),
    );
    let service = configure(store.clone());
    assert!(service.run_next_job("later-page").unwrap());
    let direct_context = command();
    let direct = service
        .identify_game_entry(&actor, game, &direct_context)
        .unwrap();
    assert_eq!(direct.len(), 1);
    let created = service.job(&actor, direct[0]).unwrap().created_at;
    clock.advance(60);
    assert_eq!(
        service
            .identify_game_entry(&actor, game, &direct_context)
            .unwrap(),
        direct
    );
    assert_eq!(service.job(&actor, direct[0]).unwrap().created_at, created);
    service.cancel_job(&actor, parent, &command()).unwrap();
    assert_ne!(
        service.job(&actor, direct[0]).unwrap().state,
        JobState::Cancelled
    );
    let review = service.metadata_review(&actor, game).unwrap();
    service
        .update_metadata_authority(
            &actor,
            game,
            UpdateMetadataAuthorityCommand {
                expected_revision: review.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "My deliberate title".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, direct[0]).unwrap().state,
        JobState::Completed
    );
    let review = service.metadata_review(&actor, game).unwrap();
    assert_eq!(review.display.title.value, "My deliberate title");
    // A game is identified against game catalogs and has a system to choose;
    // its soundtrack downloads are the plain files.
    assert!(review.catalog_identification && !review.recognized_systems.is_empty());
    assert!(
        !service
            .item_presented(&actor, game)
            .unwrap()
            .album_downloads
    );
    // Overrides carry the module's own schema version, and every source the
    // page may name has a label.
    assert_eq!(review.domain_schema_version, Some(1));
    assert!(review.candidates.iter().all(|candidate| {
        review
            .provider_labels
            .contains_key(&candidate.identity.provider.0)
    }));
    assert_eq!(
        review.display.domain_fields["platform"].value,
        "Nintendo - Game Boy"
    );
    assert!(matches!(
        review.identification.unwrap().status,
        collector_modules::games::GameDetectionStatus::Recognized
    ));
    let preview = service
        .inspect_catalog_batch(
            &actor,
            collection.id,
            vec![("replacement.dat".into(), dat("2"))],
        )
        .unwrap();
    let replacement = service
        .import_uploaded_catalog(
            &actor,
            collection.id,
            preview.entries[0].upload.clone().unwrap(),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let activation = service
        .activate_catalog_snapshot(&actor, collection.id, SnapshotId(replacement.0), &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service
            .job(&actor, activation.identification_job_id.unwrap())
            .unwrap()
            .state,
        JobState::Completed
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_review(&actor, game)
            .unwrap()
            .display
            .title
            .value,
        "My deliberate title"
    );
    assert_eq!(
        store.active_game_snapshots(collection.id).unwrap(),
        vec![SnapshotId(replacement.0)]
    );

    // A source mutation cannot publish a successful identity even if its recorded fingerprint is unchanged.
    let next = service
        .identify_game_entry(&actor, game, &command())
        .unwrap()[0];
    let current = store.item(game).unwrap();
    let capture = &current.captures[0];
    let representation = &capture.representations[0];
    let collection_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join(format!("captures/{}", capture.id)).exists())
        .unwrap();
    let payload = collection_path.join(format!(
        "captures/{}/payload/{}/disc.bin",
        capture.id, representation.id
    ));
    std::fs::write(&payload, b"xyz").unwrap();
    provider_drain(&service);
    assert_eq!(service.job(&actor, next).unwrap().state, JobState::Failed);
    std::fs::write(&payload, rom).unwrap();
    let curator_id = store
        .create_user("game-curator", "a long curator password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, curator_id, Role::Curator).unwrap();
    let curator = Principal {
        user_id: curator_id,
        administrator: false,
        device_id: None,
    };
    let denied = service
        .identify_game_entry(&curator, game, &command())
        .unwrap()[0];
    Catalog::grant(&*store, collection.id, curator_id, Role::Viewer).unwrap();
    provider_drain(&service);
    assert_eq!(
        store.job_record(denied, curator_id).unwrap().state,
        JobState::Failed
    );
    let preview = service
        .inspect_catalog_batch(&actor, collection.id, vec![("third.dat".into(), dat("3"))])
        .unwrap();
    let third = service
        .import_uploaded_catalog(
            &actor,
            collection.id,
            preview.entries[0].upload.clone().unwrap(),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let stale = service
        .identify_game_entry(&actor, game, &command())
        .unwrap()[0];
    service
        .activate_catalog_snapshot(&actor, collection.id, SnapshotId(third.0), &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(service.job(&actor, stale).unwrap().state, JobState::Failed);
    let last_owner = service
        .identify_game_entry(&actor, game, &command())
        .unwrap()[0];
    service.cancel_job(&actor, last_owner, &command()).unwrap();
    assert_eq!(
        service.job(&actor, last_owner).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        service
            .metadata_review(&actor, game)
            .unwrap()
            .display
            .title
            .value,
        "My deliberate title"
    );
}

#[test]
fn concurrent_cover_creation_converges_across_curators_and_metadata_selection() {
    let image = review_cover_image();
    let fixture =
        cover_art_review_fixture(vec![("200 OK\r\nContent-Type: image/png", image.clone())]);
    let second_user = fixture
        .store
        .create_user("cover-review-curator", "a long test password", false)
        .unwrap();
    Catalog::grant(
        &*fixture.store,
        fixture.collection.id,
        second_user,
        Role::Curator,
    )
    .unwrap();
    let second = Principal {
        user_id: second_user,
        administrator: false,
        device_id: None,
    };
    let people = [&fixture.actor, &second];
    fixture.clock.advance(60);
    let before = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap();
    let jobs: Vec<_> = people
        .iter()
        .map(|who| {
            fixture
                .service
                .resolve_metadata(
                    who,
                    fixture.item.id,
                    fixture.image_command.clone(),
                    &command(),
                )
                .unwrap()
        })
        .collect();
    // Both requester Jobs wait on this one acquisition. Then both processing
    // slots materialize the same cover concurrently, using one process identity.
    assert!(
        fixture
            .service
            .run_next_job("shared-cover-download")
            .unwrap()
    );
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    fixture
                        .service
                        .run_next_job("shared-cover-workers")
                        .unwrap()
                })
            })
            .collect();
        for thread in threads {
            assert!(thread.join().unwrap());
        }
    });
    provider_drain(&fixture.service);
    for (who, job) in people.into_iter().zip(jobs) {
        let view = fixture.service.job(who, job).unwrap();
        assert_eq!(view.state, JobState::Completed, "{:?}", view.error);
    }
    let assets = fixture
        .store
        .asset_states_for_item(fixture.item.id)
        .unwrap();
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].revision, Revision(1));
    assert_eq!(
        resource_bytes(
            fixture
                .service
                .asset_resource(
                    &fixture.actor,
                    fixture.collection.id,
                    assets[0].asset.id,
                    false,
                    None
                )
                .unwrap()
        ),
        image
    );
    let after = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap();
    assert_eq!(
        after.revision,
        Revision(before.revision.0 + 1),
        "equal selections commit one authority change"
    );
    assert_eq!(after.authority.artwork_choice, Some(assets[0].asset.id));
    assert_eq!(after.display.title.value, fixture.item.title);
    assert_eq!(fixture.artwork.requests.lock().unwrap().len(), 1);
    fixture.store.reindex().unwrap();
    assert_eq!(
        fixture
            .service
            .metadata_view(&fixture.actor, fixture.item.id)
            .unwrap()
            .authority
            .artwork_choice,
        after.authority.artwork_choice
    );
}

#[test]
fn digital_purchases_preserve_native_originals_and_play_without_encoders() {
    let (root, store, actor, service, collection) = setup();
    let flac = include_bytes!("../fixtures/digital-audio/01.flac").as_slice();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let receipt = b"private order 1234".as_slice();
    let package = IngestPackageSelection {
        album_tracks: Some(reviewed_test_tracks(&["01.flac", "02.mp3"])),
        purchase: Some(DigitalPurchase {
            store: Some("Fixture store".into()),
            order_reference: Some("private order".into()),
            ..Default::default()
        }),
        source: ImportSourceSummary {
            kind: ImportSourceKind::Browser,
            label: None,
            package_name: "Purchase".into(),
        },
        anchor_file_index: None,
        files: [
            ("01.flac", flac, Visibility::Shared),
            ("02.mp3", mp3, Visibility::Shared),
            ("receipt.txt", receipt, Visibility::Curators),
        ]
        .into_iter()
        .map(|(name, data, visibility)| UploadFile {
            name: name.into(),
            bytes: ByteLength(data.len() as u64),
            sha256: None,
            visibility: Some(visibility),
        })
        .collect(),
    };
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![package],
            },
        )
        .unwrap();
    assert!(plan.packages[0].analysis_available);
    assert!(!plan.packages[0].preparation_available);
    let key = command();
    let submitted = StartIngestCommand {
        purchase: None,
        clean_reimport: None,
        plan,
        analysis: collector_app::IngestAnalysisPolicy::Automatic,
        enrichment: IngestEnrichmentPolicy::Automatic,
        prepare_music: false,
        audio_preparation: None,
        destination: None,
    };
    let accepted = service
        .start_ingest(&actor, submitted.clone(), &key)
        .unwrap();
    let id = accepted.imports[0].import_id;
    for (index, data) in [flac, mp3, receipt].into_iter().enumerate() {
        service
            .stage_provisional_import_chunk(&actor, id, index, 0, data)
            .unwrap();
    }
    provider_drain(&service);
    service.resume_guided_ingests().unwrap();
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    // No MusicBrainz lookup is set up here: the finished import says the
    // lookup was skipped and why, instead of waiting forever.
    let lookup = detail
        .steps
        .iter()
        .find(|step| step.step == "metadata")
        .unwrap();
    assert_eq!(lookup.state, collector_app::IngestStepState::Skipped);
    assert!(lookup.message.is_some() && !lookup.retryable && !lookup.skippable);
    let item = detail.summary.target_item_id.unwrap();
    let raw = store.item(item).unwrap();
    assert!(raw.specimens.is_empty());
    let capture = &raw.captures[0];
    assert_eq!(
        capture.purchase.as_ref().unwrap().store.as_deref(),
        Some("Fixture store")
    );
    assert_eq!(capture.representations.len(), 1);
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap()
        .into_iter()
        .filter(|row| row.primary_playback())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2, "{detail:?}");
    assert!(rows.iter().all(|r| r.profile.is_none() && !r.can_prepare));
    assert_eq!(rows[0].sample_rate(), 96_000);
    assert_eq!(rows[0].frame_count.0, 24_000);
    assert_eq!(rows[0].title, "FLAC original");
    assert_eq!(rows[1].title, "MP3 original");
    let album = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(album.tracks.len(), 2);
    for (index, data) in [flac, mp3].into_iter().enumerate() {
        let mut resource = service
            .representation(&actor, item, capture.representations[0].id, index)
            .unwrap();
        let mut bytes = Vec::new();
        resource.reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, data);
    }
    assert_eq!(
        service.item_presented(&actor, item).unwrap().title,
        "Purchased album"
    );
    let search = service
        .music_search(
            &actor,
            collection.id,
            collector_app::MusicSearchQuery {
                search: Some("MP3 original".into()),
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert_eq!(search.items.len(), 1);
    assert_eq!(search.items[0].sources.len(), 1);
    let viewer_id = store
        .create_user("purchase-viewer", "long purchase viewer password", false)
        .unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let presented = serde_json::to_value(service.item_presented(&viewer, item).unwrap()).unwrap();
    assert!(!presented.to_string().contains("private order"));
    assert!(!presented.to_string().contains("receipt.txt"));
    assert!(matches!(
        service.representation(&viewer, item, capture.representations[0].id, 2),
        Err(Error::Forbidden)
    ));
    assert_eq!(
        service
            .start_ingest(&actor, submitted, &key)
            .unwrap()
            .imports[0]
            .import_id,
        id
    );

    // Album ordering and printed numbers are editable; saved targets retain the
    // immutable source positions even when the album order changes.
    use collector_app::{
        CollectionListChange, CollectionListPort, CreateCollectionList, UpdateCollectionList,
    };
    let source = capture.representations[0].id;
    let mut list = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Purchased playlist".into(),
            },
            &command(),
        )
        .unwrap();
    for _ in 0..2 {
        list = service
            .update_collection_list(
                &actor,
                collection.id,
                list.id,
                UpdateCollectionList {
                    expected_revision: list.revision,
                    change: CollectionListChange::Append {
                        item_id: item,
                        source_representation_id: None,
                        track_position: None,
                    },
                },
                &command(),
            )
            .unwrap();
    }
    let targets = store.collection_list(list.id).unwrap().entries;
    assert_eq!(targets.len(), 4);
    let review = service.metadata_review(&actor, item).unwrap();
    service.update_metadata_authority(&actor,item,UpdateMetadataAuthorityCommand {
        expected_revision:review.revision,
        change:MetadataAuthorityChange::SetDomainOverrides { overrides:ModuleData {
            module:ModuleId("org.junk.music".into()),schema_version:1,
            payload:RawJson::from_value(serde_json::json!({"artist":"My artist","track_overrides":[
                {"source_representation_id":source,"track_position":1,"album_selected":true,"title":"私のタイトル","disc_position":2,"display_position":9},
                {"source_representation_id":source,"track_position":2,"album_selected":true,"title":null,"disc_position":1,"display_position":1}
            ]}))
        }}
    },&command()).unwrap();
    assert_eq!(
        service
            .album_playback_snapshot(&actor, item, None)
            .unwrap()
            .tracks[0]
            .track_position,
        2
    );
    assert_eq!(
        serde_json::to_value(store.collection_list(list.id).unwrap().entries).unwrap(),
        serde_json::to_value(&targets).unwrap()
    );
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .find(|row| row.track_position == 1)
            .unwrap()
            .title,
        "私のタイトル"
    );
    assert!(matches!(
        service.update_digital_purchase(
            &viewer,
            item,
            capture.id,
            collector_app::UpdateDigitalPurchase {
                expected_revision: capture.revision,
                purchase: None
            },
            &command()
        ),
        Err(Error::Forbidden)
    ));
    // The ordinary stopped-server backup includes portable private purchase and
    // visibility facts, metadata authority, playlists and original bytes.
    let config = root.path().join("collector.toml");
    std::fs::write(
        &config,
        format!(
            "archive = {:?}\nstate = {:?}\n",
            root.path().join("archive"),
            root.path().join("state")
        ),
    )
    .unwrap();
    let backup = root.path().join("digital-backup");
    store.backup(&backup, &config).unwrap();
    drop(service);
    drop(store);
    for scope in [
        collector_app::RestoreScope::Full,
        collector_app::RestoreScope::ArchiveOnly,
    ] {
        let restore = root
            .path()
            .join(if matches!(scope, collector_app::RestoreScope::Full) {
                "full-digital"
            } else {
                "archive-digital"
            });
        std::fs::create_dir(&restore).unwrap();
        let archive = restore.join("archive");
        let state = restore.join("state");
        collector_store::restore_backup(
            &backup,
            &archive,
            &state,
            &restore.join("collector.toml"),
            format!("archive = {archive:?}\nstate = {state:?}\n").as_bytes(),
            scope,
        )
        .unwrap();
        let rebuilt = Arc::new(Store::open(archive, state).unwrap());
        let recovered = CollectionService::new(rebuilt.clone(), Arc::new(Registry::builtins()));
        let restored_actor = if scope == collector_app::RestoreScope::ArchiveOnly {
            let user_id = rebuilt
                .create_user("restored-owner", "long restored purchase password", true)
                .unwrap();
            collector_app::LocalOwnershipRecoveryService::new(rebuilt.clone())
                .recover_owner(collection.id, "restored-owner")
                .unwrap();
            Principal {
                user_id,
                administrator: true,
                device_id: None,
            }
        } else {
            actor.clone()
        };
        let retained = rebuilt.item(item).unwrap();
        assert_eq!(
            serde_json::to_value(&retained.captures[0].purchase).unwrap(),
            serde_json::to_value(&capture.purchase).unwrap()
        );
        assert_eq!(
            retained.captures[0].representations[0].files[2].visibility,
            Visibility::Curators
        );
        assert_eq!(
            serde_json::to_value(rebuilt.collection_list(list.id).unwrap().entries).unwrap(),
            serde_json::to_value(&targets).unwrap()
        );
        assert_eq!(
            recovered
                .recorded_music_track_availability(&restored_actor, item)
                .unwrap()
                .iter()
                .find(|r| r.track_position == 1)
                .unwrap()
                .title,
            "私のタイトル"
        );
        let mut bytes = Vec::new();
        recovered
            .representation(&restored_actor, item, source, 0)
            .unwrap()
            .reader
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, flac);
    }
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    store.reindex().unwrap();
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .filter(|row| row.primary_playback())
            .count(),
        2
    );
    assert_eq!(
        service
            .music_search(
                &actor,
                collection.id,
                collector_app::MusicSearchQuery {
                    search: Some("MP3 original".into()),
                    cursor: None,
                    limit: None
                }
            )
            .unwrap()
            .items
            .len(),
        1
    );
    drop(service);
    drop(store);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    assert_eq!(
        service
            .album_playback_snapshot(&actor, item, None)
            .unwrap()
            .tracks
            .len(),
        2
    );
}

#[test]
fn same_codec_alternates_require_selection_without_retargeting_tracks() {
    let (_root, store, actor, service, collection) = setup();
    let detail = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01.flac", "alternate.flac", "booklet.pdf"],
        &[
            include_bytes!("../fixtures/digital-audio/01.flac"),
            include_bytes!("../fixtures/digital-audio/01.flac"),
            b"original companion",
        ],
    );
    let item = detail.summary.target_item_id.unwrap();
    let raw = store.item(item).unwrap();
    let source = raw.captures[0].representations[0].id;
    assert_eq!(
        raw.captures[0].representations[0].files[2].visibility,
        Visibility::Curators
    );
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap();
    assert_eq!(rows.iter().filter(|row| row.primary_playback()).count(), 2);
    assert!(
        rows.iter()
            .all(|row| row.album_selection == collector_app::MusicAlbumSelection::NeedsReview)
    );
    assert!(matches!(
        service.item_presented(&actor, item).unwrap().album_playback,
        Some(collector_app::AlbumPlaybackReadiness::NeedsAttention { .. })
    ));
    assert!(service.album_playback_snapshot(&actor, item, None).is_err());
    // Once the tracks are read, Review says the same thing, with a way out.
    while service.rebuild_next_library_entry().unwrap() {}
    let blocked = service
        .metadata_review(&actor, item)
        .unwrap()
        .review_reasons
        .into_iter()
        .find(|reason| reason.code == collector_app::review_reasons::ALBUM_PLAYBACK)
        .expect("blocked playback is a reason");
    assert_eq!(blocked.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(
        blocked.ways_out[0].action,
        collector_modules::review::actions::EDIT_TRACKS
    );
    assert_views_agree(&service, &actor, collection.id, item);
    let review = service.metadata_review(&actor, item).unwrap();
    service.update_metadata_authority(&actor,item,UpdateMetadataAuthorityCommand {
        expected_revision:review.revision,change:MetadataAuthorityChange::SetDomainOverrides {overrides:ModuleData {
            module:ModuleId("org.junk.music".into()),schema_version:1,payload:RawJson::from_value(serde_json::json!({"track_overrides":[
                {"source_representation_id":source,"track_position":1,"title":null,"disc_position":null,"display_position":null,"album_selected":true},
                {"source_representation_id":source,"track_position":2,"title":null,"disc_position":null,"display_position":null,"album_selected":false}
            ]}))
        }}
    },&command()).unwrap();
    assert_eq!(
        service.item_presented(&actor, item).unwrap().album_playback,
        Some(collector_app::AlbumPlaybackReadiness::Ready)
    );
    while service.rebuild_next_library_entry().unwrap() {}
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_app::review_reasons::ALBUM_PLAYBACK
        )
        .is_none(),
        "choosing what plays clears it"
    );
    assert_eq!(
        service
            .album_playback_snapshot(&actor, item, None)
            .unwrap()
            .tracks
            .len(),
        1
    );
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .filter(|row| row.primary_playback())
            .count(),
        2
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .album_playback_snapshot(&actor, item, None)
            .unwrap()
            .tracks[0]
            .track_position,
        1
    );
}
#[test]
fn an_album_plays_only_the_copy_it_uses_when_it_holds_two() {
    let (_root, store, actor, service, collection) = setup();
    let admit = || {
        admit_digital_test_package(
            &service,
            &actor,
            collection.id,
            &["01.flac"],
            &[include_bytes!("../fixtures/digital-audio/01.flac")],
        )
    };
    let kept = admit().summary.target_item_id.unwrap();
    let other = admit().summary.target_item_id.unwrap();
    // Move the second purchase onto the first entry, as combining two
    // entries for the same album does.
    let mut capture = store.item(other).unwrap().captures[0].clone();
    let revision = capture.revision;
    capture.association.item_id = Some(kept);
    Catalog::save_capture(store.as_ref(), capture.clone(), revision).unwrap();
    let raw = store.item(kept).unwrap();
    assert_eq!(raw.captures.len(), 2);
    let unused = capture.representations[0].id;
    let used = raw
        .captures
        .iter()
        .flat_map(|capture| &capture.representations)
        .find(|representation| representation.id != unused && representation.source.is_none())
        .unwrap()
        .id;
    // Both copies count toward the album, so it can't tell which disc each is.
    assert!(service.album_playback_snapshot(&actor, kept, None).is_err());

    let review = service.metadata_review(&actor, kept).unwrap();
    service.update_metadata_authority(&actor,kept,UpdateMetadataAuthorityCommand {
        expected_revision:review.revision,change:MetadataAuthorityChange::SetDomainOverrides {overrides:ModuleData {
            module:ModuleId("org.junk.music".into()),schema_version:1,payload:RawJson::from_value(serde_json::json!({"track_overrides":[
                {"source_representation_id":unused,"track_position":1,"title":null,"disc_position":null,"display_position":null,"album_selected":false}
            ]}))
        }}
    },&command()).unwrap();
    let album = service.album_playback_snapshot(&actor, kept, None).unwrap();
    assert_eq!(
        album
            .tracks
            .iter()
            .map(|track| track.source_representation_id)
            .collect::<Vec<_>>(),
        vec![used]
    );
    assert_eq!(
        service.item_presented(&actor, kept).unwrap().album_playback,
        Some(collector_app::AlbumPlaybackReadiness::Ready)
    );
    // The copy left out still plays on its own.
    assert_eq!(
        service
            .album_playback_snapshot(&actor, kept, Some(unused))
            .unwrap()
            .tracks
            .len(),
        1
    );
}

#[test]
fn deleting_a_combined_album_deletes_the_entries_merged_into_it() {
    let (root, store, actor, service, collection) = setup();
    let (album, merged, other) = (
        admit_one_track(&service, &actor, collection.id),
        admit_one_track(&service, &actor, collection.id),
        admit_one_track(&service, &actor, collection.id),
    );
    combine(&service, &store, &actor, album, merged);
    assert_eq!(store.item(album).unwrap().captures.len(), 2);
    assert_eq!(
        store.item(merged).unwrap().lifecycle.merged_into,
        Some(album)
    );
    // A merged placeholder is deleted through its album, not on its own.
    let placeholder = store.item(merged).unwrap();
    assert!(matches!(
        service.purge_item(&actor, merged, placeholder.revision),
        Err(Error::Invalid(_))
    ));
    remove_and_purge(&service, &store, &actor, album);
    for id in [album, merged] {
        assert!(matches!(store.item(id), Err(Error::NotFound)));
        assert_eq!(
            rows_mentioning(root.path(), &id.to_string()),
            Vec::<String>::new()
        );
        assert_eq!(
            archive_paths_mentioning(root.path(), &id.to_string()),
            Vec::<String>::new()
        );
    }
    assert!(
        !root
            .path()
            .join("archive")
            .read_dir()
            .unwrap()
            .any(|entry| entry.unwrap().file_name() == ".purge")
    );
    drop(service);
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert!(matches!(Catalog::item(&store, album), Err(Error::NotFound)));
    assert_eq!(Catalog::item(&store, other).unwrap().captures.len(), 1);
}

#[test]
fn one_disc_can_be_deleted_from_an_album_with_or_without_its_copy_record() {
    let (root, store, actor, service, collection) = setup();
    let album = admit_one_track(&service, &actor, collection.id);
    let copy = SpecimenId::new();
    let mut with_copy = store.item(album).unwrap();
    let expected = with_copy.revision;
    with_copy.specimens.push(Specimen {
        id: copy,
        label: "CD set".into(),
        condition: Condition::Good,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        components: vec![],
        loans: vec![],
        private_notes: None,
    });
    Catalog::save(store.as_ref(), with_copy, expected).unwrap();
    // Two discs of one physical copy, moved onto the album.
    let discs = [0, 1].map(|_| {
        let source = admit_one_track(&service, &actor, collection.id);
        let mut capture = store.item(source).unwrap().captures[0].clone();
        let revision = capture.revision;
        capture.association.item_id = Some(album);
        capture.association.specimen_id = Some(copy);
        Catalog::save_capture(store.as_ref(), capture.clone(), revision).unwrap();
        // Re-save the entry the disc left, as moving a disc between entries does.
        let left = store.item(source).unwrap();
        let expected = left.revision;
        Catalog::save(store.as_ref(), left, expected).unwrap();
        capture.id
    });
    assert_eq!(store.item(album).unwrap().captures.len(), 3);

    // The copy stays while its other disc stays, even when asked to go.
    let current = store.item(album).unwrap();
    let freed = service
        .purge_item_files(
            &actor,
            album,
            collector_app::PurgeItemFiles {
                expected_revision: current.revision,
                captures: vec![discs[0]],
                remove_copies: true,
            },
        )
        .unwrap();
    assert!(freed.freed_bytes > 0);
    let kept = store.item(album).unwrap();
    assert_eq!(kept.captures.len(), 2);
    assert!(kept.specimens.iter().any(|s| s.id == copy));
    assert_eq!(
        rows_mentioning_outside_lookup_history(root.path(), &discs[0].to_string()),
        Vec::<String>::new()
    );
    assert_eq!(
        archive_paths_mentioning(root.path(), &discs[0].to_string()),
        Vec::<String>::new()
    );

    // Keeping the record: the disc's files go, the copy stays.
    let kept_record = {
        let mut copy_kept = store.item(album).unwrap();
        let expected = copy_kept.revision;
        copy_kept.specimens[0].label = "Given away".into();
        Catalog::save(store.as_ref(), copy_kept, expected).unwrap()
    };
    let _ = kept_record;
    let current = store.item(album).unwrap();
    // Asking to remove the record of the last disc removes it.
    service
        .purge_item_files(
            &actor,
            album,
            collector_app::PurgeItemFiles {
                expected_revision: current.revision,
                captures: vec![discs[1]],
                remove_copies: true,
            },
        )
        .unwrap();
    let kept = store.item(album).unwrap();
    assert_eq!(kept.captures.len(), 1);
    assert!(!kept.specimens.iter().any(|s| s.id == copy));
    assert_eq!(
        rows_mentioning_outside_lookup_history(root.path(), &copy.to_string()),
        Vec::<String>::new()
    );
    assert!(!deletion_saved(&root, album));
    drop(service);
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert_eq!(Catalog::item(&store, album).unwrap().captures.len(), 1);
}

#[test]
fn a_disc_from_a_combined_album_can_be_deleted() {
    let (root, store, actor, service, collection) = setup();
    let (album, merged) = (
        admit_one_track(&service, &actor, collection.id),
        admit_one_track(&service, &actor, collection.id),
    );
    // The disc that came from the merged entry is named in the combine record.
    let disc = store.item(merged).unwrap().captures[0].id;
    let _grouped = combine(&service, &store, &actor, album, merged);
    let current = store.item(album).unwrap();
    service
        .purge_item_files(
            &actor,
            album,
            collector_app::PurgeItemFiles {
                expected_revision: current.revision,
                captures: vec![disc],
                remove_copies: true,
            },
        )
        .unwrap();
    assert_eq!(store.item(album).unwrap().captures.len(), 1);
    assert_eq!(
        archive_paths_mentioning(root.path(), &disc.to_string()),
        Vec::<String>::new()
    );
    drop(service);
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert_eq!(Catalog::item(&store, album).unwrap().captures.len(), 1);
}

#[test]
fn malformed_purchase_audio_never_advertises_ready_playback() {
    let (_root, _store, actor, service, collection) = setup();
    for (name, data) in [
        (
            "mislabelled.mp3",
            include_bytes!("../fixtures/digital-audio/01.flac").as_slice(),
        ),
        (
            "truncated.mp3",
            &include_bytes!("../fixtures/digital-audio/02.mp3")[..2000],
        ),
    ] {
        let detail = admit_digital_test_package(&service, &actor, collection.id, &[name], &[data]);
        assert_eq!(
            detail.import.phase,
            ImportPhase::Published,
            "preservation remains useful: {detail:?}"
        );
        assert_eq!(
            detail.summary.outcome,
            collector_app::IngestStepState::Failed,
            "{detail:?}"
        );
        assert!(detail.summary.target_item_id.is_none_or(|item| {
            service
                .recorded_music_track_availability(&actor, item)
                .unwrap()
                .is_empty()
        }));
        assert!(
            detail
                .steps
                .iter()
                .any(|step| step.state == collector_app::IngestStepState::Failed),
            "{detail:?}"
        );
    }
}

#[test]
fn private_purchase_audio_does_not_publish_its_embedded_tags_or_artwork() {
    let (_root, store, actor, service, collection) = setup();
    let detail = admit_digital_test_package_with_visibility(
        &service,
        &actor,
        collection.id,
        &["hidden.flac"],
        &[include_bytes!("../fixtures/digital-audio/embedded.flac")],
        Some(Visibility::Curators),
    );
    let item = detail.summary.target_item_id.unwrap();
    let shown = service.item_presented(&actor, item).unwrap();
    assert_ne!(shown.title, "Purchased album");
    assert!(shown.primary_artwork.is_none());
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .filter(|row| row.primary_playback())
            .count(),
        1
    );
    let viewer = Principal {
        user_id: store
            .create_user("private-audio-viewer", "long private audio password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    store
        .grant(collection.id, viewer.user_id, Role::Viewer)
        .unwrap();
    assert!(
        service
            .recorded_music_track_availability(&viewer, item)
            .unwrap()
            .is_empty()
    );
    let raw = store.item(item).unwrap();
    assert_eq!(
        raw.captures[0].representations[0].files[0].visibility,
        Visibility::Curators
    );
}

#[test]
fn mp3_single_and_multidisc_purchase_have_distinct_items_and_native_order() {
    let (_root, store, actor, service, collection) = setup();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let single =
        admit_digital_test_package(&service, &actor, collection.id, &["single.mp3"], &[mp3]);
    let album = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["Disc 2/01.flac", "Disc 1/02.mp3"],
        &[
            include_bytes!("../fixtures/digital-audio/disc-two.flac"),
            mp3,
        ],
    );
    let single = single.summary.target_item_id.unwrap();
    let album = album.summary.target_item_id.unwrap();
    assert_ne!(single, album);
    assert!(store.item(single).unwrap().specimens.is_empty());
    assert!(store.item(album).unwrap().specimens.is_empty());
    assert_eq!(
        service
            .album_playback_snapshot(&actor, single, None)
            .unwrap()
            .tracks
            .len(),
        1
    );
    let tracks = service
        .album_playback_snapshot(&actor, album, None)
        .unwrap()
        .tracks;
    assert_eq!(
        tracks
            .iter()
            .map(|r| (r.track_position, r.disc_position, r.sample_rate()))
            .collect::<Vec<_>>(),
        vec![(2, Some(1), 44100), (1, Some(2), 96000)]
    );
    assert_eq!(
        store.item(album).unwrap().captures[0]
            .association
            .specimen_id,
        None
    );
}

#[test]
fn backup_reminder_records_validated_completion_preserves_failures_and_reads_bounded_history() {
    use collector_app::{BackupReminderSettings, BackupReminderStatus};
    let clock = Arc::new(TestClock::new(1800000000));
    let (root, store, actor, service, _collection) = setup_with_clock(Some(clock.clone()));
    let service = service.with_backup_history(store.clone());
    let settings = BackupReminderSettings {
        after_days: 30,
        externally_managed: false,
        external_completed_at: None,
        external_failed_at: None,
    };
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Unknown
    );
    let config = root.path().join("collector.toml");
    std::fs::write(&config, b"# test configuration").unwrap();
    let backup = root.path().join("backup");
    store.backup(&backup, &config).unwrap();
    collector_store::validate_backup(&backup).unwrap();
    let completed = service.backup_reminder(&actor, &settings).unwrap();
    assert_eq!(completed.status, BackupReminderStatus::Recent);
    clock.advance(31 * 86400);
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Due
    );
    assert!(store.backup(&backup, &config).is_err()); // Existing destination is never overwritten.
    let failed = service.backup_reminder(&actor, &settings).unwrap();
    assert_eq!(failed.status, BackupReminderStatus::Failed);
    assert_eq!(failed.last_completed_at, completed.last_completed_at);
    let receipt = root.path().join("state/backup-history.v1.json");
    let mut history = collector_store::read_backup_history(&root.path().join("state"))
        .unwrap()
        .unwrap();
    history.outcome = collector_app::BackupAttemptOutcome::Started;
    std::fs::write(&receipt, serde_json::to_vec(&history).unwrap()).unwrap();
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Unconfirmed
    );
    std::fs::write(&receipt, b"corrupt").unwrap();
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Unknown
    );
    history.version = 2;
    std::fs::write(&receipt, serde_json::to_vec(&history).unwrap()).unwrap();
    assert!(store.backup(&backup, &config).is_err());
    assert_eq!(
        service
            .backup_reminder(&actor, &settings)
            .unwrap()
            .last_completed_at,
        None
    );
    std::fs::write(&receipt, vec![b' '; 4097]).unwrap();
    assert!(collector_store::read_backup_history(&root.path().join("state")).is_err());
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Unknown
    );
    clock.advance(60);
    store
        .backup(&root.path().join("recovered-backup"), &config)
        .unwrap();
    assert_eq!(
        service.backup_reminder(&actor, &settings).unwrap().status,
        BackupReminderStatus::Recent
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&receipt).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn album_playback_uses_available_discs_while_release_media_remain_missing() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    automatic_group_metadata(&service, &actor, &items[0], &release);
    let viewer_id = store
        .create_user("album-status-viewer", "another long test password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    let viewer_view = service.item_presented(&viewer, items[0].id).unwrap();
    assert!(viewer_view.domain.payload.is_none());
    assert_eq!(
        viewer_view.album_playback,
        service
            .item_presented(&actor, items[0].id)
            .unwrap()
            .album_playback
    );
    // A provider-listed absent disc remains visible in coverage, but does not
    // block selecting the available tracks. Their originals play through live
    // conversion, so no saved copy is needed for playback.
    assert_eq!(
        service
            .music_album_coverage(&actor, items[0].id)
            .unwrap()
            .media
            .len(),
        2
    );
    let view = service.item_presented(&actor, items[0].id).unwrap();
    assert!(matches!(
        view.album_playback,
        Some(collector_app::AlbumPlaybackReadiness::Ready)
    ));
    let snapshot = service
        .album_playback_snapshot(&actor, items[0].id, None)
        .unwrap();
    assert_eq!(snapshot.tracks.len(), 2);
}

#[test]
fn cd_album_plays_from_originals_and_stays_ready_with_opus_only_tracks() {
    let (_root, store, actor, service, collection) = setup();
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(album.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let attention_query = BrowseQuery {
        collection_id: Some(collection.id),
        ..Default::default()
    };
    let row_ready = |service: &CollectionService| {
        matches!(
            service
                .library_entries(&actor, attention_query.clone())
                .unwrap()
                .items
                .iter()
                .find(|entry| entry.id == album.id)
                .unwrap()
                .album_playback,
            Some(collector_app::AlbumPlaybackReadiness::Ready)
        )
    };
    rebuild_library_summaries(&service);
    // The CD originals play through live conversion before any saved copy
    // exists, so the album's row is ready and not missing from Playable.
    assert!(row_ready(&service));
    assert!(
        service
            .library_entries(
                &actor,
                BrowseQuery {
                    filter: BrowseFilter::FilesAttached,
                    ..attention_query.clone()
                }
            )
            .unwrap()
            .items
            .iter()
            .any(|entry| entry.id == album.id)
    );
    assert!(
        service
            .library_entries(
                &actor,
                BrowseQuery {
                    filter: BrowseFilter::Playable,
                    ..attention_query.clone()
                }
            )
            .unwrap()
            .items
            .iter()
            .any(|entry| entry.id == album.id)
    );
    for position in 1..=2 {
        let mut request = derivative_command(&imported, position);
        request.profile = ConversionProfile::Opus {
            bitrate_kbps: if position == 1 { 128 } else { 192 },
        };
        let job = service
            .prepare_music_derivative(&actor, imported.capture_id, request, &command())
            .unwrap();
        while service.run_next_job("album-opus-readiness").unwrap() {}
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
        let ready = true;
        assert_eq!(
            matches!(
                service
                    .item_presented(&actor, album.id)
                    .unwrap()
                    .album_playback,
                Some(collector_app::AlbumPlaybackReadiness::Ready)
            ),
            ready
        );
        rebuild_library_summaries(&service);
        assert!(
            service
                .library_entries(
                    &actor,
                    BrowseQuery {
                        filter: BrowseFilter::Playable,
                        ..attention_query.clone()
                    }
                )
                .unwrap()
                .items
                .iter()
                .any(|entry| entry.id == album.id)
        );
        assert_eq!(row_ready(&service), ready);
    }
    let snapshot = service
        .album_playback_snapshot(&actor, album.id, None)
        .unwrap();
    let live_rows = service.music_track_availability(&actor, album.id).unwrap();
    let recorded_rows = service
        .recorded_music_track_availability(&actor, album.id)
        .unwrap();
    assert_eq!(snapshot.tracks.len(), 2);
    for target in &snapshot.tracks {
        let live = live_rows
            .iter()
            .find(|row| {
                row.source_representation_id == target.source_representation_id
                    && row.track_position == target.track_position
                    && matches!(
                        row.state,
                        collector_app::MusicTrackAvailabilityState::Available { .. }
                    )
            })
            .unwrap();
        assert!(matches!(live.profile, Some(ConversionProfile::Opus { .. })));
        let recorded = recorded_rows
            .iter()
            .find(|row| {
                row.source_representation_id == live.source_representation_id
                    && row.track_position == live.track_position
                    && row.profile == live.profile
            })
            .unwrap();
        assert_eq!(recorded.start_frame, live.start_frame);
        assert_eq!(recorded.frame_count, live.frame_count);
        assert_eq!(
            serde_json::to_value(&recorded.state).unwrap(),
            serde_json::to_value(&live.state).unwrap()
        );
    }
    store.reindex().unwrap();
    rebuild_library_summaries(&service);
    assert_eq!(
        service
            .item_presented(&actor, album.id)
            .unwrap()
            .album_playback,
        Some(collector_app::AlbumPlaybackReadiness::Ready)
    );
    assert!(row_ready(&service));
}

#[test]
fn album_edition_fit_reassesses_incremental_discs_and_preserves_manual_choice() {
    let (_root, store, actor, service, collection) = setup();
    let (items, mut limited) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7]);
    limited.release_id = "00000000-0000-4000-8000-000000000000".into();
    limited.disambiguation = Some("Limited edition".into());
    let mut normal = limited.clone();
    normal.release_id = "11111111-1111-4111-8111-111111111111".into();
    normal.media.truncate(2);
    normal.disc_ids = normal
        .media
        .iter()
        .flat_map(|m| m.disc_ids.clone())
        .collect();
    normal.disambiguation = None;
    let mut single = normal.clone();
    single.release_id = "22222222-2222-4222-8222-222222222222".into();
    single.media.truncate(1);
    single.disc_ids = single.media[0].disc_ids.clone();
    let choices = automatic_group_metadata_options(
        &service,
        &actor,
        &items[0],
        &[limited.clone(), normal.clone(), single],
    );
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .candidate,
        Some(choices[2].clone())
    );
    let attach = |index: usize| {
        let mut capture = Catalog::capture(&*store, items[index].captures[0].id).unwrap();
        let revision = capture.revision;
        capture.association.item_id = Some(items[0].id);
        Catalog::save_capture(&*store, capture, revision).unwrap();
    };
    attach(1);
    // Immediate reads use the new source set before the maintenance sweep runs.
    let view = service.metadata_view(&actor, items[0].id).unwrap();
    assert_eq!(view.display.candidate, Some(choices[1].clone()));
    // Maintenance must not invalidate the frozen inputs of admitted work.
    let before = store
        .metadata_authority(collection.id, items[0].id)
        .unwrap()
        .unwrap();
    let job = store
        .enqueue_job(JobSpec {
            id: JobId::new(),
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(items[0].id),
            kind: "maintenance-fence-fixture".into(),
            phase: "queued".into(),
            total_units: 0,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    service.reconcile_music_metadata().unwrap();
    assert_eq!(
        store
            .metadata_authority(collection.id, items[0].id)
            .unwrap()
            .unwrap()
            .revision,
        before.revision
    );
    let mut denied = before.clone();
    denied.revision = Revision(before.revision.0 + 1);
    assert!(matches!(
        store.publish_metadata_maintenance(UserId::new(), denied),
        Err(Error::Forbidden)
    ));
    service.cancel_job(&actor, job, &command()).unwrap();
    // A later per-disc response may omit the normal edition. It must not erase
    // that still-compatible strong match learned during the first lookup.
    let limited_candidate = store
        .metadata_candidates(collection.id, items[0].id)
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.identity == choices[0])
        .unwrap();
    service
        .refresh_metadata(
            &actor,
            items[0].id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: view.revision,
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![limited_candidate],
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"later disc response"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    let view = service.metadata_view(&actor, items[0].id).unwrap();
    assert!(view.current_candidates.contains(&choices[1]));
    assert_eq!(view.display.candidate, Some(choices[1].clone()));
    assert_eq!(
        service
            .music_album_coverage(&actor, items[0].id)
            .unwrap()
            .media
            .len(),
        2
    );
    service.reconcile_music_metadata().unwrap();
    let revision = store
        .metadata_authority(collection.id, items[0].id)
        .unwrap()
        .unwrap()
        .revision;
    service.reconcile_music_metadata().unwrap();
    assert_eq!(
        store
            .metadata_authority(collection.id, items[0].id)
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .candidate,
        Some(choices[1].clone())
    );
    automatic_group_select(&service, &actor, &items[0], &choices[0]);
    service.reconcile_music_metadata().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .authority
            .selected_candidate,
        Some(choices[0].clone())
    );
    assert_eq!(
        service
            .album_playback_snapshot(&actor, items[0].id, None)
            .unwrap()
            .tracks
            .len(),
        4
    );
    // After returning to automatic matching, the normal edition wins again.
    let view = service.metadata_view(&actor, items[0].id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            items[0].id,
            UpdateMetadataAuthorityCommand {
                expected_revision: view.revision,
                change: MetadataAuthorityChange::ClearSelectedCandidate,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .candidate,
        Some(choices[1].clone())
    );
    attach(2);
    service.reconcile_music_metadata().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .candidate,
        Some(choices[0].clone())
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .candidate,
        Some(choices[0].clone())
    );
}

#[test]
fn equivalent_metadata_versions_consolidate_without_losing_selected_sources_or_artwork() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) = automatic_group_sources(&store, &actor, &service, collection.id, &[5]);
    let choices = automatic_group_metadata_options(&service, &actor, &items[0], &[release]);
    let original = store
        .metadata_candidates(collection.id, items[0].id)
        .unwrap()[0]
        .clone();
    let mut duplicate = original.clone();
    duplicate.identity.provider_record_version = Some("different-response-hash".into());
    let mut reordered = duplicate.clone();
    reordered.identity.provider_record_version = Some("third-response-hash".into());
    reordered.observation = RawJson::from_json(
        serde_json::to_string_pretty(&original.observation.value().unwrap()).unwrap(),
    )
    .unwrap();
    let view = service.metadata_view(&actor, items[0].id).unwrap();
    service
        .refresh_metadata(
            &actor,
            items[0].id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: view.revision,
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![original.clone(), duplicate, reordered],
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"equivalent versions"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    automatic_group_select(&service, &actor, &items[0], &choices[0]);
    service.reconcile_music_metadata().unwrap();
    let view = service.metadata_review(&actor, items[0].id).unwrap();
    assert_eq!(view.candidates.len(), 1);
    assert_eq!(view.candidates[0].identity, choices[0]);
    assert!(view.candidates[0].selected);
    assert!(view.candidates[0].current);
    assert_eq!(
        store
            .metadata_candidates(collection.id, items[0].id)
            .unwrap()
            .len(),
        1,
        "superseded duplicate versions of the same release are pruned"
    );
    let revision = view.revision;
    service.reconcile_music_metadata().unwrap();
    assert_eq!(
        service.metadata_view(&actor, items[0].id).unwrap().revision,
        revision
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_review(&actor, items[0].id)
            .unwrap()
            .candidates
            .len(),
        1
    );
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .authority
            .selected_candidate,
        Some(choices[0].clone())
    );
}

#[test]
fn automatic_and_one_click_cd_checks_confirm_only_matching_audio_and_recover() {
    use collector_app::{
        BulkLibraryKind, CheckAccurateRip, LibrarySelection, PreviewBulkLibrary,
        UpdateCdLibrarySettings,
    };
    let (root, store, actor, base_service, collection) = setup();
    let frames = 451_u64 * 588;
    let pcm = [1_u8, 0, 0, 0].repeat(frames as usize);
    // Independent constant-PCM v1 oracle, also used by the qualified CD workflow.
    let checksum = ((2940_u64 + (frames - 2940)) * (frames - 5879) / 2) as u32;
    let mut dbar = vec![1];
    for value in [451_u32, 903, 0x0200_0601] {
        dbar.extend_from_slice(&value.to_le_bytes());
    }
    dbar.push(17);
    dbar.extend_from_slice(&checksum.to_le_bytes());
    dbar.extend_from_slice(&0_u32.to_le_bytes());
    let unavailable = Arc::new(AtomicBool::new(false));
    let no_data = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(FixtureAccurateRipProvider {
        bytes: dbar,
        unavailable: unavailable.clone(),
        no_data: no_data.clone(),
    });
    let make_service = |store: Arc<Store>| {
        CollectionService::new(store, Arc::new(Registry::builtins()))
            .with_streaming_provider(
                ModuleId(ACCURATERIP_PROVIDER_ID.into()),
                Arc::new(collector_app::BoundedProviderAdapter(provider.clone())),
            )
            .unwrap()
            .with_catalog_parser(
                ModuleId(ACCURATERIP_PROVIDER_ID.into()),
                Arc::new(
                    AccurateRipProvider::with_test_origin(
                        "junk-collector-test/1",
                        "http://127.0.0.1:1/",
                        Duration::from_millis(50),
                    )
                    .unwrap(),
                ),
            )
            .unwrap()
    };
    let service = make_service(store.clone());
    drop(base_service);
    service
        .update_cd_library_settings(
            &actor,
            collection.id,
            UpdateCdLibrarySettings {
                opus_import: None,
                expected_revision: Revision(0),
                check_accuraterip_on_ingest: true,
                maximum_offset: 0,
            },
            &command(),
        )
        .unwrap();
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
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
                        package_name: "Automatic CD".into(),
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
                        UploadFile {
                            visibility: Default::default(),
                            name: "alternative.cue".into(),
                            bytes: ByteLength(cue.len() as u64),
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
    let import = accepted.imports[0].import_id;
    let item = accepted.imports[0].target_item_id.unwrap();
    service
        .update_cd_library_settings(
            &actor,
            collection.id,
            UpdateCdLibrarySettings {
                opus_import: None,
                expected_revision: Revision(1),
                check_accuraterip_on_ingest: false,
                maximum_offset: 1,
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 1, 0, &pcm)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 2, 0, cue)
        .unwrap();
    for _ in 0..20 {
        service.run_next_job("automatic-cd").unwrap();
        if service
            .accuraterip_checks(&actor, item)
            .unwrap()
            .first()
            .is_some_and(|v| v.job.phase.starts_with("waiting_"))
        {
            break;
        }
    }
    let checks = service.accuraterip_checks(&actor, item).unwrap();
    assert_eq!(checks.len(), 1);
    assert!(
        matches!(
            service.check_accuraterip(
                &actor,
                item,
                CheckAccurateRip {
                    representation_id: Some(checks[0].sources[0])
                },
                &command()
            ),
            Err(Error::Unavailable(_))
        ),
        "overlapping disc workflows cannot duplicate CPU work"
    );
    let job = checks[0].job.id;
    assert!(!store.guided_ingest_intent(import).unwrap().unwrap().settled);
    let Some(FrozenJobInput::AccurateRip(frozen)) =
        store.frozen_job_input(job, actor.user_id).unwrap()
    else {
        panic!("missing CD check")
    };
    assert_eq!(
        frozen.maximum_offset, 0,
        "ingest uses its accepted defaults"
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = make_service(store.clone());
    for _ in 0..20 {
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("restarted-cd").unwrap() {
            break;
        }
    }
    let checks = service.accuraterip_checks(&actor, item).unwrap();
    assert_eq!(checks[0].job.state, JobState::Completed);
    assert!(checks[0].result.as_ref().unwrap().confirmed);
    assert!(store.guided_ingest_intent(import).unwrap().unwrap().settled);
    let source = checks[0].sources[0];
    let excluded = service
        .preview_bulk_library(
            &actor,
            PreviewBulkLibrary {
                profile: collector_core::ConversionProfile::Flac,
                kind: BulkLibraryKind::AccurateRip,
                metadata_mode: collector_app::MetadataBatchMode::Lookup,
                acquire_artwork: None,
                selection: LibrarySelection::Explicit { items: vec![item] },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(excluded.excluded, 1, "confirmed originals are excluded");
    assert!(
        service
            .bulk_library_members(&actor, excluded.id, None, 50)
            .unwrap()
            .items
            .is_empty()
    );
    no_data.store(true, Ordering::SeqCst);
    let receipt = command();
    let direct = service
        .check_accuraterip(
            &actor,
            item,
            CheckAccurateRip {
                representation_id: Some(source),
            },
            &receipt,
        )
        .unwrap();
    assert_eq!(
        service
            .check_accuraterip(
                &actor,
                item,
                CheckAccurateRip {
                    representation_id: Some(source)
                },
                &receipt
            )
            .unwrap(),
        direct
    );
    for _ in 0..15 {
        if !service.run_next_job("one-click-cd").unwrap() {
            break;
        }
    }
    let result = service
        .accuraterip_checks(&actor, item)
        .unwrap()
        .into_iter()
        .find(|v| v.job.id == direct)
        .unwrap()
        .result
        .unwrap();
    assert!(!result.confirmed);
    assert_eq!(
        result.discs[0].status,
        music::AudioVerificationStatus::NoData
    );
    let batch = service
        .preview_bulk_library(
            &actor,
            PreviewBulkLibrary {
                profile: collector_core::ConversionProfile::Flac,
                kind: BulkLibraryKind::AccurateRip,
                metadata_mode: collector_app::MetadataBatchMode::Lookup,
                acquire_artwork: None,
                selection: LibrarySelection::AllMatching {
                    query: collector_app::MetadataCareQuery {
                        collection_id: Some(collection.id),
                        search: String::new(),
                        reason: None,
                        level: None,
                        needs_attention: false,
                        setup_system: None,
                        intake_id: None,
                        include_polish: false,
                        metadata_status: None,
                        module: None,
                        item_id: None,
                        cursor: None,
                        limit: Some(200),
                    },
                    exclusions: vec![],
                },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(batch.pending, 1);
    service
        .start_bulk_library(&actor, batch.id, &command())
        .unwrap();
    for _ in 0..20 {
        service.resume_bulk_library().unwrap();
        if !service.run_next_job("bulk-cd").unwrap() {
            break;
        }
    }
    service.resume_bulk_library().unwrap();
    let batch = service.bulk_library(&actor, batch.id).unwrap();
    assert_eq!(batch.pending, 0);
    assert_eq!(batch.failed, 1);
    assert_eq!(
        batch.succeeded, 0,
        "a completed search without data is not confirmation"
    );
    // Constant PCM matches several offsets; freeze zero for a unique retry oracle.
    service
        .update_cd_library_settings(
            &actor,
            collection.id,
            UpdateCdLibrarySettings {
                opus_import: None,
                expected_revision: Revision(2),
                check_accuraterip_on_ingest: false,
                maximum_offset: 0,
            },
            &command(),
        )
        .unwrap();
    unavailable.store(true, Ordering::SeqCst);
    let failed = service
        .check_accuraterip(
            &actor,
            item,
            CheckAccurateRip {
                representation_id: Some(source),
            },
            &command(),
        )
        .unwrap();
    for _ in 0..10 {
        if !service.run_next_job("failed-cd").unwrap() {
            break;
        }
    }
    assert_eq!(service.job(&actor, failed).unwrap().state, JobState::Failed);
    unavailable.store(false, Ordering::SeqCst);
    no_data.store(false, Ordering::SeqCst);
    service.retry_job(&actor, failed, &command()).unwrap();
    for _ in 0..10 {
        if !service.run_next_job("retried-cd").unwrap() {
            break;
        }
    }
    assert_eq!(
        service.job(&actor, failed).unwrap().state,
        JobState::Completed
    );
    assert!(
        service
            .accuraterip_checks(&actor, item)
            .unwrap()
            .iter()
            .find(|v| v.job.id == failed)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .confirmed
    );
    let cancelled = service
        .check_accuraterip(
            &actor,
            item,
            CheckAccurateRip {
                representation_id: Some(source),
            },
            &command(),
        )
        .unwrap();
    service.run_next_job("cancel-cd").unwrap();
    service.cancel_job(&actor, cancelled, &command()).unwrap();
    for _ in 0..10 {
        if !service.run_next_job("cancel-cd").unwrap() {
            break;
        }
    }
    assert_eq!(
        service.job(&actor, cancelled).unwrap().state,
        JobState::Cancelled
    );
    // Older preservation-only originals acquire their missing structure in the same workflow.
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
                        package_name: "Older uninspected CD".into(),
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
    let older = service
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
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let older = older.imports[0].clone();
    service
        .stage_provisional_import_chunk(&actor, older.import_id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, older.import_id, 1, 0, &pcm)
        .unwrap();
    for _ in 0..10 {
        if !service.run_next_job("preserve-only-cd").unwrap() {
            break;
        }
    }
    let older_item = older.target_item_id.unwrap();
    let check = service
        .check_accuraterip(
            &actor,
            older_item,
            CheckAccurateRip {
                representation_id: None,
            },
            &command(),
        )
        .unwrap();
    for _ in 0..15 {
        if !service.run_next_job("inspect-and-check-cd").unwrap() {
            break;
        }
    }
    assert!(
        service
            .accuraterip_checks(&actor, older_item)
            .unwrap()
            .iter()
            .find(|v| v.job.id == check)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .confirmed
    );
    let payloads = files_named(&root.path().join("archive"), "disc.bin");
    for path in &payloads {
        std::fs::rename(path, path.with_extension("temporarily-missing")).unwrap();
    }
    let missing = service
        .check_accuraterip(
            &actor,
            older_item,
            CheckAccurateRip {
                representation_id: None,
            },
            &command(),
        )
        .unwrap();
    for _ in 0..10 {
        if !service.run_next_job("missing-source-cd").unwrap() {
            break;
        }
    }
    assert_eq!(
        service.job(&actor, missing).unwrap().state,
        JobState::Failed,
        "admission reads recorded fingerprints; the worker validates actual bytes before success"
    );
    for path in &payloads {
        std::fs::rename(path.with_extension("temporarily-missing"), path).unwrap();
    }
    service
        .reindex(&test_authentication(&actor), &command())
        .unwrap();
    assert!(
        !service
            .accuraterip_checks(&actor, item)
            .unwrap()
            .iter()
            .any(|v| v.job.id == cancelled && v.result.as_ref().is_some_and(|r| r.confirmed))
    );
}
#[test]
fn wav_completion_matching_uses_original_pcm_and_retains_retry_apply_workflow() {
    if encoders::flac().is_some() {
        digital_matching_full_workflow(true, false, DigitalDiscoveryScenario::Normal);
    }
}
#[test]
fn digital_album_discovery_expands_after_an_unrelated_seed_candidate() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::MisleadingSeed);
}
#[test]
fn digital_album_complete_match_remains_usable_when_edition_lookup_fails() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::EditionFailure);
}
#[test]
fn digital_album_complete_match_survives_an_edition_detail_refusal() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::EditionDetailFailure);
}
#[test]
fn digital_album_complete_match_survives_editions_above_the_track_bound() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::OversizedEdition);
}
#[test]
fn digital_album_editions_use_existing_page_before_expansion_and_check_bonus_layouts() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::ManyEditions);
}

#[test]
fn wav_digital_originals_prepare_native_flac_without_reencoding_mp3_or_flac() {
    use collector_app::MusicTrackAvailabilityState;
    let Some(flac) = encoders::flac() else {
        return;
    };
    let (_root, store, actor, service, collection) = setup();
    let tool = collector_providers::ConfiguredEncoder::probe(
        collector_providers::EncoderKind::Flac,
        &flac,
    )
    .unwrap();
    let service = service.with_audio_converter(Arc::new(
        collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap(),
    ));
    let clean_wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    let mut original_with_suffix = clean_wav.to_vec();
    original_with_suffix.extend(b"ID3\xffuninterpreted trailer\xff");
    let wav = original_with_suffix.as_slice();
    let flac = include_bytes!("../fixtures/digital-audio/01.flac").as_slice();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let mut stereo = wav.to_vec();
    stereo[22..24].copy_from_slice(&2u16.to_le_bytes());
    stereo[28..32].copy_from_slice(&576000u32.to_le_bytes());
    stereo[32..34].copy_from_slice(&6u16.to_le_bytes());
    let detail = admit_reviewed_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01.flac", "03.wav", "04.wav", "02.mp3"],
        &[flac, wav, &stereo, mp3],
    );
    assert_eq!(
        service
            .provisional_import(&actor, detail.summary.import_id)
            .unwrap()
            .limitations
            .len(),
        1
    );
    let item_id = detail.summary.target_item_id.unwrap();
    let item = store.item(item_id).unwrap();
    assert!(item.specimens.is_empty());
    let source = item.captures[0].representations[0].id;
    let original = resource_bytes(service.representation(&actor, item_id, source, 1).unwrap());
    assert_eq!(original, wav);
    let rows = service
        .recorded_music_track_availability(&actor, item_id)
        .unwrap();
    let wave = rows.iter().find(|r| r.track_position == 2).unwrap();
    assert_eq!(wave.sample_rate(), 96000);
    assert_eq!(wave.audio_format.as_ref().unwrap().channels, 1);
    assert_eq!(
        wave.audio_format.as_ref().unwrap().bits_per_sample,
        Some(24)
    );
    assert!(wave.can_prepare);
    assert!(matches!(
        wave.state,
        MusicTrackAvailabilityState::Unavailable { .. }
    ));
    assert!(
        rows.iter()
            .filter(|r| r.primary_playback() && !matches!(r.track_position, 2 | 3))
            .all(|r| r.profile.is_none() && !r.can_prepare)
    );
    let plan = service
        .music_album_preparation_plan(&actor, item_id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert!(plan.can_submit, "{plan:?}");
    let request = collector_app::PrepareMusicAlbum {
        profile: collector_core::ConversionProfile::Flac,
        source_representation_ids: vec![source],
    };
    let key = command();
    let batch = service
        .prepare_music_album(&actor, item_id, request.clone(), &key)
        .unwrap();
    provider_drain(&service);
    let batch = service
        .music_preparation_batch(&actor, batch.batch_id)
        .unwrap();
    assert_eq!(batch.succeeded, 4, "{batch:?}");
    assert_eq!(
        batch
            .members
            .iter()
            .filter(|m| m.state == collector_app::MusicPreparationMemberState::Succeeded)
            .count(),
        2
    );
    assert_eq!(
        batch
            .members
            .iter()
            .filter(|m| m.state == collector_app::MusicPreparationMemberState::AlreadyAvailable)
            .count(),
        2
    );
    assert_eq!(
        service
            .prepare_music_album(&actor, item_id, request, &key)
            .unwrap()
            .batch_id,
        batch.batch_id
    );
    let item = store.item(item_id).unwrap();
    assert_eq!(item.captures[0].representations.len(), 3);
    let rows = service
        .recorded_music_track_availability(&actor, item_id)
        .unwrap();
    let wave = rows.iter().find(|r| r.track_position == 2).unwrap();
    let MusicTrackAvailabilityState::Available {
        representation_id,
        file_index,
        ..
    } = wave.state
    else {
        panic!("{wave:?}")
    };
    let encoded = resource_bytes(
        service
            .representation(&actor, item_id, representation_id, file_index)
            .unwrap(),
    );
    let mut source_pcm =
        junk_libs_pcm::WavReader::open(std::io::Cursor::new(clean_wav), &mut || Ok(())).unwrap();
    junk_libs_pcm::validate_flac(
        &[(0, 96000)],
        &mut source_pcm,
        &mut std::io::Cursor::new(&encoded),
        96000,
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(
        service
            .album_playback_snapshot(&actor, item_id, None)
            .unwrap()
            .tracks
            .len(),
        4
    );
    let summaries = service
        .capture_processing_summaries(&actor, item.captures[0].id, source, None, 20)
        .unwrap();
    let analysis = summaries
        .items
        .iter()
        .find(|s| s.operation.as_str() == "org.junk.music.import-analysis")
        .unwrap();
    assert_eq!(analysis.limitations.len(), 1);
    let output: collector_modules::music::MusicImportAnalysisOutput =
        analysis.result.parse().unwrap();
    let manifest = output.file_tracks.unwrap();
    assert_eq!(
        manifest.tracks[1].wav_trailing_bytes,
        (wav.len() - clean_wav.len()) as u64
    );
    store.reindex().unwrap();
    let rows = service
        .recorded_music_track_availability(&actor, item_id)
        .unwrap();
    assert!(
        rows.iter()
            .filter(|row| row.primary_playback())
            .all(|r| matches!(r.state, MusicTrackAvailabilityState::Available { .. }))
    );
    assert_eq!(
        resource_bytes(service.representation(&actor, item_id, source, 1).unwrap()),
        wav
    );
}

#[test]
fn wav_preservation_without_encoder_and_private_audio_do_not_advertise_playback_or_leak() {
    use collector_app::MusicTrackAvailabilityState;
    let (_root, store, actor, service, collection) = setup();
    let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    let detail = admit_digital_test_package_with_visibility(
        &service,
        &actor,
        collection.id,
        &["03.wav"],
        &[wav],
        Some(Visibility::Curators),
    );
    let item = detail.summary.target_item_id.unwrap();
    let source = store.item(item).unwrap().captures[0].representations[0].id;
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap()
        .into_iter()
        .filter(|row| row.primary_playback())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].can_prepare);
    assert!(matches!(
        rows[0].state,
        MusicTrackAvailabilityState::Unavailable { .. }
    ));
    assert_eq!(
        resource_bytes(service.representation(&actor, item, source, 0).unwrap()),
        wav
    );
    let viewer = Principal {
        user_id: store
            .create_user("wav-viewer", "a long wav viewer password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    store
        .grant(collection.id, viewer.user_id, Role::Viewer)
        .unwrap();
    assert!(
        service
            .recorded_music_track_availability(&viewer, item)
            .unwrap()
            .is_empty()
    );
    assert!(service.representation(&viewer, item, source, 0).is_err());
    assert!(
        service
            .prepare_music_album(
                &viewer,
                item,
                collector_app::PrepareMusicAlbum {
                    profile: collector_core::ConversionProfile::Flac,
                    source_representation_ids: vec![source]
                },
                &command()
            )
            .is_err()
    );
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let capture = store.item(item).unwrap().captures[0].id;
    let job = service
        .prepare_configured_music_track(
            &actor,
            item,
            capture,
            collector_app::PrepareMusicTrack {
                source_representation_id: source,
                profile: ConversionProfile::Flac,
            },
            1,
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let rows = service
        .recorded_music_track_availability(&actor, item)
        .unwrap();
    let MusicTrackAvailabilityState::Available {
        representation_id, ..
    } = rows[0].state
    else {
        panic!("{rows:?}")
    };
    assert!(
        service
            .representation(&viewer, item, representation_id, 0)
            .is_err(),
        "a private WAV's FLAC must stay private even through a direct media URL"
    );
    assert!(
        service
            .recorded_music_track_availability(&viewer, item)
            .unwrap()
            .is_empty()
    );
    assert!(
        service
            .export_music_flac(&viewer, item, source, 1, &mut || Ok(()))
            .is_err()
    );
    let malformed = &wav[..wav.len() - 1];
    let broken = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["broken.wav"],
        &[malformed],
    );
    assert_eq!(broken.import.phase, ImportPhase::Published);
    assert!(
        service
            .recorded_music_track_availability(&actor, broken.summary.target_item_id.unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn wav_preparation_cancellation_and_changed_source_never_publish_success() {
    for corrupt in [false, true] {
        let (root, store, actor, service, collection) = setup();
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let service = service.with_audio_converter(encoder.clone());
        let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
        let detail =
            admit_digital_test_package(&service, &actor, collection.id, &["03.wav"], &[wav]);
        let item = detail.summary.target_item_id.unwrap();
        let capture = &store.item(item).unwrap().captures[0];
        let source = capture.representations[0].id;
        if corrupt {
            let path = files_named(&root.path().join("archive"), "03.wav")
                .pop()
                .unwrap();
            let mut changed = wav.to_vec();
            changed[44] ^= 1;
            std::fs::write(path, changed).unwrap();
        }
        // Catalog reads and admission use frozen observations, not live payload scans.
        assert!(
            service
                .recorded_music_track_availability(&actor, item)
                .unwrap()[0]
                .can_prepare
        );
        let job = service
            .prepare_configured_music_track(
                &actor,
                item,
                capture.id,
                collector_app::PrepareMusicTrack {
                    source_representation_id: source,
                    profile: ConversionProfile::Flac,
                },
                1,
                &command(),
            )
            .unwrap();
        if !corrupt {
            service.cancel_job(&actor, job, &command()).unwrap();
        }
        provider_drain(&service);
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            if corrupt {
                JobState::Failed
            } else {
                JobState::Cancelled
            }
        );
        assert_eq!(encoder.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            store.item(item).unwrap().captures[0].representations.len(),
            1
        );
    }
}

#[test]
fn wav_completion_tagged_original_artwork_native_flac_and_portable_export() {
    let Some(flac) = encoders::flac() else {
        return;
    };
    let (_root, store, actor, service, collection) = setup();
    let tool = collector_providers::ConfiguredEncoder::probe(
        collector_providers::EncoderKind::Flac,
        &flac,
    )
    .unwrap();
    let service = service.with_audio_converter(Arc::new(
        collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap(),
    ));
    let bytes = include_bytes!("../fixtures/digital-audio/03-tagged.wav");
    let detail = admit_digital_test_package(&service, &actor, collection.id, &["03.wav"], &[bytes]);
    let id = detail.summary.target_item_id.unwrap();
    let shown = service.item_presented(&actor, id).unwrap();
    assert_eq!(shown.title, "Tagged WAV album");
    assert_eq!(shown.subtitle, "Tagged WAV artist");
    assert!(shown.primary_artwork.is_some());
    let capture = &store.item(id).unwrap().captures[0];
    let source = capture.representations[0].id;
    let rows = service
        .recorded_music_track_availability(&actor, id)
        .unwrap();
    assert_eq!(
        (
            &*rows[0].title,
            rows[0].disc_position,
            rows[0].display_position
        ),
        ("WAV title", Some(2), Some(7))
    );
    let batch = service
        .prepare_music_album(
            &actor,
            id,
            collector_app::PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![source],
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service
            .music_preparation_batch(&actor, batch.batch_id)
            .unwrap()
            .failed,
        0
    );
    let rows = service
        .recorded_music_track_availability(&actor, id)
        .unwrap();
    let collector_app::MusicTrackAvailabilityState::Available {
        representation_id,
        file_index,
        ..
    } = rows[0].state
    else {
        panic!("{rows:?}")
    };
    let retained = resource_bytes(
        service
            .representation(&actor, id, representation_id, file_index)
            .unwrap(),
    );
    let exported = service
        .export_music_flac(&actor, id, source, 1, &mut || Ok(()))
        .unwrap();
    assert!(exported.download_name.contains("Tagged WAV album"));
    assert!(exported.download_name.ends_with(".flac"));
    let output = resource_bytes(exported);
    let audio = junk_libs_audio_for_export_test(output.clone());
    assert_eq!(audio.tag("title"), Some("WAV title"));
    assert_eq!(audio.tag("album"), Some("Tagged WAV album"));
    assert_eq!(audio.tag("artist"), Some("Tagged WAV artist"));
    assert_eq!(audio.tag("disc_number"), Some("2"));
    assert_eq!(audio.tag("track_number"), Some("7"));
    assert_eq!(audio.pictures.len(), 1);
    let mut source_pcm =
        junk_libs_pcm::WavReader::open(std::io::Cursor::new(bytes), &mut || Ok(())).unwrap();
    junk_libs_pcm::validate_flac(
        &[(0, 96000)],
        &mut source_pcm,
        &mut std::io::Cursor::new(output),
        96000,
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(
        resource_bytes(service.representation(&actor, id, source, 0).unwrap()),
        bytes
    );
    assert_eq!(
        resource_bytes(
            service
                .representation(&actor, id, representation_id, file_index)
                .unwrap()
        ),
        retained
    );
    assert!(
        service
            .export_music_flac(&actor, id, source, 1, &mut || Err(Error::JobCancelled))
            .is_err()
    );
    let missing = CollectionService::new(store.clone(), Arc::new(Registry::default()));
    assert_eq!(
        resource_bytes(
            missing
                .export_music_flac(&actor, id, source, 1, &mut || Ok(()))
                .unwrap()
        ),
        retained,
        "missing modules must retain authorized historical FLAC downloads"
    );
    let review = service.metadata_review(&actor, id).unwrap();
    service.update_metadata_authority(&actor,id,UpdateMetadataAuthorityCommand {expected_revision:review.revision,change:MetadataAuthorityChange::SetDomainOverrides{overrides:ModuleData{module:ModuleId("org.junk.music".into()),schema_version:1,payload:RawJson::from_value(serde_json::json!({"artist":"My artist","track_overrides":[{"source_representation_id":source,"track_position":1,"title":"私のタイトル","disc_position":3,"display_position":9}]}))}}},&command()).unwrap();
    let exported = service
        .export_music_flac(&actor, id, source, 1, &mut || Ok(()))
        .unwrap();
    assert!(exported.download_name.starts_with("03-09"));
    assert!(exported.download_name.contains("私のタイトル"));
    let tags = junk_libs_audio_for_export_test(resource_bytes(exported));
    assert_eq!(tags.tag("title"), Some("私のタイトル"));
    assert_eq!(tags.tag("artist"), Some("My artist"));
    assert_eq!(tags.tag("album_artist"), Some("My artist"));
    assert_eq!(tags.tag("track_number"), Some("9"));
    store.reindex().unwrap();
    assert_eq!(
        service.item_presented(&actor, id).unwrap().primary_artwork,
        shown.primary_artwork
    );
}

#[test]
fn retry_skipped_identification_uses_saved_wavs_and_disc_assignments() {
    use collector_app::{IngestAnalysisPolicy, IngestStepState, RetryIngestCommand};
    use collector_modules::music::files::MusicImportTrack;

    let (root, store, actor, service, collection) = setup();
    let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let files = [
        ("a.mp3", mp3),
        ("a.wav", wav),
        ("b.mp3", mp3),
        ("b.wav", wav),
        ("c.mp3", mp3),
        ("c.wav", wav),
        ("z.flac", b"unreadable excluded lossless copy".as_slice()),
    ];
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![IngestPackageSelection {
                    album_tracks: Some(
                        [("a.wav", 3), ("b.wav", 1), ("c.wav", 2)]
                            .into_iter()
                            .map(|(name, disc)| MusicImportTrack {
                                file_name: name.into(),
                                disc_position: Some(disc),
                                display_position: None,
                            })
                            .collect(),
                    ),
                    purchase: None,
                    anchor_file_index: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "Three-disc purchase".into(),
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
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: IngestAnalysisPolicy::PreserveOnly,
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
    for (index, (_, bytes)) in files.iter().enumerate() {
        service
            .stage_provisional_import_chunk(&actor, id, index, 0, bytes)
            .unwrap();
    }
    provider_drain(&service);
    let preserved = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(preserved.import.phase, ImportPhase::Published);
    let item = preserved.summary.target_item_id.unwrap();
    let capture = store.capture(preserved.import.capture_id).unwrap();

    // Preservation and the review exist, but the oversized request never became a Job.
    let mut skipped = store.import_record(id).unwrap();
    skipped
        .view
        .limitations
        .push("Automatic analysis unavailable: Selection is oversized".into());
    store
        .save_import(skipped.clone(), skipped.view.revision)
        .unwrap();
    // Files saved without reading can have their tracks read later.
    assert!(
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .steps
            .iter()
            .any(|step| step.step == "identification" && step.retryable)
    );
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    db.execute(
        "UPDATE guided_ingest_intents SET analysis='automatic',
         enrichment_error='music structure analysis is unavailable',
         preparation_error='no selected audio tracks' WHERE import_id=?",
        [id.to_string()],
    )
    .unwrap();
    drop(db);
    let before = service.ingest_detail(&actor, id).unwrap();
    assert!(before.steps.iter().any(|step| step.step == "identification"
        && step.state == IngestStepState::Skipped
        && step.job_id.is_none()
        && step.retryable));
    assert!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .is_empty()
    );
    let context = command();
    let retry = || {
        service
            .retry_ingest(&actor, id, RetryIngestCommand { job_id: None }, &context)
            .unwrap()
    };
    let queued = retry();
    let intent = store.guided_ingest_intent(id).unwrap().unwrap();
    assert!(!intent.settled);
    assert!(intent.enrichment_error.is_none() && intent.preparation_error.is_none());
    provider_drain(&service);
    let completed = retry();
    assert!(
        completed
            .steps
            .iter()
            .any(|step| step.step == "identification"
                && step.state == IngestStepState::Succeeded
                && step.job_id
                    == queued
                        .steps
                        .iter()
                        .find(|step| step.step == "identification")
                        .unwrap()
                        .job_id),
        "{completed:?}"
    );
    let playback = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(
        playback
            .tracks
            .iter()
            .map(|track| (track.track_position, track.disc_position))
            .collect::<Vec<_>>(),
        [(4, Some(1)), (6, Some(2)), (2, Some(3))]
    );
    assert!(
        completed
            .import
            .limitations
            .iter()
            .any(|message| message.contains("z.flac"))
    );
    assert_eq!(
        serde_json::to_value(store.capture(capture.id).unwrap()).unwrap(),
        serde_json::to_value(capture).unwrap()
    );
    assert_eq!(
        serde_json::to_value(completed.import.files).unwrap(),
        serde_json::to_value(before.import.files).unwrap()
    );
}

#[test]
fn preserved_file_analysis_retry_resumes_requested_wav_preparation() {
    if encoders::flac().is_some() {
        preserved_file_analysis_retry(false, true);
    }
}

#[test]
fn digital_album_queue_retains_multiple_albums_and_parallel_track_claims_across_restart() {
    digital_multiple_album_fixture(false);
}
#[test]
fn digital_album_cancellation_survives_restart_without_losing_other_albums() {
    digital_multiple_album_fixture(true);
}

#[test]
fn worker_catalog_contention_resumes_shared_provider_work_without_manual_retry() {
    let (_root, store, actor, base, collection) = setup();
    let service = base
        .with_streaming_provider(
            ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            Arc::new(BusyOnceProvider(AtomicBool::new(true))),
        )
        .unwrap();
    let parent = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "busy-once"),
            &command(),
        )
        .unwrap();
    // The parent yields to its durable shared acquisition; no browser is driving this loop.
    for _ in 0..20 {
        service.run_next_job("contention-test").unwrap();
        let view = service.job(&actor, parent).unwrap();
        assert_ne!(view.state, JobState::Failed, "{:?}", view.error);
        if view.state == JobState::Completed {
            completed_provider_snapshot(&service, &actor, parent);
            return;
        }
    }
    panic!(
        "shared provider did not resume after catalog contention: {:?}",
        store.job_record(parent, actor.user_id)
    );
}

#[test]
fn automatic_cover_falls_back_to_another_release_of_the_same_album() {
    use collector_modules::music::{COVER_ART_ARCHIVE_PROVIDER_ID, MUSICBRAINZ_PROVIDER_ID};
    let scanless = "22222222-2222-4222-8222-222222222222";
    let scanned = "33333333-3333-4333-8333-333333333333";
    let other_album = "55555555-5555-4555-8555-555555555555";
    let group = "44444444-4444-4444-8444-444444444444";
    let (_root, _store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let musicbrainz = metadata_fixture_server(vec![(
        "200 OK\r\nContent-Type: application/json",
        format!(
            r#"{{"releases":[
              {{"id":"{scanless}","title":"Shared album","release-group":{{"id":"{group}"}}}},
              {{"id":"{scanned}","title":"Shared album","release-group":{{"id":"{group}"}}}},
              {{"id":"{other_album}","title":"Shared album","release-group":{{"id":"66666666-6666-4666-8666-666666666666"}}}}
            ]}}"#
        )
        .into_bytes(),
    )]);
    let artwork = metadata_fixture_server(vec![
        // The chosen pressing has no scan at all.
        ("404 Not Found\r\nContent-Type: text/plain", b"not found".to_vec()),
        (
            "200 OK\r\nContent-Type: application/json",
            format!(
                r#"{{"release":"https://musicbrainz.org/release/{scanned}","images":[{{"id":"9001","front":true,"back":false,"approved":true,"types":["Front"]}}]}}"#
            )
            .into_bytes(),
        ),
        ("200 OK\r\nContent-Type: image/png", review_cover_image()),
    ]);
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
        .with_catalog_parser(ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()), caa)
        .unwrap();
    let lookup = |acquire_artwork| collector_app::ResolveMetadataCommand {
        lookup: collector_app::AcquireMetadataCommand::MusicBrainzSearch {
            query: "shared album".into(),
            refresh: false,
        },
        acquire_artwork,
    };
    service
        .resolve_metadata(&actor, saved.id, lookup(false), &command())
        .unwrap();
    provider_drain(&service);
    let view = service.metadata_view(&actor, saved.id).unwrap();
    let release = |id: &str| {
        view.candidates
            .iter()
            .find(|candidate| candidate.identity.provider_record_id == id)
            .unwrap()
            .identity
            .clone()
    };
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: view.revision,
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: release(scanless),
                },
            },
            &command(),
        )
        .unwrap();
    let job = service
        .resolve_metadata(&actor, saved.id, lookup(true), &command())
        .unwrap();
    provider_drain(&service);
    let resolution = service
        .metadata_resolutions(&actor, saved.id)
        .unwrap()
        .into_iter()
        .find(|value| value.job.id == job)
        .unwrap();
    assert_eq!(resolution.job.state, JobState::Completed);
    assert_eq!(resolution.result.unwrap().artwork_error, None);

    let review = service.metadata_review(&actor, saved.id).unwrap();
    // History keeps every observed version of a release; any of them may hold the cover.
    let cover = |id: &str| {
        review
            .candidates
            .iter()
            .filter(|candidate| candidate.identity.provider_record_id == id)
            .find_map(|candidate| candidate.artwork)
    };
    assert_eq!(
        review.display.candidate.unwrap().provider_record_id,
        scanless
    );
    assert!(
        cover(scanned).is_some(),
        "the cover stays linked to its own release"
    );
    assert_eq!(
        cover(scanless),
        None,
        "no scan is invented for the chosen release"
    );
    assert_eq!(cover(other_album), None, "a different album is never asked");
    assert_eq!(review.display.artwork, cover(scanned));
    assert!(
        !review
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::MISSING_ARTWORK)
    );
    let requests = artwork.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert!(requests[0].contains(scanless));
    assert!(requests[1].contains(scanned));
}

#[test]
fn ambiguous_disc_folders_ask_for_numbers_with_a_form() {
    let (_root, store, actor, service, collection) = setup();
    // Two folders that both say "CD1": guessing could put both on one disc.
    let (intake, items, imports) = import_folders(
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
    let listed = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                reason: Some(collector_app::review_reasons::DISCS_NEED_NUMBERS),
                intake_id: Some(intake),
                ..review_query(collection.id)
            },
        )
        .unwrap();
    assert_eq!(listed.items.len(), 1, "listed under its reason");
    let review = service.metadata_review(&actor, item).unwrap();
    let reason = review
        .review_reasons
        .iter()
        .find(|reason| reason.code == collector_app::review_reasons::DISCS_NEED_NUMBERS)
        .expect("the album asks for disc numbers")
        .clone();
    assert_eq!(reason.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(
        reason.ways_out[0].action,
        collector_modules::review::actions::NUMBER_DISCS
    );
    // The form lists each import, with nothing guessed for either.
    let discs = reason.discs.clone().expect("the form's imports");
    assert_eq!(discs.len(), 2);
    assert!(
        discs
            .iter()
            .all(|disc| disc.suggested_disc_position.is_none())
    );
    assert!(
        discs
            .iter()
            .all(|disc| disc.folder.is_some() && disc.tracks == 1)
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // The batch summary on Add and Review's lists agree: the album that needs
    // you is counted there only, never also as added (Done recently).
    let summary = service.intake_review_summary(&actor, intake).unwrap();
    assert_eq!(summary.groups.needs_you, vec![item], "{summary:?}");
    assert_eq!(summary.groups.added_count, 0, "{summary:?}");
    let done = service
        .review_done(
            &actor,
            collector_app::ReviewDoneQuery {
                collection_id: Some(collection.id),
                intake_id: Some(intake),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(done.items.is_empty(), "not also listed as added");
    let counts = service
        .review_counts(&actor, review_counts_query(collection.id, Some(intake)))
        .unwrap();
    assert_eq!(
        (counts.needs_you, counts.done_recently),
        (
            summary.groups.needs_you_count + summary.groups.needs_you_imports_count,
            summary.groups.added_count
        )
    );
    // Blocked entries sort first.
    let sources = imports
        .iter()
        .map(|import| store.import_record(*import).unwrap().view.representation_id)
        .collect::<Vec<_>>();
    let number = |source, disc| {
        let revision = service.metadata_review(&actor, item).unwrap().revision;
        service.update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: revision,
                change: MetadataAuthorityChange::NumberDiscs {
                    discs: vec![collector_app::DiscNumber {
                        source_representation_id: source,
                        disc_position: disc,
                    }],
                },
            },
            &command(),
        )
    };
    // Automatic numbering can't decide; it says so instead of guessing.
    let revision = service.metadata_review(&actor, item).unwrap().revision;
    assert!(
        service
            .update_metadata_authority(
                &actor,
                item,
                UpdateMetadataAuthorityCommand {
                    expected_revision: revision,
                    change: MetadataAuthorityChange::NumberDiscs { discs: vec![] },
                },
                &command(),
            )
            .is_err()
    );
    number(sources[1], 1).unwrap();
    number(sources[0], 2).unwrap();
    drain_imports_and_library(&service);
    let snapshot = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(snapshot.tracks.len(), 2);
    assert_eq!(snapshot.tracks[0].source_representation_id, sources[1]);
    assert!(
        !service
            .metadata_review(&actor, item)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::DISCS_NEED_NUMBERS)
    );
}

#[test]
fn copies_of_one_disc_share_its_number_and_one_is_chosen_to_play() {
    use collector_app::{IngestAnalysisPolicy, IngestDestination};
    use collector_modules::review::{actions, reasons};
    let (_root, store, actor, service, collection) = setup();
    // Two files are tagged disc 1 and a third has no tag; the later ones are
    // added to the first's entry. They are three copies of one disc.
    let policy = (
        IngestAnalysisPolicy::Automatic,
        IngestEnrichmentPolicy::None,
    );
    let (first_import, item) = guided_folder_import(
        &service,
        &actor,
        collection.id,
        "Disc one",
        &[(
            "01.flac",
            include_bytes!("../fixtures/digital-audio/01.flac").as_slice(),
        )],
        policy,
        None,
    );
    let mut imports = vec![first_import];
    for (name, file, bytes) in [
        (
            "Disc one again",
            "01.flac",
            include_bytes!("../fixtures/digital-audio/disc-one-again.flac").as_slice(),
        ),
        ("Disc one, third copy", "01.wav", WAV),
    ] {
        let (import, added) = guided_folder_import(
            &service,
            &actor,
            collection.id,
            name,
            &[(file, bytes)],
            policy,
            Some(IngestDestination {
                item_id: item,
                expected_revision: store.item(item).unwrap().revision,
            }),
        );
        assert_eq!(added, item);
        imports.push(import);
    }
    drain_imports_and_library(&service);
    // Tags alone can't say whether these are copies or a set tagged alike.
    let reason = reason_on(&service, &actor, item, reasons::DISCS_NEED_NUMBERS)
        .expect("imports sharing a disc only by their tags ask for numbers");
    assert_eq!(reason.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(ways(&reason), [actions::NUMBER_DISCS]);
    assert_eq!(reason.discs.as_ref().map(Vec::len), Some(3));
    assert_eq!(
        library_playback_agrees(&service, &actor, item, &reason),
        collector_app::AlbumPlaybackIssue::DiscsUnnumbered
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // "Number the discs": all three are disc 1.
    let sources = imports
        .iter()
        .map(|import| store.import_record(*import).unwrap().view.representation_id)
        .collect::<Vec<_>>();
    let revision = service.metadata_review(&actor, item).unwrap().revision;
    service
        .update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: revision,
                change: MetadataAuthorityChange::NumberDiscs {
                    discs: sources
                        .iter()
                        .map(|source| collector_app::DiscNumber {
                            source_representation_id: *source,
                            disc_position: 1,
                        })
                        .collect(),
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, item, reasons::DISCS_NEED_NUMBERS).is_none());
    // Now the album asks which copy plays, never playing disc 1 three times.
    let reason = reason_on(&service, &actor, item, reasons::ALBUM_PLAYBACK)
        .expect("copies of one disc ask which one plays");
    assert_eq!(ways(&reason), [actions::EDIT_TRACKS]);
    assert_eq!(
        library_playback_agrees(&service, &actor, item, &reason),
        collector_app::AlbumPlaybackIssue::AlternativeImports
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // "Choose what plays": the second and third copies are left out.
    let revision = service.metadata_review(&actor, item).unwrap().revision;
    let edits = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            serde_json::json!({
                "source_representation_id": source,
                "track_position": 1,
                "disc_position": 1,
                "album_selected": if index == 0 { serde_json::Value::Null } else { false.into() },
            })
        })
        .collect::<Vec<_>>();
    service
        .update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: revision,
                change: MetadataAuthorityChange::SetDomainOverrides {
                    overrides: ModuleData {
                        module: ModuleId("org.junk.music".into()),
                        schema_version: 1,
                        payload: RawJson::from_value(serde_json::json!({"track_overrides": edits})),
                    },
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, item, reasons::ALBUM_PLAYBACK).is_none());
    assert!(reason_on(&service, &actor, item, reasons::DISCS_NEED_NUMBERS).is_none());
    assert!(plays_as_a_whole(&service, &actor, item));
    let whole = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(whole.tracks.len(), 1);
    assert_eq!(whole.tracks[0].source_representation_id, sources[0]);
    // A copy left out still plays on its own.
    let alone = service
        .album_playback_snapshot(&actor, item, Some(sources[2]))
        .unwrap();
    assert_eq!(alone.tracks.len(), 1);
    assert_eq!(alone.tracks[0].source_representation_id, sources[2]);
}

/// Music naming: an album saved without reading has only its folder's name,
/// so it is unidentified and asks for a name until one is typed.
#[test]
fn an_album_nothing_named_asks_for_a_name_until_one_is_typed() {
    use collector_modules::review::{actions, reasons};
    let (_root, _store, actor, service, collection) = setup();
    let (_, item) = guided_folder_import(
        &service,
        &actor,
        collection.id,
        "Kept only",
        &[("01.wav", WAV)],
        (
            collector_app::IngestAnalysisPolicy::PreserveOnly,
            IngestEnrichmentPolicy::None,
        ),
        None,
    );
    assert_eq!(
        service.item_presented(&actor, item).unwrap().identity,
        IdentityState::Unidentified
    );
    let reason = reason_on(&service, &actor, item, reasons::MISSING_NAME).expect("no name");
    assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
    assert_eq!(ways(&reason), [actions::SEARCH, actions::NAME_IT]);
    assert_views_agree(&service, &actor, collection.id, item);
    // "Type a name".
    let record = service.metadata_view(&actor, item).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Night Songs".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, item, reasons::MISSING_NAME).is_none());
}

/// A metadata save stopped at any step, then saved again in the same process,
/// then reopened. The revision folder a failed save moved into place is kept,
/// a later save that still expects the older revision gets an ordinary
/// Conflict, and the next start neither refuses nor loses either save.
#[test]
fn metadata_save_stopped_at_each_step_then_saved_again_reopens() {
    use collector_store::PublicationFaultPoint as Point;
    for point in [Point::PayloadPublished, Point::RevisionCommitted] {
        for save_again in [false, true] {
            let (root, store, actor, service, collection) = setup();
            let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
            drop(service);
            drop(store);
            let faulted = Arc::new(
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
            let service = CollectionService::new(faulted.clone(), Arc::new(Registry::builtins()));
            let change = |value: &str| UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: value.into(),
                    language: None,
                },
            };
            assert!(
                service
                    .update_metadata_authority(&actor, saved.id, change("First save"), &command())
                    .is_err(),
                "{point:?}"
            );
            // Faults from the revision move on leave that revision in place.
            let first_in_place = !matches!(
                point,
                Point::Prepared | Point::BytesStaged | Point::PayloadPublished
            );
            let expected = first_in_place.then_some("First save");
            if save_again {
                let again = service.update_metadata_authority(
                    &actor,
                    saved.id,
                    change("Second save"),
                    &command(),
                );
                if first_in_place {
                    assert!(
                        matches!(again, Err(Error::Conflict)),
                        "{point:?}: {again:?}"
                    );
                    // The failed save's revision is what the catalog shows now.
                    let current =
                        ProcessingPort::metadata_authority(&*faulted, collection.id, saved.id)
                            .unwrap()
                            .unwrap();
                    assert_eq!(current.revision, Revision(1), "{point:?}");
                    assert_eq!(current.authority.field_overrides[0].value, "First save");
                } else {
                    // A save whose revision never moved into place keeps an
                    // unfinished journal, so metadata saves wait for the
                    // restart that settles it.
                    assert!(
                        matches!(again, Err(Error::Unavailable(_))),
                        "{point:?}: {again:?}"
                    );
                }
            }
            drop(service);
            drop(faulted);
            let reopened =
                Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
            let authority =
                ProcessingPort::metadata_authority(&reopened, collection.id, saved.id).unwrap();
            assert_eq!(
                authority
                    .as_ref()
                    .map(|record| record.authority.field_overrides[0].value.as_str()),
                expected,
                "{point:?}, saved again: {save_again}"
            );
            assert!(
                std::fs::read_dir(root.path().join("archive/.transactions"))
                    .unwrap()
                    .next()
                    .is_none(),
                "{point:?}: a publication journal was left after startup"
            );
            AdministrationPort::reindex(&reopened).unwrap();
            // A save after the restart still works.
            let service =
                CollectionService::new(Arc::new(reopened), Arc::new(Registry::builtins()));
            service
                .update_metadata_authority(
                    &actor,
                    saved.id,
                    UpdateMetadataAuthorityCommand {
                        expected_revision: authority.map_or(Revision(0), |record| record.revision),
                        change: MetadataAuthorityChange::SetFieldOverride {
                            field: MetadataField::Title,
                            value: "After restart".into(),
                            language: None,
                        },
                    },
                    &command(),
                )
                .unwrap();
        }
    }
}

#[test]
fn album_zip_reuses_well_tagged_flac_originals_upgrades_untagged_and_writes_no_disk_cache() {
    use std::collections::BTreeMap;
    let (root, store, actor, service, collection) = setup();
    let fixture = include_bytes!("../fixtures/digital-audio/01.flac").as_slice();
    let mut tagged_flac = Vec::new();
    junk_libs_pcm::flac::repack(
        &mut &fixture[..],
        &mut tagged_flac,
        &junk_libs_pcm::flac::ExportMetadata {
            tags: BTreeMap::from([
                ("TITLE".into(), "Well Tagged".into()),
                ("ALBUM".into(), "Zip Test Album".into()),
                ("ARTIST".into(), "Zip Artist".into()),
                ("ALBUMARTIST".into(), "Zip Artist".into()),
                ("TRACKNUMBER".into(), "1".into()),
            ]),
            picture: None,
        },
        &mut || Ok(()),
    )
    .unwrap();
    let mut untagged_flac = Vec::new();
    junk_libs_pcm::flac::repack(
        &mut &fixture[..],
        &mut untagged_flac,
        &junk_libs_pcm::flac::ExportMetadata {
            tags: BTreeMap::new(),
            picture: None,
        },
        &mut || Ok(()),
    )
    .unwrap();

    let detail = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01 - Well Tagged.flac", "02 - Needs Tags.flac"],
        &[&tagged_flac, &untagged_flac],
    );
    let item_id = detail.summary.target_item_id.unwrap();

    // Server-side eligibility reports FLAC ready for the whole album.
    let coverage = service.music_album_coverage(&actor, item_id).unwrap();
    assert!(coverage.album_zip_available);
    assert_eq!(
        coverage.album_export_profiles,
        vec![ConversionProfile::Flac]
    );
    let catalog = service
        .collection_music_exports(&actor, collection.id)
        .unwrap();
    assert_eq!(catalog.albums.len(), 1);
    assert_eq!(catalog.albums[0].item_id, item_id);
    assert!(catalog.albums[0].all_lossless);
    assert_eq!(catalog.skipped_count, 0);

    let parse_zip = |zip_bytes: &[u8]| -> BTreeMap<String, Vec<u8>> {
        let eocd = &zip_bytes[zip_bytes.len() - 22..];
        assert_eq!(&eocd[0..4], b"PK\x05\x06");
        let count = u16::from_le_bytes(eocd[10..12].try_into().unwrap()) as usize;
        let mut cd_pos = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as usize;
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            assert_eq!(&zip_bytes[cd_pos..cd_pos + 4], b"PK\x01\x02");
            let size = u32::from_le_bytes(zip_bytes[cd_pos + 20..cd_pos + 24].try_into().unwrap())
                as usize;
            let name_len =
                u16::from_le_bytes(zip_bytes[cd_pos + 28..cd_pos + 30].try_into().unwrap())
                    as usize;
            let extra_len =
                u16::from_le_bytes(zip_bytes[cd_pos + 30..cd_pos + 32].try_into().unwrap())
                    as usize;
            let comment_len =
                u16::from_le_bytes(zip_bytes[cd_pos + 32..cd_pos + 34].try_into().unwrap())
                    as usize;
            let lfh_offset =
                u32::from_le_bytes(zip_bytes[cd_pos + 42..cd_pos + 46].try_into().unwrap())
                    as usize;
            let name = std::str::from_utf8(&zip_bytes[cd_pos + 46..cd_pos + 46 + name_len])
                .unwrap()
                .to_owned();
            let lfh_name_len = u16::from_le_bytes(
                zip_bytes[lfh_offset + 26..lfh_offset + 28]
                    .try_into()
                    .unwrap(),
            ) as usize;
            let lfh_extra_len = u16::from_le_bytes(
                zip_bytes[lfh_offset + 28..lfh_offset + 30]
                    .try_into()
                    .unwrap(),
            ) as usize;
            let data_start = lfh_offset + 30 + lfh_name_len + lfh_extra_len;
            entries.insert(name, zip_bytes[data_start..data_start + size].to_vec());
            cd_pos += 46 + name_len + extra_len + comment_len;
        }
        entries
    };

    // Before adding cover or overriding metadata: track 1's tags match the album
    // metadata, so its original FLAC bytes are reused directly; track 2 is upgraded.
    let mut no_live = |_pcm: Box<dyn junk_libs_pcm::IntegerPcmReader>,
                       _frames: u64,
                       _meta: &junk_libs_pcm::flac::ExportMetadata,
                       _out: &mut dyn std::io::Write,
                       _cp: &mut dyn FnMut() -> Result<()>|
     -> Result<()> { unreachable!("live FLAC encoder not expected") };
    let plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .unwrap();
    assert!(plan.download_name.ends_with(".zip"));
    let mut zip_bytes = Vec::new();
    service
        .stream_music_album_zip(&actor, plan, &mut zip_bytes, &mut no_live, &mut || Ok(()))
        .unwrap();
    let entries = parse_zip(&zip_bytes);
    assert_eq!(entries.len(), 2, "expected 2 FLAC tracks");
    let track1 = entries
        .iter()
        .find(|(k, _)| k.contains("/01 - "))
        .map(|(_, v)| v)
        .unwrap();
    let track2 = entries
        .iter()
        .find(|(k, _)| k.contains("/02 - "))
        .map(|(_, v)| v)
        .unwrap();
    assert_eq!(track1.as_slice(), tagged_flac.as_slice());
    assert_ne!(track2.as_slice(), untagged_flac.as_slice());
    let inspected2 = junk_libs_audio::inspect_file_audio(
        junk_libs_audio::ByteSource::new(
            std::io::Cursor::new(track2.clone()),
            junk_libs_audio::MediaHint::new(None, Some("flac"), None),
        ),
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(inspected2.tag("track_number"), Some("2"));
    assert_eq!(inspected2.tag("album"), Some("Zip Test Album"));

    // After adding cover art and overriding the album title, track 1 must also be
    // repacked so the ZIP reflects the curator's edits and cover art.
    let presented = service.item_presented(&actor, item_id).unwrap();
    let cover_png = review_cover_image();
    service
        .publish_cover(
            &actor,
            item_id,
            presented.revision,
            &cover_png,
            "Front cover".into(),
            &command(),
        )
        .unwrap();
    let authority =
        ProcessingPort::metadata_authority(store.as_ref(), collection.id, item_id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item_id,
            UpdateMetadataAuthorityCommand {
                expected_revision: authority.map_or(Revision(0), |record| record.revision),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Renamed Album".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();

    let updated_plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .unwrap();
    assert_eq!(updated_plan.download_name, "Renamed Album.zip");
    let mut updated_zip = Vec::new();
    service
        .stream_music_album_zip(
            &actor,
            updated_plan,
            &mut updated_zip,
            &mut no_live,
            &mut || Ok(()),
        )
        .unwrap();
    let updated_entries = parse_zip(&updated_zip);
    assert_eq!(updated_entries.len(), 3, "expected cover + 2 FLAC tracks");
    assert!(updated_entries.contains_key("Renamed Album/cover.png"));
    let updated_track1 = updated_entries
        .iter()
        .find(|(k, _)| k.starts_with("Renamed Album/01 - "))
        .map(|(_, v)| v)
        .unwrap();
    assert_ne!(updated_track1.as_slice(), tagged_flac.as_slice());
    let inspected1 = junk_libs_audio::inspect_file_audio(
        junk_libs_audio::ByteSource::new(
            std::io::Cursor::new(updated_track1.clone()),
            junk_libs_audio::MediaHint::new(None, Some("flac"), None),
        ),
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(inspected1.tag("album"), Some("Renamed Album"));

    // A mid-stream failure (e.g. item edited between prepare and stream) must
    // abort without letting ZipWriter's Drop emit a valid EOCD footer.
    let stale_plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .unwrap();
    let authority =
        ProcessingPort::metadata_authority(store.as_ref(), collection.id, item_id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item_id,
            UpdateMetadataAuthorityCommand {
                expected_revision: authority.map_or(Revision(0), |record| record.revision),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Renamed Again".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    let mut aborted_zip = Vec::new();
    let err = service
        .stream_music_album_zip(
            &actor,
            stale_plan,
            &mut aborted_zip,
            &mut no_live,
            &mut || Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, Error::Conflict));
    assert!(
        !aborted_zip.windows(4).any(|w| w == b"PK\x05\x06"),
        "aborted album ZIP must not contain an EOCD footer"
    );

    // Verify no ZIP files were cached anywhere on disk.
    fn has_zip(dir: &std::path::Path) -> bool {
        let Ok(read) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if has_zip(&path) {
                    return true;
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("zip") {
                return true;
            }
        }
        false
    }
    assert!(
        !has_zip(root.path()),
        "album ZIP must never be cached on disk"
    );
}

#[test]
fn album_zip_streams_tagged_opus_album_with_cover_and_reports_coverage() {
    use std::collections::BTreeMap;
    struct ValidOpusFixtureEncoder;
    impl collector_app::AudioConversionPort for ValidOpusFixtureEncoder {
        fn configured_availability(
            &self,
            profile: &ConversionProfile,
        ) -> collector_app::EncoderAvailability {
            match profile {
                ConversionProfile::Opus { .. } => collector_app::EncoderAvailability::Available {
                    encoder: "opusenc".into(),
                    version: "opus-fixture 1".into(),
                },
                ConversionProfile::Flac => collector_app::EncoderAvailability::Unavailable {
                    reason: "not needed".into(),
                },
            }
        }
        fn availability(&self, recipe: &ConversionRecipe) -> collector_app::EncoderAvailability {
            match recipe.settings {
                ConversionSettings::Opus { .. } => collector_app::EncoderAvailability::Available {
                    encoder: "opusenc".into(),
                    version: "opus-fixture 1".into(),
                },
                ConversionSettings::Flac { .. } => {
                    collector_app::EncoderAvailability::Unavailable {
                        reason: "not needed".into(),
                    }
                }
            }
        }
        fn convert(
            &self,
            recipe: &ConversionRecipe,
            _source: &mut dyn junk_libs_pcm::IntegerPcmReader,
            scratch: &mut dyn collector_app::ConversionScratch,
            _execution: &mut dyn collector_app::ProcessingExecutionContext,
        ) -> Result<collector_app::ConversionValidation> {
            fn ogg_crc(bytes: &[u8]) -> u32 {
                let mut crc = 0u32;
                for &b in bytes {
                    crc ^= u32::from(b) << 24;
                    for _ in 0..8 {
                        crc = if crc & 0x8000_0000 != 0 {
                            (crc << 1) ^ 0x04c1_1db7
                        } else {
                            crc << 1
                        };
                    }
                }
                crc
            }
            fn push_page(
                out: &mut Vec<u8>,
                header_type: u8,
                granule: u64,
                serial: u32,
                seq: u32,
                payload: &[u8],
            ) {
                let mut page = Vec::new();
                page.extend_from_slice(b"OggS");
                page.push(0);
                page.push(header_type);
                page.extend_from_slice(&granule.to_le_bytes());
                page.extend_from_slice(&serial.to_le_bytes());
                page.extend_from_slice(&seq.to_le_bytes());
                page.extend_from_slice(&0u32.to_le_bytes());
                page.push(1);
                page.push(payload.len() as u8);
                page.extend_from_slice(payload);
                let crc = ogg_crc(&page);
                page[22..26].copy_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&page);
            }
            let serial = 0x4242_1234u32;
            let mut opus = Vec::new();
            let mut head = b"OpusHead".to_vec();
            head.extend_from_slice(&[1, 2]);
            head.extend_from_slice(&312u16.to_le_bytes());
            head.extend_from_slice(&48000u32.to_le_bytes());
            head.extend_from_slice(&0i16.to_le_bytes());
            head.push(0);
            push_page(&mut opus, 0x02, 0, serial, 0, &head);
            let mut tags = b"OpusTags".to_vec();
            tags.extend_from_slice(&4u32.to_le_bytes());
            tags.extend_from_slice(b"test");
            tags.extend_from_slice(&0u32.to_le_bytes());
            push_page(&mut opus, 0x00, 0, serial, 1, &tags);
            push_page(&mut opus, 0x04, 960, serial, 2, &[0xf8, 0xff, 0xfe]);

            scratch.write_all(&opus).unwrap();
            scratch.flush().unwrap();
            Ok(collector_app::ConversionValidation {
                media_type: "audio/ogg; codecs=opus".into(),
                bytes: ByteLength(opus.len() as u64),
                digest: Digest::sha256(&opus),
                decoded_format: recipe.output_format.clone(),
                decoded_frames: (recipe.tracks[0].length.0 * 160).div_ceil(147),
                lossless_pcm_equal: false,
                encoder_delay_frames: 312,
                end_padding_frames: 0,
            })
        }
    }

    let (_root, store, actor, service, collection) = setup();
    let service = service.with_audio_converter(Arc::new(ValidOpusFixtureEncoder));
    let wav = include_bytes!("../fixtures/digital-audio/03.wav").as_slice();
    let detail =
        admit_digital_test_package(&service, &actor, collection.id, &["01 - Synth.wav"], &[wav]);
    let item_id = detail.summary.target_item_id.unwrap();
    let presented = service.item_presented(&actor, item_id).unwrap();
    service
        .publish_cover(
            &actor,
            item_id,
            presented.revision,
            &review_cover_image(),
            "Cover".into(),
            &command(),
        )
        .unwrap();
    let capture = &store.item(item_id).unwrap().captures[0];
    let profile = ConversionProfile::Opus { bitrate_kbps: 128 };
    let job = service
        .prepare_configured_music_track(
            &actor,
            item_id,
            capture.id,
            collector_app::PrepareMusicTrack {
                source_representation_id: capture.representations[0].id,
                profile: profile.clone(),
            },
            1,
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);

    let coverage = service.music_album_coverage(&actor, item_id).unwrap();
    assert!(coverage.album_zip_available);
    assert!(coverage.album_export_profiles.contains(&profile));

    // Also verify on-the-fly FLAC encoding works for the raw WAV album even
    // without a pre-made FLAC derivative.
    let flac_plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .unwrap();
    let mut live_called = false;
    let flac_fixture = include_bytes!("../fixtures/digital-audio/01.flac").as_slice();
    let mut live_encoder = |_pcm: Box<dyn junk_libs_pcm::IntegerPcmReader>,
                            frames: u64,
                            metadata: &junk_libs_pcm::flac::ExportMetadata,
                            out: &mut dyn std::io::Write,
                            cp: &mut dyn FnMut() -> Result<()>|
     -> Result<()> {
        live_called = true;
        assert!(frames > 0);
        junk_libs_pcm::flac::repack(&mut &flac_fixture[..], out, metadata, &mut || {
            cp().map_err(std::io::Error::other)
        })
        .map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(())
    };
    let mut live_zip = Vec::new();
    service
        .stream_music_album_zip(
            &actor,
            flac_plan,
            &mut live_zip,
            &mut live_encoder,
            &mut || Ok(()),
        )
        .unwrap();
    assert!(
        live_called,
        "raw WAV album must invoke on-the-fly FLAC encoder"
    );
    assert!(live_zip.windows(4).any(|w| w == b"fLaC"));

    let plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Opus { bitrate_kbps: 128 },
            &mut || Ok(()),
        )
        .unwrap();
    assert!(plan.download_name.ends_with(" (Opus 128k).zip"));
    let mut zip_bytes = Vec::new();
    service
        .stream_music_album_zip(
            &actor,
            plan,
            &mut zip_bytes,
            &mut |_pcm, _frames, _meta, _out, _cp| unreachable!(),
            &mut || Ok(()),
        )
        .unwrap();

    let eocd = &zip_bytes[zip_bytes.len() - 22..];
    assert_eq!(&eocd[0..4], b"PK\x05\x06");
    let count = u16::from_le_bytes(eocd[10..12].try_into().unwrap()) as usize;
    let mut cd_pos = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as usize;
    assert_eq!(count, 2, "expected cover + 1 Opus track");
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let size =
            u32::from_le_bytes(zip_bytes[cd_pos + 20..cd_pos + 24].try_into().unwrap()) as usize;
        let name_len =
            u16::from_le_bytes(zip_bytes[cd_pos + 28..cd_pos + 30].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(zip_bytes[cd_pos + 30..cd_pos + 32].try_into().unwrap()) as usize;
        let comment_len =
            u16::from_le_bytes(zip_bytes[cd_pos + 32..cd_pos + 34].try_into().unwrap()) as usize;
        let lfh_offset =
            u32::from_le_bytes(zip_bytes[cd_pos + 42..cd_pos + 46].try_into().unwrap()) as usize;
        let name = std::str::from_utf8(&zip_bytes[cd_pos + 46..cd_pos + 46 + name_len])
            .unwrap()
            .to_owned();
        let lfh_name_len = u16::from_le_bytes(
            zip_bytes[lfh_offset + 26..lfh_offset + 28]
                .try_into()
                .unwrap(),
        ) as usize;
        let lfh_extra_len = u16::from_le_bytes(
            zip_bytes[lfh_offset + 28..lfh_offset + 30]
                .try_into()
                .unwrap(),
        ) as usize;
        let data_start = lfh_offset + 30 + lfh_name_len + lfh_extra_len;
        entries.insert(name, zip_bytes[data_start..data_start + size].to_vec());
        cd_pos += 46 + name_len + extra_len + comment_len;
    }
    assert!(entries.keys().any(|k| k.ends_with("/cover.png")));
    let opus_bytes = entries
        .iter()
        .find(|(k, _)| k.ends_with(".opus"))
        .map(|(_, v)| v)
        .unwrap();
    assert_eq!(&opus_bytes[..4], b"OggS");
    assert!(opus_bytes.windows(8).any(|w| w == b"OpusHead"));
    assert!(opus_bytes.windows(8).any(|w| w == b"OpusTags"));
    assert!(
        opus_bytes
            .windows(b"METADATA_BLOCK_PICTURE=".len())
            .any(|w| w == b"METADATA_BLOCK_PICTURE=")
    );
    assert!(
        opus_bytes
            .windows(b"TRACKNUMBER=1".len())
            .any(|w| w == b"TRACKNUMBER=1")
    );
}

#[test]
fn album_zip_tags_lossy_mp3_originals_and_blocks_failed_integrity_dumps() {
    let (root, _store, actor, service, collection) = setup();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let detail = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01 - Lossy Track.mp3"],
        &[mp3],
    );
    let item_id = detail.summary.target_item_id.unwrap();
    let coverage = service.music_album_coverage(&actor, item_id).unwrap();
    assert!(coverage.album_zip_available);
    assert!(coverage.album_export_profiles.is_empty());

    let catalog = service
        .collection_music_exports(&actor, collection.id)
        .unwrap();
    assert_eq!(catalog.albums.len(), 1);
    assert_eq!(catalog.albums[0].item_id, item_id);
    assert!(!catalog.albums[0].all_lossless);
    assert_eq!(catalog.skipped_count, 0);

    let plan = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .unwrap();
    let mut zip_bytes = Vec::new();
    service
        .stream_music_album_zip(
            &actor,
            plan,
            &mut zip_bytes,
            &mut |_pcm, _frames, _meta, _out, _cp| unreachable!(),
            &mut || Ok(()),
        )
        .unwrap();
    assert!(zip_bytes.windows(4).any(|w| w == b".mp3"));
    assert!(zip_bytes.windows(6).any(|w| w == b"ID3\x03\x00\x00"));

    // Corrupt the archived MP3 and run a real integrity check: the album must
    // now be blocked from album ZIP export and counted as skipped.
    let path = files_named(&root.path().join("archive"), "01 - Lossy Track.mp3")
        .pop()
        .unwrap();
    std::fs::write(path, b"corrupted mp3 bytes").unwrap();
    service
        .verify_integrity(&actor, item_id, &command())
        .unwrap();

    let blocked_coverage = service.music_album_coverage(&actor, item_id).unwrap();
    assert!(!blocked_coverage.album_zip_available);
    assert!(blocked_coverage.album_export_profiles.is_empty());

    let blocked_catalog = service
        .collection_music_exports(&actor, collection.id)
        .unwrap();
    assert!(blocked_catalog.albums.is_empty());
    assert_eq!(blocked_catalog.skipped_count, 1);

    let err = service
        .prepare_music_album_zip(
            &actor,
            item_id,
            collector_app::AlbumExportFormat::Default,
            &mut || Ok(()),
        )
        .err()
        .unwrap();
    assert!(matches!(err, Error::Unavailable(_)));
}

#[test]
fn collection_zip_streams_multiple_albums_without_disk_cache() {
    let (_root, _store, actor, service, collection) = setup();
    let flac = include_bytes!("../fixtures/digital-audio/01.flac").as_slice();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let first = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01 - First.flac"],
        &[flac],
    );
    let second = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01 - Second.mp3"],
        &[mp3],
    );
    let id1 = first.summary.target_item_id.unwrap();
    let id2 = second.summary.target_item_id.unwrap();

    let plan = service
        .prepare_music_collection_zip(&actor, collection.id, &[id1, id2], None, &mut || Ok(()))
        .unwrap();
    assert!(plan.download_name.ends_with(".zip"));
    let mut zip_bytes = Vec::new();
    service
        .stream_music_collection_zip(
            &actor,
            plan,
            &mut zip_bytes,
            &mut |_pcm, _frames, _meta, _out, _cp| unreachable!(),
            &mut || Ok(()),
        )
        .unwrap();
    assert_eq!(&zip_bytes[..4], b"PK\x03\x04");
    assert!(zip_bytes.windows(5).any(|w| w == b".flac"));
    assert!(zip_bytes.windows(4).any(|w| w == b".mp3"));
    assert!(zip_bytes.windows(4).any(|w| w == b"PK\x05\x06"));
}
