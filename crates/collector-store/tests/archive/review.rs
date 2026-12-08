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
fn review_cannot_move_another_users_capture() {
    let (_root, store, owner, service, private_collection) = setup();
    let capture = save_capture_record(
        &service,
        &owner,
        Capture {
            purchase: None,
            id: CaptureId::new(),
            collection_id: private_collection.id,
            revision: Revision(0),
            association: CaptureAssociation::default(),
            created_at: chrono::Utc::now(),
            representations: vec![],
        },
        Revision(0),
    )
    .unwrap();
    let attacker_id = store
        .create_user("other", "another long password", true)
        .unwrap();
    let attacker = Principal {
        user_id: attacker_id,
        administrator: true,
        device_id: None,
    };
    let other_collection = service
        .create_collection(
            &test_authentication(&attacker),
            typed_collection("Other"),
            &command(),
        )
        .unwrap();
    assert!(service.capture(&attacker, capture.id).is_err());
    let mut stolen = capture.clone();
    stolen.collection_id = other_collection.id;
    assert!(
        save_capture_record(&service, &attacker, stolen, capture.revision).is_err(),
        "unauthorized capture move was accepted"
    );
}

#[test]
fn review_same_specimen_cannot_belong_to_two_items() {
    let (_root, store, _actor, _service, collection) = setup();
    let mut first = item(collection.id);
    first.specimens.push(Specimen {
        id: SpecimenId::new(),
        label: "copy".into(),
        components: vec![],
        condition: Condition::Unknown,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        private_notes: None,
        loans: vec![],
    });
    let mut second = first.clone();
    second.id = ItemId::new();
    Catalog::save(&*store, first, Revision(0)).unwrap();
    assert!(
        Catalog::save(&*store, second, Revision(0)).is_err(),
        "duplicate physical identity was accepted"
    );
}

#[test]
fn review_capture_links_must_form_chain_when_middle_links_omitted() {
    let (_root, _store, actor, service, collection) = setup();
    let first = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let mut second = item(collection.id);
    let carrier_id = CarrierId::new();
    second.specimens.push(Specimen {
        id: SpecimenId::new(),
        label: "copy".into(),
        components: vec![Component {
            id: ComponentId::new(),
            label: "disc".into(),
            position: 1,
            kind: ComponentKind::OpticalDisc,
            carrier: Some(Carrier {
                id: carrier_id,
                label: "disc".into(),
                kind: CarrierKind::OpticalDisc,
            }),
            migration_provenance: None,
        }],
        condition: Condition::Unknown,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        private_notes: None,
        loans: vec![],
    });
    save_inventory(&service, &actor, second, Revision(0)).unwrap();
    let capture = Capture {
        purchase: None,
        id: CaptureId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        association: CaptureAssociation {
            item_id: Some(first.id),
            carrier_id: Some(carrier_id),
            ..Default::default()
        },
        created_at: chrono::Utc::now(),
        representations: vec![],
    };
    assert!(
        save_capture_record(&service, &actor, capture, Revision(0)).is_err(),
        "links to one item and another item's carrier were accepted"
    );
}

#[test]
fn guided_music_preparation_uses_the_album_batch_and_reuses_its_valid_output() {
    let (_root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let toc = b"TRACK AUDIO\nFILE \"disc.bin\" 00:00:00\n";
    let pcm = vec![0_u8; 2352 * 10];
    let selection = IngestPackageSelection {
        album_tracks: None,
        purchase: None,
        anchor_file_index: Some(0),
        source: ImportSourceSummary {
            kind: ImportSourceKind::Browser,
            label: None,
            package_name: "Prepared album.cue".into(),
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
                name: "disc.toc".into(),
                bytes: ByteLength(toc.len() as u64),
                sha256: None,
            },
        ],
    };
    let unavailable = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![selection.clone()],
            },
        )
        .unwrap();
    assert!(!unavailable.packages[0].preparation_available);
    assert!(matches!(
        service.start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: unavailable,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: true,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![selection],
            },
        )
        .unwrap();
    assert!(plan.packages[0].preparation_available);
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
    service
        .stage_provisional_import_chunk(&actor, id, 2, 0, toc)
        .unwrap();
    let queued = service.ingest_detail(&actor, id).unwrap().summary.work;
    assert!(queued.iter().any(|work| work.kind == "import_analysis"
        && work.state == collector_app::IngestWorkState::Queued));
    assert!(service.run_next_job("guided-preparation-analysis").unwrap());
    assert!(
        service
            .run_next_job("guided-preparation-publication")
            .unwrap()
    );
    assert!(
        service.run_next_job("guided-preparation-batch").unwrap(),
        "{:?}",
        service.ingest_detail(&actor, id).unwrap()
    );
    let during = service.ingest_detail(&actor, id).unwrap();
    let importing_item = during.summary.target_item_id.unwrap();
    assert!(
        service
            .item_presented(&actor, importing_item)
            .unwrap()
            .import_in_progress,
        "Preserved originals do not settle downstream audio preparation"
    );
    let preparation = during
        .steps
        .iter()
        .find(|step| step.step == "preparation")
        .unwrap();
    assert_eq!(preparation.state, collector_app::IngestStepState::Active);
    assert!(preparation.job_id.is_some());
    assert!(
        during
            .summary
            .work
            .iter()
            .any(|work| work.kind == "music_derivative"
                && work.state == collector_app::IngestWorkState::Queued
                && work.jobs == 1),
        "A completed batch admission must still expose its queued track: {:?}",
        during.summary.work
    );
    let observing_service = service.clone();
    let observing_actor = actor.clone();
    *encoder.after_encode.lock().unwrap() = Some(Box::new(move || {
        assert!(
            observing_service
                .item_presented(&observing_actor, importing_item)
                .unwrap()
                .import_in_progress
        );
        let working = observing_service
            .ingest_detail(&observing_actor, id)
            .unwrap();
        assert!(
            working
                .summary
                .work
                .iter()
                .any(|work| work.kind == "music_derivative"
                    && work.state == collector_app::IngestWorkState::Running
                    && work.phase == "preparing_audio"
                    && work.jobs == 1)
        );
    }));
    assert!(service.run_next_job("guided-preparation-track").unwrap());
    service.resume_guided_ingests().unwrap();
    let completed = service.ingest_detail(&actor, id).unwrap();
    assert!(completed.summary.work.is_empty());
    assert_eq!(
        completed.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    assert!(completed.steps.iter().any(|step| {
        step.step == "preparation" && step.state == collector_app::IngestStepState::Succeeded
    }));
    let target = completed.summary.target_item_id.unwrap();
    assert!(
        !service
            .item_presented(&actor, target)
            .unwrap()
            .import_in_progress
    );
    let capture = store.capture(completed.summary.capture_id).unwrap();
    assert_eq!(capture.representations.len(), 2);
    assert_eq!(
        capture.representations[0].role,
        RepresentationRole::PreservationMaster
    );
    assert_eq!(
        capture.representations[1].role,
        RepresentationRole::LosslessDerivative
    );

    let reused = service
        .prepare_music_album(
            &actor,
            target,
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![capture.representations[0].id],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(reused.succeeded, 1);
    assert_eq!(
        reused.members[0].state,
        collector_app::MusicPreparationMemberState::AlreadyAvailable
    );
    assert_eq!(encoder.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn album_batches_fan_out_durably_overlap_without_duplicate_tracks_and_retry_partial_failure() {
    let clock = Arc::new(TestClock::new(chrono::Utc::now().timestamp()));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let plan = service
        .music_album_preparation_plan(&actor, saved.id, &collector_core::ConversionProfile::Flac)
        .unwrap();
    assert_eq!(plan.discs.len(), 1);
    assert_eq!(plan.total_tracks, 2);
    assert!(plan.discs[0].sources[0].default_selected);
    let request = PrepareMusicAlbum {
        profile: collector_core::ConversionProfile::Flac,
        source_representation_ids: vec![imported.representation_id],
    };
    let first = service
        .prepare_music_album(&actor, saved.id, request.clone(), &command())
        .unwrap();
    clock.advance(7);
    let second = service
        .prepare_music_album(&actor, saved.id, request, &command())
        .unwrap();
    assert_ne!(first.batch_id, second.batch_id);
    assert_eq!(first.members.len(), 2);
    assert_eq!(
        first
            .members
            .iter()
            .map(|member| member.job_id)
            .collect::<Vec<_>>(),
        second
            .members
            .iter()
            .map(|member| member.job_id)
            .collect::<Vec<_>>()
    );
    clock.advance(7);
    service.run_next_job("album-fanout-1").unwrap();
    let second = service
        .music_preparation_batch(&actor, second.batch_id)
        .unwrap();
    assert_eq!(second.queued, 2);
    service
        .cancel_music_preparation_batch(&actor, first.batch_id, &command())
        .unwrap();
    service.run_next_job("album-fanout-2").unwrap();
    encoder.broken.store(true, Ordering::SeqCst);
    service.run_next_job("album-track-failure").unwrap();
    encoder.broken.store(false, Ordering::SeqCst);
    service.run_next_job("album-track-success").unwrap();
    let partial = service
        .music_preparation_batch(&actor, second.batch_id)
        .unwrap();
    assert_eq!(partial.failed, 1);
    assert_eq!(partial.succeeded, 1);
    assert!(partial.can_retry);
    service
        .retry_music_preparation_batch(&actor, second.batch_id, &command())
        .unwrap();
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_audio_converter(encoder.clone());
    service.run_next_job("album-restart-retry").unwrap();
    let completed = service
        .music_preparation_batch(&actor, second.batch_id)
        .unwrap();
    assert_eq!(completed.succeeded, 2);
    assert_eq!(completed.failed, 0);
    let attempts = completed
        .members
        .iter()
        .filter_map(|member| member.job_id)
        .map(|id| store.job_record(id, actor.user_id).unwrap())
        .collect::<Vec<_>>();
    let retried = attempts.iter().find(|job| job.attempt == 2).unwrap();
    assert_eq!(
        retried.result.as_ref().unwrap()["prior_failures"][0]["attempt"],
        1
    );
    assert!(
        retried.result.as_ref().unwrap()["prior_failures"][0]["error"]
            .as_str()
            .is_some()
    );

    assert_eq!(encoder.calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        Catalog::capture(store.as_ref(), imported.capture_id)
            .unwrap()
            .representations
            .len(),
        3
    );
}

#[test]
fn album_group_commit_preserves_distinct_inventory_and_guarded_undo() {
    use collector_app::{AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PreviewAlbumGroup};
    let (_root, store, actor, service, collection) = setup();
    let mut left = item(collection.id);
    let mut right = item(collection.id);
    for (inventory, position) in [(&mut left, 1), (&mut right, 2)] {
        inventory.wishlist = false;
        inventory.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: format!("Copy {position}"),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            components: vec![Component {
                id: ComponentId::new(),
                label: format!("Disc {position}"),
                kind: ComponentKind::OpticalDisc,
                position,
                carrier: Some(Carrier {
                    id: CarrierId::new(),
                    kind: CarrierKind::OpticalDisc,
                    label: String::new(),
                }),
                migration_provenance: None,
            }],
            acquisition: None,
            private_notes: Some("Preserved private note".into()),
            loans: vec![],
        });
    }
    let left = Catalog::save(&*store, left, Revision(0)).unwrap();
    let right = Catalog::save(&*store, right, Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            right.id,
            right.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "original.bin".into(),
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
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let right = store.item(right.id).unwrap();
    let original_evidence = store.evidence(right.id).unwrap();
    assert!(!original_evidence.is_empty());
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
    assert!(preview.can_confirm, "{:?}", preview.conflicts);
    let context = command();
    let merged = service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request.clone(),
                token: preview.token.clone(),
            },
            &context,
        )
        .unwrap();
    store.reindex().unwrap();
    assert_eq!(
        store.evidence(right.id).unwrap().len(),
        original_evidence.len()
    );
    assert_eq!(store.item(left.id).unwrap().captures.len(), 1);
    assert_eq!(
        service
            .confirm_album_group(
                &actor,
                ConfirmAlbumGroup {
                    preview: request,
                    token: preview.token
                },
                &context
            )
            .unwrap()
            .group_id,
        merged.group_id
    );
    let destination = Catalog::item(&*store, left.id).unwrap();
    assert_eq!(destination.specimens.len(), 2);
    assert_eq!(destination.specimens[0].id, left.specimens[0].id);
    assert_eq!(
        destination.specimens[1].components[0]
            .carrier
            .as_ref()
            .unwrap()
            .id,
        right.specimens[0].components[0]
            .carrier
            .as_ref()
            .unwrap()
            .id
    );
    let source = Catalog::item(&*store, right.id).unwrap();
    assert!(source.deleted);
    assert_eq!(source.lifecycle.merged_into, Some(left.id));
    assert!(source.specimens.is_empty());
    store.reindex().unwrap();
    assert_eq!(
        serde_json::to_string(&Catalog::item(&*store, left.id).unwrap()).unwrap(),
        serde_json::to_string(&destination).unwrap()
    );
    let _ = merged;
    store.reindex().unwrap();
    assert!(Catalog::item(&*store, right.id).unwrap().deleted);
}

#[test]
fn grouped_distinct_copies_are_established_before_first_package_freezes_revision() {
    grouped_disc_publication_case(false, false, true, true);
}

#[test]
fn grouped_distinct_copies_keep_manual_conflicts_on_retry() {
    grouped_disc_publication_case(true, true, true, true);
}

#[test]
fn album_group_conflicts_copy_assembly_unknown_fields_and_later_edits() {
    use collector_app::{
        AlbumGroupChoices, ConfirmAlbumGroup, GroupConflictKind, GroupDiscPosition, GroupEntry,
        PhysicalSetAssembly, PreviewAlbumGroup,
    };
    let (_root, store, actor, service, collection) = setup();
    let mut inventories = Vec::new();
    for i in 0..2 {
        let mut v = item(collection.id);
        v.title = format!("Manual album {i}");
        v.wishlist = false;
        v.domain.payload = RawJson::from_value(
            serde_json::json!({"future_extension":{"copy":i,"unknown":[null,{"keep":true}]}}),
        );
        v.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: format!("Set {i}"),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            acquisition: None,
            private_notes: None,
            loans: vec![],
            components: vec![Component {
                id: ComponentId::new(),
                label: "Disc".into(),
                kind: ComponentKind::OpticalDisc,
                position: 1,
                carrier: None,
                migration_provenance: None,
            }],
        });
        inventories.push(Catalog::save(&*store, v, Revision(0)).unwrap());
    }
    let left = &inventories[0];
    let right = &inventories[1];
    let mut request = PreviewAlbumGroup {
        destination: left.id,
        entries: inventories
            .iter()
            .map(|i| GroupEntry {
                item_id: i.id,
                expected_revision: i.revision,
            })
            .collect(),
        choices: AlbumGroupChoices::default(),
    };
    let preview = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(!preview.can_confirm);
    assert!(
        preview
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::ManualTitle))
    );
    assert!(
        preview
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::DomainInformation))
    );
    request.choices.title_from = Some(left.id);
    request.choices.domain_from = Some(left.id);
    request.choices.assemblies = vec![PhysicalSetAssembly {
        destination: left.specimens[0].id,
        sources: vec![right.specimens[0].id],
    }];
    let preview = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(
        preview
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::PhysicalInventory))
    );
    request.choices.disc_positions = vec![GroupDiscPosition {
        component_id: right.specimens[0].components[0].id,
        position: 2,
    }];
    let preview = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.conflicts);
    let group = service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request,
                token: preview.token,
            },
            &command(),
        )
        .unwrap();
    let merged = Catalog::item(&*store, left.id).unwrap();
    assert_eq!(merged.specimens.len(), 1);
    assert_eq!(merged.specimens[0].components.len(), 2);
    let _ = group;
    let mut edited = merged.clone();
    edited.subtitle = "Edited after grouping".into();
    Catalog::save(&*store, edited, merged.revision).unwrap();
    store.reindex().unwrap();
    assert_eq!(
        Catalog::item(&*store, left.id).unwrap().subtitle,
        "Edited after grouping"
    );
}

#[test]
fn album_group_keeps_loaned_copies_distinct_and_blocks_contradictory_set_assembly() {
    use collector_app::{
        AlbumGroupChoices, GroupConflictKind, GroupEntry, PhysicalSetAssembly, PreviewAlbumGroup,
    };
    let (_root, store, actor, service, collection) = setup();
    let mut inventories = Vec::new();
    for i in 0..2 {
        let mut v = item(collection.id);
        v.wishlist = false;
        v.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: "Copy".into(),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: if i == 0 {
                Possession::Lent
            } else {
                Possession::Present
            },
            acquisition: None,
            private_notes: None,
            components: vec![],
            loans: if i == 0 {
                vec![Loan {
                    id: LoanId::new(),
                    contact: "A friend".into(),
                    lent_at: chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
                    due_at: None,
                    returned_at: None,
                }]
            } else {
                vec![]
            },
        });
        inventories.push(Catalog::save(&*store, v, Revision(0)).unwrap());
    }
    let mut request = PreviewAlbumGroup {
        destination: inventories[0].id,
        entries: inventories
            .iter()
            .map(|i| GroupEntry {
                item_id: i.id,
                expected_revision: i.revision,
            })
            .collect(),
        choices: AlbumGroupChoices::default(),
    };
    assert!(
        service
            .preview_album_group(&actor, request.clone())
            .unwrap()
            .can_confirm
    );
    request.choices.assemblies = vec![PhysicalSetAssembly {
        destination: inventories[0].specimens[0].id,
        sources: vec![inventories[1].specimens[0].id],
    }];
    assert!(
        service
            .preview_album_group(&actor, request.clone())
            .unwrap()
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::ActiveLoan))
    );
    let mut v = inventories[0].clone();
    v.specimens[0].loans[0].returned_at =
        Some(chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap());
    v.specimens[0].possession = Possession::Elsewhere;
    let rev = v.revision;
    let v = Catalog::save(&*store, v, rev).unwrap();
    request.entries[0].expected_revision = v.revision;
    assert!(
        service
            .preview_album_group(&actor, request)
            .unwrap()
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::Possession))
    );
}

#[test]
fn bulk_parent_cancellation_preserves_later_direct_and_other_batch_requests() {
    use collector_app::{LibrarySelection, StartLibraryPreparation};
    let clock = Arc::new(TestClock::new(chrono::Utc::now().timestamp()));
    let (_root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = store.capture(imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    store.save_capture(capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let request = StartLibraryPreparation {
        profile: collector_core::ConversionProfile::Flac,
        selection: LibrarySelection::Explicit {
            items: vec![saved.id],
        },
        sources: Default::default(),
    };
    let first = service
        .start_library_preparation(&actor, request.clone(), &command())
        .unwrap();
    clock.advance(1);
    let second = service
        .start_library_preparation(&actor, request, &command())
        .unwrap();
    // Both bulk roots precede their album children; both album children precede
    // their track children. Advancing time defeats accidental timestamp equality.
    for _ in 0..4 {
        clock.advance(2);
        assert!(service.run_next_job("shared-bulk-admission").unwrap());
    }
    let child = |id| {
        service
            .bulk_library_members(&actor, id, None, 20)
            .unwrap()
            .items[0]
            .job_id
            .unwrap()
    };
    let first_album = service
        .music_preparation_batch(&actor, child(first.id))
        .unwrap();
    let second_album = service
        .music_preparation_batch(&actor, child(second.id))
        .unwrap();
    assert_eq!(
        first_album.members[0].job_id,
        second_album.members[0].job_id
    );
    let shared = first_album.members[1].job_id.unwrap();
    let original_timestamp = store.job_record(shared, actor.user_id).unwrap().created_at;
    clock.advance(10);
    let direct = service
        .prepare_configured_music_track(
            &actor,
            saved.id,
            imported.capture_id,
            PrepareMusicTrack {
                source_representation_id: imported.representation_id,
                profile: ConversionProfile::Flac,
            },
            first_album.members[0].track_position,
            &command(),
        )
        .unwrap();
    assert_eq!(Some(direct), first_album.members[0].job_id);
    assert_eq!(
        store.job_record(shared, actor.user_id).unwrap().created_at,
        original_timestamp
    );
    service
        .change_bulk_library(&actor, first.id, true, &command())
        .unwrap();
    assert_eq!(
        store.job_record(shared, actor.user_id).unwrap().state,
        JobState::Queued
    );
    clock.advance(2);
    service.cancel_job(&actor, second.id, &command()).unwrap();
    assert_eq!(
        store.job_record(shared, actor.user_id).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        store.job_record(direct, actor.user_id).unwrap().state,
        JobState::Queued
    );
    assert!(
        service
            .run_next_job("direct-survives-bulk-cancellation")
            .unwrap()
    );
    assert_eq!(
        store.job_record(direct, actor.user_id).unwrap().state,
        JobState::Completed
    );
}

#[test]
fn album_group_cannot_assemble_copies_without_known_disc_inventory() {
    use collector_app::{
        AlbumGroupChoices, GroupConflictKind, GroupEntry, PhysicalSetAssembly, PreviewAlbumGroup,
    };
    let (_root, store, actor, service, collection) = setup();
    let mut entries = Vec::new();
    for label in ["Uncatalogued first copy", "Uncatalogued second copy"] {
        let mut inventory = item(collection.id);
        inventory.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: label.into(),
            condition: Condition::Unknown,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            components: vec![],
            acquisition: None,
            private_notes: None,
            loans: vec![],
        });
        entries.push(Catalog::save(store.as_ref(), inventory, Revision(0)).unwrap());
    }
    let preview = service
        .preview_album_group(
            &actor,
            PreviewAlbumGroup {
                destination: entries[0].id,
                entries: entries
                    .iter()
                    .map(|i| GroupEntry {
                        item_id: i.id,
                        expected_revision: i.revision,
                    })
                    .collect(),
                choices: AlbumGroupChoices {
                    assemblies: vec![PhysicalSetAssembly {
                        destination: entries[0].specimens[0].id,
                        sources: vec![entries[1].specimens[0].id],
                    }],
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert!(!preview.can_confirm);
    assert!(
        preview
            .conflicts
            .iter()
            .any(|c| matches!(c.kind, GroupConflictKind::PhysicalInventory))
    );
}

#[test]
fn collection_lists_generic_items_and_music_source_choices_remain_distinct() {
    use collector_app::{
        CollectionListChange as Change, CollectionListPort, CreateCollectionList, ListEntriesQuery,
        UpdateCollectionList,
    };
    let (_root, store, actor, service, collection) = setup();
    let games = service
        .create_collection(
            &store
                .login("owner", "a long test password", "lists")
                .unwrap()
                .1,
            CreateCollectionCommand {
                name: "Games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let mut game = item(games.id);
    game.domain = ModuleData {
        module: ModuleId("org.junk.games".into()),
        schema_version: 1,
        payload: RawJson::from_json("{}").unwrap(),
    };
    let game = save_inventory(&service, &actor, game, Revision(0)).unwrap();
    let list = service
        .create_collection_list(
            &actor,
            games.id,
            CreateCollectionList {
                kind: None,
                name: "To finish".into(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(list.kind, CollectionListKind::Items);
    let updated = service
        .update_collection_list(
            &actor,
            games.id,
            list.id,
            UpdateCollectionList {
                expected_revision: list.revision,
                change: Change::Append {
                    item_id: game.id,
                    source_representation_id: None,
                    track_position: None,
                },
            },
            &command(),
        )
        .unwrap();
    let view = service
        .collection_list_view(
            &actor,
            games.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert!(matches!(
        view.entries.items[0].availability,
        collector_app::ListEntryAvailability::Entry
    ));
    assert!(matches!(
        service.update_collection_list(
            &actor,
            games.id,
            list.id,
            UpdateCollectionList {
                expected_revision: updated.revision,
                change: Change::Append {
                    item_id: game.id,
                    source_representation_id: Some(RepresentationId::new()),
                    track_position: Some(1)
                }
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let first = derivative_import(&service, &actor, collection.id);
    let second = derivative_import(&service, &actor, collection.id);
    for imported in [&first, &second] {
        let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
        let revision = capture.revision;
        capture.association.item_id = Some(album.id);
        Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    }
    let playlist = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Music".into(),
            },
            &command(),
        )
        .unwrap();
    let readiness = service
        .item_presented(&actor, album.id)
        .unwrap()
        .album_playback;
    assert!(matches!(
        readiness,
        Some(collector_app::AlbumPlaybackReadiness::NeedsAttention { .. })
    ));
    // Unlinked originals do not acquire album positions from UUID/discovery order.
    assert!(matches!(
        service.update_collection_list(
            &actor,
            collection.id,
            playlist.id,
            UpdateCollectionList {
                expected_revision: playlist.revision,
                change: Change::Append {
                    item_id: album.id,
                    source_representation_id: None,
                    track_position: None
                }
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
    let added = service
        .update_collection_list(
            &actor,
            collection.id,
            playlist.id,
            UpdateCollectionList {
                expected_revision: playlist.revision,
                change: Change::Append {
                    item_id: album.id,
                    source_representation_id: Some(second.representation_id),
                    track_position: None,
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(added.entry_count, 2);
    let record = store.collection_list(playlist.id).unwrap();
    assert!(record.entries.iter().all(|entry|matches!(entry.target,ListTarget::MusicTrack{source_representation_id,..} if source_representation_id==second.representation_id)));
    assert!(matches!(
        service.update_collection_list(
            &actor,
            collection.id,
            playlist.id,
            UpdateCollectionList {
                expected_revision: added.revision,
                change: Change::Append {
                    item_id: album.id,
                    source_representation_id: Some(first.representation_id),
                    track_position: Some(99)
                }
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn collection_lists_append_several_entries_all_or_none() {
    use collector_app::{
        CollectionListChange as Change, CollectionListPort, CreateCollectionList,
        UpdateCollectionList,
    };
    let (_root, store, actor, service, collection) = setup();
    let games = service
        .create_collection(
            &store
                .login("owner", "a long test password", "lists")
                .unwrap()
                .1,
            CreateCollectionCommand {
                name: "Games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    let game = |title: &str| {
        let mut game = item(games.id);
        game.title = title.into();
        game.domain = ModuleData {
            module: ModuleId("org.junk.games".into()),
            schema_version: 1,
            payload: RawJson::from_json("{}").unwrap(),
        };
        save_inventory(&service, &actor, game, Revision(0)).unwrap()
    };
    let (first, second, third) = (game("First"), game("Second"), game("Third"));
    let elsewhere = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let removed = game("Removed");
    // The removal is what matters here; presenting the removed entry
    // afterwards is outside this test.
    let _ = service.set_item_removed(&actor, removed.id, removed.revision, true, &command());
    assert!(Catalog::item(&*store, removed.id).unwrap().deleted);
    let list = service
        .create_collection_list(
            &actor,
            games.id,
            CreateCollectionList {
                kind: None,
                name: "Backlog".into(),
            },
            &command(),
        )
        .unwrap();
    let append = |revision: Revision, item_ids: Vec<ItemId>| {
        service.update_collection_list(
            &actor,
            games.id,
            list.id,
            UpdateCollectionList {
                expected_revision: revision,
                change: Change::AppendEntries { item_ids },
            },
            &command(),
        )
    };
    // One entry that can't be added refuses the whole change, wherever it
    // sits in the selection: the list keeps its revision and entries.
    for refused in [
        vec![first.id, removed.id, second.id],
        vec![first.id, second.id, elsewhere.id],
        vec![first.id, ItemId::new()],
        vec![first.id, second.id, first.id],
        vec![],
    ] {
        assert!(append(list.revision, refused).is_err());
        let record = store.collection_list(list.id).unwrap();
        assert_eq!(record.revision, list.revision);
        assert!(record.entries.is_empty());
    }
    let too_many = (0..=collector_app::MAX_APPENDED_ENTRIES)
        .map(|_| ItemId::new())
        .collect();
    assert!(matches!(
        append(list.revision, too_many),
        Err(Error::Invalid(_))
    ));
    let added = append(list.revision, vec![third.id, first.id, second.id]).unwrap();
    assert_eq!(added.entry_count, 3);
    assert_eq!(added.revision, Revision(list.revision.0 + 1));
    let record = store.collection_list(list.id).unwrap();
    let order: Vec<ItemId> = record
        .entries
        .iter()
        .map(|entry| match entry.target {
            ListTarget::Item { item_id } => item_id,
            _ => panic!("a games list holds whole entries"),
        })
        .collect();
    assert_eq!(order, vec![third.id, first.id, second.id]);
    // A stale revision is a conflict, not a second copy.
    assert!(matches!(
        append(list.revision, vec![first.id]),
        Err(Error::Conflict)
    ));
}

#[test]
fn collection_lists_follow_merged_capture_ownership_and_guarded_undo() {
    use collector_app::{
        AlbumGroupChoices, CollectionListChange as Change, ConfirmAlbumGroup, CreateCollectionList,
        GroupEntry, ListEntriesQuery, PreviewAlbumGroup, UpdateCollectionList,
    };
    let (_root, store, actor, service, collection) = setup();
    let left = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let right = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(left.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let list = service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Across grouping".into(),
            },
            &command(),
        )
        .unwrap();
    service
        .update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: list.revision,
                change: Change::Append {
                    item_id: left.id,
                    source_representation_id: None,
                    track_position: None,
                },
            },
            &command(),
        )
        .unwrap();
    let preview = PreviewAlbumGroup {
        destination: right.id,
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
    let checked = service
        .preview_album_group(&actor, preview.clone())
        .unwrap();
    assert!(checked.can_confirm, "{:?}", checked.conflicts);
    let merged = service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview,
                token: checked.token,
            },
            &command(),
        )
        .unwrap();
    let view = service
        .collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert_eq!(view.entries.items.len(), 2);
    assert!(
        view.entries
            .items
            .iter()
            .all(|entry| entry.item_id == Some(right.id))
    );
    let _ = merged;
    let missing = CollectionService::new(store.clone(), Arc::new(Registry::default()));
    let view = missing
        .collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert!(view.entries.items.iter().all(|entry| matches!(
        entry.availability,
        collector_app::ListEntryAvailability::ModuleUnavailable
    )));
    service
        .set_item_removed(
            &actor,
            right.id,
            Catalog::item(store.as_ref(), right.id).unwrap().revision,
            true,
            &command(),
        )
        .unwrap();
    let view = service
        .collection_list_view(
            &actor,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None,
            },
        )
        .unwrap();
    assert!(
        view.entries
            .items
            .iter()
            .all(|entry| entry.item_id.is_none()
                && matches!(
                    entry.availability,
                    collector_app::ListEntryAvailability::EntryRemoved
                ))
    );
}

#[test]
fn collection_lists_block_partial_disc_expansion_when_originals_are_missing() {
    use collector_app::{
        CollectionListChange as Change, CollectionListPort, CreateCollectionList,
        UpdateCollectionList,
    };
    for prepared_tracks in 0..=2 {
        let (root, store, actor, service, collection) = setup();
        let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        let imported = derivative_import(&service, &actor, collection.id);
        let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
        let revision = capture.revision;
        capture.association.item_id = Some(album.id);
        Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
        let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
        for position in 1..=prepared_tracks {
            service
                .prepare_music_derivative(
                    &actor,
                    imported.capture_id,
                    derivative_command(&imported, position),
                    &command(),
                )
                .unwrap();
        }
        while service.run_next_job("list-partial-source").unwrap() {}
        let readiness = service
            .item_presented(&actor, album.id)
            .unwrap()
            .album_playback
            .unwrap();
        // While the originals exist, unprepared tracks play through live
        // conversion, so the album is ready however many tracks were saved.
        assert!(matches!(
            readiness,
            collector_app::AlbumPlaybackReadiness::Ready
        ));
        let pcm: Vec<u8> = (0..5 * 588)
            .flat_map(|i| [i as u8, 0x80, 0xff, 0x7f])
            .collect();
        let payload = find_file_with_bytes(&root.path().join("archive"), &pcm).unwrap();
        std::fs::remove_file(&payload).unwrap();
        for source in [None, Some(imported.representation_id)] {
            let list = service
                .create_collection_list(
                    &actor,
                    collection.id,
                    CreateCollectionList {
                        kind: None,
                        name: "Complete disc scope".into(),
                    },
                    &command(),
                )
                .unwrap();
            let request = UpdateCollectionList {
                expected_revision: list.revision,
                change: Change::Append {
                    item_id: album.id,
                    source_representation_id: source,
                    track_position: None,
                },
            };
            let result =
                service.update_collection_list(&actor, collection.id, list.id, request, &command());
            if prepared_tracks == 2 {
                assert_eq!(result.unwrap().entry_count, 2);
            } else {
                assert!(matches!(result, Err(Error::Invalid(_))));
                assert!(store.collection_list(list.id).unwrap().entries.is_empty());
                if prepared_tracks == 1 {
                    let single = service
                        .update_collection_list(
                            &actor,
                            collection.id,
                            list.id,
                            UpdateCollectionList {
                                expected_revision: list.revision,
                                change: Change::Append {
                                    item_id: album.id,
                                    source_representation_id: Some(imported.representation_id),
                                    track_position: Some(1),
                                },
                            },
                            &command(),
                        )
                        .unwrap();
                    assert_eq!(single.entry_count, 1);
                }
            }
        }
        // Restoring the original makes both recorded tracks available to expand
        // again, without requiring new preparation or a payload integrity scan.
        std::fs::write(payload, &pcm).unwrap();
        let list = service
            .create_collection_list(
                &actor,
                collection.id,
                CreateCollectionList {
                    kind: None,
                    name: "Restored disc".into(),
                },
                &command(),
            )
            .unwrap();
        assert_eq!(
            service
                .update_collection_list(
                    &actor,
                    collection.id,
                    list.id,
                    UpdateCollectionList {
                        expected_revision: list.revision,
                        change: Change::Append {
                            item_id: album.id,
                            source_representation_id: None,
                            track_position: None,
                        },
                    },
                    &command(),
                )
                .unwrap()
                .entry_count,
            2
        );
    }
}

#[test]
fn automatic_disc_grouping_recovers_existing_metadata_preserves_inventory_and_honors_undo() {
    let (root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7]);
    for inventory in &items[..2] {
        automatic_group_metadata(&service, &actor, inventory, &release);
    }
    // A newly admitted request must settle before a background merge can move its inputs.
    let work = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: work,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(items[0].id),
            kind: "fixture.busy".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    assert!(!store.item(items[0].id).unwrap().deleted);
    let claim = store
        .claim_job("finish-before-grouping", 30)
        .unwrap()
        .unwrap();
    store
        .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
        .unwrap();
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service.reconcile_automatic_album_groups().unwrap();
    let destination = items[..2]
        .iter()
        .map(|item| store.item(item.id).unwrap())
        .find(|item| !item.deleted)
        .unwrap();
    assert_eq!(destination.captures.len(), 2);
    assert!(destination.lifecycle.merge_group.is_some());
    assert_eq!(destination.specimens.len(), 2);
    assert!(destination.specimens.iter().all(|copy| {
        copy.private_notes
            .as_deref()
            .unwrap()
            .starts_with("Retain note")
    }));
    let original_files = items
        .iter()
        .flat_map(|item| {
            item.captures
                .iter()
                .flat_map(|capture| capture.representations.clone())
        })
        .collect::<Vec<_>>();
    // A later disc joins the existing destination rather than creating a second album.
    automatic_group_metadata(&service, &actor, &items[2], &release);
    service.reconcile_automatic_album_groups().unwrap();
    let album = store.item(destination.id).unwrap();
    assert_eq!(album.captures.len(), 3);
    assert_eq!(album.specimens.len(), 3);
    let revision = album.revision;
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(store.item(album.id).unwrap().revision, revision);
    for source in original_files {
        let current = album
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
            .find(|r| r.id == source.id)
            .unwrap();
        assert_eq!(
            serde_json::to_value(current).unwrap(),
            serde_json::to_value(source).unwrap()
        );
    }
    store.reindex().unwrap();
    let current = store.item(album.id).unwrap();
    let split_capture = items[2].captures[0].id;
    let split = service
        .split_item_captures(
            &actor,
            album.id,
            collector_app::SplitItemCaptures {
                expected_revision: current.revision,
                capture_ids: vec![split_capture],
                preserve_release: false,
            },
            &command(),
        )
        .unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(store.item(album.id).unwrap().captures.len(), 2);
    assert!(
        store
            .item(split.new_item_id)
            .unwrap()
            .lifecycle
            .automatic_grouping_disabled
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service.reconcile_automatic_album_groups().unwrap();
    assert!(!store.item(split.new_item_id).unwrap().deleted);
}

#[test]
fn automatic_disc_grouping_leaves_duplicates_conflicts_and_incomplete_matches_for_review() {
    for problem in [
        "duplicate",
        "disc-conflict",
        "layout",
        "manual",
        "unknown",
        "release-group",
    ] {
        let (_root, store, actor, service, collection) = setup();
        let (items, mut release) = automatic_group_sources(
            &store,
            &actor,
            &service,
            collection.id,
            if problem == "duplicate" {
                &[5, 5]
            } else {
                &[5, 6]
            },
        );
        if problem == "disc-conflict" {
            let duplicate = release.media[0].disc_ids[0].clone();
            release.media[1].disc_ids.push(duplicate);
        }
        if problem == "duplicate" {
            release.media[1].disc_ids = vec!["OtherDiscId".into()];
        }
        if problem == "layout" {
            release.media[1].tracks.pop();
        }
        automatic_group_metadata(&service, &actor, &items[0], &release);
        if problem == "release-group" {
            release.release_group_id = Some("66666666-6666-4666-8666-666666666666".into());
        }
        automatic_group_metadata(&service, &actor, &items[1], &release);
        if problem == "manual" {
            for (index, item) in items.iter().enumerate() {
                let record = store
                    .metadata_authority(collection.id, item.id)
                    .unwrap()
                    .unwrap();
                service
                    .update_metadata_authority(
                        &actor,
                        item.id,
                        UpdateMetadataAuthorityCommand {
                            expected_revision: record.revision,
                            change: MetadataAuthorityChange::SetFieldOverride {
                                field: MetadataField::Title,
                                value: format!("My title {index}"),
                                language: None,
                            },
                        },
                        &command(),
                    )
                    .unwrap();
            }
        }
        if problem == "unknown" {
            let mut item = store.item(items[1].id).unwrap();
            let revision = item.revision;
            item.domain.payload = RawJson::from_json(r#"{"future":{"ordered":[2,1]}}"#).unwrap();
            Catalog::save(&*store, item, revision).unwrap();
        }
        service.reconcile_automatic_album_groups().unwrap();
        assert!(
            items
                .iter()
                .all(|item| !store.item(item.id).unwrap().deleted),
            "unsafe auto-group for {problem}"
        );
    }
}

#[test]
fn automatic_group_candidates_are_paged_and_require_a_current_curator() {
    use collector_app::AlbumGroupingPort;
    let (_root, store, actor, service, collection) = setup();
    for index in 0..2 {
        let (items, mut release) =
            automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
        if index == 1 {
            release.release_group_id = Some("77777777-7777-4777-8777-777777777777".into());
        }
        for item in &items {
            automatic_group_metadata(&service, &actor, item, &release);
        }
    }
    let curator = store
        .create_user("automatic-curator", "a long test password", false)
        .unwrap();
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        curator,
        Revision(0),
        Some(Role::Curator),
    )
    .unwrap();
    let first = store.automatic_album_group_candidates(None, 1).unwrap();
    assert_eq!(first.len(), 1);
    let second = store
        .automatic_album_group_candidates(Some(first[0].item_id), 1)
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].item_id, second[0].item_id);
    assert!(
        store
            .automatic_album_group_candidates(Some(second[0].item_id), 1)
            .unwrap()
            .is_empty()
    );
    let grant = store
        .grant_for_user(collection.id, curator)
        .unwrap()
        .unwrap();
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        curator,
        grant.revision,
        Some(Role::Viewer),
    )
    .unwrap();
    let current = store.automatic_album_group_candidates(None, 10).unwrap();
    assert_eq!(current.len(), 2);
    assert!(
        current
            .iter()
            .all(|candidate| candidate.user_id == actor.user_id)
    );
    service.reconcile_automatic_album_groups().unwrap();
}

#[test]
fn automatic_disc_grouping_keeps_unproven_alternatives_until_an_album_is_chosen() {
    for conflicting in [false, true] {
        let (_root, store, actor, service, collection) = setup();
        let (items, release) =
            automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
        let mut alternative = automatic_group_alternative(&release);
        if conflicting {
            let duplicate = alternative.media[0].disc_ids[0].clone();
            alternative.media[1].disc_ids.push(duplicate);
        } else {
            // An advertised album option lacks the track coverage needed to
            // prove membership. Missing coverage cannot eliminate that option.
            for medium in &mut alternative.media {
                medium.tracks.pop();
            }
        }
        let mut choices = Vec::new();
        for item in &items {
            choices.push(automatic_group_metadata_options(
                &service,
                &actor,
                item,
                &[release.clone(), alternative.clone()],
            ));
        }
        service.reconcile_automatic_album_groups().unwrap();
        assert_eq!(automatic_group_live(&store, &items).len(), 2);
        for item in &items {
            let view = service.metadata_view(&actor, item.id).unwrap();
            assert_eq!(view.display.resolution, MetadataResolutionKind::Tentative);
            assert_eq!(view.current_candidates.len(), 2);
        }
        // An explicit choice can still establish a unique compatible target;
        // the other entry's incomplete alternative must not veto that choice.
        automatic_group_select(&service, &actor, &items[0], &choices[0][0]);
        service.reconcile_automatic_album_groups().unwrap();
        assert_eq!(automatic_group_live(&store, &items).len(), 1);
    }
}

#[test]
fn automatic_disc_grouping_accepts_equivalent_manual_release_and_version_choices() {
    for different_release in [false, true] {
        let (_root, store, actor, service, collection) = setup();
        let (items, release) =
            automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
        let mut other = release.clone();
        if different_release {
            other.release_id = "22222222-2222-4222-8222-222222222222".into();
        }
        other.title = "Chosen translated title".into();
        other.language = Some("ja".into());
        let first = automatic_group_metadata_options(&service, &actor, &items[0], &[release]);
        let second = automatic_group_metadata_options(&service, &actor, &items[1], &[other]);
        automatic_group_select(&service, &actor, &items[0], &first[0]);
        automatic_group_select(&service, &actor, &items[1], &second[0]);
        service.reconcile_automatic_album_groups().unwrap();
        let albums = automatic_group_live(&store, &items);
        assert_eq!(albums.len(), 1);
        let view = service.metadata_view(&actor, albums[0].id).unwrap();
        let selected = view.authority.selected_candidate.unwrap();
        assert!(selected == first[0] || selected == second[0]);
        assert_eq!(view.display.resolution, MetadataResolutionKind::Selected);
        assert!(
            view.candidates
                .iter()
                .any(|candidate| candidate.identity == first[0])
        );
        assert!(
            view.candidates
                .iter()
                .any(|candidate| candidate.identity == second[0])
        );
        store.reindex().unwrap();
        assert_eq!(
            service
                .metadata_view(&actor, albums[0].id)
                .unwrap()
                .authority
                .selected_candidate,
            Some(selected)
        );
    }
}

#[test]
fn automatic_disc_grouping_reassesses_unresolved_siblings_after_a_manual_choice() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    let alternative = automatic_group_alternative(&release);
    let choices = automatic_group_metadata_options(
        &service,
        &actor,
        &items[0],
        &[release.clone(), alternative.clone()],
    );
    automatic_group_metadata_options(&service, &actor, &items[1], &[release, alternative]);
    automatic_group_select(&service, &actor, &items[0], &choices[0]);
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 1);
    let view = service.metadata_view(&actor, albums[0].id).unwrap();
    assert_eq!(view.authority.selected_candidate, Some(choices[0].clone()));
    assert_eq!(view.current_candidates, vec![choices[0].clone()]);
    assert!(
        view.candidates
            .iter()
            .any(|candidate| candidate.identity == choices[1])
    );
}

#[test]
fn automatic_disc_grouping_does_not_steal_an_unresolved_disc_from_competing_accepted_albums() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 7, 8]);
    let alternative = automatic_group_alternative(&release);
    automatic_group_metadata(&service, &actor, &items[0], &release);
    automatic_group_metadata(&service, &actor, &items[1], &release);
    automatic_group_metadata(&service, &actor, &items[2], &alternative);
    automatic_group_metadata_options(&service, &actor, &items[3], &[release, alternative]);
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 3);
    assert!(albums.iter().any(|album| album.captures.len() == 2));
    assert!(!store.item(items[2].id).unwrap().deleted);
    assert!(!store.item(items[3].id).unwrap().deleted);
    assert_eq!(
        service
            .metadata_view(&actor, items[3].id)
            .unwrap()
            .display
            .resolution,
        MetadataResolutionKind::Tentative
    );
    // A later explicit choice identifies a unique target and triggers attachment.
    let view = service.metadata_view(&actor, items[3].id).unwrap();
    let selected = view
        .candidates
        .iter()
        .find(|candidate| {
            candidate.identity.provider_record_id == "11111111-1111-4111-8111-111111111111"
        })
        .unwrap()
        .identity
        .clone();
    automatic_group_select(&service, &actor, &items[3], &selected);
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 2);
    assert!(albums.iter().any(|album| album.captures.len() == 3));
}

#[test]
fn automatic_disc_grouping_ambiguous_duplicates_and_incompatible_metadata_do_not_veto_a_safe_subset()
 {
    for conflict in ["duplicate", "manual", "unknown", "placement"] {
        let (_root, store, actor, service, collection) = setup();
        let (items, mut release) = automatic_group_sources(
            &store,
            &actor,
            &service,
            collection.id,
            if conflict == "duplicate" {
                &[5, 5, 6, 7]
            } else {
                &[5, 6, 7, 8]
            },
        );
        if conflict == "duplicate" {
            release.media.remove(1);
        }
        for (index, item) in items.iter().enumerate() {
            let mut releases = vec![release.clone()];
            if conflict == "placement" && index < 2 {
                let mut other = release.clone();
                other.release_id = "22222222-2222-4222-8222-222222222222".into();
                other.media[0].disc_ids = release.media[1].disc_ids.clone();
                other.media[1].disc_ids = release.media[0].disc_ids.clone();
                releases.push(other);
            }
            automatic_group_metadata_options(&service, &actor, item, &releases);
            if conflict == "manual" && index < 2 {
                let view = service.metadata_view(&actor, item.id).unwrap();
                service
                    .update_metadata_authority(
                        &actor,
                        item.id,
                        UpdateMetadataAuthorityCommand {
                            expected_revision: view.revision,
                            change: MetadataAuthorityChange::SetFieldOverride {
                                field: MetadataField::Title,
                                value: format!("Different manual choice {index}"),
                                language: None,
                            },
                        },
                        &command(),
                    )
                    .unwrap();
            }
            if conflict == "unknown" && index < 2 {
                let mut item = store.item(item.id).unwrap();
                let revision = item.revision;
                item.domain.payload = RawJson::from_value(serde_json::json!({"future":index}));
                Catalog::save(&*store, item, revision).unwrap();
            }
        }
        service.reconcile_automatic_album_groups().unwrap();
        let albums = automatic_group_live(&store, &items);
        assert_eq!(albums.len(), 3, "{conflict}");
        assert!(
            albums.iter().any(|album| album.captures.len() == 2),
            "{conflict}"
        );
        for item in &items[..2] {
            assert!(!store.item(item.id).unwrap().deleted, "{conflict}");
        }
    }
}

#[test]
fn automatic_disc_grouping_does_not_infer_membership_from_overlapping_options() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    let b = automatic_group_alternative(&release);
    let mut c = b.clone();
    c.release_id = "33333333-3333-4333-8333-333333333333".into();
    c.release_group_id = Some("77777777-7777-4777-8777-777777777777".into());
    automatic_group_metadata_options(&service, &actor, &items[0], &[release.clone(), b]);
    automatic_group_metadata_options(&service, &actor, &items[1], &[release, c]);
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
}

#[test]
fn automatic_disc_grouping_allows_option_dependent_disc_numbers_without_selecting_metadata() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    let mut alternative = automatic_group_alternative(&release);
    alternative.media[0].position = 2;
    alternative.media[1].position = 1;
    for item in &items {
        automatic_group_metadata_options(
            &service,
            &actor,
            item,
            &[release.clone(), alternative.clone()],
        );
    }
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 1);
    let view = service.metadata_view(&actor, albums[0].id).unwrap();
    assert_eq!(view.display.resolution, MetadataResolutionKind::Tentative);
    assert!(
        view.authority.domain_overrides.is_none(),
        "Grouping must not invent a fixed disc assignment across unresolved choices"
    );
}

#[test]
fn automatic_disc_grouping_established_subset_precedes_an_unresolved_duplicate() {
    let (_root, store, actor, service, collection) = setup();
    let (items, mut release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6, 5]);
    release.media.pop();
    let alternative = automatic_group_alternative(&release);
    for item in &items[..2] {
        automatic_group_metadata(&service, &actor, item, &release);
    }
    automatic_group_metadata_options(&service, &actor, &items[2], &[release, alternative]);
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 2);
    assert!(albums.iter().any(|album| album.captures.len() == 2));
    assert!(!store.item(items[2].id).unwrap().deleted);
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
}

#[test]
fn automatic_disc_grouping_does_not_reuse_automatically_cleared_metadata() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    for item in &items {
        automatic_group_metadata(&service, &actor, item, &release);
    }
    let record = store
        .metadata_authority(collection.id, items[0].id)
        .unwrap()
        .unwrap();
    let mut current = store.item(items[0].id).unwrap();
    let revision = current.revision;
    current.lifecycle.automatic_metadata_through = record.revision.0;
    Catalog::save(&*store, current, revision).unwrap();
    let view = service.metadata_view(&actor, items[0].id).unwrap();
    assert!(view.display.candidate.is_none());
    assert!(
        !view.candidates.is_empty(),
        "historical evidence is retained"
    );
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 2);
    // A later deliberate choice can use retained history again.
    automatic_group_select(&service, &actor, &items[0], &view.candidates[0].identity);
    service.reconcile_automatic_album_groups().unwrap();
    assert_eq!(automatic_group_live(&store, &items).len(), 1);
}

#[test]
fn automatic_disc_grouping_does_not_restore_explicit_choices_cleared_by_inventory_reset() {
    let (_root, store, actor, service, collection) = setup();
    let (items, release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    let alternative = automatic_group_alternative(&release);
    for item in &items {
        let choices = automatic_group_metadata_options(
            &service,
            &actor,
            item,
            &[release.clone(), alternative.clone()],
        );
        automatic_group_select(&service, &actor, item, &choices[0]);
        let record = store
            .metadata_authority(collection.id, item.id)
            .unwrap()
            .unwrap();
        let mut current = store.item(item.id).unwrap();
        let revision = current.revision;
        current.lifecycle.reset_fields_through = record.revision.0;
        Catalog::save(&*store, current, revision).unwrap();
        assert_eq!(
            service
                .metadata_view(&actor, item.id)
                .unwrap()
                .display
                .resolution,
            MetadataResolutionKind::Tentative
        );
    }
    service.reconcile_automatic_album_groups().unwrap();
    let albums = automatic_group_live(&store, &items);
    assert_eq!(albums.len(), 1);
    let view = service.metadata_view(&actor, albums[0].id).unwrap();
    assert!(view.authority.selected_candidate.is_none());
    assert_eq!(view.display.resolution, MetadataResolutionKind::Tentative);
}

#[test]
fn accurate_rip_member_pages_skip_exclusions_before_pagination() {
    use collector_app::{
        BulkLibraryKind, BulkLibraryPort, BulkMemberFilter, BulkMemberState, LibrarySelection,
        PreviewBulkLibrary, PrivateBulkLibrary,
    };
    let (_root, store, actor, service, collection) = setup();
    let saved = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
    let preview = service
        .preview_bulk_library(
            &actor,
            PreviewBulkLibrary {
                profile: collector_core::ConversionProfile::Flac,
                kind: BulkLibraryKind::AccurateRip,
                metadata_mode: collector_app::MetadataBatchMode::Lookup,
                acquire_artwork: None,
                selection: LibrarySelection::Explicit {
                    items: vec![saved.id],
                },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(preview.excluded, 1);
    let empty = service
        .bulk_library_members(&actor, preview.id, None, 1)
        .unwrap();
    assert!(empty.items.is_empty());
    assert!(empty.next_cursor.is_none());
    let template = BulkLibraryPort::bulk_library_members(
        &*store,
        actor.user_id,
        preview.id,
        None,
        1,
        BulkMemberFilter::All,
        None,
    )
    .unwrap()
    .items
    .remove(0);
    // A read fixture puts actionable and terminal outcomes between long runs of
    // exclusions. The query must fill pages without exposing or paging over skips.
    let states = [
        BulkMemberState::Ready,
        BulkMemberState::Succeeded,
        BulkMemberState::Failed,
        BulkMemberState::Review,
        BulkMemberState::Cancelled,
    ];
    let members = (0..306)
        .map(|position| {
            let mut member = template.clone();
            member.view.position = position;
            if position % 60 == 59 && position < 300 {
                member.view.state = states[(position / 60) as usize];
            }
            member
        })
        .collect::<Vec<_>>();
    for kind in [BulkLibraryKind::AccurateRip, BulkLibraryKind::Metadata] {
        let mut summary = preview.clone();
        summary.id = JobId::new();
        summary.kind = kind;
        summary.selected = 306;
        summary.excluded = 301;
        BulkLibraryPort::freeze_bulk_library(
            &*store,
            PrivateBulkLibrary {
                user_id: actor.user_id,
                summary: summary.clone(),
            },
            members.clone(),
        )
        .unwrap();
        if kind == BulkLibraryKind::Metadata {
            let page = service
                .bulk_library_members(&actor, summary.id, None, 2)
                .unwrap();
            assert_eq!(page.items.len(), 2);
            assert!(
                page.items
                    .iter()
                    .all(|m| m.state == BulkMemberState::Excluded)
            );
            assert!(page.next_cursor.is_some());
            continue;
        }
        let mut after = None;
        let mut seen = Vec::new();
        loop {
            let page = service
                .bulk_library_members(&actor, summary.id, after, 2)
                .unwrap();
            assert_eq!(page.items.len(), if seen.len() == 4 { 1 } else { 2 });
            seen.extend(page.items.into_iter().map(|m| (m.position, m.state)));
            let Some(next) = page.next_cursor else {
                break;
            };
            after = Some(next.parse().unwrap());
        }
        assert_eq!(
            seen,
            states
                .into_iter()
                .enumerate()
                .map(|(i, state)| ((i as u32 + 1) * 60 - 1, state))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn digital_album_matching_uses_real_audio_and_applies_reviewed_tracks_without_rewriting_masters() {
    digital_matching_full_workflow(false, false, DigitalDiscoveryScenario::Normal);
}
#[test]
fn digital_album_partial_recognition_accepts_only_complete_reviewed_assignments() {
    digital_matching_full_workflow(false, true, DigitalDiscoveryScenario::Normal);
}

#[test]
fn large_reviewed_music_package_admits_analysis_without_copying_its_inventory() {
    let (_root, store, actor, service, collection) = setup();
    let mp3 = include_bytes!("../fixtures/digital-audio/02.mp3").as_slice();
    let names = (1..=310)
        .map(|index| {
            format!(
                "MP3/{index:03} - {}.mp3",
                "Long soundtrack filename ".repeat(7)
            )
        })
        .collect::<Vec<_>>();
    let names_ref = names.iter().map(String::as_str).collect::<Vec<_>>();
    let mut files: Vec<&[u8]> = vec![b"invalid alternate MP3"; names.len()];
    files[309] = mp3;
    let detail = admit_digital_test_package_with_review(
        &service,
        &actor,
        collection.id,
        &names_ref,
        &files,
        |_| None,
        Some(vec![collector_modules::music::files::MusicImportTrack {
            file_name: names[309].clone(),
            disc_position: None,
            display_position: None,
        }]),
    );
    let job = detail
        .import
        .analysis_job_id
        .expect("analysis job was admitted");
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let item = detail.summary.target_item_id.unwrap();
    let saved = store.item(item).unwrap();
    assert_eq!(
        saved.captures[0].representations[0].files.len(),
        names.len()
    );
    let album = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(album.tracks.len(), 1);
    assert!(matches!(
        album.tracks[0].state,
        collector_app::MusicTrackAvailabilityState::Available {
            file_index: 309,
            ..
        }
    ));
}

#[test]
fn saved_formats_list_their_origin_and_can_be_removed_without_touching_originals() {
    let (_root, store, actor, service, collection) = setup();
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(album.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    while service.run_next_job("saved-formats").unwrap() {}
    let query = collector_app::SavedFormatsQuery {
        collection_id: Some(collection.id),
        ..Default::default()
    };
    let page = service.saved_formats(&actor, query.clone()).unwrap();
    assert_eq!(page.items.len(), 1);
    let listed = &page.items[0];
    assert_eq!(listed.item_id, album.id);
    let flac = &listed.formats[0];
    assert_eq!(flac.profile, ConversionProfile::Flac);
    assert_eq!(flac.tracks, 1);
    assert_eq!(
        flac.requested_by,
        vec![collector_core::FormatRequest::Track]
    );
    assert!(!flac.unknown_origin);
    // One of the album's tracks is saved, so the format is partial.
    assert!(listed.album_tracks > flac.tracks);
    assert_eq!(
        service
            .saved_formats(
                &actor,
                collector_app::SavedFormatsQuery {
                    partial_only: true,
                    ..query.clone()
                }
            )
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(page.totals.len(), 1);
    assert_eq!(page.totals[0].albums, 1);
    assert_eq!(page.totals[0].bytes, flac.bytes);
    // The Files tab asks for one entry: that entry only, totals included.
    let one = service
        .saved_formats(
            &actor,
            collector_app::SavedFormatsQuery {
                item_id: Some(album.id),
                ..query.clone()
            },
        )
        .unwrap();
    assert_eq!(one.items.len(), 1);
    assert_eq!(one.totals[0].bytes, flac.bytes);
    let other = service
        .saved_formats(
            &actor,
            collector_app::SavedFormatsQuery {
                item_id: Some(collector_core::ItemId::new()),
                ..query.clone()
            },
        )
        .unwrap();
    assert!(other.items.is_empty() && other.totals.is_empty());
    let stranger = Principal {
        user_id: store
            .create_user("formats-stranger", "a long stranger password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.saved_formats(&stranger, query.clone()),
        Err(Error::NotFound)
    ));
    let target = &flac.captures[0];
    let before = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let payload_of = |role_is_original: bool| {
        let id = before
            .representations
            .iter()
            .find(|r| (r.role == RepresentationRole::PreservationMaster) == role_is_original)
            .unwrap()
            .id;
        walkdir_find(&_root.path().join("archive"), &id.to_string())
    };
    let copy_folder = payload_of(false).expect("saved copy folder");
    let original_folder = payload_of(true).expect("original folder");
    let removed = service
        .remove_saved_format(
            &actor,
            album.id,
            collector_app::RemoveSavedFormat {
                capture_id: target.capture_id,
                expected_revision: target.revision,
                profile: ConversionProfile::Flac,
            },
            &command(),
        )
        .unwrap();
    assert!(removed.album.formats.is_empty());
    // The copy's files are gone and the space is reported; the originals stay.
    assert!(!copy_folder.exists());
    assert_eq!(removed.freed_bytes, flac.bytes);
    assert!(original_folder.exists());
    let capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    assert!(
        capture
            .representations
            .iter()
            .any(|r| r.role == RepresentationRole::PreservationMaster)
    );
    assert!(capture.representations.iter().all(|r| r.profile.is_none()));
    assert!(
        service
            .saved_formats(&actor, query)
            .unwrap()
            .items
            .is_empty()
    );
    // The original still plays through live conversion.
    assert!(matches!(
        service
            .item_presented(&actor, album.id)
            .unwrap()
            .album_playback,
        Some(collector_app::AlbumPlaybackReadiness::Ready)
    ));
    // A stale revision is refused rather than removing from a newer capture.
    assert!(
        service
            .remove_saved_format(
                &actor,
                album.id,
                collector_app::RemoveSavedFormat {
                    capture_id: target.capture_id,
                    expected_revision: target.revision,
                    profile: ConversionProfile::Flac,
                },
                &command(),
            )
            .is_err()
    );
    // The same format can be made again. The removed copy's records stay in
    // the archive, so the new copy gets its own identity.
    service
        .prepare_music_derivative(
            &actor,
            imported.capture_id,
            derivative_command(&imported, 1),
            &command(),
        )
        .unwrap();
    while service.run_next_job("saved-formats-again").unwrap() {}
    let again = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let remade = again
        .representations
        .iter()
        .find(|r| r.profile == Some(ConversionProfile::Flac))
        .expect("format made again");
    assert!(!before.representations.iter().any(|r| r.id == remade.id));
    assert!(payload_of_id(&_root, remade.id).is_some());
    // Reopening validates every listed copy against its records.
    drop(service);
    drop(store);
    Store::open(_root.path().join("archive"), _root.path().join("state")).unwrap();
}

#[test]
fn review_lists_blocked_entries_first_across_pages() {
    let (root, _store, actor, service, _collection) = setup();
    let collection = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Review order games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    // Alphabetically first, but only needs a decision (a malformed header).
    let decision = import_identified_game(
        &service,
        &actor,
        collection.id,
        "Alpha.nes",
        &[("Alpha.nes", b"NES\x1a\x01")],
    );
    // Two CUE sheets: the main file must be chosen before anything else.
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
    let blocked = import_identified_game(
        &service,
        &actor,
        collection.id,
        "Zeta",
        &[
            ("Zeta/one.cue", cue),
            ("Zeta/two.cue", cue),
            ("Zeta/disc.bin", &[0_u8; 2352]),
        ],
    );
    let query = |cursor: Option<String>| collector_app::MetadataCareQuery {
        collection_id: Some(collection.id),
        needs_attention: true,
        search: String::new(),
        reason: None,
        level: None,
        setup_system: None,
        intake_id: None,
        include_polish: false,
        metadata_status: None,
        module: None,
        item_id: None,
        cursor,
        limit: Some(1),
    };
    let first = service.metadata_care(&actor, query(None)).unwrap();
    assert_eq!(first.items[0].id, blocked, "{:?}", first.items[0].reasons);
    assert!(
        first.items[0]
            .reasons
            .iter()
            .any(|reason| reason.code == collector_modules::games::NEEDS_MAIN_FILE)
    );
    let second = service
        .metadata_care(&actor, query(first.next_cursor.clone()))
        .unwrap();
    assert_eq!(second.items[0].id, decision);
    assert!(second.next_cursor.is_none());
    let revision = service.preparation_revision().unwrap();
    // A CD that is recognized but has no catalog waits on setup, grouped by
    // the catalogs that could settle it.
    let waiting = import_identified_game(
        &service,
        &actor,
        collection.id,
        "Middle",
        &[("Middle/game.cue", cue), ("Middle/disc.bin", &[0_u8; 2352])],
    );
    let counts = service
        .review_counts(&actor, review_counts_query(collection.id, None))
        .unwrap();
    assert_eq!(counts.setup, 1, "{counts:?}");
    assert_eq!(counts.setup_systems.len(), 1);
    assert_eq!(counts.setup_systems[0].key, "ps1,saturn,segacd");
    assert_eq!(counts.setup_systems[0].systems.len(), 3);
    assert_eq!(counts.setup_systems[0].entries, 1);
    // A cursor resumes after its sort key, so a change to the library
    // between pages (here, the import above) does not end it.
    assert_ne!(revision, service.preparation_revision().unwrap());
    let resumed = service
        .metadata_care(&actor, query(first.next_cursor.clone()))
        .unwrap();
    assert_eq!(resumed.items[0].id, decision);
    // Narrowed to one entry, the list says whether that entry is in it
    // under the same filters.
    let only = |item, search: &str| {
        service
            .metadata_care(
                &actor,
                collector_app::MetadataCareQuery {
                    item_id: Some(item),
                    search: search.into(),
                    ..query(None)
                },
            )
            .unwrap()
            .items
            .iter()
            .map(|i| i.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(only(decision, ""), vec![decision]);
    assert_eq!(only(blocked, ""), vec![blocked]);
    assert!(
        only(decision, "Zeta").is_empty(),
        "the other filters still apply"
    );
    let listed = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                needs_attention: false,
                level: Some(collector_app::ReviewLevel::Setup),
                setup_system: Some("ps1,saturn,segacd".into()),
                limit: Some(10),
                ..query(None)
            },
        )
        .unwrap();
    assert_eq!(
        listed.items.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![waiting]
    );
    // Filtering Needs you by that catalog shows the entry waiting for it,
    // and the count is exactly that row.
    let shown = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                setup_system: Some("ps1,saturn,segacd".into()),
                limit: Some(10),
                ..query(None)
            },
        )
        .unwrap();
    assert_eq!(
        shown.items.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![waiting]
    );
    let filtered = service
        .review_counts(
            &actor,
            collector_app::ReviewCountsQuery {
                setup_system: Some("ps1,saturn,segacd".into()),
                ..review_counts_query(collection.id, None)
            },
        )
        .unwrap();
    assert_eq!(filtered.needs_you, 1, "{filtered:?}");
    assert_eq!(filtered.needs_you_imports, 0);
    // With nice-to-haves shown, the order puts an entry waiting for setup
    // (a game catalog) before every entry flagged as only a nice-to-have, so
    // it never sits under or splits the "Nice-to-haves" heading. No game
    // reason is a nice-to-have today, so the saved flags are set directly:
    // "Middle" waits and also has a nice-to-have; "Alpha", which sorts
    // before it by name, has only a nice-to-have.
    let catalog = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    catalog
        .execute(
            "UPDATE metadata_health SET polish=1 WHERE item_id=?",
            [waiting.to_string()],
        )
        .unwrap();
    catalog
        .execute(
            "UPDATE metadata_health SET polish=1,needs_attention=0,blocked=0 WHERE item_id=?",
            [decision.to_string()],
        )
        .unwrap();
    drop(catalog);
    let mut rows = Vec::new();
    let mut cursor = None;
    loop {
        let page = service
            .metadata_care(
                &actor,
                collector_app::MetadataCareQuery {
                    include_polish: true,
                    limit: Some(1),
                    ..query(cursor)
                },
            )
            .unwrap();
        rows.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let order = rows
        .iter()
        .map(|row| {
            (
                row.title.clone(),
                row.reasons.iter().map(|r| r.level).collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let at = |id| {
        rows.iter()
            .position(|row| row.id == id)
            .unwrap_or_else(|| panic!("{order:?}"))
    };
    assert!(at(waiting) < at(decision), "{order:?}");
}

#[test]
fn album_groups_are_suggested_from_package_names_for_music_only() {
    let (_root, _store, actor, service, collection) = setup();
    let names = vec![
        "Harbour Lights (Disc 1)".to_string(),
        "Harbour Lights (Disc 2)".to_string(),
        "Other Album".to_string(),
    ];
    let suggested = service
        .suggest_album_groups(
            &actor,
            collector_app::SuggestAlbumGroups {
                collection_id: collection.id,
                names: names.clone(),
            },
        )
        .unwrap();
    assert_eq!(suggested.groups.len(), 1);
    assert_eq!(suggested.groups[0].title, "Harbour Lights");
    assert_eq!(
        suggested.groups[0]
            .members
            .iter()
            .map(|m| (m.index, m.disc))
            .collect::<Vec<_>>(),
        vec![(0, 1), (1, 2)]
    );
    let games = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Suggestion games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .suggest_album_groups(
                &actor,
                collector_app::SuggestAlbumGroups {
                    collection_id: games.id,
                    names,
                },
            )
            .unwrap()
            .groups
            .is_empty()
    );
}

#[test]
fn grouped_disc_folders_without_disc_tags_play_as_one_album() {
    let (_root, store, actor, service, collection) = setup();
    // Disc 2 is listed first: the numbers come from the folder names.
    let (intake, items, imports) = import_folders(
        &service,
        &store,
        &actor,
        collection.id,
        &[
            ("Night Songs (Disc 2)", &[("01 - Track 1.wav", WAV)]),
            ("Night Songs (Disc 1)", &[("01 - Track 1.wav", WAV)]),
        ],
        true,
    );
    assert_eq!(items.len(), 1, "one album");
    let item = items[0];
    let snapshot = service.album_playback_snapshot(&actor, item, None).unwrap();
    assert_eq!(snapshot.tracks.len(), 2, "the album plays as a whole");
    assert_eq!(
        snapshot.tracks[0].source_representation_id,
        store
            .import_record(imports[1])
            .unwrap()
            .view
            .representation_id,
        "disc 1 plays first"
    );
    let review = service.metadata_review(&actor, item).unwrap();
    assert!(
        !review.review_reasons.iter().any(|reason| matches!(
            reason.code,
            collector_app::review_reasons::DISCS_NEED_NUMBERS
                | collector_app::review_reasons::ALBUM_PLAYBACK
        )),
        "{:?}",
        review.review_reasons
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // One entry in the batch summary, Done recently and counts.
    let summary = service.intake_review_summary(&actor, intake).unwrap();
    assert!(summary.finished, "{summary:?}");
    assert_eq!(summary.folders, 2);
    assert_eq!(summary.groups.added_count, 1, "{summary:?}");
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
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].id, item);
    assert_eq!(done.items[0].imports, 2);
    let counts = service
        .review_counts(&actor, review_counts_query(collection.id, Some(intake)))
        .unwrap();
    assert_eq!(counts.working, 0);
    assert_eq!(counts.done_recently, 1);
    assert_eq!(counts.needs_you, 0);
    // The switch's count is exactly the rows it adds.
    let with_polish = service
        .metadata_care(
            &actor,
            collector_app::MetadataCareQuery {
                include_polish: true,
                module: None,
                intake_id: Some(intake),
                ..review_query(collection.id)
            },
        )
        .unwrap()
        .items
        .len() as u64;
    assert_eq!(with_polish, counts.needs_you_with_polish);
    assert_eq!(
        counts.needs_you_with_polish,
        counts.needs_you + counts.nice_to_haves
    );
}

#[test]
fn folders_without_playable_audio_get_a_truthful_reason_on_their_entry() {
    use collector_app::{IngestListFilter, IngestListStatus, IngestStepState};
    use collector_modules::review::actions;
    let (_root, store, actor, service, collection) = setup();
    let (_, items, imports) = import_folders(
        &service,
        &store,
        &actor,
        collection.id,
        &[
            ("Not Music", &[("readme.txt", b"liner notes")]),
            ("M4A album", &[("01.m4a", b"m4a"), ("02.m4a", b"m4a")]),
            ("Lone image", &[("disc.bin", b"raw")]),
        ],
        false,
    );
    assert_eq!(items.len(), 3);
    let expected = [
        (
            collector_modules::music::NO_AUDIO,
            "No audio found in this folder (1 text file). The files are saved.",
        ),
        (
            collector_modules::music::UNSUPPORTED_AUDIO,
            "These audio files can't be played yet (2 M4A files). The files are saved.",
        ),
        (
            collector_modules::music::CD_IMAGE_WITHOUT_SHEET,
            "This CD image has no .cue or .toc file saying where its tracks are, so it can't be read (1 BIN file). The files are saved.",
        ),
    ];
    for ((item, import), (code, sentence)) in items.iter().zip(&imports).zip(expected) {
        let detail = service.ingest_detail(&actor, *import).unwrap();
        assert!(
            !detail
                .steps
                .iter()
                .any(|step| step.state == IngestStepState::Failed),
            "{:?}",
            detail.steps
        );
        let review = service.metadata_review(&actor, *item).unwrap();
        assert_eq!(
            review.review_reasons.len(),
            1,
            "{:?}",
            review.review_reasons
        );
        let reason = &review.review_reasons[0];
        assert_eq!(reason.code, code);
        assert_eq!(reason.sentence, sentence);
        assert_eq!(
            reason
                .ways_out
                .iter()
                .map(|way| way.action)
                .collect::<Vec<_>>(),
            [actions::KEEP_FILES_ONLY, actions::DELETE]
        );
        assert_views_agree(&service, &actor, collection.id, *item);
        let presented = service.item_presented(&actor, *item).unwrap();
        assert!(presented.files_only.is_some(), "files only is a plain fact");
        assert!(presented.album_playback.is_none(), "no playback warning");
    }
    // One list: entries carry the reasons; no import row repeats them.
    assert!(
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
            .is_empty()
    );
    // "Keep as files only" leaves Needs you.
    let item = items[0];
    let review = service.metadata_review(&actor, item).unwrap();
    service
        .update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: review.revision,
                change: MetadataAuthorityChange::AcceptReview {
                    reason: review.review_reasons[0].code,
                    state: review.review_state.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .metadata_review(&actor, item)
            .unwrap()
            .review_reasons
            .is_empty()
    );
    let counts = service
        .review_counts(&actor, review_counts_query(collection.id, None))
        .unwrap();
    assert_eq!(counts.needs_you, 2, "{counts:?}");
    // Done recently pages one entry at a time without repeats.
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = service
            .review_done(
                &actor,
                collector_app::ReviewDoneQuery {
                    collection_id: Some(collection.id),
                    cursor,
                    limit: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        seen.extend(page.items.iter().map(|entry| entry.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, vec![item], "only the entry that needs nothing");
}

/// Times Review counts and the first Needs you page over 3,000 entries.
/// Run with `--ignored --nocapture`; prints the numbers.
#[test]
#[ignore]
fn review_counts_and_listing_scale() {
    let (_root, _store, actor, service, collection) = setup();
    for index in 0..3000 {
        let mut inventory = item(collection.id);
        inventory.title = format!("Entry {index:04}");
        save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
    }
    let started = std::time::Instant::now();
    for _ in 0..10 {
        service
            .review_counts(&actor, review_counts_query(collection.id, None))
            .unwrap();
    }
    let counts = started.elapsed() / 10;
    let started = std::time::Instant::now();
    for _ in 0..10 {
        service
            .metadata_care(
                &actor,
                collector_app::MetadataCareQuery {
                    needs_attention: false,
                    level: Some(collector_app::ReviewLevel::Polish),
                    limit: Some(50),
                    ..review_query(collection.id)
                },
            )
            .unwrap();
    }
    let page = started.elapsed() / 10;
    println!("review counts: {counts:?}; first page of 50: {page:?}");
}

/// The startup pass covers every entry of a catalog written before the
/// reason rules changed, without reading files, and resumes if stopped.
#[test]
fn the_startup_pass_gives_every_existing_entry_its_reasons() {
    let (root, store, actor, service, collection) = setup();
    let (_, items, _) = import_folders(
        &service,
        &store,
        &actor,
        collection.id,
        &[
            ("Not Music", &[("readme.txt", b"liner notes")]),
            ("Cover Only", &[("cover.jpg", b"img")]),
        ],
        false,
    );
    drop(service);
    drop(store);
    // The old catalog: no saved facts, and no entry has saved reasons.
    let catalog = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    catalog
        .execute_batch("DELETE FROM metadata_health;")
        .unwrap();
    drop(catalog);
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "DELETE FROM settings WHERE key LIKE 'metadata_health_reasons_v5%'",
            [],
        )
        .unwrap();
    // Pretend a previous run stopped after the first entry.
    let mut ids = items.clone();
    ids.sort();
    private
        .execute(
            "INSERT INTO settings(key,value) VALUES('metadata_health_reasons_v5_after',?)",
            [ids[0].to_string()],
        )
        .unwrap();
    drop(private);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let listed = service
        .metadata_care(&actor, review_query(collection.id))
        .unwrap()
        .items;
    // The resumed pass reached the entries after the saved point; a full
    // pass on the next start reaches the rest.
    assert!(listed.iter().any(|row| row.id == ids[1]), "{listed:?}");
    drop(service);
    drop(store);
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "DELETE FROM settings WHERE key LIKE 'metadata_health_reasons_v5%'",
            [],
        )
        .unwrap();
    drop(private);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let listed = service
        .metadata_care(&actor, review_query(collection.id))
        .unwrap()
        .items;
    assert_eq!(listed.len(), 2, "{listed:?}");
    for row in listed {
        assert_eq!(row.reasons.len(), 1);
        assert!(
            row.reasons[0]
                .sentence
                .starts_with("No audio found in this folder (1 "),
            "{}",
            row.reasons[0].sentence
        );
    }
}

/// A CD whose tracks don't fit the chosen release is a reason on its entry
/// once its tracks are read, in the list and on the entry alike.
#[test]
fn a_disc_that_does_not_fit_the_release_is_a_reason() {
    use collector_modules::review::actions;
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    // The chosen release lists a third track this CD doesn't have.
    let mut release = boxed_release(&[&[]], "1");
    release.media[0]
        .tracks
        .push(collector_modules::music::MusicBrainzTrackObservation {
            position: 3,
            title: "A track this disc doesn't have".into(),
            ..Default::default()
        });
    choose_release(&service, &actor, item, &release);
    assert_eq!(
        service.music_album_coverage(&actor, item).unwrap().sources[0].match_state,
        collector_app::MusicDiscMatchState::TrackLayoutMismatch
    );
    let reason = reason_on(
        &service,
        &actor,
        item,
        collector_modules::music::DISC_MATCH_ISSUE,
    )
    .expect("the disc match problem is a reason");
    assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
    assert_eq!(ways(&reason), [actions::CHOOSE_MATCH, actions::EDIT_TRACKS]);
    assert_views_agree(&service, &actor, collection.id, item);
    // "Choose the release": a version whose disc fits.
    choose_release(
        &service,
        &actor,
        item,
        &boxed_release(&[&[&discs[0].1]], "2"),
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::DISC_MATCH_ISSUE
        )
        .is_none()
    );
}

/// A saved file that no longer matches what was imported is a blocked
/// reason with "Check again"; once a check passes again it is gone.
#[test]
fn integrity_mismatch_is_a_blocked_reason_until_a_check_passes() {
    use collector_modules::review::actions;
    let (root, _store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "changes-on-disk.bin".into(),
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
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let paths = files_named(&root.path().join("archive"), "changes-on-disk.bin");
    assert!(!paths.is_empty());
    for path in &paths {
        std::fs::write(path, b"bad!").unwrap();
    }
    service
        .enqueue_integrity_verification(&actor, saved.id, &command())
        .unwrap();
    while service.run_next_job("integrity").unwrap() {}
    let reason = service
        .metadata_review(&actor, saved.id)
        .unwrap()
        .review_reasons
        .into_iter()
        .find(|reason| reason.code == collector_app::review_reasons::INTEGRITY_MISMATCH)
        .expect("a failed integrity check is a reason");
    assert_eq!(reason.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(
        reason.sentence,
        "A saved file no longer matches what was imported, so it may be damaged."
    );
    assert_eq!(
        reason
            .ways_out
            .iter()
            .map(|way| way.action)
            .collect::<Vec<_>>(),
        [actions::VERIFY_FILES, actions::OPEN_IMPORT]
    );
    assert_views_agree(&service, &actor, collection.id, saved.id);
    // Check again once the file is right: the reason goes.
    for path in &paths {
        std::fs::write(path, b"data").unwrap();
    }
    std::thread::sleep(Duration::from_millis(1100));
    service
        .enqueue_integrity_verification(&actor, saved.id, &command())
        .unwrap();
    while service.run_next_job("integrity").unwrap() {}
    assert!(
        !service
            .metadata_review(&actor, saved.id)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::INTEGRITY_MISMATCH)
    );
}

/// An AccurateRip result that differs from other people's copies is a
/// reason, saved in the same step as the result; "Accept as is" clears it.
#[test]
fn an_accuraterip_mismatch_is_a_reason_until_accepted() {
    use collector_modules::review::actions;
    let (_root, store, actor, base_service, collection) = setup();
    let frames = 451_u64 * 588;
    let pcm = [1_u8, 0, 0, 0].repeat(frames as usize);
    // Everyone else's copy has a different checksum.
    let checksum = ((2940_u64 + (frames - 2940)) * (frames - 5879) / 2) as u32 ^ 0x5555;
    let mut dbar = vec![1];
    for value in [451_u32, 903, 0x0200_0601] {
        dbar.extend_from_slice(&value.to_le_bytes());
    }
    dbar.push(17);
    dbar.extend_from_slice(&checksum.to_le_bytes());
    dbar.extend_from_slice(&0_u32.to_le_bytes());
    let provider = Arc::new(FixtureAccurateRipProvider {
        bytes: dbar,
        unavailable: Arc::new(AtomicBool::new(false)),
        no_data: Arc::new(AtomicBool::new(false)),
    });
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(
            ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            Arc::new(collector_app::BoundedProviderAdapter(provider)),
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
        .unwrap();
    drop(base_service);
    service
        .update_cd_library_settings(
            &actor,
            collection.id,
            collector_app::UpdateCdLibrarySettings {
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
                        package_name: "Mismatched CD".into(),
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
    let import = accepted.imports[0].import_id;
    let item = accepted.imports[0].target_item_id.unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import, 1, 0, &pcm)
        .unwrap();
    drain_imports_and_library(&service);
    let review = service.metadata_review(&actor, item).unwrap();
    let reason = review
        .review_reasons
        .iter()
        .find(|reason| reason.code == collector_modules::music::AUDIO_CHECK_MISMATCH)
        .unwrap_or_else(|| panic!("no mismatch reason: {:?}", review.review_reasons))
        .clone();
    assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
    assert_eq!(
        reason.sentence,
        "AccurateRip found that this rip differs from other people's copies."
    );
    assert_eq!(
        reason
            .ways_out
            .iter()
            .map(|way| way.action)
            .collect::<Vec<_>>(),
        [actions::CHECK_AGAIN, actions::ACCEPT_AS_IS]
    );
    assert_views_agree(&service, &actor, collection.id, item);
    service
        .update_metadata_authority(
            &actor,
            item,
            UpdateMetadataAuthorityCommand {
                expected_revision: review.revision,
                change: MetadataAuthorityChange::AcceptReview {
                    reason: reason.code,
                    state: review.review_state.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    assert!(
        !service
            .metadata_review(&actor, item)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_modules::music::AUDIO_CHECK_MISMATCH)
    );
    assert_views_agree(&service, &actor, collection.id, item);
}

#[test]
fn refreshing_a_chosen_release_that_now_lists_lengths_keeps_it_chosen_with_lengths() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (_, id) = &discs[0];
    // Chosen from a snapshot saved before lengths were kept.
    let old = boxed_release(&[&[id]], "1");
    choose_release(&service, &actor, item, &old);
    let chosen = service
        .metadata_view(&actor, item)
        .unwrap()
        .authority
        .selected_candidate
        .unwrap();
    // The same release read again, now with lengths.
    let mut fresh = old.clone();
    for medium in &mut fresh.media {
        for track in &mut medium.tracks {
            track.length_ms = Some(180_000 + u32::from(track.position));
        }
    }
    let identity = MetadataCandidateIdentity {
        provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
        provider_record_id: fresh.release_id.clone(),
        provider_record_version: Some(Digest::sha256(&serde_json::to_vec(&fresh).unwrap()).hex),
    };
    service
        .refresh_metadata(
            &actor,
            item,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: service.metadata_view(&actor, item).unwrap().revision,
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![MetadataCandidateObservation {
                        identity: identity.clone(),
                        title: MetadataText {
                            value: fresh.title.clone(),
                            language: Some(LanguageTag::new("en").unwrap()),
                        },
                        subtitle: None,
                        artwork: None,
                        complete_identity: true,
                        strength: MatchStrength::Identifier,
                        provider_priority: 1,
                        observation: RawJson::from_value(serde_json::to_value(&fresh).unwrap()),
                    }],
                    raw_observation: RawJson::from_value(
                        serde_json::json!({"fixture":"MusicBrainz refresh"}),
                    ),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    let view = service.metadata_view(&actor, item).unwrap();
    assert_ne!(chosen, identity, "the fixture versions should differ");
    assert_eq!(
        view.authority.selected_candidate,
        Some(identity.clone()),
        "the choice stayed on the version without lengths"
    );
    let candidate = view
        .candidates
        .iter()
        .find(|candidate| candidate.identity == identity)
        .unwrap();
    let release: collector_modules::music::MusicBrainzReleaseObservation =
        candidate.observation.parse().unwrap();
    assert_eq!(release.media[0].tracks[0].length_ms, Some(180_001));
    // The older superseded version is pruned.
    assert_eq!(view.candidates.len(), 1);
    assert!(
        !view
            .candidates
            .iter()
            .any(|candidate| candidate.identity == chosen)
    );
}

#[test]
fn a_disc_id_listed_on_two_discs_is_a_reason() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (source, id) = &discs[0];
    choose_release(&service, &actor, item, &boxed_release(&[&[id], &[id]], "1"));
    disc_match_reason_clears_when_placed(
        &service,
        &actor,
        collection.id,
        item,
        *source,
        collector_app::MusicDiscMatchState::AmbiguousDiscId,
        1,
    );
}

#[test]
fn unplaced_disc_does_not_report_missing_discs() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let (_, disc1_id) = &discs[0];
    let (disc2_source, _) = &discs[1];
    // Disc 1 matches by Disc ID; Disc 2's ID is not listed on the release.
    choose_release(
        &service,
        &actor,
        item,
        &boxed_release(&[&[disc1_id], &[]], "1"),
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_none(),
        "an unplaced CD should not trigger Missing Disc 2"
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::review::reasons::CDS_NEED_PLACING
        )
        .is_some(),
        "unplaced CD should still require placing"
    );
    place_discs(&service, &actor, item, &[(*disc2_source, 2)]);
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_none()
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::review::reasons::CDS_NEED_PLACING
        )
        .is_none()
    );
}

#[test]
fn switching_release_carries_over_compatible_disc_assignments() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let (disc1_source, disc1_id) = &discs[0];
    let (disc2_source, disc2_id) = &discs[1];

    // First choose Official release (only Disc 2's ID is listed) and assign both discs.
    let official = boxed_release(&[&[], &[disc2_id]], "official");
    choose_release(&service, &actor, item, &official);
    place_discs(
        &service,
        &actor,
        item,
        &[(*disc1_source, 1), (*disc2_source, 2)],
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::review::reasons::CDS_NEED_PLACING
        )
        .is_none()
    );

    // Switch to Pseudo-Release with the same 2 media and track counts, where only Disc 1's ID is listed.
    let mut pseudo = boxed_release(&[&[disc1_id], &[]], "pseudo");
    pseudo.release_id = "698393ac-5eb1-4fa8-beda-02633e1f7055".into();
    pseudo.status = Some("Pseudo-Release".into());
    choose_release(&service, &actor, item, &pseudo);

    // Disc 2's compatible assignment carried over, so both discs are placed and playable.
    let coverage = service.music_album_coverage(&actor, item).unwrap();
    let disc2 = coverage
        .sources
        .iter()
        .find(|source| source.source_representation_id == *disc2_source)
        .unwrap();
    assert_eq!(disc2.assigned_medium_position, Some(2));
    assert_eq!(disc2.medium_position, Some(2));
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::review::reasons::CDS_NEED_PLACING
        )
        .is_none()
    );
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_none()
    );
}

#[test]
fn digital_disc_assignment_covers_missing_disc_on_hybrid_album() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (_, disc1_id) = &discs[0];
    let mut cd_only_release = boxed_release(&[&[disc1_id], &[]], "cd-cd");
    cd_only_release.media[0].format = Some("CD".into());
    cd_only_release.media[1].format = Some("CD".into());
    choose_release(&service, &actor, item, &cd_only_release);
    // With only Disc 1 CD imported, Disc 2 is genuinely missing.
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_some()
    );

    // Import a digital audio capture (no CD TOC layout) and assign it to Disc 2.
    let bytes = b"fLaC-placeholder";
    let created = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "disc-2-flac".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "2-01 Bonus.flac".into(),
                    bytes: ByteLength(bytes.len() as u64),
                    sha256: None,
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, created.id, 0, 0, bytes)
        .unwrap();
    let staged = service.provisional_import(&actor, created.id).unwrap();
    let item_revision = store.item(item).unwrap().revision;
    let reviewed = service
        .review_provisional_import(
            &actor,
            created.id,
            ReviewImportCommand {
                expected_revision: staged.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation {
                    item_id: Some(item),
                    ..Default::default()
                },
                expected_item_revision: Some(item_revision),
            },
            &command(),
        )
        .unwrap();
    service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.run_next_job("hybrid-digital-publication").unwrap();
    let coverage = service.music_album_coverage(&actor, item).unwrap();
    let digital_source = coverage
        .sources
        .iter()
        .find(|source| source.recorded_disc_id.is_none())
        .unwrap()
        .source_representation_id;

    // Assign the digital import to Disc 2.
    place_discs(&service, &actor, item, &[(digital_source, 2)]);
    // Because Disc 2 is a CD medium, digital files alone do not satisfy it.
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_some(),
        "CD medium should still expect a disc TOC"
    );

    // When Disc 2 is a non-CD medium (e.g. DVD), digital files cover it.
    let mut hybrid_release = boxed_release(&[&[disc1_id], &[]], "cd-dvd");
    hybrid_release.media[0].format = Some("CD".into());
    hybrid_release.media[1].format = Some("DVD".into());
    choose_release(&service, &actor, item, &hybrid_release);
    assert!(
        reason_on(
            &service,
            &actor,
            item,
            collector_modules::music::MISSING_DISCS
        )
        .is_none(),
        "digital import assigned to a DVD medium should cover Disc 2"
    );
}

#[test]
fn a_disc_placed_against_its_disc_id_is_a_reason() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (source, id) = &discs[0];
    choose_release(&service, &actor, item, &boxed_release(&[&[id], &[]], "1"));
    // The person puts the CD on disc 2, though its ID names disc 1.
    place_discs(&service, &actor, item, &[(*source, 2)]);
    disc_match_reason_clears_when_placed(
        &service,
        &actor,
        collection.id,
        item,
        *source,
        collector_app::MusicDiscMatchState::AssignmentConflictsWithDiscId,
        1,
    );
}

#[test]
fn a_disc_placed_on_a_disc_the_release_lost_is_a_reason() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (source, _) = &discs[0];
    // Neither disc lists this CD's ID, so the person places it on disc 2.
    choose_release(&service, &actor, item, &boxed_release(&[&[], &[]], "1"));
    place_discs(&service, &actor, item, &[(*source, 2)]);
    assert_eq!(
        service.music_album_coverage(&actor, item).unwrap().sources[0].match_state,
        collector_app::MusicDiscMatchState::CuratorAssigned
    );
    // A newer version of the same release has one disc, and the person
    // chooses it: the CD's disc is gone.
    choose_release(&service, &actor, item, &boxed_release(&[&[]], "2"));
    disc_match_reason_clears_when_placed(
        &service,
        &actor,
        collection.id,
        item,
        *source,
        collector_app::MusicDiscMatchState::NeedsAssignment,
        1,
    );
}

#[test]
fn cds_not_placed_on_discs_of_the_release_are_a_reason() {
    use collector_modules::review::{actions, reasons};
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let reason = reason_on(&service, &actor, item, reasons::CDS_NEED_PLACING)
        .expect("two CDs on no disc are a reason");
    assert_eq!(reason.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(ways(&reason), [actions::CHOOSE_MATCH, actions::EDIT_TRACKS]);
    assert_eq!(
        library_playback_agrees(&service, &actor, item, &reason),
        collector_app::AlbumPlaybackIssue::CdDiscsUnplaced
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // "Choose the release": its discs list these CDs' IDs.
    choose_release(
        &service,
        &actor,
        item,
        &boxed_release(&[&[&discs[0].1], &[&discs[1].1]], "1"),
    );
    assert!(reason_on(&service, &actor, item, reasons::CDS_NEED_PLACING).is_none());
    assert!(plays_as_a_whole(&service, &actor, item));
}

#[test]
fn a_library_row_saved_with_the_old_duplicate_disc_issue_asks_for_disc_numbers_again() {
    use collector_app::{IngestAnalysisPolicy, IngestDestination};
    let (root, store, actor, service, collection) = setup();
    // A two-disc set whose discs are both tagged disc 1.
    let policy = (
        IngestAnalysisPolicy::Automatic,
        IngestEnrichmentPolicy::None,
    );
    let (_, item) = guided_folder_import(
        &service,
        &actor,
        collection.id,
        "Set disc A",
        &[(
            "01.flac",
            include_bytes!("../fixtures/digital-audio/01.flac").as_slice(),
        )],
        policy,
        None,
    );
    guided_folder_import(
        &service,
        &actor,
        collection.id,
        "Set disc B",
        &[(
            "01.flac",
            include_bytes!("../fixtures/digital-audio/disc-one-again.flac").as_slice(),
        )],
        policy,
        Some(IngestDestination {
            item_id: item,
            expected_revision: store.item(item).unwrap().revision,
        }),
    );
    drain_imports_and_library(&service);
    let query = BrowseQuery {
        collection_id: Some(collection.id),
        ..Default::default()
    };
    let issue = |service: &CollectionService| {
        service
            .library_entries(&actor, query.clone())
            .unwrap()
            .items
            .into_iter()
            .find(|row| row.id == item)
            .and_then(|row| row.album_playback)
    };
    assert!(matches!(
        issue(&service),
        Some(collector_app::AlbumPlaybackReadiness::NeedsAttention {
            issue: collector_app::AlbumPlaybackIssue::DiscsUnnumbered,
            ..
        })
    ));
    // The cached row as an older release saved it.
    drop(service);
    drop(store);
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let changed = db
        .execute(
            "UPDATE library_entries SET record=replace(record,'\"discs_unnumbered\"','\"duplicate_disc_numbers\"') WHERE item_id=?",
            [item.to_string()],
        )
        .unwrap();
    assert!(changed > 0, "the cached row holds the issue");
    drop(db);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    // Startup marked it to be worked out again: until it is, the row shows
    // no readiness at all, never a choice of which copy plays.
    assert_eq!(issue(&service), None);
    while service.rebuild_next_library_entry().unwrap() {}
    assert!(matches!(
        issue(&service),
        Some(collector_app::AlbumPlaybackReadiness::NeedsAttention {
            issue: collector_app::AlbumPlaybackIssue::DiscsUnnumbered,
            ..
        })
    ));
    // A later start finds nothing left to mark.
    drop(service);
    drop(store);
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let left: i64 = db
        .query_row(
            "SELECT count(*) FROM library_entries WHERE instr(record,'\"duplicate_disc_numbers\"')>0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn tracks_saved_without_reading_are_a_reason_until_read() {
    use collector_modules::review::{actions, reasons};
    let (_root, _store, actor, service, collection) = setup();
    let (import, item) = guided_folder_import(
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
    let reason = reason_on(&service, &actor, item, reasons::TRACKS_NOT_READ)
        .expect("unread tracks are a reason");
    assert_eq!(reason.level, collector_app::ReviewLevel::Blocked);
    assert_eq!(ways(&reason), [actions::RETRY, actions::OPEN_IMPORT]);
    assert_eq!(reason.import_id, Some(import));
    assert_eq!(
        library_playback_agrees(&service, &actor, item, &reason),
        collector_app::AlbumPlaybackIssue::TracksNotRead
    );
    assert_views_agree(&service, &actor, collection.id, item);
    // "Read the tracks".
    service
        .retry_ingest(
            &actor,
            import,
            collector_app::RetryIngestCommand { job_id: None },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, item, reasons::TRACKS_NOT_READ).is_none());
    assert!(plays_as_a_whole(&service, &actor, item));
}

/// The entry's own review works out the track-reading reasons when read, so
/// it is right before the background library build saves them: the strip
/// shows the reason with its ways out at once, and drops it as soon as the
/// tracks are read.
#[test]
fn an_entry_review_works_out_track_reasons_before_the_library_build() {
    use collector_modules::review::{actions, reasons};
    let (root, _store, actor, service, collection) = setup();
    let (import, item) = guided_folder_import(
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
    // As if the library build had not reached the entry yet.
    rusqlite::Connection::open(root.path().join("state/catalog.sqlite"))
        .unwrap()
        .execute(
            "UPDATE metadata_health SET derived_token=NULL,derived_reasons='[]',derived_blocked=0",
            [],
        )
        .unwrap();
    let review = service.metadata_review(&actor, item).unwrap();
    assert!(!review.track_reasons_pending);
    // The reason says it, so the album's own sentence is not repeated.
    assert_eq!(review.album_playback_note, None);
    let reason = review
        .review_reasons
        .iter()
        .find(|reason| reason.code == reasons::TRACKS_NOT_READ)
        .expect("unread tracks are a reason before the build");
    assert_eq!(ways(reason), [actions::RETRY, actions::OPEN_IMPORT]);
    assert_eq!(reason.import_id, Some(import));
    // The build saves the reason; reading the tracks makes that copy old.
    while service.rebuild_next_library_entry().unwrap() {}
    // Read the tracks, then look before the library build runs again.
    service
        .retry_ingest(
            &actor,
            import,
            collector_app::RetryIngestCommand { job_id: None },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    for _ in 0..400 {
        service.resume_guided_ingests().unwrap();
        if !service.run_next_job("review-reasons").unwrap() {
            break;
        }
    }
    service.resume_guided_ingests().unwrap();
    let review = service.metadata_review(&actor, item).unwrap();
    assert!(!review.track_reasons_pending);
    assert_eq!(review.album_playback_note, None);
    assert!(
        review
            .review_reasons
            .iter()
            .all(|reason| reason.code != reasons::TRACKS_NOT_READ)
    );
    assert!(plays_as_a_whole(&service, &actor, item));
}

/// Game identity through guided imports: a catalog match is labelled as an
/// automatic match and needs nobody; no match asks for a name or acceptance;
/// a file of a system with no catalog waits for one, until it is loaded.
#[test]
fn game_identity_follows_the_catalog_and_its_reasons_clear() {
    use collector_modules::review::{actions, reasons};
    let (_root, _store, actor, service, collection) = game_catalog_setup();
    let import = |name: &str, file: &str, bytes: &[u8]| {
        guided_folder_import(
            &service,
            &actor,
            collection.id,
            name,
            &[(file, bytes)],
            (
                collector_app::IngestAnalysisPolicy::Automatic,
                IngestEnrichmentPolicy::Automatic,
            ),
            None,
        )
        .1
    };
    let identity = |item| service.item_presented(&actor, item).unwrap().identity;
    let known = import("Known", "game.gb", b"data");
    assert_eq!(
        service.item_presented(&actor, known).unwrap().title,
        "Known Game"
    );
    assert_eq!(identity(known), IdentityState::Tentative);
    assert!(
        service
            .metadata_review(&actor, known)
            .unwrap()
            .review_reasons
            .iter()
            .all(|reason| reason.level == collector_app::ReviewLevel::Polish),
        "a catalog match needs nobody"
    );

    // "Type a name" answers no match.
    let named = import("Named", "named.gb", b"none");
    assert!(reason_on(&service, &actor, named, reasons::NO_MATCH).is_some());
    let record = service.metadata_view(&actor, named).unwrap();
    service
        .update_metadata_authority(
            &actor,
            named,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "My homebrew game".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, named, reasons::NO_MATCH).is_none());
    assert!(reason_on(&service, &actor, named, reasons::MISSING_NAME).is_none());

    let unknown = import("Unknown", "other.gb", b"nope");
    assert_eq!(identity(unknown), IdentityState::Unidentified);
    let reason = reason_on(&service, &actor, unknown, reasons::NO_MATCH).expect("no match");
    assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
    assert_eq!(ways(&reason), [actions::NAME_IT, actions::ACCEPT_AS_IS]);
    assert_views_agree(&service, &actor, collection.id, unknown);
    // "Accept as is".
    let review = service.metadata_review(&actor, unknown).unwrap();
    service
        .update_metadata_authority(
            &actor,
            unknown,
            UpdateMetadataAuthorityCommand {
                expected_revision: review.revision,
                change: MetadataAuthorityChange::AcceptReview {
                    reason: reasons::NO_MATCH,
                    state: review.review_state.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    drain_imports_and_library(&service);
    assert!(reason_on(&service, &actor, unknown, reasons::NO_MATCH).is_none());

    // A Game Boy catalog says nothing about a Game Gear file.
    let game_gear = import("Game Gear", "thing.gg", b"nope");
    let reason = reason_on(
        &service,
        &actor,
        game_gear,
        collector_modules::games::NO_CATALOG,
    )
    .expect("waits");
    assert_eq!(reason.level, collector_app::ReviewLevel::Setup);
    assert_eq!(ways(&reason), [collector_modules::games::GAME_CATALOGS]);
    assert!(reason.sentence.contains("Game Gear"), "{}", reason.sentence);
    assert_views_agree(&service, &actor, collection.id, game_gear);
    // The entry itself names the system its files point to, as a
    // detection: no catalog confirmed it, so `platform` stays unset.
    let presented = service.item_presented(&actor, game_gear).unwrap();
    assert!(
        presented
            .detected_system
            .as_deref()
            .is_some_and(|system| system.contains("Game Gear")),
        "{:?}",
        presented.detected_system
    );
    assert!(
        !presented
            .effective_metadata
            .domain_fields
            .contains_key("platform")
    );
    // Its import is named by where the files came from; a viewer is not
    // told.
    assert!(!presented.captures.is_empty());
    assert!(
        presented
            .captures
            .iter()
            .all(|capture| capture.origin == Some(collector_app::CaptureSource::Upload))
    );
    let viewer_id = _store
        .create_user("viewer", "another long password", false)
        .unwrap();
    _store
        .grant(collection.id, viewer_id, Role::Viewer)
        .unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    let seen = service.item_presented(&viewer, game_gear).unwrap();
    assert!(seen.captures.iter().all(|capture| capture.origin.is_none()));
    // "Game catalogs": load the Game Gear catalog, then check the file again.
    load_game_catalog(&service, &actor, collection.id, "gg");
    service
        .identify_game_entry(&actor, game_gear, &command())
        .unwrap();
    // A job deferred by a busy database runs a moment later, after the drains
    // have stopped, so keep draining until the reason clears.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        provider_drain(&service);
        drain_imports_and_library(&service);
        if reason_on(
            &service,
            &actor,
            game_gear,
            collector_modules::games::NO_CATALOG,
        )
        .is_none()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the no-catalog reason did not clear after the catalog was loaded"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(identity(game_gear), IdentityState::Tentative);
}

#[test]
fn library_rows_mark_exactly_what_review_lists_under_needs_you() {
    let (_root, store, actor, service, collection) = setup();
    // A hand-entered (wishlist) album has nothing to play, so nothing about
    // its playback can be wrong.
    let entered = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    // Two copies of the same track: the album can't play as a whole until
    // one is chosen, which Review lists under Needs you.
    let flac: &[u8] = include_bytes!("../fixtures/digital-audio/01.flac");
    let blocked = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["01.flac", "alternate.flac"],
        &[flac, flac],
    )
    .summary
    .target_item_id
    .unwrap();
    rebuild_library_summaries(&service);
    assert_eq!(
        service
            .item_presented(&actor, entered.id)
            .unwrap()
            .album_playback,
        None
    );
    let query = BrowseQuery {
        collection_id: Some(collection.id),
        ..Default::default()
    };
    let rows = service
        .library_entries_for_listener(&actor, query.clone(), true)
        .unwrap()
        .items;
    assert_eq!(rows.len(), 2);
    // A listener without curation (the browsing one) gets plain rows.
    assert!(
        service
            .library_entries_for_listener(&actor, query.clone(), false)
            .unwrap()
            .items
            .iter()
            .all(|row| row.needs_you.is_none())
    );
    let entered_row = rows.iter().find(|row| row.id == entered.id).unwrap();
    assert_eq!(entered_row.album_playback, None);
    // The same rule and words as Review: a row is marked exactly when Review
    // lists it, with Review's most urgent reason.
    let review = service
        .metadata_care(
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
                limit: Some(200),
            },
        )
        .unwrap()
        .items;
    for row in &rows {
        let urgent = review
            .iter()
            .find(|entry| entry.id == row.id)
            .map(|entry| {
                entry
                    .reasons
                    .iter()
                    .filter(|reason| {
                        matches!(
                            reason.level,
                            collector_app::ReviewLevel::Blocked
                                | collector_app::ReviewLevel::Decision
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert_eq!(
            row.needs_you,
            urgent.first().map(|first| collector_app::RowNeedsYou {
                label: first.label.clone(),
                sentence: first.sentence.clone(),
                others: (urgent.len() - 1) as u16,
            }),
            "{}",
            row.title
        );
    }
    let marked = rows.iter().find(|row| row.id == blocked).unwrap();
    assert!(
        marked.needs_you.is_some(),
        "an album that can't play is not marked"
    );
    // Viewers can't fix anything, and never see curation reasons.
    let viewer_id = store
        .create_user("needs-you-viewer", "another long test password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    rebuild_library_summaries(&service);
    assert!(
        service
            .library_entries_for_listener(&viewer, query, true)
            .unwrap()
            .items
            .iter()
            .all(|row| row.needs_you.is_none())
    );
}

/// A metadata save that failed after moving its revision into place must not
/// block grouping that entry until a restart: grouping catches the catalog up
/// first, so a proposal made before the catch-up gets an ordinary Conflict
/// and a fresh one goes through.
#[test]
fn album_group_after_a_failed_metadata_save_needs_no_restart() {
    use collector_app::{AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PreviewAlbumGroup};
    let (root, store, actor, service, collection) = setup();
    let mut saved = Vec::new();
    for position in [1, 2] {
        let mut inventory = item(collection.id);
        inventory.wishlist = false;
        inventory.specimens.push(Specimen {
            id: SpecimenId::new(),
            label: format!("Copy {position}"),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            components: vec![Component {
                id: ComponentId::new(),
                label: format!("Disc {position}"),
                kind: ComponentKind::OpticalDisc,
                position,
                carrier: Some(Carrier {
                    id: CarrierId::new(),
                    kind: CarrierKind::OpticalDisc,
                    label: String::new(),
                }),
                migration_provenance: None,
            }],
            acquisition: None,
            private_notes: None,
            loans: vec![],
        });
        saved.push(Catalog::save(&*store, inventory, Revision(0)).unwrap());
    }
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
    let request = PreviewAlbumGroup {
        destination: saved[0].id,
        entries: saved
            .iter()
            .map(|entry| GroupEntry {
                item_id: entry.id,
                expected_revision: entry.revision,
            })
            .collect(),
        choices: AlbumGroupChoices::default(),
    };
    let stale = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(stale.can_confirm, "{:?}", stale.conflicts);
    assert!(
        service
            .update_metadata_authority(
                &actor,
                saved[0].id,
                UpdateMetadataAuthorityCommand {
                    expected_revision: Revision(0),
                    change: MetadataAuthorityChange::SetFieldOverride {
                        field: MetadataField::Title,
                        value: "Saved before the failure".into(),
                        language: None,
                    },
                },
                &command(),
            )
            .is_err()
    );
    assert!(matches!(
        service.confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request.clone(),
                token: stale.token,
            },
            &command(),
        ),
        Err(Error::Conflict)
    ));
    let fresh = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    // The fresh proposal sees the caught-up title, which now differs from
    // the other entry's, so it asks which to keep.
    assert!(!fresh.can_confirm);
    let request = PreviewAlbumGroup {
        choices: AlbumGroupChoices {
            title_from: Some(saved[0].id),
            subtitle_from: Some(saved[0].id),
            ..Default::default()
        },
        ..request
    };
    let fresh = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(fresh.can_confirm, "{:?}", fresh.conflicts);
    service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request,
                token: fresh.token,
            },
            &command(),
        )
        .unwrap();
    drop(service);
    drop(faulted);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let authority = ProcessingPort::metadata_authority(&reopened, collection.id, saved[0].id)
        .unwrap()
        .unwrap();
    assert!(authority.revision.0 >= 2);
    assert!(
        authority
            .authority
            .field_overrides
            .iter()
            .any(|value| value.value == "Saved before the failure")
    );
}

#[test]
fn album_group_disc_assignments_persist_and_validate() {
    use collector_app::{
        AlbumGroupChoices, ConfirmAlbumGroup, GroupDiscAssignment, GroupEntry, MusicDiscMatchState,
        PreviewAlbumGroup,
    };
    let (_root, store, actor, service, collection) = setup();
    let (item_a, discs_a) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (item_b, discs_b) = cd_entry(&service, &store, &actor, collection.id, &[1]);
    let release = boxed_release(&[&[], &[], &[]], "1");
    choose_release(&service, &actor, item_a, &release);
    choose_release(&service, &actor, item_b, &release);

    let saved_a = Catalog::item(&*store, item_a).unwrap();
    let saved_b = Catalog::item(&*store, item_b).unwrap();
    let rep_a = discs_a[0].0;
    let rep_b = discs_b[0].0;

    let base_request = PreviewAlbumGroup {
        destination: saved_a.id,
        entries: vec![
            GroupEntry {
                item_id: saved_a.id,
                expected_revision: saved_a.revision,
            },
            GroupEntry {
                item_id: saved_b.id,
                expected_revision: saved_b.revision,
            },
        ],
        choices: AlbumGroupChoices {
            title_from: Some(saved_a.id),
            subtitle_from: Some(saved_a.id),
            ..Default::default()
        },
    };

    // An out-of-range medium position is refused.
    let mut bad_request = base_request.clone();
    bad_request.choices.disc_assignments = vec![GroupDiscAssignment {
        source_representation_id: rep_a,
        medium_position: 9,
    }];
    assert!(matches!(
        service.preview_album_group(&actor, bad_request),
        Err(Error::Invalid(_))
    ));

    // Assigning entry A to Disc 1 and entry B to Disc 3 succeeds and persists.
    let mut request = base_request;
    request.choices.disc_assignments = vec![
        GroupDiscAssignment {
            source_representation_id: rep_a,
            medium_position: 1,
        },
        GroupDiscAssignment {
            source_representation_id: rep_b,
            medium_position: 3,
        },
    ];
    let preview = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.conflicts);
    service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request,
                token: preview.token,
            },
            &command(),
        )
        .unwrap();

    let coverage = service.music_album_coverage(&actor, saved_a.id).unwrap();
    let by_rep: std::collections::BTreeMap<_, _> = coverage
        .sources
        .iter()
        .map(|s| {
            (
                s.source_representation_id,
                (s.medium_position, s.match_state),
            )
        })
        .collect();
    assert_eq!(
        by_rep.get(&rep_a),
        Some(&(Some(1), MusicDiscMatchState::CuratorAssigned))
    );
    assert_eq!(
        by_rep.get(&rep_b),
        Some(&(Some(3), MusicDiscMatchState::CuratorAssigned))
    );
}

#[test]
fn album_group_assembles_imported_cd_copies_and_reports_missing_discs() {
    use collector_app::{
        AlbumGroupChoices, ConfirmAlbumGroup, GroupEntry, PhysicalSetAssembly, PreviewAlbumGroup,
        ReviewLevel,
    };
    use collector_modules::music::MISSING_DISCS;
    use collector_modules::review::actions;
    let (_root, store, actor, service, collection) = setup();
    let (item_a, discs_a) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (item_b, discs_b) = cd_entry(&service, &store, &actor, collection.id, &[1]);
    let release = boxed_release(&[&[&discs_a[0].1], &[], &[&discs_b[0].1]], "1");
    choose_release(&service, &actor, item_a, &release);
    choose_release(&service, &actor, item_b, &release);

    // Attach one bare "Imported copy" (0 physical components) to each entry's capture.
    let mut saved_a = Catalog::item(&*store, item_a).unwrap();
    let spec_a = SpecimenId::new();
    saved_a.specimens.push(Specimen {
        id: spec_a,
        label: "Imported copy".into(),
        condition: Condition::Unknown,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        private_notes: None,
        loans: vec![],
        components: vec![],
    });
    let mut cap_a = saved_a.captures[0].clone();
    let cap_rev_a = cap_a.revision;
    cap_a.association.specimen_id = Some(spec_a);
    cap_a.revision = Revision(cap_rev_a.0 + 1);
    let rev_a = saved_a.revision;
    saved_a.revision = Revision(rev_a.0 + 1);
    let saved_a = Catalog::save(store.as_ref(), saved_a, rev_a).unwrap();
    Catalog::save_capture(store.as_ref(), cap_a, cap_rev_a).unwrap();

    let mut saved_b = Catalog::item(&*store, item_b).unwrap();
    let spec_b = SpecimenId::new();
    saved_b.specimens.push(Specimen {
        id: spec_b,
        label: "Imported copy".into(),
        condition: Condition::Unknown,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        private_notes: None,
        loans: vec![],
        components: vec![],
    });
    let mut cap_b = saved_b.captures[0].clone();
    let cap_rev_b = cap_b.revision;
    cap_b.association.specimen_id = Some(spec_b);
    cap_b.revision = Revision(cap_rev_b.0 + 1);
    let rev_b = saved_b.revision;
    saved_b.revision = Revision(rev_b.0 + 1);
    let saved_b = Catalog::save(store.as_ref(), saved_b, rev_b).unwrap();
    Catalog::save_capture(store.as_ref(), cap_b, cap_rev_b).unwrap();

    let request = PreviewAlbumGroup {
        destination: saved_a.id,
        entries: vec![
            GroupEntry {
                item_id: saved_a.id,
                expected_revision: saved_a.revision,
            },
            GroupEntry {
                item_id: saved_b.id,
                expected_revision: saved_b.revision,
            },
        ],
        choices: AlbumGroupChoices {
            title_from: Some(saved_a.id),
            subtitle_from: Some(saved_a.id),
            assemblies: vec![PhysicalSetAssembly {
                destination: spec_a,
                sources: vec![spec_b],
            }],
            ..Default::default()
        },
    };
    let preview = service
        .preview_album_group(&actor, request.clone())
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.conflicts);
    assert_eq!(preview.physical_copies, 1);

    let result = service
        .confirm_album_group(
            &actor,
            ConfirmAlbumGroup {
                preview: request,
                token: preview.token,
            },
            &command(),
        )
        .unwrap();

    let merged = Catalog::item(&*store, saved_a.id).unwrap();
    assert_eq!(merged.specimens.len(), 1);
    let positions: Vec<u16> = merged.specimens[0]
        .components
        .iter()
        .map(|c| c.position)
        .collect();
    assert_eq!(positions, vec![1, 3]);
    assert!(
        merged
            .captures
            .iter()
            .all(|capture| capture.association.component_id.is_some())
    );

    // Partial set (Discs 1 & 3 of 3) surfaces a Decision-level missing_discs reason.
    let reason = reason_on(&service, &actor, saved_a.id, MISSING_DISCS)
        .expect("partial multi-disc album reports missing_discs");
    assert_eq!(reason.level, ReviewLevel::Decision);
    assert!(
        reason.sentence.contains("Missing Disc 2"),
        "{}",
        reason.sentence
    );
    assert_eq!(ways(&reason), [actions::ACCEPT_AS_IS]);
    let _ = result;
}

#[test]
fn split_item_captures_supports_clean_and_preserve_release_modes() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let (_, disc1_id) = &discs[0];
    let (_, disc2_id) = &discs[1];
    let release = boxed_release(&[&[disc1_id], &[disc2_id]], "split-test");
    choose_release(&service, &actor, item, &release);
    let original = store.item(item).unwrap();
    let cap2 = original.captures[1].id;

    // Default (preserve_release: false): split-off entry starts fresh without chosen release.
    let split_clean = service
        .split_item_captures(
            &actor,
            item,
            collector_app::SplitItemCaptures {
                expected_revision: original.revision,
                capture_ids: vec![cap2],
                preserve_release: false,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(store.item(item).unwrap().captures.len(), 1);
    let clean_new = store.item(split_clean.new_item_id).unwrap();
    assert_eq!(clean_new.captures.len(), 1);
    assert_eq!(clean_new.captures[0].id, cap2);
    assert!(clean_new.lifecycle.automatic_grouping_disabled);
    assert!(
        store
            .metadata_authority(collection.id, split_clean.new_item_id)
            .unwrap()
            .is_none()
    );

    // preserve_release: true: split-off entry copies the parent's chosen release.
    let (item2, discs2) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let release2 = boxed_release(&[&[&discs2[0].1], &[&discs2[1].1]], "split-copy");
    choose_release(&service, &actor, item2, &release2);
    let original2 = store.item(item2).unwrap();
    let cap2_copy = original2.captures[1].id;
    let split_copy = service
        .split_item_captures(
            &actor,
            item2,
            collector_app::SplitItemCaptures {
                expected_revision: original2.revision,
                capture_ids: vec![cap2_copy],
                preserve_release: true,
            },
            &command(),
        )
        .unwrap();
    let copy_auth = store
        .metadata_authority(collection.id, split_copy.new_item_id)
        .unwrap()
        .expect("preserve_release copies metadata authority");
    assert_eq!(
        copy_auth
            .authority
            .selected_candidate
            .as_ref()
            .map(|c| c.provider_record_id.as_str()),
        Some(release2.release_id.as_str())
    );
    // Catalog rebuild must succeed with preserve_release: true and keep the copied release.
    store.reindex().unwrap();
    let rebuilt_auth = store
        .metadata_authority(collection.id, split_copy.new_item_id)
        .unwrap()
        .expect("copied metadata authority survives reindex");
    assert_eq!(
        rebuilt_auth
            .authority
            .selected_candidate
            .as_ref()
            .map(|c| c.provider_record_id.as_str()),
        Some(release2.release_id.as_str())
    );
    // Purging the original source item after a split must leave the split-off item intact.
    remove_and_purge(&service, &store, &actor, item2);
    assert!(matches!(store.item(item2), Err(Error::NotFound)));
    assert_eq!(
        store.item(split_copy.new_item_id).unwrap().captures.len(),
        1
    );
    store.reindex().unwrap();
    assert_eq!(
        store.item(split_copy.new_item_id).unwrap().captures.len(),
        1
    );
}

#[test]
fn split_item_captures_refuses_dropping_shared_physical_specimen() {
    let (_root, store, actor, service, collection) = setup();
    let (item, _discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let mut current = store.item(item).unwrap();
    let specimen_id = SpecimenId::new();
    current.specimens.push(Specimen {
        id: specimen_id,
        label: "Boxed CD set".into(),
        condition: Condition::Good,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        components: vec![],
        loans: vec![],
        private_notes: None,
    });
    let expected = current.revision;
    let saved = Catalog::save(store.as_ref(), current.clone(), expected).unwrap();
    for mut capture in current.captures {
        let rev = capture.revision;
        capture.association.specimen_id = Some(specimen_id);
        Catalog::save_capture(store.as_ref(), capture, rev).unwrap();
    }
    let cap2 = store.item(item).unwrap().captures[1].id;

    let err = service
        .split_item_captures(
            &actor,
            item,
            collector_app::SplitItemCaptures {
                expected_revision: saved.revision,
                capture_ids: vec![cap2],
                preserve_release: false,
            },
            &command(),
        )
        .unwrap_err();
    assert!(
        matches!(err, Error::Invalid(_)),
        "expected Invalid when splitting a capture off a shared specimen, got {err:?}"
    );
}

#[test]
fn refreshing_same_release_prunes_stale_candidate_and_refresh_history() {
    let (root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0, 1]);
    let (_, disc1_id) = &discs[0];
    let (_, disc2_id) = &discs[1];
    let refresh_ids = || -> Vec<ObservationId> {
        let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
        let mut stmt = db
            .prepare("SELECT id FROM metadata_refreshes WHERE item_id=? ORDER BY rowid")
            .unwrap();
        stmt.query_map([item.to_string()], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|id| ObservationId(id.unwrap().parse().unwrap()))
            .collect()
    };

    // First refresh: stub release without medium formats.
    let stub = boxed_release(&[&[disc1_id], &[disc2_id]], "stub");
    choose_release(&service, &actor, item, &stub);
    let before_view = service.metadata_view(&actor, item).unwrap();
    assert_eq!(before_view.candidates.len(), 1);
    let before_refreshes = refresh_ids();
    assert_eq!(before_refreshes.len(), 1);
    let first_refresh_id = before_refreshes[0];

    // Second refresh: same release ID with medium formats & details_fetched.
    let mut detailed = stub.clone();
    detailed.media[0].format = Some("CD".into());
    detailed.media[1].format = Some("DVD".into());
    detailed.details_fetched = true;
    choose_release(&service, &actor, item, &detailed);

    let after_view = service.metadata_view(&actor, item).unwrap();
    assert_eq!(
        after_view.candidates.len(),
        1,
        "stale older version of the same release should be pruned"
    );
    let after_refreshes = refresh_ids();
    assert_eq!(
        after_refreshes.len(),
        1,
        "stale older refresh row should be pruned"
    );
    let second_refresh_id = after_refreshes[0];
    assert_ne!(first_refresh_id, second_refresh_id);
    // Pruned refresh observation ID must still be recognized for retry idempotency.
    assert!(
        store
            .metadata_refresh_observed(collection.id, item, first_refresh_id)
            .unwrap()
    );
    assert!(
        store
            .metadata_refresh_observed(collection.id, item, second_refresh_id)
            .unwrap()
    );

    store.reindex().unwrap();
    let rebuilt_view = service.metadata_view(&actor, item).unwrap();
    assert_eq!(rebuilt_view.candidates.len(), 1);
    let rebuilt_refreshes = refresh_ids();
    assert_eq!(rebuilt_refreshes.len(), 1);
    assert_eq!(rebuilt_refreshes[0], second_refresh_id);
    assert!(
        store
            .metadata_refresh_observed(collection.id, item, first_refresh_id)
            .unwrap()
    );
}

#[test]
fn cd_album_matching_fingerprints_raw_cd_pcm_and_completes() {
    use collector_app::FindDigitalAlbums;
    use collector_modules::music::*;
    let (_root, store, actor, base, collection) = setup();
    let (item_id, _discs) = cd_entry(&base, &store, &actor, collection.id, &[0]);
    let saved = store.item(item_id).unwrap();
    let provider = Arc::new(DigitalMatchingFixtureProvider {
        fail_lookup: false.into(),
        partial: false,
        covers: Default::default(),
        fingerprints: Default::default(),
        calls: 0.into(),
        musicbrainz_requests: Default::default(),
        scenario: DigitalDiscoveryScenario::Normal,
    });
    drop(base);
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(ModuleId(ACOUSTID_PROVIDER_ID.into()), provider.clone())
        .unwrap()
        .with_streaming_provider(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), provider.clone())
        .unwrap();
    let job_id = service
        .find_digital_albums(
            &actor,
            saved.id,
            FindDigitalAlbums {
                expected_revision: saved.revision,
                extended: false,
                refresh: false,
            },
            &command(),
        )
        .unwrap();
    while service.run_next_job("cd-acoustid").unwrap() {}
    let job = service.job(&actor, job_id).unwrap();
    assert_eq!(job.state, JobState::Completed, "{:?}", job.error);
    let status = service
        .digital_album_matches(&actor, saved.id, None)
        .unwrap();
    assert!(status.available);
    assert_eq!(status.jobs.len(), 1);
    assert!(!status.jobs[0].stale);
}
