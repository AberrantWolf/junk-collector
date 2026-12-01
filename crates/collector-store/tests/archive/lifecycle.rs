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
fn assignment_crashes_recover_to_pre_or_post_state() {
    use collector_store::PublicationFaultPoint as Point;
    for point in [
        Point::Prepared,
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::RevisionCommitted,
        Point::ProjectionApplied,
        Point::Completed,
    ] {
        let (root, _, collection_id, _) = legacy_collection_fixture();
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
        let service =
            CollectionTypeAdministrationService::new(store.clone(), Arc::new(Registry::builtins()));
        assert!(
            service
                .assign(
                    collection_id,
                    Revision(1),
                    ModuleId("org.junk.music".into()),
                    chrono::Utc::now(),
                )
                .is_err()
        );
        drop(service);
        drop(store);
        let recovered = Store::open(&archive, &state).unwrap();
        let current = CollectionTypePort::collection_type_snapshot(&recovered, collection_id)
            .unwrap()
            .collection;
        if matches!(
            point,
            Point::Prepared | Point::BytesStaged | Point::PayloadPublished
        ) {
            assert_eq!(current.binding, CollectionBinding::LegacyUnassigned);
        } else {
            assert!(matches!(
                current.binding,
                CollectionBinding::Assigned { .. }
            ));
        }
    }
}

#[test]
fn same_key_replays_after_restart_and_changed_payload_conflicts() {
    let (root, store, actor, service, collection) = setup();
    let original = item(collection.id);
    let id = original.id;
    let command = SaveItemCommand::from(original);
    let context = CommandContext::new("stable-item-command").unwrap();
    let saved = service
        .save_item(&actor, id, command.clone(), Revision(0), &context)
        .unwrap();
    drop(service);
    drop(store);

    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let replay = service
        .save_item(&actor, id, command.clone(), Revision(0), &context)
        .unwrap();
    assert_eq!(replay.revision, saved.revision);
    assert_eq!(replay.title, saved.title);

    let mut changed = command;
    changed.title = "different request".into();
    assert!(matches!(
        service.save_item(&actor, id, changed, Revision(0), &context),
        Err(Error::IdempotencyConflict)
    ));
    assert_eq!(Catalog::item(&*store, id).unwrap().revision, Revision(1));
}

#[test]
fn conflicting_duplicate_evidence_id_blocks_schema3_migration() {
    let root = tempfile::tempdir().unwrap();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wave-1-schema-2/archive");
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    copy_tree(&fixture, &archive);
    let revision = archive.join(
        "collections/synthetic--018f0000-0000-7000-8000-000000000001/items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000002",
    );
    let record_path = revision.join("record.v2.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["evidence"][0]["details"]["claim"] =
        serde_json::json!("conflicting body under a reused EvidenceId");
    let bytes = serde_json::to_vec_pretty(&record).unwrap();
    std::fs::write(&record_path, &bytes).unwrap();
    let manifest_path = revision.join("manifest.v2.toml");
    let manifest = std::fs::read_to_string(&manifest_path)
        .unwrap()
        .lines()
        .map(|line| {
            if line.starts_with("record_sha256 =") {
                format!("record_sha256 = \"{}\"", Digest::sha256(&bytes).hex)
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(manifest_path, manifest).unwrap();

    let error = match Store::open(&archive, &state) {
        Ok(_) => panic!("conflicting Evidence identity must block migration"),
        Err(error) => error,
    };
    assert!(matches!(error, Error::Storage(_)));
    assert!(
        !archive
            .join(".archive-migrations/schema-2-to-3/complete")
            .exists()
    );
    let catalog = rusqlite::Connection::open(state.join("catalog.sqlite")).unwrap();
    assert_eq!(
        catalog
            .query_row("SELECT COUNT(*) FROM items", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[test]
fn committed_schema_one_fixture_migrates_additively_and_restarts() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    copy_tree(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema-1"
        )),
        &archive,
    );
    let original = std::fs::read(archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001/items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000002/record.json")).unwrap();
    let original_digest = Digest::sha256(&original);
    let store = Store::open(&archive, root.path().join("state")).unwrap();
    let item = store
        .item("018f0000-0000-7000-8000-000000000010".parse().unwrap())
        .unwrap();
    assert_eq!(item.revision, Revision(2));
    assert!(matches!(
        item.identity_link,
        ItemIdentityLink::Edition { .. }
    ));
    assert_eq!(
        item.domain.payload.get(),
        r#"{"z":1e+02,"a":null,"ordered":[3,2,1]}"#
    );
    assert_eq!(
        item.metadata.candidates[0].observation.get(),
        r#"{"providerOrder":2,"number":1.00,"missing":null}"#
    );
    assert_eq!(item.specimens.len(), 2);
    assert_eq!(item.specimens[0].components.len(), 4);
    assert!(item.specimens[0].components[0].carrier.is_some());
    assert!(item.specimens[0].components[2].carrier.is_none());
    assert_eq!(
        item.specimens[0]
            .acquisition
            .as_ref()
            .unwrap()
            .cost
            .as_ref()
            .unwrap()
            .currency
            .as_str(),
        "JPY"
    );
    assert_eq!(item.captures[0].revision, Revision(2));
    assert_eq!(
        item.captures[0].representations[0].files[0].digest.hex,
        "a".repeat(64)
    );
    assert!(
        String::from_utf8(original.clone())
            .unwrap()
            .contains(&"A".repeat(64))
    );
    assert!(
        archive
            .join(".archive-migrations/schema-1-to-2/complete")
            .exists()
    );
    assert!(archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001/works/018f0000-0000-7000-8000-000000000020/revisions/00000000000000000001/record.json").exists());
    assert_eq!(Digest::sha256(&std::fs::read(archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001/items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000002/record.json")).unwrap()), original_digest);
    let user = store
        .create_user("fixture-owner", "a sufficiently long password", true)
        .unwrap();
    store.grant(item.collection_id, user, Role::Owner).unwrap();
    let legacy_file = ContentPort::representation(
        &store,
        item.id,
        "018f0000-0000-7000-8000-000000000060".parse().unwrap(),
        0,
    )
    .unwrap();
    assert_eq!(resource_bytes(legacy_file), b"disc-one\n");
    drop(store);
    std::fs::remove_file(archive.join(".archive-migrations/schema-1-to-2/complete")).unwrap();
    let second = archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001/items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000002");
    std::fs::remove_file(second.join("record.v2.json")).unwrap();
    std::fs::remove_file(second.join("manifest.v2.toml")).unwrap();
    std::fs::remove_file(archive.join(".archive-migrations/schema-1-to-2/records/018f0000-0000-7000-8000-000000000010-00000000000000000002.done")).unwrap();
    let reopened = Store::open(&archive, root.path().join("state")).unwrap();
    assert_eq!(
        reopened.item(item.id).unwrap().domain.payload.get(),
        item.domain.payload.get()
    );
    assert_eq!(
        reopened.item(item.id).unwrap().specimens[0].components[0].id,
        item.specimens[0].components[0].id
    );
    drop(reopened);
    let repeated = Store::open(&archive, root.path().join("state")).unwrap();
    assert_eq!(repeated.item(item.id).unwrap().revision, Revision(2));
}

#[test]
fn standalone_unidentified_capture_round_trips_without_fabricated_links() {
    let (_root, store, actor, service, collection) = setup();
    let capture = Capture {
        purchase: None,
        id: CaptureId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        association: CaptureAssociation::default(),
        created_at: chrono::Utc::now(),
        representations: vec![],
    };
    let saved = save_capture_record(&service, &actor, capture, Revision(0)).unwrap();
    assert_eq!(saved.revision, Revision(1));
    assert_eq!(saved.association, CaptureAssociation::default());
    store.reindex().unwrap();
    let restored = service.capture(&actor, saved.id).unwrap();
    assert_eq!(restored.association, CaptureAssociation::default());
}

#[test]
fn clean_work_edition_and_edition_linked_item_round_trip() {
    let (_root, store, actor, service, collection) = setup();
    let work = save_work_record(
        &service,
        &actor,
        Work {
            id: WorkId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            provisional: false,
            title: "A work".into(),
            translations: vec![],
            identifiers: vec![],
            migration_provenance: vec![],
            deleted: false,
            updated_at: chrono::Utc::now(),
        },
        Revision(0),
    )
    .unwrap();
    let edition = save_edition_record(
        &service,
        &actor,
        Edition {
            id: EditionId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            work_id: Some(work.id),
            provisional: false,
            title: "An edition".into(),
            expected_components: vec![ExpectedComponent {
                position: 1,
                label: "Disc 1".into(),
                kind: ComponentKind::OpticalDisc,
            }],
            identifiers: vec![],
            migration_provenance: vec![],
            deleted: false,
            updated_at: chrono::Utc::now(),
        },
        Revision(0),
    )
    .unwrap();
    let mut value = item(collection.id);
    value.identity_link = ItemIdentityLink::Edition {
        edition_id: edition.id,
    };
    let saved = save_inventory(&service, &actor, value, Revision(0)).unwrap();
    store.reindex().unwrap();
    assert_eq!(service.work(&actor, work.id).unwrap().revision, Revision(1));
    assert_eq!(
        service.edition(&actor, edition.id).unwrap().work_id,
        Some(work.id)
    );
    assert!(
        matches!(service.item_presented(&actor, saved.id).unwrap().identity_link, ItemIdentityLink::Edition { edition_id } if edition_id == edition.id)
    );
}

#[test]
fn schema_one_migration_rejects_conflicting_edition_works() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    copy_tree(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema-1"
        )),
        &archive,
    );
    let record = archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001/items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000002/record.json");
    rewrite_record(&record, |value| {
        value["item"]["work_id"] = serde_json::json!("018f0000-0000-7000-8000-000000000099")
    });
    assert!(matches!(
        Store::open(&archive, root.path().join("state")),
        Err(Error::Invalid(_))
    ));
}
#[test]
fn names_other_systems_cannot_store_are_kept_and_stored_under_portable_paths() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let bytes = b"portable name payload";
    let name = "Disc 1: Intro\\Live.bin";
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: name.into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, bytes)
        .unwrap();
    let committed = service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let stored = &committed
        .captures
        .iter()
        .flat_map(|capture| &capture.representations)
        .find(|representation| representation.id == upload.representation_id)
        .unwrap()
        .files[0];
    assert_eq!(stored.name, name);
    let resource = service
        .representation(&actor, saved.id, upload.representation_id, 0)
        .unwrap();
    assert_eq!(resource_bytes(resource), bytes);
    let path = find_file_with_bytes(&root.path().join("archive"), bytes).unwrap();
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        "Disc 1\u{FF1A} Intro\u{FF3C}Live.bin"
    );
    service
        .verify_integrity(&actor, saved.id, &command())
        .unwrap();
    assert_eq!(
        store.evidence(saved.id).unwrap().last().unwrap().outcome,
        EvidenceOutcome::Passed
    );
}

#[test]
fn malicious_paths_and_invented_file_references_are_rejected() {
    let (_root, _store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    for name in [
        "../secret",
        "/absolute",
        "dir/../../secret",
        "a/./b",
        "a//b",
    ] {
        assert!(
            service
                .create_upload(
                    &actor,
                    saved.id,
                    saved.revision,
                    vec![UploadFile {
                        visibility: Default::default(),
                        name: name.into(),
                        bytes: ByteLength(1),
                        sha256: None
                    }],
                    &command(),
                )
                .is_err()
        );
    }
    let mut edited = saved;
    edited.captures.push(Capture {
        purchase: None,
        id: CaptureId::new(),
        collection_id: edited.collection_id,
        revision: Revision(1),
        association: CaptureAssociation {
            item_id: Some(edited.id),
            ..Default::default()
        },
        created_at: chrono::Utc::now(),
        representations: vec![],
    });
    let mut command =
        serde_json::to_value(collector_app::SaveItemCommand::from(edited.clone())).unwrap();
    command.as_object_mut().unwrap().insert(
        "captures".into(),
        serde_json::to_value(edited.captures).unwrap(),
    );
    assert!(
        serde_json::from_value::<collector_app::SaveItemCommand>(command).is_err(),
        "item commands accepted invented capture records"
    );
}

#[test]
fn standalone_assets_cover_all_subjects_and_keep_independent_history() {
    let (root, store, actor, service, collection) = setup();
    let work = save_work_record(
        &service,
        &actor,
        Work {
            id: WorkId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            provisional: false,
            title: "Asset work".into(),
            translations: vec![],
            identifiers: vec![],
            migration_provenance: vec![],
            deleted: false,
            updated_at: chrono::Utc::now(),
        },
        Revision(0),
    )
    .unwrap();
    let edition = save_edition_record(
        &service,
        &actor,
        Edition {
            id: EditionId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            work_id: Some(work.id),
            provisional: false,
            title: "Asset edition".into(),
            expected_components: vec![],
            identifiers: vec![],
            migration_provenance: vec![],
            deleted: false,
            updated_at: chrono::Utc::now(),
        },
        Revision(0),
    )
    .unwrap();
    let mut inventory = item(collection.id);
    inventory.identity_link = ItemIdentityLink::Edition {
        edition_id: edition.id,
    };
    let inventory = save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
    let inventory = service
        .create_specimen(
            &actor,
            inventory.id,
            inventory.revision,
            SpecimenDetails {
                label: "Asset copy".into(),
                condition: Condition::Good,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: None,
                private_notes: None,
            },
            &CommandContext::new("asset-specimen").unwrap(),
        )
        .unwrap();
    let specimen_id = inventory.specimens[0].id;
    let inventory = service
        .create_component(
            &actor,
            inventory.id,
            specimen_id,
            inventory.revision,
            ComponentDetails {
                label: "Disc one".into(),
                kind: ComponentKind::OpticalDisc,
                position: 1,
                carrier: Some(CarrierDetails {
                    label: "CD".into(),
                    kind: CarrierKind::OpticalDisc,
                }),
            },
            &CommandContext::new("asset-component").unwrap(),
        )
        .unwrap();
    let component_id = inventory.specimens[0].components[0].id;
    let carrier_id = inventory.specimens[0].components[0]
        .carrier
        .as_ref()
        .unwrap()
        .id;
    let capture = save_capture_record(
        &service,
        &actor,
        Capture {
            purchase: None,
            id: CaptureId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            association: CaptureAssociation {
                item_id: Some(inventory.id),
                specimen_id: Some(specimen_id),
                component_id: Some(component_id),
                carrier_id: Some(carrier_id),
            },
            created_at: chrono::Utc::now(),
            representations: vec![],
        },
        Revision(0),
    )
    .unwrap();
    let item_revision = store.item(inventory.id).unwrap().revision;

    let subjects = [
        AssetSubject::Item {
            item_id: inventory.id,
        },
        AssetSubject::Specimen { specimen_id },
        AssetSubject::Component { component_id },
        AssetSubject::Capture {
            capture_id: capture.id,
        },
        AssetSubject::Work { work_id: work.id },
        AssetSubject::Edition {
            edition_id: edition.id,
        },
    ];
    let formats = [
        (image::ImageFormat::Png, "image/png"),
        (image::ImageFormat::Jpeg, "image/jpeg"),
        (image::ImageFormat::WebP, "image/webp"),
    ];
    let kinds = [AssetKind::Cover, AssetKind::Photo, AssetKind::Scan];
    let mut states = Vec::new();
    let mut originals = Vec::new();
    for (index, subject) in subjects.into_iter().enumerate() {
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(480 + index as u32, 240, image::Rgb([index as u8, 40, 80]))
            .write_to(&mut encoded, formats[index % formats.len()].0)
            .unwrap();
        let bytes = encoded.into_inner();
        let context = CommandContext::new(format!("asset-create-{index}")).unwrap();
        let command = CreateAssetCommand {
            collection_id: collection.id,
            subject,
            kind: kinds[index % kinds.len()].clone(),
            visibility: Visibility::Shared,
            alt_text: format!("Asset {index}"),
        };
        let state = service
            .create_asset(&actor, command.clone(), &bytes, &context)
            .unwrap();
        assert_eq!(state.revision, Revision(1));
        assert_eq!(state.subject, subject);
        assert_eq!(state.media_type, formats[index % formats.len()].1);
        assert_eq!(
            state.original.as_ref().unwrap().bytes,
            ByteLength(bytes.len() as u64)
        );
        let thumbnail = state.thumbnail.as_ref().unwrap();
        assert_eq!(thumbnail.name, "thumbnail.png");
        let thumbnail_path = files_named(&root.path().join("archive"), "thumbnail.png")
            .into_iter()
            .find(|path| path.to_string_lossy().contains(&state.id.to_string()))
            .unwrap();
        let thumbnail_image = image::open(thumbnail_path).unwrap();
        assert!(thumbnail_image.width() <= 192 && thumbnail_image.height() <= 192);
        let replay = service
            .create_asset(&actor, command, &bytes, &context)
            .unwrap();
        assert_eq!(replay.revision, Revision(1));
        assert_eq!(replay.id, state.id);
        originals.push(bytes);
        states.push(state);
    }
    assert_eq!(store.item(inventory.id).unwrap().revision, item_revision);
    for bytes in &originals {
        assert!(find_file_with_bytes(&root.path().join("archive"), bytes).is_some());
    }
    let mut registry = Registry::default();
    registry
        .register(Box::new(ArtworkSelectingModule {
            selected: states[1].id,
        }))
        .unwrap();
    let selection_service = CollectionService::new(store.clone(), Arc::new(registry));
    let presented = selection_service
        .item_presented(&actor, inventory.id)
        .unwrap();
    assert_eq!(presented.primary_artwork, Some(states[1].id));
    assert_eq!(presented.presentation.artwork[0].asset_id, states[1].id);

    let original_id = states[0].id;
    let updated = service
        .update_asset(
            &actor,
            original_id,
            Revision(1),
            UpdateAssetCommand {
                visibility: Visibility::Curators,
                alt_text: "Private archival cover".into(),
            },
            &CommandContext::new("asset-update").unwrap(),
        )
        .unwrap();
    assert_eq!(updated.revision, Revision(2));
    // The mechanism must reject an asset changed after application authorization.
    assert!(matches!(
        ContentPort::asset_resource(store.as_ref(), original_id, true, Revision(1)),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        service.asset_resource(&actor, collection.id, original_id, true, Some(Revision(1))),
        Err(Error::Conflict)
    ));
    assert!(
        service
            .asset_resource(
                &actor,
                collection.id,
                original_id,
                true,
                Some(updated.revision)
            )
            .is_ok()
    );

    assert_eq!(updated.subject, states[0].subject);
    assert_eq!(
        updated.original.as_ref().unwrap().digest,
        states[0].original.as_ref().unwrap().digest
    );
    assert_eq!(store.item(inventory.id).unwrap().revision, item_revision);
    let tombstone = service
        .tombstone_asset(
            &actor,
            original_id,
            Revision(2),
            &CommandContext::new("asset-tombstone").unwrap(),
        )
        .unwrap();
    assert_eq!(tombstone.revision, Revision(3));
    assert!(tombstone.archived);
    assert!(
        service
            .asset(&actor, inventory.id, original_id, false)
            .is_err()
    );
    assert!(find_file_with_bytes(&root.path().join("archive"), &originals[0]).is_some());
    let revision_records = files_named(&root.path().join("archive"), "record.v3.json")
        .into_iter()
        .filter(|path| path.to_string_lossy().contains(&original_id.to_string()))
        .count();
    assert_eq!(revision_records, 3);
    assert_eq!(
        ContentPort::asset_state(&*store, original_id)
            .unwrap()
            .revision,
        Revision(3)
    );
    assert_eq!(store.item(inventory.id).unwrap().revision, item_revision);

    store.reindex().unwrap();
    for state in states.iter().skip(1) {
        assert_eq!(
            ContentPort::asset_state(&*store, state.id)
                .unwrap()
                .revision,
            Revision(1)
        );
    }
    assert!(
        ContentPort::asset_state(&*store, original_id)
            .unwrap()
            .deleted
    );
}

#[test]
fn unsupported_or_invalid_asset_inputs_publish_nothing() {
    let (root, _store, actor, service, collection) = setup();
    let inventory = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let staging = root.path().join("state/asset-publication");
    let staging_count = || {
        std::fs::read_dir(&staging)
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    let before = staging_count();
    let command_for = |kind| CreateAssetCommand {
        collection_id: collection.id,
        subject: AssetSubject::Item {
            item_id: inventory.id,
        },
        kind,
        visibility: Visibility::Shared,
        alt_text: "Evidence".into(),
    };
    assert!(matches!(
        service.create_asset(
            &actor,
            command_for(AssetKind::Document),
            b"binary\0document",
            &CommandContext::new("asset-document").unwrap()
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        service.create_asset(
            &actor,
            command_for(AssetKind::Cover),
            b"not an image",
            &CommandContext::new("asset-corrupt").unwrap()
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        service.create_asset(
            &actor,
            command_for(AssetKind::Photo),
            &vec![0; collector_app::MAX_ASSET_BYTES + 1],
            &CommandContext::new("asset-oversized").unwrap()
        ),
        Err(Error::Invalid(_))
    ));
    let other = service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Other"),
            &command(),
        )
        .unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    assert!(matches!(
        service.create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: other.id,
                ..command_for(AssetKind::Scan)
            },
            png.get_ref(),
            &CommandContext::new("asset-cross-collection").unwrap()
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(staging_count(), before);
    assert!(
        files_named(&root.path().join("archive"), "record.v3.json")
            .into_iter()
            .all(|path| !path.to_string_lossy().contains("/assets/"))
    );
}
#[test]
fn archive_lock_prevents_second_writer() {
    let (root, _store, _, _, _) = setup();
    assert!(matches!(
        Store::open(root.path().join("archive"), root.path().join("other-state")),
        Err(Error::Unavailable(_))
    ));
}

#[test]
fn durable_claims_fence_stale_workers_and_allow_same_user_parallelism() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Store::open_with_clock(
        root.path().join("archive"),
        root.path().join("state"),
        clock.clone(),
    )
    .unwrap();
    let user = UserId::new();
    let first = JobSpec {
        frozen_input: None,
        id: JobId::new(),
        user_id: user,
        collection_id: None,
        item_id: None,
        kind: "test.first".into(),
        phase: "queued".into(),
        total_units: 1,
        request: serde_json::json!({"fixture":1}),
    };
    let second = JobSpec {
        frozen_input: None,
        id: JobId::new(),
        kind: "test.second".into(),
        request: serde_json::json!({"fixture":2}),
        ..first.clone()
    };
    store.enqueue_job(first.clone()).unwrap();
    store.enqueue_job(second.clone()).unwrap();

    let original = store.claim_job("server-a", 30).unwrap().unwrap();
    assert_eq!(original.id, first.id);
    let concurrent = store.claim_job("server-a", 30).unwrap().unwrap();
    assert_eq!(concurrent.id, second.id);
    assert!(store.claim_job("server-a", 30).unwrap().is_none());
    store
        .complete_job(
            concurrent.id,
            &concurrent.claim_token,
            serde_json::json!({}),
        )
        .unwrap();
    assert!(matches!(
        store.complete_job(original.id, "wrong-token", serde_json::json!({})),
        Err(Error::CommandInProgress)
    ));

    clock.advance(31);
    let recovered = store.claim_job("server-b", 30).unwrap().unwrap();
    assert_eq!(recovered.id, original.id);
    assert_ne!(recovered.claim_token, original.claim_token);
    assert!(matches!(
        store.complete_job(original.id, &original.claim_token, serde_json::json!({})),
        Err(Error::CommandInProgress)
    ));
    assert!(matches!(
        store.renew_job_lease(original.id, &original.claim_token, 30),
        Err(Error::CommandInProgress)
    ));
    store
        .complete_job(
            recovered.id,
            &recovered.claim_token,
            serde_json::json!({"completed":true}),
        )
        .unwrap();
    assert!(store.claim_job("server-b", 30).unwrap().is_none());
}

#[test]
fn durable_claims_enforce_the_global_limit_in_storage() {
    for count in 1..=8 {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("archive"), root.path().join("state"))
            .unwrap()
            .with_job_settings(collector_app::JobSettings {
                processing_workers: count,
                copy_workers: 1,
            })
            .unwrap();
        for _ in 0..count + 1 {
            store
                .enqueue_job(JobSpec {
                    id: JobId::new(),
                    user_id: UserId::new(),
                    collection_id: None,
                    item_id: None,
                    kind: "test.processing".into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({}),
                    frozen_input: None,
                })
                .unwrap();
        }
        for _ in 0..count {
            store.claim_job("server-a", 30).unwrap().unwrap();
        }
        assert!(
            store.claim_job("server-a", 30).unwrap().is_none(),
            "limit {count}"
        );
        for _ in 0..collector_app::PROVIDER_JOB_SLOTS + 1 {
            store
                .enqueue_job(JobSpec {
                    id: JobId::new(),
                    user_id: UserId::new(),
                    collection_id: None,
                    item_id: None,
                    kind: "provider_acquisition".into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({}),
                    frozen_input: None,
                })
                .unwrap();
        }
        for _ in 0..collector_app::PROVIDER_JOB_SLOTS {
            assert_eq!(
                store.claim_job("server-a", 30).unwrap().unwrap().kind,
                "provider_acquisition"
            );
        }
        assert!(
            store.claim_job("server-a", 30).unwrap().is_none(),
            "provider capacity remains bounded at processing limit {count}"
        );
    }
}

#[test]
fn durable_progress_is_monotonic_and_phase_changes_persist_immediately() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let state = root.path().join("state");
    let store = Store::open_with_clock(root.path().join("archive"), &state, clock.clone()).unwrap();
    let job = JobSpec {
        frozen_input: None,
        id: JobId::new(),
        user_id: UserId::new(),
        collection_id: None,
        item_id: None,
        kind: "test.progress".into(),
        phase: "queued".into(),
        total_units: 3,
        request: serde_json::json!({}),
    };
    store.enqueue_job(job).unwrap();
    let claim = store.claim_job("server-a", 30).unwrap().unwrap();

    store
        .heartbeat_job(claim.id, &claim.claim_token, "reading", 1, 30)
        .unwrap();
    store
        .heartbeat_job(claim.id, &claim.claim_token, "reading", 2, 30)
        .unwrap();
    store
        .heartbeat_job(claim.id, &claim.claim_token, "hashing", 2, 30)
        .unwrap();
    let db = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
    let phase_change: (String, u64) = db
        .query_row(
            "SELECT phase,completed_units FROM jobs WHERE id=?",
            [claim.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(phase_change, ("hashing".into(), 2));

    assert!(matches!(
        store.heartbeat_job(claim.id, &claim.claim_token, "hashing", 1, 30),
        Err(Error::CommandInProgress)
    ));
    clock.advance(1);
    store
        .heartbeat_job(claim.id, &claim.claim_token, "hashing", 3, 30)
        .unwrap();
}

#[test]
fn cancellation_after_revision_commit_has_a_stable_too_late_result() {
    let bytes = b"committed source";
    let (root, store, actor, service, collection) = setup();
    let (_saved, upload) = ready_upload(&store, &actor, &service, collection.id, bytes);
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
    let service = CollectionService::new(faulted, Arc::new(Registry::builtins()));
    service
        .enqueue_upload_commit(&actor, upload.id, &command())
        .unwrap();
    assert!(service.run_next_job("server-a").unwrap());
    assert!(matches!(
        service.cancel_upload(&actor, upload.id, &command()),
        Err(Error::CancellationTooLate)
    ));
}

#[test]
fn cancellation_at_payload_boundary_aborts_before_revision_commit() {
    struct PauseAtPayload {
        arrived: std::sync::Barrier,
        release: std::sync::Barrier,
        paused: AtomicBool,
    }
    impl collector_store::PublicationFaultInjector for PauseAtPayload {
        fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
            if point == collector_store::PublicationFaultPoint::PayloadPublished
                && !self.paused.swap(true, Ordering::SeqCst)
            {
                self.arrived.wait();
                self.release.wait();
            }
            Ok(())
        }
    }

    let (root, store, actor, service, collection) = setup();
    let (saved, upload) = ready_upload(&store, &actor, &service, collection.id, b"cancel me");
    drop(service);
    drop(store);
    let pause = Arc::new(PauseAtPayload {
        arrived: std::sync::Barrier::new(2),
        release: std::sync::Barrier::new(2),
        paused: AtomicBool::new(false),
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
        .enqueue_upload_commit(&actor, upload.id, &command())
        .unwrap();
    let worker = {
        let service = service.clone();
        std::thread::spawn(move || service.run_next_job("server-a"))
    };
    pause.arrived.wait();
    service
        .cancel_upload(&actor, upload.id, &command())
        .unwrap();
    pause.release.wait();
    assert!(worker.join().unwrap().unwrap());

    assert_eq!(
        service.upload(&actor, upload.id).unwrap().state,
        JobState::Cancelled
    );
    assert!(store.item(saved.id).unwrap().captures.is_empty());
    assert!(store.evidence(saved.id).unwrap().is_empty());
    assert!(
        std::fs::read_dir(root.path().join("archive/.transactions"))
            .unwrap()
            .next()
            .is_none()
    );
    assert!(find_file_with_bytes(&root.path().join("state"), b"cancel me").is_some());
}

#[test]
fn integrity_verification_runs_as_a_real_durable_job() {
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
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let before = store.evidence(saved.id).unwrap().len();

    let key = command();
    let job = service
        .enqueue_integrity_verification(&actor, saved.id, &key)
        .unwrap();
    assert_eq!(
        service
            .enqueue_integrity_verification(&actor, saved.id, &key)
            .unwrap(),
        job
    );
    assert!(service.run_next_job("test-server").unwrap());
    assert_eq!(store.evidence(saved.id).unwrap().len(), before + 1);
    assert_eq!(
        service
            .jobs(&actor)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.id == job)
            .unwrap()
            .state,
        JobState::Completed
    );
}

#[test]
fn reclaimed_integrity_job_does_not_publish_twice() {
    let (root, store, actor, service, collection) = setup();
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
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let job = service
        .enqueue_integrity_verification(&actor, saved.id, &command())
        .unwrap();
    let claim = store.claim_job("server-before-crash", 30).unwrap().unwrap();
    assert_eq!(claim.id, job);
    store
        .verify_integrity_for_job(
            saved.id,
            job,
            &claim.claim_token,
            claim.created_at,
            &mut |_| Ok(()),
        )
        .unwrap();
    let evidence_after_publication = store.evidence(saved.id).unwrap().len();
    let revision_after_publication = store.item(saved.id).unwrap().revision;
    // Recovery must not rehash changed/unavailable payloads or need the owner module.
    let payload = find_file_with_bytes(&root.path().join("archive"), b"data").unwrap();
    std::fs::write(payload, b"changed after the evidence commit").unwrap();
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::default()));

    assert!(service.run_next_job("server-after-restart").unwrap());
    assert_eq!(
        store.evidence(saved.id).unwrap().len(),
        evidence_after_publication
    );
    assert_eq!(
        store.item(saved.id).unwrap().revision,
        revision_after_publication
    );
    assert_eq!(
        service
            .jobs(&actor)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.id == job)
            .unwrap()
            .state,
        JobState::Completed
    );
}

#[test]
fn integrity_job_observes_cancellation_between_files() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![
                UploadFile {
                    visibility: Default::default(),
                    name: "one.bin".into(),
                    bytes: ByteLength(3),
                    sha256: None,
                },
                UploadFile {
                    visibility: Default::default(),
                    name: "two.bin".into(),
                    bytes: ByteLength(3),
                    sha256: None,
                },
            ],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, b"one")
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 1, 0, b"two")
        .unwrap();
    service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let before = store.evidence(saved.id).unwrap().len();
    let job = service
        .enqueue_integrity_verification(&actor, saved.id, &command())
        .unwrap();
    let claim = store.claim_job("server-a", 30).unwrap().unwrap();
    let mut progress = |completed| {
        if completed == 1 {
            store.request_job_cancellation(job, actor.user_id)?;
        }
        if store.cancellation_requested(job, &claim.claim_token)? {
            Err(Error::JobCancelled)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        store.verify_integrity_for_job(
            saved.id,
            job,
            &claim.claim_token,
            claim.created_at,
            &mut progress,
        ),
        Err(Error::JobCancelled)
    ));
    store.cancel_claimed_job(job, &claim.claim_token).unwrap();
    assert_eq!(store.evidence(saved.id).unwrap().len(), before);
}

#[test]
fn job_views_are_cursor_paged_and_omit_execution_secrets() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = UserId::new();
    let other = UserId::new();
    let mut ids = Vec::new();
    for fixture in 0..3 {
        let id = JobId::new();
        ids.push(id);
        store
            .enqueue_job(JobSpec {
                frozen_input: None,
                id,
                user_id: user,
                collection_id: None,
                item_id: None,
                kind: "fixture".into(),
                phase: "queued".into(),
                total_units: 1,
                request: serde_json::json!({"private_marker":format!("secret-{fixture}")}),
            })
            .unwrap();
    }
    let first = store.job_records(user, None, 2).unwrap();
    assert_eq!(first.items.len(), 2);
    let second = store
        .job_records(user, Some(first.next_cursor.unwrap().parse().unwrap()), 2)
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none());
    let listed = first
        .items
        .into_iter()
        .chain(second.items)
        .map(|job| job.id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(listed, ids.into_iter().collect());
    assert!(matches!(
        store.job_record(listed.iter().copied().next().unwrap(), other),
        Err(Error::NotFound)
    ));

    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let actor = Principal {
        user_id: user,
        administrator: false,
        device_id: None,
    };
    let claim = store.claim_job("private-worker", 30).unwrap().unwrap();
    let serialized = serde_json::to_string(&service.job(&actor, claim.id).unwrap()).unwrap();
    assert!(!serialized.contains("private_marker"));
    assert!(!serialized.contains(&claim.claim_token));
    assert!(!serialized.contains("private-worker"));
}

#[test]
fn failed_integrity_job_retries_with_the_same_identity_and_attempt_history() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "retry-integrity.bin".into(),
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
    let job = service
        .enqueue_integrity_verification(&actor, saved.id, &command())
        .unwrap();
    let claim = store.claim_job("server-a", 30).unwrap().unwrap();
    store
        .fail_job(job, &claim.claim_token, "injected tool failure")
        .unwrap();

    assert_eq!(service.retry_job(&actor, job, &command()).unwrap(), job);
    let queued = service.job(&actor, job).unwrap();
    assert_eq!(queued.state, JobState::Queued);
    assert_eq!(queued.attempt, 2);
    assert!(service.run_next_job("server-a").unwrap());
    let completed = service.job(&actor, job).unwrap();
    assert_eq!(
        completed.state,
        JobState::Completed,
        "{:?}",
        completed.error
    );
}

#[test]
fn capture_reassociation_retains_payload_and_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    copy_tree(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema-1"
        )),
        &archive,
    );
    let store = Arc::new(Store::open(&archive, root.path().join("state")).unwrap());
    let user = store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let original = store
        .item("018f0000-0000-7000-8000-000000000010".parse().unwrap())
        .unwrap();
    store
        .grant(original.collection_id, user, Role::Owner)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let mut registry = Registry::builtins();
    registry
        .register(Box::new(LegacyUnavailableModule))
        .unwrap();
    let registry = Arc::new(registry);
    let assignment = CollectionTypeAdministrationService::new(store.clone(), registry.clone());
    let report = assignment.inspect(original.collection_id).unwrap();
    let module = report.eligible_modules.first().unwrap().clone();
    assignment
        .assign(
            original.collection_id,
            Revision(1),
            module.clone(),
            chrono::Utc::now(),
        )
        .unwrap();
    drop(assignment);
    let service = CollectionService::new(store.clone(), registry);
    let mut new_value = item(original.collection_id);
    new_value.domain.module = module;
    new_value.domain.schema_version = 7;
    let new_item = save_inventory(&service, &actor, new_value, Revision(0)).unwrap();
    let mut capture = original.captures[0].clone();
    capture.association = CaptureAssociation {
        item_id: Some(new_item.id),
        ..Default::default()
    };
    let updated = save_capture_record(&service, &actor, capture.clone(), capture.revision).unwrap();
    // A stale item compatibility snapshot cannot downgrade the capture.
    assert!(matches!(
        store.save(original.clone(), original.revision),
        Err(Error::Conflict)
    ));
    store.reindex().unwrap();
    let moved = service.item_presented(&actor, new_item.id).unwrap();
    assert_eq!(moved.captures[0].revision, updated.revision);
    let representation = moved.captures[0].representations[0].id;
    let resource = service
        .representation(&actor, new_item.id, representation, 0)
        .unwrap();
    assert_eq!(resource_bytes(resource), b"disc-one\n");
    assert!(
        serde_json::from_value::<collector_app::SaveCaptureCommand>(serde_json::json!({
            "collection_id": updated.collection_id,
            "association": updated.association,
            "legacy_payload_locator": {"item_id": new_item.id, "relative_path": "/private"}
        }))
        .is_err(),
        "capture commands accepted a private archive locator"
    );
    drop(service);
    drop(store);
    let reopened = Store::open(&archive, root.path().join("state")).unwrap();
    assert_eq!(
        reopened.capture(updated.id).unwrap().revision,
        updated.revision
    );
    assert_eq!(
        reopened.item(new_item.id).unwrap().captures[0].id,
        updated.id
    );
}

#[test]
fn incomplete_typed_migration_output_recovers_but_committed_sidecars_do_not_change() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    copy_tree(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema-1"
        )),
        &archive,
    );
    let collection = archive.join("collections/synthetic--018f0000-0000-7000-8000-000000000001");
    let partial = collection
        .join("works/018f0000-0000-7000-8000-000000000020/revisions/00000000000000000001");
    std::fs::create_dir_all(&partial).unwrap();
    std::fs::write(partial.join("record.json"), b"{").unwrap();
    let store = Store::open(&archive, root.path().join("state")).unwrap();
    drop(store);
    // A checkpoint exists, so missing/modified output must fail instead of being silently regenerated.
    std::fs::remove_file(archive.join(".archive-migrations/schema-1-to-2/complete")).unwrap();
    let sidecar = collection.join("items/two-disc--018f0000-0000-7000-8000-000000000010/revisions/00000000000000000001/record.v2.json");
    std::fs::write(sidecar, b"{}").unwrap();
    assert!(matches!(
        Store::open(&archive, root.path().join("state")),
        Err(Error::Storage(_))
    ));
}

#[test]
fn a_copy_is_deleted_with_its_parts_loans_and_purchase_and_nothing_else() {
    let (root, store, actor, service, collection) = setup();
    let (saved, specimen) = copy_with_history(&service, &actor, collection.id, "delete");
    let kept = serde_json::to_value(&saved.specimens[0]).unwrap();
    let viewer_id = store
        .create_user("viewer", "another long password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    // A viewer can't delete a copy.
    assert!(matches!(
        service.delete_specimen(
            &viewer,
            (saved.id, specimen),
            saved.revision,
            &CommandContext::new("delete-as-viewer").unwrap(),
        ),
        Err(Error::Forbidden)
    ));
    // A request from an older version is a clash.
    assert!(matches!(
        service.delete_specimen(
            &actor,
            (saved.id, specimen),
            Revision(saved.revision.0 - 1),
            &CommandContext::new("delete-stale").unwrap(),
        ),
        Err(Error::Conflict)
    ));
    // A copy that isn't the entry's is not found.
    assert!(matches!(
        service.delete_specimen(
            &actor,
            (saved.id, SpecimenId::new()),
            saved.revision,
            &CommandContext::new("delete-missing").unwrap(),
        ),
        Err(Error::NotFound)
    ));
    let context = CommandContext::new("delete-copy").unwrap();
    let deleted = service
        .delete_specimen(&actor, (saved.id, specimen), saved.revision, &context)
        .unwrap();
    assert_eq!(deleted.specimens.len(), 1);
    assert_eq!(serde_json::to_value(&deleted.specimens[0]).unwrap(), kept);
    // Repeating the same request returns the same result.
    let replay = service
        .delete_specimen(&actor, (saved.id, specimen), saved.revision, &context)
        .unwrap();
    assert_eq!(replay.revision, deleted.revision);
    // The delete is durable.
    store.reindex().unwrap();
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let durable = reopened.item(saved.id).unwrap();
    assert_eq!(durable.specimens.len(), 1);
    assert_eq!(serde_json::to_value(&durable.specimens[0]).unwrap(), kept);
}

#[test]
fn a_copy_that_is_lent_or_has_files_or_attachments_is_not_deleted() {
    let (_root, store, actor, service, collection) = setup();
    let (saved, specimen) = copy_with_history(&service, &actor, collection.id, "refuse");
    let refused = |copy, key: &str| {
        let revision = store.item(saved.id).unwrap().revision;
        let result = service.delete_specimen(
            &actor,
            (saved.id, copy),
            revision,
            &CommandContext::new(key).unwrap(),
        );
        assert!(
            matches!(result, Err(Error::Invalid(_))),
            "{key}: {result:?}"
        );
        assert_eq!(store.item(saved.id).unwrap().specimens.len(), 2, "{key}");
    };
    // Lent out: who has it would be forgotten.
    let lent = service
        .start_loan(
            &actor,
            saved.id,
            specimen,
            saved.revision,
            StartLoanCommand {
                contact: "Alex".into(),
                lent_at: chrono::NaiveDate::from_ymd_opt(2026, 9, 5).unwrap(),
                due_at: None,
            },
            &CommandContext::new("refuse-lend-again").unwrap(),
        )
        .unwrap();
    refused(specimen, "refuse-lent");
    let loan = lent.specimens[1].loans[1].id;
    let back = service
        .return_loan(
            &actor,
            (saved.id, specimen, loan),
            lent.revision,
            ReturnLoanCommand {
                returned_at: chrono::NaiveDate::from_ymd_opt(2026, 9, 6).unwrap(),
                possession: ReturnedPossession::Present,
            },
            &CommandContext::new("refuse-return-again").unwrap(),
        )
        .unwrap();
    // An attachment on one of its parts.
    let part = back.specimens[1].components[0].id;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Component { component_id: part },
                kind: AssetKind::Photo,
                visibility: Visibility::Curators,
                alt_text: "Disc face".into(),
            },
            png.get_ref(),
            &CommandContext::new("refuse-photo").unwrap(),
        )
        .unwrap();
    refused(specimen, "refuse-attachment");
    // Imported files that belong to the other copy.
    let other = saved.specimens[0].id;
    save_capture_record(
        &service,
        &actor,
        Capture {
            purchase: None,
            id: CaptureId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            association: CaptureAssociation {
                item_id: Some(saved.id),
                specimen_id: Some(other),
                ..Default::default()
            },
            created_at: chrono::Utc::now(),
            representations: vec![],
        },
        Revision(0),
    )
    .unwrap();
    refused(other, "refuse-files");
}

#[test]
fn a_disposal_is_undone_exactly() {
    let (_root, store, actor, service, collection) = setup();
    let (saved, specimen) = copy_with_history(&service, &actor, collection.id, "undo");
    let before = serde_json::to_value(&saved.specimens[1]).unwrap();
    let dispose = |revision, reason: &str, key: &str| {
        service.dispose_specimen(
            &actor,
            saved.id,
            specimen,
            revision,
            DisposeSpecimenCommand {
                date: chrono::NaiveDate::from_ymd_opt(2026, 9, 8).unwrap(),
                reason: reason.into(),
                possession: ReturnedPossession::Unknown,
            },
            &CommandContext::new(key).unwrap(),
        )
    };
    let gone = dispose(saved.revision, "Sold", "undo-dispose").unwrap();
    // Correcting what happened keeps the state the first record kept.
    let gone = dispose(gone.revision, "Given away", "undo-correct").unwrap();
    assert!(matches!(
        &gone.specimens[1].ownership,
        Ownership::Disposed { reason, before: Some(_), .. } if reason == "Given away"
    ));
    let viewer_id = store
        .create_user("viewer", "another long password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.undo_disposal(
            &viewer,
            (saved.id, specimen),
            gone.revision,
            UndoDisposalCommand::default(),
            &CommandContext::new("undo-as-viewer").unwrap(),
        ),
        Err(Error::Forbidden)
    ));
    let undone = service
        .undo_disposal(
            &actor,
            (saved.id, specimen),
            gone.revision,
            UndoDisposalCommand::default(),
            &CommandContext::new("undo-undo").unwrap(),
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&undone.specimens[1]).unwrap(), before);
    // A copy that isn't gone has nothing to undo.
    assert!(matches!(
        service.undo_disposal(
            &actor,
            (saved.id, specimen),
            undone.revision,
            UndoDisposalCommand::default(),
            &CommandContext::new("undo-again").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn a_disposal_recorded_without_its_earlier_state_is_undone_only_as_the_person_says() {
    let (_root, store, actor, service, collection) = setup();
    let (saved, specimen) = copy_with_history(&service, &actor, collection.id, "old");
    // A disposal saved before the earlier state was kept, as an older
    // release wrote it.
    let mut old = store.item(saved.id).unwrap();
    old.specimens[1].ownership = serde_json::from_value(serde_json::json!({
        "state": "disposed", "date": "2026-09-08", "reason": "Lost"
    }))
    .unwrap();
    old.specimens[1].possession = Possession::Unknown;
    let old = Catalog::save(&*store, old, saved.revision).unwrap();
    assert!(matches!(
        service.undo_disposal(
            &actor,
            (saved.id, specimen),
            old.revision,
            UndoDisposalCommand::default(),
            &CommandContext::new("old-undo-unsaid").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
    let undone = service
        .undo_disposal(
            &actor,
            (saved.id, specimen),
            old.revision,
            UndoDisposalCommand {
                ownership: Some(ActiveOwnership::Owned),
                possession: Some(ReturnedPossession::Present),
            },
            &CommandContext::new("old-undo").unwrap(),
        )
        .unwrap();
    let copy = &undone.specimens[1];
    assert!(matches!(copy.ownership, Ownership::Owned));
    assert_eq!(copy.possession, Possession::Present);
    assert_eq!(copy.loans.len(), 1);
    assert_eq!(copy.components.len(), 1);
    assert!(copy.acquisition.is_some());
}

#[test]
fn loans_are_corrected_in_place_and_rule_refusals_are_not_clashes() {
    let (_root, _store, actor, service, collection) = setup();
    let day = |d: u32| chrono::NaiveDate::from_ymd_opt(2026, 9, d).unwrap();
    let base = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let copy = service
        .create_specimen(
            &actor,
            base.id,
            base.revision,
            SpecimenDetails {
                label: "Copy".into(),
                condition: Condition::Good,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: None,
                private_notes: None,
            },
            &CommandContext::new("loan-fix-copy").unwrap(),
        )
        .unwrap();
    let specimen = copy.specimens[0].id;
    let lent = service
        .start_loan(
            &actor,
            base.id,
            specimen,
            copy.revision,
            StartLoanCommand {
                contact: "Sma".into(),
                lent_at: day(10),
                due_at: None,
            },
            &CommandContext::new("loan-fix-start").unwrap(),
        )
        .unwrap();
    let loan = lent.specimens[0].loans[0].id;
    // A return before the lent day is a rule refusal, not a revision clash.
    assert!(matches!(
        service.return_loan(
            &actor,
            (base.id, specimen, loan),
            lent.revision,
            ReturnLoanCommand {
                returned_at: day(5),
                possession: ReturnedPossession::Present,
            },
            &CommandContext::new("loan-fix-early-return").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
    // A request from an older version is a clash even when a rule would also refuse it.
    assert!(matches!(
        service.start_loan(
            &actor,
            base.id,
            specimen,
            copy.revision,
            StartLoanCommand {
                contact: "Someone".into(),
                lent_at: day(11),
                due_at: None,
            },
            &CommandContext::new("loan-fix-stale").unwrap(),
        ),
        Err(Error::Conflict)
    ));
    let fix = |contact: &str, lent_at, due_at, returned_at| CorrectLoanCommand {
        contact: contact.into(),
        lent_at,
        due_at,
        returned_at,
    };
    let corrected = service
        .correct_loan(
            &actor,
            (base.id, specimen, loan),
            lent.revision,
            fix("Sam", day(9), Some(day(20)), None),
            &CommandContext::new("loan-fix-name").unwrap(),
        )
        .unwrap();
    let fixed = &corrected.specimens[0].loans[0];
    assert_eq!(
        (
            fixed.id,
            fixed.contact.as_str(),
            fixed.lent_at,
            fixed.due_at,
            fixed.returned_at
        ),
        (loan, "Sam", day(9), Some(day(20)), None)
    );
    assert_eq!(corrected.specimens[0].possession, Possession::Lent);
    // A return is recorded by the return command, not by a correction.
    assert!(matches!(
        service.correct_loan(
            &actor,
            (base.id, specimen, loan),
            corrected.revision,
            fix("Sam", day(9), None, Some(day(12))),
            &CommandContext::new("loan-fix-return-by-correction").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
    for (key, bad) in [
        ("loan-fix-due", fix("Sam", day(9), Some(day(1)), None)),
        ("loan-fix-blank", fix("  ", day(9), None, None)),
    ] {
        assert!(matches!(
            service.correct_loan(
                &actor,
                (base.id, specimen, loan),
                corrected.revision,
                bad,
                &CommandContext::new(key).unwrap(),
            ),
            Err(Error::Invalid(_))
        ));
    }
    let returned = service
        .return_loan(
            &actor,
            (base.id, specimen, loan),
            corrected.revision,
            ReturnLoanCommand {
                returned_at: day(12),
                possession: ReturnedPossession::Elsewhere,
            },
            &CommandContext::new("loan-fix-return").unwrap(),
        )
        .unwrap();
    // A wrong return date is corrected; the loan stays returned.
    let redated = service
        .correct_loan(
            &actor,
            (base.id, specimen, loan),
            returned.revision,
            fix("Sam", day(9), Some(day(20)), Some(day(14))),
            &CommandContext::new("loan-fix-return-date").unwrap(),
        )
        .unwrap();
    assert_eq!(redated.specimens[0].loans[0].returned_at, Some(day(14)));
    assert_eq!(redated.specimens[0].possession, Possession::Elsewhere);
    assert!(matches!(
        service.correct_loan(
            &actor,
            (base.id, specimen, loan),
            redated.revision,
            fix("Sam", day(9), None, Some(day(8))),
            &CommandContext::new("loan-fix-return-early").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
    // A return recorded by mistake is undone: the loan is current again.
    let reopened = service
        .correct_loan(
            &actor,
            (base.id, specimen, loan),
            redated.revision,
            fix("Sam", day(9), Some(day(20)), None),
            &CommandContext::new("loan-fix-reopen").unwrap(),
        )
        .unwrap();
    assert_eq!(reopened.specimens[0].loans.len(), 1);
    assert_eq!(reopened.specimens[0].loans[0].returned_at, None);
    assert_eq!(reopened.specimens[0].possession, Possession::Lent);
}

#[test]
fn component_order_and_references_are_protected_by_focused_commands() {
    let (_root, store, actor, service, collection) = setup();
    let base = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let with_specimen = service
        .create_specimen(
            &actor,
            base.id,
            base.revision,
            SpecimenDetails {
                label: "Two-disc set".into(),
                condition: Condition::Excellent,
                ownership: ActiveOwnership::Owned,
                possession: Possession::Present,
                acquisition: None,
                private_notes: None,
            },
            &CommandContext::new("component-specimen").unwrap(),
        )
        .unwrap();
    let specimen_id = with_specimen.specimens[0].id;
    let disc_two = service
        .create_component(
            &actor,
            base.id,
            specimen_id,
            with_specimen.revision,
            ComponentDetails {
                label: "Disc 2".into(),
                kind: ComponentKind::OpticalDisc,
                position: 2,
                carrier: Some(CarrierDetails {
                    label: "Disc 2".into(),
                    kind: CarrierKind::OpticalDisc,
                }),
            },
            &CommandContext::new("disc-two").unwrap(),
        )
        .unwrap();
    let disc_one = service
        .create_component(
            &actor,
            base.id,
            specimen_id,
            disc_two.revision,
            ComponentDetails {
                label: "Disc 1".into(),
                kind: ComponentKind::OpticalDisc,
                position: 1,
                carrier: Some(CarrierDetails {
                    label: "Disc 1".into(),
                    kind: CarrierKind::OpticalDisc,
                }),
            },
            &CommandContext::new("disc-one").unwrap(),
        )
        .unwrap();
    assert_eq!(
        disc_one.specimens[0]
            .components
            .iter()
            .map(|component| component.position)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    let second_component_id = disc_one.specimens[0].components[1].id;
    let updated = service
        .update_component(
            &actor,
            (base.id, specimen_id, second_component_id),
            disc_one.revision,
            ComponentDetails {
                label: "Bonus disc".into(),
                kind: ComponentKind::OpticalDisc,
                position: 2,
                carrier: Some(CarrierDetails {
                    label: "Bonus disc".into(),
                    kind: CarrierKind::OpticalDisc,
                }),
            },
            &CommandContext::new("rename-disc-two").unwrap(),
        )
        .unwrap();
    assert_eq!(updated.specimens[0].components[1].label, "Bonus disc");
    let disc_one = service
        .remove_component(
            &actor,
            base.id,
            specimen_id,
            second_component_id,
            updated.revision,
            &CommandContext::new("remove-unreferenced-disc").unwrap(),
        )
        .unwrap();
    assert_eq!(disc_one.specimens[0].components.len(), 1);
    let component_id = disc_one.specimens[0].components[0].id;
    let carrier_id = disc_one.specimens[0].components[0]
        .carrier
        .as_ref()
        .unwrap()
        .id;
    let capture = Capture {
        purchase: None,
        id: CaptureId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        association: CaptureAssociation {
            item_id: Some(base.id),
            specimen_id: Some(specimen_id),
            component_id: Some(component_id),
            carrier_id: Some(carrier_id),
        },
        created_at: chrono::Utc::now(),
        representations: vec![],
    };
    save_capture_record(&service, &actor, capture, Revision(0)).unwrap();
    let current = store.item(base.id).unwrap();
    assert!(matches!(
        service.remove_component(
            &actor,
            base.id,
            specimen_id,
            component_id,
            current.revision,
            &CommandContext::new("remove-referenced-disc").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));

    let current = store.item(base.id).unwrap();
    let with_insert = service
        .create_component(
            &actor,
            base.id,
            specimen_id,
            current.revision,
            ComponentDetails {
                label: "Booklet".into(),
                kind: ComponentKind::Booklet,
                position: 2,
                carrier: None,
            },
            &CommandContext::new("booklet-component").unwrap(),
        )
        .unwrap();
    let booklet_id = with_insert.specimens[0].components[1].id;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut with_asset = service
        .publish_cover(
            &actor,
            base.id,
            with_insert.revision,
            png.get_ref(),
            "Booklet scan".into(),
            &CommandContext::new("booklet-cover").unwrap(),
        )
        .unwrap();
    with_asset.assets[0].subject = AssetSubject::Component {
        component_id: booklet_id,
    };
    let with_asset = Catalog::save(&*store, with_asset.clone(), with_asset.revision).unwrap();
    assert!(matches!(
        service.remove_component(
            &actor,
            base.id,
            specimen_id,
            booklet_id,
            with_asset.revision,
            &CommandContext::new("remove-asset-subject").unwrap(),
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn removed_components_are_removed_from_projection() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let saved = service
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
            &CommandContext::new("projection-specimen").unwrap(),
        )
        .unwrap();
    let specimen_id = saved.specimens[0].id;
    let saved = service
        .create_component(
            &actor,
            saved.id,
            specimen_id,
            saved.revision,
            ComponentDetails {
                label: "case".into(),
                kind: ComponentKind::Case,
                position: 1,
                carrier: None,
            },
            &CommandContext::new("projection-component").unwrap(),
        )
        .unwrap();
    let component_id = saved.specimens[0].components[0].id;
    service
        .remove_component(
            &actor,
            saved.id,
            specimen_id,
            component_id,
            saved.revision,
            &CommandContext::new("projection-remove").unwrap(),
        )
        .unwrap();
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let count: u64 = db
        .query_row("SELECT COUNT(*) FROM components", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    store.reindex().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM components", [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn guided_two_created_items_retire_only_the_reassigned_source_after_settlement() {
    let (_root, store, actor, service, collection) = setup();
    let cue = b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
    let pcm = vec![0_u8; 2352 * 10];
    let packages = ["Disc A", "Disc B"]
        .into_iter()
        .map(|name| IngestPackageSelection {
            album_tracks: None,
            purchase: None,
            anchor_file_index: None,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Browser,
                label: None,
                package_name: name.into(),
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
        })
        .collect();
    let plan = service
        .plan_ingest(
            &actor,
            PlanIngestCommand {
                collection_id: collection.id,
                packages,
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
    assert_eq!(accepted.imports.len(), 2);
    for summary in &accepted.imports {
        service
            .stage_provisional_import_chunk(&actor, summary.import_id, 0, 0, cue)
            .unwrap();
        service
            .stage_provisional_import_chunk(&actor, summary.import_id, 1, 0, &pcm)
            .unwrap();
    }
    for _ in 0..20 {
        if !service.run_next_job("two-guided-imports").unwrap() {
            break;
        }
    }
    let source = accepted.imports[0].target_item_id.unwrap();
    let target = accepted.imports[1].target_item_id.unwrap();
    assert_ne!(source, target);
    let first = service
        .ingest_detail(&actor, accepted.imports[0].import_id)
        .unwrap();
    let second = service
        .ingest_detail(&actor, accepted.imports[1].import_id)
        .unwrap();
    assert_eq!(first.import.phase, ImportPhase::Published);
    assert_eq!(second.import.phase, ImportPhase::Published);
    service
        .correct_ingest_association(
            &actor,
            first.summary.import_id,
            collector_app::CorrectIngestAssociationCommand {
                expected_capture_revision: first.summary.capture_revision.unwrap(),
                association: CaptureAssociation {
                    item_id: Some(target),
                    ..Default::default()
                },
                expected_item_revision: Some(store.item(target).unwrap().revision),
            },
            &command(),
        )
        .unwrap();
    assert!(store.item(source).unwrap().deleted);
    service.resume_guided_ingests().unwrap();
    assert!(
        store.item(source).unwrap().deleted,
        "reconciliation revived a retired placeholder"
    );
    store.reindex().unwrap();
    assert!(store.item(source).unwrap().deleted);
    assert_eq!(store.item(target).unwrap().captures.len(), 2);
}

#[test]
fn guided_existing_destination_preserves_inventory_and_is_never_retired_as_a_placeholder() {
    let (_root, store, actor, service, collection) = setup();
    let existing = store.save(item(collection.id), Revision(0)).unwrap();
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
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
                        package_name: "260919_134632_disk7".into(),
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
    let destination = Some(collector_app::IngestDestination {
        item_id: existing.id,
        expected_revision: existing.revision,
    });
    assert!(matches!(
        service.start_ingest(
            &actor,
            StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan: plan.clone(),
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: Some(collector_app::IngestDestination {
                    item_id: existing.id,
                    expected_revision: Revision(0)
                })
            },
            &command()
        ),
        Err(Error::Conflict)
    ));
    let accepted_command = StartIngestCommand {
        purchase: None,
        clean_reimport: None,
        plan,
        analysis: collector_app::IngestAnalysisPolicy::Automatic,
        enrichment: IngestEnrichmentPolicy::None,
        prepare_music: false,
        audio_preparation: None,
        destination,
    };
    let acceptance_key = command();
    let accepted = service
        .start_ingest(&actor, accepted_command.clone(), &acceptance_key)
        .unwrap();
    let id = accepted.imports[0].import_id;
    assert!(
        !store
            .guided_ingest_intent(id)
            .unwrap()
            .unwrap()
            .created_item
    );
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, &pcm)
        .unwrap();
    assert!(service.run_next_job("existing-analysis").unwrap());
    assert!(service.run_next_job("existing-publication").unwrap());
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert_eq!(detail.summary.target_item_id, Some(existing.id));
    let saved = store.item(existing.id).unwrap();
    assert_eq!(saved.title, existing.title);
    assert_eq!(saved.subtitle, existing.subtitle);
    assert_eq!(saved.specimens.len(), existing.specimens.len());
    let mut edited = saved.clone();
    edited.title = "Edited after acceptance".into();
    let edited = store.save(edited, saved.revision).unwrap();
    let replay = service
        .start_ingest(&actor, accepted_command.clone(), &acceptance_key)
        .unwrap();
    assert_eq!(replay.imports[0].import_id, id);
    let mut changed_request = accepted_command;
    changed_request
        .destination
        .as_mut()
        .unwrap()
        .expected_revision = edited.revision;
    assert!(matches!(
        service.start_ingest(&actor, changed_request, &acceptance_key),
        Err(Error::IdempotencyConflict)
    ));
    let other = store.save(item(collection.id), Revision(0)).unwrap();
    service
        .correct_ingest_association(
            &actor,
            id,
            collector_app::CorrectIngestAssociationCommand {
                expected_capture_revision: detail.summary.capture_revision.unwrap(),
                association: CaptureAssociation {
                    item_id: Some(other.id),
                    ..Default::default()
                },
                expected_item_revision: Some(other.revision),
            },
            &command(),
        )
        .unwrap();
    service.resume_guided_ingests().unwrap();
    assert!(!store.item(existing.id).unwrap().deleted);
}

#[test]
fn guided_preservation_only_publishes_without_claiming_analysis() {
    let (_root, store, actor, service, collection) = setup();
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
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
                        package_name: "unidentified-disc".into(),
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
                analysis: collector_app::IngestAnalysisPolicy::PreserveOnly,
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
    assert!(
        store
            .import_job_records(id, actor.user_id)
            .unwrap()
            .iter()
            .all(|job| job.kind != "import_analysis")
    );
    assert!(service.run_next_job("preservation-only").unwrap());
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert_eq!(
        detail
            .steps
            .iter()
            .find(|step| step.step == "identification")
            .unwrap()
            .state,
        collector_app::IngestStepState::Skipped
    );
}

#[test]
fn a_restart_reads_a_saved_extra_format_failure_again_under_todays_rules() {
    let (root, old_store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let id = start_two_track_prepared_import(&service, &actor, collection.id, "Album.cue");
    while service.run_next_job("album").unwrap() {}
    service.resume_guided_ingests().unwrap();
    let state = |service: &CollectionService| {
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .steps
            .into_iter()
            .find(|step| step.step == "preparation")
            .unwrap()
            .state
    };
    assert_eq!(state(&service), collector_app::IngestStepState::Succeeded);
    // An older version saved a failure the batch no longer has.
    rusqlite::Connection::open(root.path().join("state/private.sqlite"))
        .unwrap()
        .execute(
            "UPDATE guided_ingest_intents SET preparation_error='Old reason (1 other tracks need attention.)' WHERE import_id=?",
            [id.to_string()],
        )
        .unwrap();
    assert_eq!(state(&service), collector_app::IngestStepState::Failed);
    // The re-check runs once per process start, not on every recovery pass.
    service.resume_guided_ingests().unwrap();
    assert_eq!(state(&service), collector_app::IngestStepState::Failed);
    drop(service);
    drop(old_store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store, Arc::new(Registry::builtins()))
        .with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    service.resume_guided_ingests().unwrap();
    assert_eq!(state(&service), collector_app::IngestStepState::Succeeded);
}

#[test]
fn skipping_a_failed_extra_format_step_removes_what_it_made_and_keeps_originals() {
    let (root, store, actor, service, collection) = setup();
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let preparation = |detail: &collector_app::IngestDetail| {
        detail
            .steps
            .iter()
            .find(|step| step.step == "preparation")
            .unwrap()
            .clone()
    };

    // Another album whose extra formats were all made.
    let other = start_two_track_prepared_import(&service, &actor, collection.id, "Other.cue");
    while service.run_next_job("other-album").unwrap() {}
    service.resume_guided_ingests().unwrap();
    let other_detail = service.ingest_detail(&actor, other).unwrap();
    assert_eq!(
        preparation(&other_detail).state,
        collector_app::IngestStepState::Succeeded
    );
    let other_capture = store.capture(other_detail.summary.capture_id).unwrap();
    assert_eq!(other_capture.representations.len(), 3);

    // This album's first track gets its extra format; the second fails.
    let id = start_two_track_prepared_import(&service, &actor, collection.id, "Skipped.cue");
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
    let step = preparation(&failed);
    assert_eq!(step.state, collector_app::IngestStepState::Failed);
    assert!(step.retryable && step.skippable);
    // Saving the originals is never optional.
    assert!(
        failed
            .steps
            .iter()
            .filter(|step| step.step != "preparation")
            .all(|step| !step.skippable)
    );
    assert_eq!(
        failed.summary.outcome,
        collector_app::IngestStepState::Failed
    );
    let capture_id = failed.summary.capture_id;
    let before = store.capture(capture_id).unwrap();
    assert_eq!(before.representations.len(), 2, "one track got its copy");
    let original = before
        .representations
        .iter()
        .find(|r| r.role == RepresentationRole::PreservationMaster)
        .unwrap()
        .clone();
    let made = before
        .representations
        .iter()
        .find(|r| r.role != RepresentationRole::PreservationMaster)
        .unwrap()
        .id;
    let archive = root.path().join("archive");
    let all_before = files_under(&archive);
    let made_files = all_before
        .keys()
        .filter(|path| {
            // The copy's audio, under the import's payload. Its recipe and
            // check records stay, as when an extra format is removed.
            path.components().any(|c| c.as_os_str() == "payload")
                && path
                    .components()
                    .any(|c| c.as_os_str() == made.to_string().as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    assert!(!made_files.is_empty(), "the copy has files in the archive");

    assert!(matches!(
        service.skip_ingest_step(
            &actor,
            id,
            collector_app::SkipIngestStepCommand {
                step: "preservation".into()
            },
            &command()
        ),
        Err(Error::Invalid(_))
    ));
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
    let step = preparation(&skipped);
    assert_eq!(step.state, collector_app::IngestStepState::Skipped);
    assert!(!step.retryable && !step.skippable);
    assert_eq!(
        skipped.summary.preparation,
        Some(collector_app::IngestStepState::Skipped)
    );
    // The import no longer needs the person for this step.
    assert_eq!(
        skipped.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    assert!(skipped.summary.reasons.is_empty());

    // The copy that succeeded is gone with its files; the originals and
    // the other album are exactly as they were.
    let after = store.capture(capture_id).unwrap();
    assert_eq!(after.representations.len(), 1);
    assert_eq!(after.representations[0].id, original.id);
    assert_eq!(
        serde_json::to_value(&after.representations[0]).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    let all_after = files_under(&archive);
    for path in &made_files {
        assert!(!all_after.contains_key(path), "{} was left", path.display());
    }
    for (path, bytes) in &all_before {
        if !made_files.contains(path) && !path.to_string_lossy().contains("journal") {
            assert_eq!(
                all_after.get(path),
                Some(bytes),
                "{} changed",
                path.display()
            );
        }
    }
    assert_eq!(
        serde_json::to_value(
            store
                .capture(other_detail.summary.capture_id)
                .unwrap()
                .representations
        )
        .unwrap(),
        serde_json::to_value(&other_capture.representations).unwrap()
    );
    // The entry reads as having no extra formats; the other album keeps its.
    let formats = service
        .saved_formats(
            &actor,
            collector_app::SavedFormatsQuery {
                collection_id: Some(collection.id),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        formats
            .items
            .iter()
            .map(|album| album.item_id)
            .collect::<Vec<_>>(),
        vec![other_detail.summary.target_item_id.unwrap()]
    );

    // A restart leaves it skipped, and asking again changes nothing.
    service.resume_guided_ingests().unwrap();
    let again = service
        .skip_ingest_step(
            &actor,
            id,
            collector_app::SkipIngestStepCommand {
                step: "preparation".into(),
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        preparation(&again).state,
        collector_app::IngestStepState::Skipped
    );
    assert_eq!(store.capture(capture_id).unwrap().representations.len(), 1);

    // The removal happened once: copies made again from the album page
    // afterwards, with the same identities, stay through later passes.
    service
        .prepare_music_album(
            &actor,
            skipped.summary.target_item_id.unwrap(),
            PrepareMusicAlbum {
                profile: collector_core::ConversionProfile::Flac,
                source_representation_ids: vec![original.id],
            },
            &command(),
        )
        .unwrap();
    while service.run_next_job("album-again").unwrap() {}
    for _ in 0..2 {
        service.resume_guided_ingests().unwrap();
    }
    assert_eq!(store.capture(capture_id).unwrap().representations.len(), 3);
    assert_eq!(
        preparation(&service.ingest_detail(&actor, id).unwrap()).state,
        collector_app::IngestStepState::Skipped
    );
}

#[cfg(unix)]
#[test]
fn a_skipped_step_whose_removal_failed_tries_again_and_then_settles() {
    use std::os::unix::fs::PermissionsExt;
    let clock = Arc::new(TestClock::new(chrono::Utc::now().timestamp()));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    disable_automatic_cd_checks(&service, &actor, collection.id);
    let encoder = Arc::new(DerivativeFixtureEncoder::new());
    let service = service.with_audio_converter(encoder.clone());
    let preparation = |detail: &collector_app::IngestDetail| {
        detail
            .steps
            .iter()
            .find(|step| step.step == "preparation")
            .unwrap()
            .clone()
    };
    let id = start_two_track_prepared_import(&service, &actor, collection.id, "Stuck.cue");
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
    let capture_id = service
        .ingest_detail(&actor, id)
        .unwrap()
        .summary
        .capture_id;
    let made = store
        .capture(capture_id)
        .unwrap()
        .representations
        .into_iter()
        .find(|r| r.role != RepresentationRole::PreservationMaster)
        .unwrap()
        .id;
    let folder = files_under(&root.path().join("archive"))
        .into_keys()
        .find(|path| {
            path.components().any(|c| c.as_os_str() == "payload")
                && path
                    .parent()
                    .is_some_and(|parent| parent.ends_with(made.to_string()))
        })
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .expect("the copy's folder");

    // The copy's files can't be deleted for now.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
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
    let step = preparation(&skipped);
    assert_eq!(step.state, collector_app::IngestStepState::Skipped);
    // The person can ask for the removal again instead of waiting.
    assert!(step.skippable, "{step:?}");
    assert!(folder.exists());

    // Once the problem is gone, a later pass removes the files and the
    // import settles.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    // It waits before trying again, rather than trying on every pass.
    service.resume_guided_ingests().unwrap();
    assert!(folder.exists());
    clock.advance(3600);
    service.resume_guided_ingests().unwrap();
    assert!(!folder.exists(), "the copy's files were removed");
    let settled = service.ingest_detail(&actor, id).unwrap();
    let step = preparation(&settled);
    assert_eq!(step.state, collector_app::IngestStepState::Skipped);
    assert!(!step.skippable);
    assert_eq!(
        settled.summary.outcome,
        collector_app::IngestStepState::Succeeded
    );
    assert!(settled.summary.reasons.is_empty());
}

#[test]
fn guided_malformed_analysis_does_not_prevent_preserving_originals() {
    let (_root, store, actor, service, collection) = setup();
    let cue = b"FILE \"missing.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
    let files = [
        ("disc.cue", cue.as_slice()),
        ("other.bin", b"original bytes".as_slice()),
    ];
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
                        package_name: "Malformed CD".into(),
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
    for (index, (_, bytes)) in files.iter().enumerate() {
        service
            .stage_provisional_import_chunk(&actor, id, index, 0, bytes)
            .unwrap();
    }
    assert!(service.run_next_job("malformed-analysis").unwrap());
    assert!(
        service
            .run_next_job("preserve-after-analysis-failure")
            .unwrap()
    );
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert!(detail.steps.iter().any(|step| step.step == "identification"
        && step.state == collector_app::IngestStepState::Failed));
    assert_eq!(
        store
            .capture(detail.summary.capture_id)
            .unwrap()
            .representations[0]
            .role,
        RepresentationRole::PreservationMaster
    );
}

#[test]
fn streamed_snapshot_cancellation_aborts_before_commit_and_recovers_cleanly() {
    let (root, store, _actor, service, collection) = setup();
    let bytes = vec![7_u8; 2 * 1024 * 1024];
    let snapshot = SnapshotRecord {
        acquisition_key: None,
        id: SnapshotId::new(),
        collection_id: collection.id,
        provider: ModuleId("org.example.catalog".into()),
        media_type: "application/octet-stream".into(),
        bytes: ByteLength(bytes.len() as u64),
        digest: Digest::sha256(&bytes),
        parsed_observation: RawJson::from_value(serde_json::json!({})),
        created_at: chrono::Utc::now(),
    };
    let mut checks = 0;
    assert!(matches!(
        store.publish_snapshot(
            &snapshot_claim(&store, collection.id),
            snapshot.clone(),
            &mut std::io::Cursor::new(bytes),
            &mut || {
                checks += 1;
                Ok(checks > 1)
            },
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
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(matches!(
        reopened.snapshot(SnapshotQuery {
            collection_id: collection.id,
            snapshot_id: snapshot.id
        }),
        Err(Error::NotFound)
    ));
}

#[test]
fn acquisition_restart_after_snapshot_commit_reuses_frozen_response() {
    let (root, store, actor, service, collection) = setup();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let provider_id = ModuleId("org.example.catalog".into());
    let provider = Arc::new(FixtureStreamingProvider {
        calls: calls.clone(),
        bytes: b"one immutable provider response".to_vec(),
    });
    let service = service
        .with_streaming_provider(provider_id.clone(), provider.clone())
        .unwrap();
    let snapshot_id = SnapshotId::new();
    let frozen = FrozenAcquisitionJob {
        collection_binding: collection.binding.clone(),
        request: ProviderRequest {
            collection_id: collection.id,
            provider: provider_id.clone(),
            operation: OperationId::new("org.example.catalog.acquire").unwrap(),
            source_fingerprint: None,
            query: RawJson::from_value(serde_json::json!({"catalog":"fixture"})),
            maximum_response_bytes: 1024,
        },
        item_id: None,
        snapshot_id,
        created_at: chrono::Utc::now(),
    };
    let mut mismatched = frozen.clone();
    mismatched.collection_binding = CollectionBinding::Assigned {
        module: ModuleId("org.junk.games".into()),
    };
    assert!(matches!(
        service.enqueue_catalog_acquisition(&actor, mismatched, &command()),
        Err(Error::Conflict)
    ));
    let job = service
        .enqueue_catalog_acquisition(&actor, frozen, &command())
        .unwrap();
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let stored: String = private
        .query_row(
            "SELECT frozen_input FROM processing_jobs WHERE job_id=?",
            [job.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored.contains("acquisition"));
    assert!(stored.contains(&snapshot_id.to_string()));
    drop(private);
    drop(service);
    drop(store);

    let crashing = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(PanicAtImportCommit),
        )
        .unwrap(),
    );
    let crashing_service = CollectionService::new(crashing.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(provider_id.clone(), provider.clone())
        .unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crashing_service.run_next_job("acquisition-old")
        }))
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(crashing_service);
    drop(crashing);
    let mut attempts = 0;
    let reopened = loop {
        match Store::open(root.path().join("archive"), root.path().join("state")) {
            Ok(store) => break Arc::new(store),
            Err(Error::Unavailable(_)) if attempts < 100 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("processing recovery failed: {error}"),
        }
    };
    let recovered = CollectionService::new(reopened.clone(), Arc::new(Registry::default()));
    provider_drain(&recovered);
    assert_eq!(
        recovered.job(&actor, job).unwrap().state,
        JobState::Completed
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        reopened
            .snapshot(SnapshotQuery {
                collection_id: collection.id,
                snapshot_id,
            })
            .unwrap()
            .digest,
        Digest::sha256(b"one immutable provider response")
    );
}

#[test]
fn processing_summary_marks_changed_input_historical_and_denies_other_collection() {
    let (_root, store, actor, _base_service, collection) = setup();
    let mut registry = Registry::default();
    registry.register(Box::new(ImportAnalyzingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let import = staged_import(&service, &actor, collection.id, "currency");
    let job = service
        .enqueue_import_analysis(
            &actor,
            import.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    service.run_next_job("analysis").unwrap();
    let analyzed = service.provisional_import(&actor, import.id).unwrap();
    let provisional = store.provisional_observations(import.id).unwrap().remove(0);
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
    let publication = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.run_next_job("publication").unwrap();
    assert_eq!(
        service.job(&actor, publication).unwrap().state,
        JobState::Completed
    );
    let portable = store.processing_record(provisional.id).unwrap();
    // Exercise SQL pagination past its first LIMIT window, including tied times.
    let db = rusqlite::Connection::open(_root.path().join("state/catalog.sqlite")).unwrap();
    for _ in 0..6 {
        let mut copy = portable.clone();
        copy.observation.id = ObservationId::new();
        db.execute("INSERT INTO processing_observations(id,collection_id,source_scope,source_id,operation,created_at,record) VALUES(?,?,?,?,?,?,?)",
            rusqlite::params![copy.observation.id.to_string(),collection.id.to_string(),"representation",import.representation_id.to_string(),copy.observation.operation.to_string(),copy.observation.created_at.timestamp(),serde_json::to_string(&copy).unwrap()]).unwrap();
    }
    let mut page_query = ProcessingQuery {
        collection_id: collection.id,
        source: PackageScope::Representation(import.representation_id),
        source_fingerprint: portable.observation.source_fingerprint.clone(),
        operation: None,
        after: None,
        limit: 2,
    };
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = collector_app::ProcessingReadPort::observations(&*store, &page_query).unwrap();
        for entry in page.items {
            assert!(seen.insert(entry.id));
        }
        match page.next_cursor {
            Some(cursor) => page_query.after = Some(cursor.parse().unwrap()),
            None => break,
        }
    }
    assert_eq!(seen.len(), 7);
    page_query.after = Some(ObservationId::new());
    assert!(collector_app::ProcessingReadPort::observations(&*store, &page_query).is_err());
    db.execute(
        "DELETE FROM processing_observations WHERE id != ?",
        [provisional.id.to_string()],
    )
    .unwrap();
    let query = ProcessingQuery {
        collection_id: collection.id,
        source: PackageScope::Representation(import.representation_id),
        source_fingerprint: portable.observation.source_fingerprint.clone(),
        operation: None,
        after: None,
        limit: 10,
    };
    assert!(
        service
            .processing_summaries(&actor, query.clone())
            .unwrap()
            .items[0]
            .current
    );
    // Historical evidence remains readable when its module is not installed.
    let without_modules = CollectionService::new(store.clone(), Arc::new(Registry::default()));
    assert_eq!(
        without_modules
            .processing_summaries(&actor, query.clone())
            .unwrap()
            .items
            .len(),
        1
    );
    let mut changed_files = query.source_fingerprint.files.clone();
    changed_files[0].sha256 = Digest::sha256(b"changed bytes");
    let changed = SourceFingerprint::calculate(
        query.source,
        changed_files,
        query.source_fingerprint.layout_profile_digest.clone(),
        query.source_fingerprint.parameters.clone(),
    )
    .unwrap();
    let historical = service
        .processing_summaries(
            &actor,
            ProcessingQuery {
                source_fingerprint: changed,
                ..query.clone()
            },
        )
        .unwrap();
    assert!(
        historical.items[0].current,
        "client-supplied fingerprints cannot change authoritative currency"
    );
    let db = rusqlite::Connection::open(_root.path().join("state/catalog.sqlite")).unwrap();
    let mut capture = Catalog::capture(&*store, import.capture_id).unwrap();
    capture.representations[0].files[0].digest = Digest::sha256(b"new!");
    db.execute(
        "UPDATE captures SET record=? WHERE id=?",
        rusqlite::params![
            serde_json::to_string(&capture).unwrap(),
            capture.id.to_string()
        ],
    )
    .unwrap();
    assert!(
        !service
            .processing_summaries(&actor, query.clone())
            .unwrap()
            .items[0]
            .current
    );
    assert_eq!(historical.items[0].observation_id.0, job.0);

    let stranger = Principal {
        user_id: store
            .create_user("stranger", "another long password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.processing_summaries(&stranger, query),
        Err(Error::NotFound)
    ));
}

#[test]
fn representation_executor_uses_registered_owner_and_publishes_once() {
    let (_root, store, actor, base_service, collection) = setup();
    let reviewed =
        reviewed_unattached_import(&base_service, &actor, collection.id, "representation-op");
    let publication = base_service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    base_service.run_next_job("publish").unwrap();
    assert_eq!(
        base_service.job(&actor, publication).unwrap().state,
        JobState::Completed
    );

    let mut registry = Registry::builtins();
    registry.register(Box::new(ReaderProcessingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let context = command();
    let request = collector_app::StartProcessingCommand {
        operation: OperationId::new("org.example.reader.inspect").unwrap(),
        operation_version: 1,
        representation_id: reviewed.representation_id,
        snapshot_id: None,
        selection: RawJson::from_value(serde_json::json!({})),
    };
    let job = service
        .enqueue_processing_operation(&actor, reviewed.capture_id, request.clone(), &context)
        .unwrap();
    assert_eq!(
        service
            .enqueue_processing_operation(&actor, reviewed.capture_id, request, &context)
            .unwrap(),
        job
    );
    service.run_next_job("processing").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let record = store.processing_record(ObservationId(job.0)).unwrap();
    assert_eq!(
        record.observation.operation.as_str(),
        "org.example.reader.inspect"
    );
    assert_eq!(
        record.observation.typed_result.payload.value().unwrap()["sha256"],
        Digest::sha256(b"data").hex
    );
    assert!(record.import_rebinding.is_none());
    assert!(!service.run_next_job("processing").unwrap());
}

#[test]
fn final_chunk_replay() {
    let (root, store, actor, service, collection) = setup();
    let import = staged_import(&service, &actor, collection.id, "final-retry");
    assert!(
        service
            .stage_provisional_import_chunk(&actor, import.id, 0, 0, b"data")
            .is_ok(),
        "exact final chunk replay should succeed"
    );
    assert!(matches!(
        service.stage_provisional_import_chunk(&actor, import.id, 0, 0, b"evil"),
        Err(Error::Conflict)
    ));
    let reviewed = service
        .review_provisional_import(
            &actor,
            import.id,
            ReviewImportCommand {
                expected_revision: import.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.run_next_job("worker").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let published = service.provisional_import(&actor, import.id).unwrap();
    let staging = root
        .path()
        .join("state/imports")
        .join(import.id.to_string());
    assert!(!staging.exists());
    assert_eq!(
        service
            .stage_provisional_import_chunk(&actor, import.id, 0, 0, b"data")
            .unwrap()
            .revision,
        published.revision
    );
    assert!(matches!(
        service.stage_provisional_import_chunk(&actor, import.id, 0, 0, b"evil"),
        Err(Error::Conflict)
    ));
    let inventory = store
        .package_inventory(collection.id, PackageScope::Import(import.id))
        .unwrap();
    let mut reader = store
        .package_file(collection.id, inventory.scope, inventory.files[0].id)
        .unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"data");
}

#[test]
fn cancel_requested_restart() {
    let (root, store, actor, service, collection) = setup();
    let import = reviewed_unattached_import(&service, &actor, collection.id, "cancel-restart");
    let job = service
        .enqueue_import_publication(&actor, import.id, &command())
        .unwrap();
    store.claim_job("old-process", 30).unwrap().unwrap();
    store.request_job_cancellation(job, actor.user_id).unwrap();
    drop(service);
    drop(store);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(reopened.clone(), Arc::new(Registry::builtins()));
    service.run_next_job("new-process").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Cancelled);
    assert_eq!(
        service.provisional_import(&actor, import.id).unwrap().phase,
        ImportPhase::Cancelled
    );
    assert_eq!(
        std::fs::read(
            root.path()
                .join("state/imports")
                .join(import.id.to_string())
                .join("0.part")
        )
        .unwrap(),
        b"data"
    );
    assert!(matches!(
        service.stage_provisional_import_chunk(&actor, import.id, 0, 0, b"data"),
        Err(Error::Conflict)
    ));
}

#[test]
fn stale_analysis_cannot_be_rebound_to_different_published_bytes() {
    let (root, store, actor, _base_service, collection) = setup();
    let mut registry = Registry::default();
    registry.register(Box::new(ImportAnalyzingModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let import = staged_import(&service, &actor, collection.id, "portable-analysis");
    let _analysis_job = service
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
    let mut observation = store.provisional_observations(import.id).unwrap().remove(0);
    let mut files = observation.source_fingerprint.files.clone();
    files[0].sha256 = Digest::sha256(b"else");
    observation.source_fingerprint = SourceFingerprint::calculate(
        PackageScope::Import(import.id),
        files,
        None,
        Default::default(),
    )
    .unwrap();
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    db.execute(
        "UPDATE provisional_processing_observations SET record=? WHERE observation_id=?",
        rusqlite::params![
            serde_json::to_string(&observation).unwrap(),
            observation.id.to_string()
        ],
    )
    .unwrap();
    let job = service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    service.run_next_job("stale-publication").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Failed);
    assert!(matches!(
        Catalog::capture(&*store, import.capture_id),
        Err(Error::NotFound)
    ));
    assert_eq!(
        std::fs::read(
            root.path()
                .join("state/imports")
                .join(import.id.to_string())
                .join("0.part")
        )
        .unwrap(),
        b"data"
    );
}

#[test]
fn unknown_active_job_is_reported_and_blocks_assignment() {
    let (root, user, collection, _) = legacy_collection_fixture();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let job = JobId::new();
    db.execute("INSERT INTO jobs(id,user_id,collection_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request) VALUES(?,?,?,'future_operation','queued','queued',0,1,0,0,0,'{}')",
        rusqlite::params![job.to_string(),user.to_string(),collection.to_string()]).unwrap();
    let service = CollectionTypeAdministrationService::new(store, Arc::new(Registry::builtins()));
    assert!(!service.inspect(collection).unwrap().eligible);
    let error = service
        .assign(
            collection,
            Revision(1),
            ModuleId("org.junk.music".into()),
            chrono::Utc::now(),
        )
        .unwrap_err();
    assert!(error.to_string().contains(&job.to_string()));
    db.execute(
        "UPDATE jobs SET state='cancelled' WHERE id=?",
        [job.to_string()],
    )
    .unwrap();
    assert!(service.inspect(collection).unwrap().eligible);
}

#[test]
fn content_policy_keeps_legacy_reads_and_independent_activity_and_access() {
    let (root, user, collection_id, item_id) = legacy_collection_fixture();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));

    let presented = service.item_presented(&actor, item_id).unwrap();
    assert_eq!(presented.id, item_id);
    service
        .save_activity(
            &actor,
            item_id,
            serde_json::json!({"favorite":true}),
            &command(),
        )
        .unwrap();
    assert_eq!(service.activity(&actor, item_id).unwrap()["favorite"], true);
    let viewer = store
        .create_user("ct3-viewer", "a long viewer password", false)
        .unwrap();
    service
        .grant(
            &test_authentication(&actor),
            collection_id,
            viewer,
            Role::Viewer,
            &command(),
        )
        .unwrap();

    let current = Catalog::item(&*store, item_id).unwrap();
    let mut changed = SaveItemCommand::from(current.clone());
    changed.title = "blocked legacy write".into();
    assert!(matches!(
        service.save_item(&actor, item_id, changed, current.revision, &command()),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.create_specimen(
            &actor,
            item_id,
            current.revision,
            SpecimenDetails {
                label: "blocked".into(),
                condition: Condition::Unknown,
                ownership: ActiveOwnership::Unknown,
                possession: Possession::Unknown,
                acquisition: None,
                private_notes: None,
            },
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.save_work(
            &actor,
            WorkId::new(),
            collector_app::SaveWorkCommand {
                collection_id,
                provisional: true,
                title: "blocked work".into(),
                translations: vec![],
                identifiers: vec![],
            },
            Revision(0),
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.save_edition(
            &actor,
            EditionId::new(),
            collector_app::SaveEditionCommand {
                collection_id,
                work_id: None,
                provisional: true,
                title: "blocked edition".into(),
                expected_components: vec![],
                identifiers: vec![],
            },
            Revision(0),
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.save_capture(
            &actor,
            CaptureId::new(),
            collector_app::SaveCaptureCommand {
                collection_id,
                association: CaptureAssociation::default(),
            },
            Revision(0),
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.publish_cover(
            &actor,
            item_id,
            current.revision,
            b"not parsed because policy denies first",
            "blocked cover".into(),
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.create_upload(&actor, item_id, current.revision, vec![], &command()),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.enqueue_integrity_verification(&actor, item_id, &command()),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "unidentified.bin".into(),
                },
                files: vec![],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));
}

#[test]
fn item_owner_and_schema_are_application_policy() {
    let (_root, _store, actor, service, collection) = setup();
    let mut wrong_owner = item(collection.id);
    wrong_owner.domain = ModuleData {
        module: ModuleId("org.junk.games".into()),
        schema_version: 1,
        payload: RawJson::from_value(serde_json::json!({})),
    };
    assert!(matches!(
        service.save_item(
            &actor,
            wrong_owner.id,
            wrong_owner.clone().into(),
            Revision(0),
            &command(),
        ),
        Err(Error::Invalid(_))
    ));

    let mut unsupported = item(collection.id);
    unsupported.domain.schema_version = 99;
    assert!(matches!(
        service.save_item(
            &actor,
            unsupported.id,
            unsupported.into(),
            Revision(0),
            &command(),
        ),
        Err(Error::Unavailable(_))
    ));

    let wishlist = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    assert!(wishlist.wishlist);
    assert!(wishlist.captures.is_empty());

    let import = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "manual-and-soundtrack-package".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "manual-and-soundtrack.bin".into(),
                    bytes: ByteLength(1),
                    sha256: Some(Digest::sha256(b"x").hex),
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import.id, 0, 0, b"x")
        .unwrap();
    assert!(matches!(
        service.enqueue_import_analysis(
            &actor,
            import.id,
            ModuleId("org.junk.games".into()),
            &command(),
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn queued_job_rechecks_owner_availability() {
    let (_root, store, actor, service, collection) = setup();
    let provider = ModuleId("org.example.catalog".into());
    let frozen = FrozenAcquisitionJob {
        request: ProviderRequest {
            collection_id: collection.id,
            provider,
            operation: OperationId::new("org.example.catalog.acquire").unwrap(),
            source_fingerprint: None,
            query: RawJson::from_value(serde_json::json!({"catalog":"fixture"})),
            maximum_response_bytes: 1024,
        },
        collection_binding: collection.binding.clone(),
        item_id: None,
        snapshot_id: SnapshotId::new(),
        created_at: chrono::Utc::now(),
    };
    let job = service
        .enqueue_catalog_acquisition(&actor, frozen, &command())
        .unwrap();
    drop(service);

    let unavailable = CollectionService::new(store, Arc::new(Registry::default()));
    provider_drain(&unavailable);
    let failed = unavailable.job(&actor, job).unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert!(failed.error.is_some());
}

#[test]
fn edit_cannot_downgrade_an_archived_unknown_schema() {
    let (_root, store, actor, service, collection) = setup();
    let mut future = item(collection.id);
    future.domain.schema_version = 99;
    future.domain.payload =
        RawJson::from_json(r#"{"future":{"precise":1.000,"unknown":[true,null]}}"#).unwrap();
    let saved = Catalog::save(&*store, future, Revision(0)).unwrap();
    let mut replacement = saved.clone();
    replacement.domain = item(collection.id).domain;
    replacement.title = "attempted downgrade".into();
    assert!(matches!(
        service.save_item(
            &actor,
            saved.id,
            replacement.clone().into(),
            saved.revision,
            &command()
        ),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        service.adapt_wave1_item_save(&actor, saved.id, replacement, saved.revision),
        Err(Error::Unavailable(_))
    ));
    let retained = store.item(saved.id).unwrap();
    assert_eq!(retained.revision, saved.revision);
    assert_eq!(retained.domain.payload.get(), saved.domain.payload.get());
}

#[test]
fn manual_analysis_ownership_survives_guided_cancel_and_restart() {
    let clock = Arc::new(TestClock::new(1_900_100_000));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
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
                        package_name: "shared.cue".into(),
                    },
                    files: vec![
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
        .stage_provisional_import_chunk(&actor, id, 0, 0, &pcm)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, cue)
        .unwrap();
    service.resume_guided_ingests().unwrap();
    let jobs = store.import_job_records(id, actor.user_id).unwrap();
    let guided = jobs.iter().find(|j| j.kind == "import_analysis").unwrap();
    clock.advance(60);
    let direct = service
        .enqueue_import_analysis(&actor, id, ModuleId("org.junk.music".into()), &command())
        .unwrap();
    assert_eq!(direct, guided.id);
    let shared_history = service
        .work_history_entry(&actor, &collector_app::WorkTarget::Import(id))
        .unwrap();
    assert!(shared_history.shared);
    // An import says where its files come from, which names its copying
    // step; a task has no source.
    assert_eq!(
        shared_history.source,
        Some(collector_app::ImportSourceKind::Browser)
    );
    // A working import names the task it is on, as its Review summary does.
    assert_eq!(
        shared_history.task.as_ref().map(|work| work.kind.as_str()),
        Some("import_analysis")
    );
    assert_eq!(
        shared_history.task.as_ref().map(|work| work.kind.as_str()),
        service
            .ingest_detail(&actor, id)
            .unwrap()
            .summary
            .work
            .first()
            .map(|work| work.kind.as_str())
    );
    assert!(
        !shared_history
            .actions
            .contains(&collector_app::WorkHistoryAction::CancelAndClear)
    );
    assert!(
        service
            .change_work_history(
                &actor,
                collector_app::WorkHistoryCommand {
                    target: collector_app::WorkTarget::Import(id),
                    action: collector_app::WorkHistoryAction::CancelAndClear
                },
                &command()
            )
            .is_err()
    );
    let direct_history = service
        .work_history_entry(&actor, &collector_app::WorkTarget::Job(direct))
        .unwrap();
    assert!(direct_history.shared);
    assert_eq!(direct_history.source, None);
    let claim = store
        .claim_job("interrupted-shared-worker", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, direct);
    let revision = service.provisional_import(&actor, id).unwrap().revision;
    service
        .cancel_ingest(&actor, id, revision, &command())
        .unwrap();
    assert_eq!(
        service.job(&actor, direct).unwrap().state,
        JobState::Running
    );
    assert_eq!(
        service.provisional_import(&actor, id).unwrap().phase,
        ImportPhase::Analyzing
    );
    assert_eq!(
        service.provisional_import(&actor, id).unwrap().revision,
        revision,
        "parent cancellation invalidated the independent analysis revision"
    );
    store
        .fail_job(
            direct,
            &claim.claim_token,
            "interrupted independently requested analysis",
        )
        .unwrap();
    assert_eq!(
        service.retry_job(&actor, direct, &command()).unwrap(),
        direct
    );
    assert_eq!(
        store
            .claim_job("interrupted-again", 30)
            .unwrap()
            .unwrap()
            .id,
        direct
    );
    clock.advance(31);
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock,
        )
        .unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service.run_next_job("manual-after-restart").unwrap();
    assert_eq!(
        service.job(&actor, direct).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        service.provisional_import(&actor, id).unwrap().phase,
        ImportPhase::AwaitingReview
    );
    assert!(!service.run_next_job("cancelled-parent").unwrap());
}

/// An entry save or an artwork save that fails at its last step, after its
/// revision is in the archive but before its catalog row is written, doesn't
/// block later saves until a restart. The saved change shows, a caller
/// still holding the older revision gets an ordinary Conflict, and a save
/// from the newer revision succeeds.
#[test]
fn a_save_that_fails_at_its_last_step_does_not_block_later_saves() {
    let (root, store, actor, service, collection) = setup();
    let saved = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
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
                alt_text: "Cover".into(),
            },
            &encoded.into_inner(),
            &command(),
        )
        .unwrap();
    drop(service);
    drop(store);
    let fail = Arc::new(FailOnceAt {
        armed: AtomicBool::new(false),
        point: collector_store::PublicationFaultPoint::RevisionCommitted,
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

    // The entry.
    let before = store.item(saved.id).unwrap();
    let mut first = before.clone();
    first.title = "Saved before the failure".into();
    fail.armed.store(true, Ordering::SeqCst);
    assert!(Catalog::save(&*store, first, before.revision).is_err());
    let mut stale = before.clone();
    stale.title = "From the older revision".into();
    assert!(
        matches!(
            Catalog::save(&*store, stale, before.revision),
            Err(Error::Conflict)
        ),
        "a save from the older revision is an ordinary Conflict"
    );
    let current = store.item(saved.id).unwrap();
    assert_eq!(current.revision, Revision(before.revision.0 + 1));
    assert_eq!(current.title, "Saved before the failure");
    let mut next = current.clone();
    next.title = "Saved after the failure".into();
    let next = Catalog::save(&*store, next, current.revision).unwrap();
    assert_eq!(store.item(saved.id).unwrap().title, next.title);

    // The artwork.
    let alt = |text: &str| UpdateAssetCommand {
        visibility: Visibility::Shared,
        alt_text: text.into(),
    };
    fail.armed.store(true, Ordering::SeqCst);
    assert!(
        service
            .update_asset(
                &actor,
                artwork.id,
                artwork.revision,
                alt("Saved before the failure"),
                &command()
            )
            .is_err()
    );
    assert!(matches!(
        service.update_asset(
            &actor,
            artwork.id,
            artwork.revision,
            alt("From the older revision"),
            &command()
        ),
        Err(Error::Conflict)
    ));
    let current = collector_app::ContentPort::asset_state(&*store, artwork.id).unwrap();
    assert_eq!(current.revision, Revision(artwork.revision.0 + 1));
    assert_eq!(current.asset.alt_text, "Saved before the failure");
    let updated = service
        .update_asset(
            &actor,
            artwork.id,
            current.revision,
            alt("Saved after the failure"),
            &command(),
        )
        .unwrap();
    assert_eq!(updated.alt_text, "Saved after the failure");

    store.reindex().unwrap();
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert_eq!(
        reopened.item(saved.id).unwrap().title,
        "Saved after the failure"
    );
}

/// An entry save that carries a Capture with no catalog row yet (an entry
/// from before Captures had their own rows) writes that Capture's revision
/// after the entry's. When the save fails after both folders are in place,
/// the next save brings the Capture's row forward first: the files show
/// again without a restart, a save that names the Capture succeeds, and a
/// rebuild and a restart agree.
#[test]
fn a_save_that_fails_after_writing_a_legacy_capture_catches_it_up() {
    let (root, store, _actor, service, collection) = setup();
    let saved = Catalog::save(&*store, item(collection.id), Revision(0)).unwrap();
    drop(service);
    drop(store);
    let fail = Arc::new(FailNthAt {
        remaining: std::sync::atomic::AtomicUsize::new(0),
        point: collector_store::PublicationFaultPoint::RevisionCommitted,
    });
    let store = Arc::new(
        Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            fail.clone(),
        )
        .unwrap(),
    );
    let capture = Capture {
        purchase: None,
        id: CaptureId::new(),
        collection_id: collection.id,
        revision: Revision(1),
        association: CaptureAssociation {
            item_id: Some(saved.id),
            ..Default::default()
        },
        created_at: chrono::Utc::now(),
        representations: vec![],
    };
    let mut first = saved.clone();
    first.title = "Saved before the failure".into();
    first.captures = vec![capture.clone()];
    // The entry's revision is the first one committed, the Capture's the
    // second: fail just after the Capture's folder is in place.
    fail.remaining.store(2, Ordering::SeqCst);
    assert!(Catalog::save(&*store, first.clone(), saved.revision).is_err());

    assert!(
        matches!(
            Catalog::save(&*store, first, saved.revision),
            Err(Error::Conflict)
        ),
        "retrying from the older revision is an ordinary Conflict"
    );
    let current = store.item(saved.id).unwrap();
    assert_eq!(current.title, "Saved before the failure");
    assert_eq!(
        current
            .captures
            .iter()
            .map(|value| value.id)
            .collect::<Vec<_>>(),
        vec![capture.id],
        "the Capture written before the failure shows without a restart"
    );
    let mut next = current.clone();
    next.title = "Saved after the failure".into();
    next.captures = vec![capture.clone()];
    let next = Catalog::save(&*store, next, current.revision).unwrap();
    assert_eq!(next.captures.len(), 1);

    store.reindex().unwrap();
    let rebuilt = store.item(saved.id).unwrap();
    assert_eq!(rebuilt.title, "Saved after the failure");
    assert_eq!(rebuilt.captures.len(), 1);
    assert_eq!(rebuilt.captures[0].id, capture.id);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let reopened = reopened.item(saved.id).unwrap();
    assert_eq!(reopened.title, "Saved after the failure");
    assert_eq!(reopened.captures.len(), 1);
}

#[test]
fn bulk_failed_parent_admission_is_actionable_and_retries_without_losing_members() {
    use collector_app::{LibrarySelection, StartLibraryPreparation};
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = store.capture(imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(saved.id);
    store.save_capture(capture, revision).unwrap();
    let service = service.with_audio_converter(Arc::new(DerivativeFixtureEncoder::new()));
    let preview = service
        .start_library_preparation(
            &actor,
            StartLibraryPreparation {
                profile: collector_core::ConversionProfile::Flac,
                selection: LibrarySelection::Explicit {
                    items: vec![saved.id],
                },
                sources: Default::default(),
            },
            &command(),
        )
        .unwrap();
    let claim = store
        .claim_job("interrupted-admission", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, preview.id);
    store
        .fail_job(claim.id, &claim.claim_token, "Temporary admission failure")
        .unwrap();
    service.resume_bulk_library().unwrap();
    let summary = service.bulk_library(&actor, preview.id).unwrap();
    assert!(summary.can_retry);
    assert_eq!(
        summary.admission_error.as_deref(),
        Some("Temporary admission failure")
    );
    service
        .change_bulk_library(&actor, preview.id, false, &command())
        .unwrap();
    assert!(service.run_next_job("retried-bulk-root").unwrap());
    service.resume_bulk_library().unwrap();
    assert!(
        service
            .bulk_library(&actor, preview.id)
            .unwrap()
            .admission_error
            .is_none()
    );
    assert!(
        service
            .bulk_library_members(&actor, preview.id, None, 20)
            .unwrap()
            .items[0]
            .job_id
            .is_some()
    );
}

#[test]
fn shared_provider_download_has_reserved_capacity_and_private_cross_user_ownership() {
    let (_root, store, actor, base, collection) = setup();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let service = base
        .with_streaming_provider(
            ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            Arc::new(FixtureStreamingProvider {
                calls: calls.clone(),
                bytes: b"shared response".to_vec(),
            }),
        )
        .unwrap();
    let other_id = store
        .create_user("second-provider-owner", "a long test password", false)
        .unwrap();
    Catalog::grant(store.as_ref(), collection.id, other_id, Role::Curator).unwrap();
    let other = Principal {
        user_id: other_id,
        administrator: false,
        device_id: None,
    };
    let mut processing = Vec::new();
    for _ in 0..store.job_settings().unwrap().processing_workers {
        let id = JobId::new();
        store
            .enqueue_job(JobSpec {
                id,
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
        processing.push(
            store
                .claim_job("shared-provider-test", 30)
                .unwrap()
                .unwrap(),
        );
    }
    let first_input = shared_provider_input(&collection, "same-disc");
    let first = service
        .enqueue_catalog_acquisition(&actor, first_input.clone(), &command())
        .unwrap();
    let second = service
        .enqueue_catalog_acquisition(
            &other,
            shared_provider_input(&collection, "same-disc"),
            &command(),
        )
        .unwrap();
    assert_ne!(first, second);
    assert!(service.job(&other, first).is_err());
    assert!(service.job(&actor, second).is_err());
    assert!(
        service.run_next_job("shared-provider-test").unwrap(),
        "provider slot stays available with all processing slots occupied"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        service.job(&actor, first).unwrap().state,
        JobState::Queued,
        "continuation needs a processing slot"
    );
    assert!(
        store
            .claim_job("shared-provider-test", 30)
            .unwrap()
            .is_none()
    );
    for claim in processing {
        store
            .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
            .unwrap();
    }
    provider_drain(&service);
    assert_eq!(
        completed_provider_snapshot(&service, &actor, first),
        completed_provider_snapshot(&service, &other, second)
    );
    assert_eq!(
        service
            .curation_catalog_snapshots(&actor, collection.id, None, 20)
            .unwrap()
            .items
            .len(),
        1
    );
    let third = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "same-disc"),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "deliberate refresh downloads again"
    );
    assert_eq!(
        completed_provider_snapshot(&service, &actor, third),
        first_input.snapshot_id
    );
    assert!(matches!(
        service.job(&actor, third).unwrap().provider_status,
        Some(collector_app::ProviderResponseStatus::Unchanged)
    ));
    assert_eq!(
        service
            .curation_catalog_snapshots(&actor, collection.id, None, 20)
            .unwrap()
            .items
            .len(),
        1,
        "unchanged refresh does not append a snapshot"
    );
    store.reindex().unwrap();
    assert_eq!(
        completed_provider_snapshot(&service, &other, second),
        first_input.snapshot_id
    );
}
#[test]
fn shared_provider_later_owner_survives_cancel_and_last_owner_fences_admission() {
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let (_root, store, actor, base, collection) = setup_with_clock(Some(clock.clone()));
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let cancellation_seen = Arc::new(AtomicBool::new(false));
    let acknowledge_cancellation = Arc::new(AtomicBool::new(false));
    let service = Arc::new(
        base.with_streaming_provider(
            ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            Arc::new(BlockingSharedProvider {
                started: started.clone(),
                release: release.clone(),
                cancellation_seen: cancellation_seen.clone(),
                acknowledge_cancellation: acknowledge_cancellation.clone(),
            }),
        )
        .unwrap(),
    );
    let first = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "owned"),
            &command(),
        )
        .unwrap();
    let run = service.clone();
    let worker = thread::spawn(move || run.run_next_job("shared-provider-test"));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !started.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    clock.advance(2);
    let second = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "owned"),
            &command(),
        )
        .unwrap();
    service.cancel_job(&actor, first, &command()).unwrap();
    assert_eq!(service.job(&actor, second).unwrap().state, JobState::Queued);
    assert!(
        !cancellation_seen.load(Ordering::SeqCst),
        "a later owner keeps the shared request alive"
    );
    service.cancel_job(&actor, second, &command()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !cancellation_seen.load(Ordering::SeqCst) {
        assert!(
            std::time::Instant::now() < deadline,
            "last-owner cancellation must reach the provider without an idle recovery poll"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        matches!(
            service.enqueue_catalog_acquisition(
                &actor,
                shared_provider_input(&collection, "owned"),
                &command()
            ),
            Err(Error::CommandInProgress)
        ),
        "cannot resurrect last-owner cancellation before settlement"
    );
    acknowledge_cancellation.store(true, Ordering::SeqCst);
    assert!(worker.join().unwrap().unwrap());
    assert!(
        service
            .curation_catalog_snapshots(&actor, collection.id, None, 20)
            .unwrap()
            .items
            .is_empty()
    );
    release.store(true, Ordering::SeqCst);
    let third = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "owned"),
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    completed_provider_snapshot(&service, &actor, third);
    assert_eq!(
        service.job(&actor, first).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        service.job(&actor, second).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        store
            .jobs(actor.user_id)
            .unwrap()
            .iter()
            .filter(|j| j.user_id != actor.user_id)
            .count(),
        0
    );
}

#[test]
fn provider_response_identity_distinguishes_changed_bytes_inputs_and_collections() {
    let (_root, store, actor, base, collection) = setup();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let build = |bytes: &[u8]| {
        CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
            .with_streaming_provider(
                ModuleId(ACCURATERIP_PROVIDER_ID.into()),
                Arc::new(FixtureStreamingProvider {
                    calls: calls.clone(),
                    bytes: bytes.to_vec(),
                }),
            )
            .unwrap()
    };
    let service = build(b"one");
    let one = service
        .enqueue_catalog_acquisition(&actor, shared_provider_input(&collection, "a"), &command())
        .unwrap();
    provider_drain(&service);
    let other = base
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Other provider collection"),
            &command(),
        )
        .unwrap();
    let two = service
        .enqueue_catalog_acquisition(&actor, shared_provider_input(&collection, "b"), &command())
        .unwrap();
    let three = service
        .enqueue_catalog_acquisition(&actor, shared_provider_input(&other, "a"), &command())
        .unwrap();
    provider_drain(&service);
    assert_ne!(
        completed_provider_snapshot(&service, &actor, one),
        completed_provider_snapshot(&service, &actor, two)
    );
    assert_ne!(
        completed_provider_snapshot(&service, &actor, one),
        completed_provider_snapshot(&service, &actor, three)
    );
    let changed = build(b"two");
    let four = changed
        .enqueue_catalog_acquisition(&actor, shared_provider_input(&collection, "a"), &command())
        .unwrap();
    provider_drain(&changed);
    assert_ne!(
        completed_provider_snapshot(&changed, &actor, four),
        completed_provider_snapshot(&service, &actor, one)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn snapshot_duplicate_conversion_recovers_every_mutation_boundary() {
    use collector_store::PublicationFaultPoint as Point;
    for point in [
        Point::Prepared,
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::ProjectionApplied,
    ] {
        snapshot_duplicate_conversion_case(Some(point), ACCURATERIP_PROVIDER_ID);
        snapshot_duplicate_conversion_case(
            Some(point),
            collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
        );
    }
}

#[test]
fn expired_processing_claim_cannot_exceed_capacity_after_older_waiters_resume() {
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
        copy_workers: 1,
    })
    .unwrap();
    let input = |phase: &str| JobSpec {
        id: JobId::new(),
        user_id: UserId::new(),
        collection_id: None,
        item_id: None,
        kind: "test.processing".into(),
        phase: phase.into(),
        total_units: 1,
        request: serde_json::json!({}),
        frozen_input: None,
    };
    let first = input("waiting_fixture");
    let second = input("waiting_fixture");
    store.enqueue_job(first.clone()).unwrap();
    store.enqueue_job(second.clone()).unwrap();
    clock.advance(1);
    let expired = input("queued");
    store.enqueue_job(expired.clone()).unwrap();
    let old = store.claim_job("same-instance", 30).unwrap().unwrap();
    assert_eq!(old.id, expired.id);
    clock.advance(31);
    assert!(
        store.renew_job_lease(old.id, &old.claim_token, 30).is_err(),
        "expired claims cannot revive after capacity is reclaimed"
    );
    assert!(
        store
            .cancellation_requested(old.id, &old.claim_token)
            .is_err(),
        "expired worker work must stop before publication"
    );
    let frozen = FrozenAcquisitionJob {
        collection_binding: CollectionBinding::LegacyUnassigned,
        request: ProviderRequest {
            collection_id: CollectionId::new(),
            provider: ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            operation: OperationId::new("org.junk.providers.accuraterip.acquire").unwrap(),
            source_fingerprint: None,
            query: RawJson::from_value(serde_json::json!({"disc":"expired"})),
            maximum_response_bytes: 1024,
        },
        item_id: None,
        snapshot_id: SnapshotId::new(),
        created_at: chrono::Utc::now(),
    };
    assert!(store.acquisition_for_job(&old, &frozen).is_err());
    assert!(store.acquisition_owners(&old).is_err());
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let links: u64 = db
        .query_row("SELECT COUNT(*) FROM acquisition_links", [], |r| r.get(0))
        .unwrap();
    assert_eq!(links, 0, "an expired owner cannot admit shared work");
    db.execute(
        "UPDATE jobs SET phase='queued' WHERE phase='waiting_fixture'",
        [],
    )
    .unwrap();
    let active = store.claim_job("same-instance", 30).unwrap().unwrap();
    let other = store.claim_job("same-instance", 30).unwrap().unwrap();
    assert!(
        store.claim_job("same-instance", 30).unwrap().is_none(),
        "expired execution must wait for available capacity"
    );
    store
        .complete_job(active.id, &active.claim_token, serde_json::json!({}))
        .unwrap();
    let recovered = store.claim_job("same-instance", 30).unwrap().unwrap();
    assert_eq!(recovered.id, expired.id);
    assert_ne!(recovered.claim_token, old.claim_token);
    assert!(
        store
            .complete_job(old.id, &old.claim_token, serde_json::json!({}))
            .is_err()
    );
    store
        .complete_job(recovered.id, &recovered.claim_token, serde_json::json!({}))
        .unwrap();
    store
        .complete_job(other.id, &other.claim_token, serde_json::json!({}))
        .unwrap();
}

#[test]
fn existing_queued_provider_requests_join_registry_on_upgrade_without_using_processing_capacity() {
    let (root, store, actor, service, collection) = setup();
    let first = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "before-registry"),
            &command(),
        )
        .unwrap();
    let second = service
        .enqueue_catalog_acquisition(
            &actor,
            shared_provider_input(&collection, "before-registry"),
            &command(),
        )
        .unwrap();
    let created = service.job(&actor, first).unwrap().created_at;
    drop(service);
    drop(store);
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    db.execute_batch("DELETE FROM acquisition_waits; DELETE FROM acquisition_links; DELETE FROM processing_jobs WHERE job_id IN (SELECT id FROM jobs WHERE kind='provider_acquisition'); DELETE FROM jobs WHERE kind='provider_acquisition'; UPDATE jobs SET phase='queued' WHERE kind='catalog_acquisition'; PRAGMA user_version=19;").unwrap();
    drop(db);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()))
        .with_streaming_provider(
            ModuleId(ACCURATERIP_PROVIDER_ID.into()),
            Arc::new(FixtureStreamingProvider {
                calls: calls.clone(),
                bytes: b"upgraded response".to_vec(),
            }),
        )
        .unwrap();
    assert_eq!(service.job(&actor, first).unwrap().created_at, created);
    let mut claims = Vec::new();
    for _ in 0..2 {
        let id = JobId::new();
        store
            .enqueue_job(JobSpec {
                id,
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
        // Temporarily claim CPU fixtures explicitly before the older download class.
        let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
        db.execute(
            "UPDATE jobs SET phase='waiting_fixture' WHERE kind='provider_acquisition'",
            [],
        )
        .unwrap();
        claims.push(store.claim_job("upgrade", 30).unwrap().unwrap());
    }
    let db = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    db.execute(
        "UPDATE jobs SET phase='queued' WHERE kind='provider_acquisition'",
        [],
    )
    .unwrap();
    drop(db);
    service.run_next_job("upgrade").unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for claim in claims {
        store
            .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
            .unwrap();
    }
    provider_drain(&service);
    assert_eq!(
        completed_provider_snapshot(&service, &actor, first),
        completed_provider_snapshot(&service, &actor, second)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn cover_art_retention_reuses_responses_with_item_owned_assets_and_durable_retries() {
    use collector_app::{AcquireMetadataCommand, ResolveMetadataCommand};
    use collector_modules::music::{COVER_ART_ARCHIVE_PROVIDER_ID, MUSICBRAINZ_PROVIDER_ID};
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let items = [
        save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap(),
        save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap(),
    ];
    let release = "22222222-2222-4222-8222-222222222222";
    let mb_body = serde_json::to_vec(
        &serde_json::json!({"releases":[{"id":release,"title":"Retained album"}]}),
    )
    .unwrap();
    let mb_fixture =
        metadata_fixture_server(vec![("200 OK\r\nContent-Type: application/json", mb_body)]);
    let mb = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "collector-test/0.1 (test@example.invalid)",
            &mb_fixture.origin,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let image = encoded.into_inner();
    let mut changed = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([56, 34, 12]))
        .write_to(&mut changed, image::ImageFormat::Png)
        .unwrap();
    let changed = changed.into_inner();
    let listing = serde_json::to_vec(&serde_json::json!({"release":format!("https://musicbrainz.org/release/{release}"),"images":[{"id":"9001","front":true,"back":false,"approved":true,"types":["Front"]}]})).unwrap();
    let mut replies = vec![("200 OK\r\nContent-Type: application/json", listing)];
    replies.extend((0..4).map(|_| ("200 OK\r\nContent-Type: image/png", image.clone())));
    replies.push(("200 OK\r\nContent-Type: image/png", changed));
    replies.extend((0..2).map(|_| {
        (
            "404 Not Found\r\nContent-Type: text/html",
            b"no artwork".to_vec(),
        )
    }));
    // A pending request resumes after reopening and returns to the older, exact image.
    replies.push(("200 OK\r\nContent-Type: image/png", image.clone()));
    replies.push(("200 OK\r\nContent-Type: image/png", image.clone()));
    let fixture = metadata_fixture_server(replies);
    let caa = Arc::new(
        CoverArtArchiveProvider::with_test_origins(
            "collector-test/0.1 (test@example.invalid)",
            &fixture.origin,
            &[fixture.origin.as_str()],
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let configure = |service: CollectionService| {
        service
            .with_streaming_provider(ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()), caa.clone())
            .unwrap()
            .with_catalog_parser(ModuleId(COVER_ART_ARCHIVE_PROVIDER_ID.into()), caa.clone())
            .unwrap()
    };
    let service = configure(
        service
            .with_streaming_provider(
                ModuleId(MUSICBRAINZ_PROVIDER_ID.into()),
                Arc::new(collector_app::BoundedProviderAdapter(mb.clone())),
            )
            .unwrap()
            .with_catalog_parser(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), mb)
            .unwrap(),
    );
    let lookup = ResolveMetadataCommand {
        lookup: AcquireMetadataCommand::MusicBrainzSearch {
            query: "retained album".into(),
            refresh: true,
        },
        acquire_artwork: false,
    };
    let text_jobs: Vec<_> = items
        .iter()
        .map(|item| {
            service
                .resolve_metadata(&actor, item.id, lookup.clone(), &command())
                .unwrap()
        })
        .collect();
    provider_drain(&service);
    for job in text_jobs {
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    }
    let candidate = service
        .metadata_view(&actor, items[0].id)
        .unwrap()
        .candidates[0]
        .identity
        .clone();
    let listing_lookup = AcquireMetadataCommand::CoverArtListing {
        candidate: candidate.clone(),
    };
    let image_lookup = AcquireMetadataCommand::CoverArtImage {
        candidate,
        image_id: "9001".into(),
    };
    let resolve = |who: &Principal, item_id, lookup| {
        clock.advance(60);
        let job = service
            .resolve_metadata(
                who,
                item_id,
                ResolveMetadataCommand {
                    lookup,
                    acquire_artwork: false,
                },
                &command(),
            )
            .unwrap();
        provider_drain(&service);
        let view = service
            .metadata_resolutions(who, item_id)
            .unwrap()
            .into_iter()
            .find(|value| value.job.id == job)
            .unwrap();
        assert_eq!(view.job.state, JobState::Completed, "{:?}", view.job.error);
        view.result.unwrap().snapshot_id
    };
    let listing_id = resolve(&actor, items[0].id, listing_lookup.clone());
    assert_eq!(
        resolve(&actor, items[0].id, listing_lookup.clone()),
        listing_id
    );
    assert_eq!(
        fixture.requests.lock().unwrap().len(),
        1,
        "a repeated fresh listing should use the persisted cache"
    );
    let image_id = resolve(&actor, items[0].id, image_lookup.clone());
    let first = service.metadata_view(&actor, items[0].id).unwrap();
    let first_asset = first.authority.artwork_choice.unwrap();
    assert_eq!(resolve(&actor, items[0].id, image_lookup.clone()), image_id);
    assert_eq!(
        service.metadata_view(&actor, items[0].id).unwrap().revision,
        first.revision
    );
    assert_eq!(resolve(&actor, items[1].id, image_lookup.clone()), image_id);
    let second_asset = service
        .metadata_view(&actor, items[1].id)
        .unwrap()
        .authority
        .artwork_choice
        .unwrap();
    assert_ne!(
        first_asset, second_asset,
        "shared provider bytes must not share item ownership"
    );
    let other_id = store
        .create_user("cover-curator", "a long test password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, other_id, Role::Curator).unwrap();
    let other = Principal {
        user_id: other_id,
        administrator: false,
        device_id: None,
    };
    assert_eq!(resolve(&other, items[0].id, image_lookup.clone()), image_id);
    assert_eq!(
        store.asset_states_for_item(items[0].id).unwrap().len(),
        1,
        "requester identity must not duplicate a cover"
    );
    let changed_id = resolve(&actor, items[0].id, image_lookup.clone());
    assert_ne!(changed_id, image_id);
    assert_eq!(
        store.asset_states_for_item(items[0].id).unwrap().len(),
        2,
        "changed artwork retains its own source and Asset"
    );
    clock.advance(86400); // Expire the positive listing cache before observing a provider change.
    let no_data = resolve(&actor, items[0].id, listing_lookup.clone());
    assert_ne!(no_data, listing_id);
    let calls = fixture.requests.lock().unwrap().len();
    assert_eq!(
        resolve(&actor, items[0].id, listing_lookup.clone()),
        no_data
    );
    assert_eq!(
        fixture.requests.lock().unwrap().len(),
        calls,
        "negative listing responses are cached"
    );
    clock.advance(3600);
    assert_eq!(resolve(&actor, items[0].id, listing_lookup), no_data);
    assert_eq!(
        fixture.requests.lock().unwrap().len(),
        calls + 1,
        "negative cache expires without rewriting equivalent evidence"
    );
    let pending_request = ResolveMetadataCommand {
        lookup: image_lookup,
        acquire_artwork: false,
    };
    let receipt = command();
    let pending = service
        .resolve_metadata(&actor, items[0].id, pending_request.clone(), &receipt)
        .unwrap();
    let cancelled = service
        .resolve_metadata(&actor, items[1].id, pending_request.clone(), &command())
        .unwrap();
    service.cancel_job(&actor, cancelled, &command()).unwrap();
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .display
            .title
            .value,
        items[0].title
    );
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock,
        )
        .unwrap(),
    );
    let service = configure(CollectionService::new(
        store.clone(),
        Arc::new(Registry::builtins()),
    ));
    assert_eq!(
        service
            .resolve_metadata(&actor, items[0].id, pending_request.clone(), &receipt)
            .unwrap(),
        pending
    );
    provider_drain(&service);
    let view = service
        .metadata_resolutions(&actor, items[0].id)
        .unwrap()
        .into_iter()
        .find(|value| value.job.id == pending)
        .unwrap();
    assert_eq!(view.job.state, JobState::Completed, "{:?}", view.job.error);
    assert_eq!(view.result.unwrap().snapshot_id, image_id);
    assert_eq!(
        service.job(&actor, cancelled).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .authority
            .artwork_choice,
        Some(first_asset)
    );
    assert_eq!(store.asset_states_for_item(items[0].id).unwrap().len(), 2);
    // Access loss cannot turn shared response ownership into a new write grant.
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        other_id,
        Revision(1),
        None,
    )
    .unwrap();
    assert!(matches!(
        service.resolve_metadata(&other, items[0].id, pending_request.clone(), &command()),
        Err(Error::NotFound)
    ));
    let payload = files_named(&root.path().join("archive"), "source.bin")
        .into_iter()
        .find(|path| {
            path.components()
                .any(|part| part.as_os_str() == image_id.to_string().as_str())
        })
        .unwrap();
    std::fs::write(payload, vec![0; image.len()]).unwrap();
    let corrupt = service
        .resolve_metadata(&actor, items[0].id, pending_request, &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, corrupt).unwrap().state,
        JobState::Failed,
        "corrupt retained bytes must never become an unchanged success"
    );
    assert_eq!(
        service
            .metadata_view(&actor, items[0].id)
            .unwrap()
            .authority
            .artwork_choice,
        Some(first_asset)
    );
    assert_eq!(fixture.requests.lock().unwrap().len(), 10);
    assert_eq!(
        service
            .curation_catalog_snapshots(&actor, collection.id, None, 100)
            .unwrap()
            .items
            .len(),
        5,
        "one text response and four distinct artwork responses"
    );
}

#[test]
fn explicit_cover_reacquisition_restores_history_but_automatic_refresh_cannot() {
    let image = review_cover_image();
    let listing = br#"{"release":"https://musicbrainz.org/release/22222222-2222-4222-8222-222222222222","images":[{"id":"9001","front":true,"back":false,"approved":true,"types":["Front"]}]}"#.to_vec();
    let mut fixture = cover_art_review_fixture(vec![
        ("200 OK\r\nContent-Type: image/png", image.clone()),
        ("200 OK\r\nContent-Type: application/json", listing),
        ("200 OK\r\nContent-Type: image/png", image.clone()),
        ("200 OK\r\nContent-Type: image/png", image.clone()),
        ("200 OK\r\nContent-Type: image/png", image.clone()),
        ("200 OK\r\nContent-Type: image/png", image.clone()),
        ("200 OK\r\nContent-Type: image/png", image.clone()),
    ]);
    let first = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    assert_eq!(
        fixture.service.job(&fixture.actor, first).unwrap().state,
        JobState::Completed
    );
    let asset = fixture
        .store
        .asset_states_for_item(fixture.item.id)
        .unwrap()
        .remove(0);
    let edited = fixture
        .service
        .update_asset(
            &fixture.actor,
            asset.asset.id,
            asset.revision,
            UpdateAssetCommand {
                visibility: Visibility::Curators,
                alt_text: "My retained cover description".into(),
            },
            &command(),
        )
        .unwrap();
    let archived = fixture
        .service
        .tombstone_asset(&fixture.actor, asset.asset.id, edited.revision, &command())
        .unwrap();
    let tombstone = files_named(&fixture.root.path().join("archive"), "record.v3.json")
        .into_iter()
        .find(|path| {
            path.components()
                .any(|part| part.as_os_str() == asset.asset.id.to_string().as_str())
                && std::fs::read_to_string(path).is_ok_and(|raw| raw.contains("\"deleted\": true"))
        })
        .unwrap();
    let tombstone_bytes = std::fs::read(&tombstone).unwrap();
    let current = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap();
    fixture
        .service
        .update_metadata_authority(
            &fixture.actor,
            fixture.item.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: current.revision,
                change: MetadataAuthorityChange::ClearArtworkChoice,
            },
            &command(),
        )
        .unwrap();
    // A selected release gives the text-first automatic workflow a concrete
    // album whose front cover it should attempt to acquire.
    let cleared = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap();
    fixture
        .service
        .update_metadata_authority(
            &fixture.actor,
            fixture.item.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: cleared.revision,
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: current.candidates[0].identity.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    fixture.clock.advance(60);
    let automatic = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            collector_app::ResolveMetadataCommand {
                lookup: collector_app::AcquireMetadataCommand::MusicBrainzSearch {
                    query: "retained album".into(),
                    refresh: false,
                },
                acquire_artwork: true,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    let automatic = fixture
        .service
        .metadata_resolutions(&fixture.actor, fixture.item.id)
        .unwrap()
        .into_iter()
        .find(|view| view.job.id == automatic)
        .unwrap();
    assert_eq!(automatic.job.state, JobState::Completed);
    assert!(
        automatic.result.unwrap().artwork_error.is_some(),
        "automatic refresh must explain why archived artwork was not selected"
    );
    assert!(fixture.store.asset_state(asset.asset.id).unwrap().deleted);
    assert_eq!(
        fixture.store.asset_state(asset.asset.id).unwrap().revision,
        archived.revision
    );
    fixture.clock.advance(60);
    let receipt = command();
    let restore = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &receipt,
        )
        .unwrap();
    fixture = fixture.reopen();
    provider_drain(&fixture.service);
    let restored = fixture.store.asset_state(asset.asset.id).unwrap();
    assert_eq!(
        fixture.service.job(&fixture.actor, restore).unwrap().state,
        JobState::Completed
    );
    assert!(!restored.deleted);
    assert_eq!(restored.revision, Revision(archived.revision.0 + 1));
    assert_eq!(restored.asset.visibility, Visibility::Curators);
    assert_eq!(restored.asset.alt_text, "My retained cover description");
    assert_eq!(
        fixture
            .store
            .asset_states_for_item(fixture.item.id)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        resource_bytes(
            fixture
                .service
                .asset_resource(
                    &fixture.actor,
                    fixture.collection.id,
                    asset.asset.id,
                    false,
                    None
                )
                .unwrap()
        ),
        image
    );
    assert_eq!(std::fs::read(&tombstone).unwrap(), tombstone_bytes);
    assert_eq!(
        fixture
            .service
            .resolve_metadata(
                &fixture.actor,
                fixture.item.id,
                fixture.image_command.clone(),
                &receipt
            )
            .unwrap(),
        restore
    );
    fixture.store.reindex().unwrap();
    let authority = fixture
        .service
        .metadata_view(&fixture.actor, fixture.item.id)
        .unwrap();
    assert_eq!(authority.authority.artwork_choice, Some(asset.asset.id));
    assert_eq!(authority.display.title.value, fixture.item.title);
    // A later direct selection reuses the restored revision rather than restoring again.
    let again = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    assert_eq!(
        fixture.service.job(&fixture.actor, again).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        fixture.store.asset_state(asset.asset.id).unwrap().revision,
        restored.revision
    );
    // Keep the clock unchanged: revision ownership, not time inference, must
    // prevent an old queued lookup from undoing a newer archive decision.
    let older_lookup = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    let later_archive = fixture
        .service
        .tombstone_asset(
            &fixture.actor,
            asset.asset.id,
            restored.revision,
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    assert_eq!(
        fixture
            .service
            .job(&fixture.actor, older_lookup)
            .unwrap()
            .state,
        JobState::Failed
    );
    assert!(fixture.store.asset_state(asset.asset.id).unwrap().deleted);
    assert_eq!(
        fixture.store.asset_state(asset.asset.id).unwrap().revision,
        later_archive.revision
    );
    let fresh = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    provider_drain(&fixture.service);
    assert_eq!(
        fixture.service.job(&fixture.actor, fresh).unwrap().state,
        JobState::Completed
    );
    assert_eq!(
        fixture.store.asset_state(asset.asset.id).unwrap().revision,
        Revision(later_archive.revision.0 + 1)
    );
}

#[test]
fn provider_cover_materialization_fences_content_restore_revision_and_job_claim() {
    use collector_app::{ItemEffectContext, ItemEffectSource};
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let (_root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let other = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let image = review_cover_image();
    let asset = AssetId::new();
    let input = CreateAssetCommand {
        collection_id: collection.id,
        subject: AssetSubject::Item { item_id: saved.id },
        kind: AssetKind::Cover,
        visibility: Visibility::Shared,
        alt_text: "Provider cover".into(),
    };
    let context = ItemEffectContext {
        item_id: saved.id,
        generation: 0,
        source: ItemEffectSource::Command,
    };
    let created = store
        .materialize_provider_artwork(asset, input.clone(), &image, context, None)
        .unwrap();
    let mut different = input.clone();
    different.subject = AssetSubject::Item { item_id: other.id };
    assert!(matches!(
        store.materialize_provider_artwork(
            asset,
            different,
            &image,
            ItemEffectContext {
                item_id: other.id,
                ..context
            },
            None
        ),
        Err(Error::IdempotencyConflict)
    ));
    let mut changed = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([56, 34, 12]))
        .write_to(&mut changed, image::ImageFormat::Png)
        .unwrap();
    assert!(matches!(
        store.materialize_provider_artwork(
            asset,
            input.clone(),
            &changed.into_inner(),
            context,
            None
        ),
        Err(Error::IdempotencyConflict)
    ));
    let archived = store.tombstone_asset(asset, created.revision).unwrap();
    assert!(matches!(
        store.materialize_provider_artwork(asset, input.clone(), &image, context, None),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        store.materialize_provider_artwork(
            asset,
            input.clone(),
            &image,
            context,
            Some(created.revision)
        ),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        store.materialize_provider_artwork(
            asset,
            input.clone(),
            &image,
            ItemEffectContext {
                generation: 1,
                ..context
            },
            Some(archived.revision)
        ),
        Err(Error::Conflict)
    ));
    let restored = store
        .materialize_provider_artwork(
            asset,
            input.clone(),
            &image,
            context,
            Some(archived.revision),
        )
        .unwrap();
    assert!(!restored.deleted);
    assert_eq!(restored.revision, Revision(archived.revision.0 + 1));
    // A second authorized restorer accepts the already restored effect without
    // another revision; a newer tombstone must reject the old restore revision.
    assert_eq!(
        store
            .materialize_provider_artwork(
                asset,
                input.clone(),
                &image,
                context,
                Some(archived.revision)
            )
            .unwrap()
            .revision,
        restored.revision
    );
    let archived_again = store.tombstone_asset(asset, restored.revision).unwrap();
    assert!(matches!(
        store.materialize_provider_artwork(
            asset,
            input.clone(),
            &image,
            context,
            Some(archived.revision)
        ),
        Err(Error::Conflict)
    ));
    let job = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: job,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(saved.id),
            kind: "test.cover".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({}),
            frozen_input: None,
        })
        .unwrap();
    let claim = store.claim_job("cover-claim-fence", 30).unwrap().unwrap();
    let claimed = ItemEffectContext {
        source: ItemEffectSource::Job {
            id: job,
            claim: claim.claim_token.parse().unwrap(),
        },
        ..context
    };
    clock.advance(31);
    assert!(
        store
            .materialize_provider_artwork(
                asset,
                input.clone(),
                &image,
                claimed,
                Some(archived_again.revision)
            )
            .is_err()
    );
    let current = store.claim_job("cover-claim-fence", 30).unwrap().unwrap();
    store.request_job_cancellation(job, actor.user_id).unwrap();
    let cancelled = ItemEffectContext {
        source: ItemEffectSource::Job {
            id: job,
            claim: current.claim_token.parse().unwrap(),
        },
        ..context
    };
    assert!(
        store
            .materialize_provider_artwork(
                asset,
                input,
                &image,
                cancelled,
                Some(archived_again.revision)
            )
            .is_err()
    );
    assert!(store.asset_state(asset).unwrap().deleted);
    assert_eq!(
        store.asset_state(asset).unwrap().revision,
        archived_again.revision
    );
}

#[test]
fn provider_cover_restoration_recovers_before_and_after_revision_commit() {
    use collector_app::{ItemEffectContext, ItemEffectSource};
    use collector_store::PublicationFaultPoint;
    for point in [
        PublicationFaultPoint::Prepared,
        PublicationFaultPoint::RevisionCommitted,
    ] {
        let (root, store, actor, service, collection) = setup();
        let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        let image = review_cover_image();
        let asset = AssetId::new();
        let input = CreateAssetCommand {
            collection_id: collection.id,
            subject: AssetSubject::Item { item_id: saved.id },
            kind: AssetKind::Cover,
            visibility: Visibility::Shared,
            alt_text: "Restored cover".into(),
        };
        let context = ItemEffectContext {
            item_id: saved.id,
            generation: 0,
            source: ItemEffectSource::Command,
        };
        let created = store
            .materialize_provider_artwork(asset, input.clone(), &image, context, None)
            .unwrap();
        let archived = store.tombstone_asset(asset, created.revision).unwrap();
        drop(service);
        drop(store);
        let failed = Store::open_with_publication_fault(
            root.path().join("archive"),
            root.path().join("state"),
            Arc::new(FailPublicationOnce {
                point,
                failed: AtomicBool::new(false),
            }),
        )
        .unwrap();
        assert!(
            failed
                .materialize_provider_artwork(
                    asset,
                    input.clone(),
                    &image,
                    context,
                    Some(archived.revision)
                )
                .is_err()
        );
        drop(failed);
        let recovered =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        assert_eq!(
            recovered.asset_state(asset).unwrap().deleted,
            point == PublicationFaultPoint::Prepared
        );
        let restored = recovered
            .materialize_provider_artwork(asset, input, &image, context, Some(archived.revision))
            .unwrap();
        assert!(!restored.deleted);
        assert_eq!(
            restored.revision,
            Revision(archived.revision.0 + 1),
            "recovery/retry cannot restore twice"
        );
        recovered.reindex().unwrap();
        let service = CollectionService::new(recovered, Arc::new(Registry::builtins()));
        assert_eq!(
            resource_bytes(
                service
                    .asset_resource(&actor, collection.id, asset, false, None)
                    .unwrap()
            ),
            image
        );
    }
}

#[test]
fn a_removed_entry_can_be_deleted_permanently_with_everything_it_owns() {
    let (root, store, actor, service, collection) = setup();
    let admit = || {
        admit_digital_test_package(
            &service,
            &actor,
            collection.id,
            &["01.flac", "02.mp3"],
            &[
                include_bytes!("../fixtures/digital-audio/01.flac"),
                include_bytes!("../fixtures/digital-audio/02.mp3"),
            ],
        )
    };
    let doomed = admit();
    let kept = admit().summary.target_item_id.unwrap();
    let item = doomed.summary.target_item_id.unwrap();
    let capture = doomed.import.capture_id;
    let import = doomed.summary.import_id;
    assert!(!archive_paths_mentioning(root.path(), &capture.to_string()).is_empty());
    // Every cover keeps its bytes in the asset's own payload folder.
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let cover = service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id: item },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Doomed cover".into(),
            },
            &encoded.into_inner(),
            &command(),
        )
        .unwrap();
    assert!(!archive_paths_mentioning(root.path(), &cover.id.to_string()).is_empty());

    // Only a removed entry can be deleted permanently.
    let current = store.item(item).unwrap();
    assert!(matches!(
        service.purge_item(&actor, item, current.revision),
        Err(Error::Invalid(_))
    ));
    let removed = service
        .set_item_removed(&actor, item, current.revision, true, &command())
        .unwrap();
    assert!(matches!(
        service.purge_item(&actor, item, current.revision),
        Err(Error::Conflict)
    ));
    let result = service.purge_item(&actor, item, removed.revision).unwrap();
    assert!(result.freed_bytes > 0);

    assert!(matches!(store.item(item), Err(Error::NotFound)));
    for id in [
        item.to_string(),
        capture.to_string(),
        import.to_string(),
        cover.id.to_string(),
    ] {
        assert_eq!(
            archive_paths_mentioning(root.path(), &id),
            Vec::<String>::new()
        );
        assert_eq!(
            rows_mentioning(root.path(), &id),
            Vec::<String>::new(),
            "{id}"
        );
    }
    assert!(
        !root
            .path()
            .join("archive/.purge")
            .join(item.to_string())
            .exists()
    );
    assert!(!deletion_saved(&root, item));
    assert!(store.item(kept).unwrap().captures.len() == 1);
    // A replayed command can't bring the deleted entry back.
    let mut revived = self::item(collection.id);
    revived.id = item;
    assert!(Catalog::save(store.as_ref(), revived, Revision(0)).is_err());

    // The next start reuses the catalog, and a full rebuild agrees with it.
    drop(service);
    drop(store);
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert!(store.catalog_reused_at_startup());
    assert!(matches!(Catalog::item(&store, item), Err(Error::NotFound)));
    store.reindex().unwrap();
    assert!(matches!(Catalog::item(&store, item), Err(Error::NotFound)));
    assert_eq!(Catalog::item(&store, kept).unwrap().captures.len(), 1);
}

#[test]
fn an_entry_in_the_older_archive_layout_can_be_deleted_permanently() {
    // The schema-2 fixture keeps its original files and cover inside the
    // entry's own folder (`files/<representation>`, `assets/<asset>`).
    let root = tempfile::tempdir().unwrap();
    let fixture = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/wave-1-schema-2"
    ));
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    copy_tree(&fixture.join("archive"), &archive);
    // Bind the collection to its entries' type so it isn't read-only.
    let manifest = files_named(&archive, "collection.toml").remove(0);
    let mut settings = std::fs::read_to_string(&manifest).unwrap();
    settings.push_str("\n[binding]\nstate = \"assigned\"\nmodule = \"org.example.unavailable\"\n");
    std::fs::write(&manifest, settings).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let private = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
    private
        .execute_batch(&std::fs::read_to_string(fixture.join("private-v2.sql")).unwrap())
        .unwrap();
    drop(private);
    Store::enroll_archive(&archive, &state, None).unwrap();
    let store = Arc::new(Store::open_existing(&archive, &state, None).unwrap());
    let item_id: ItemId = "018f0000-0000-7000-8000-000000000010".parse().unwrap();
    let item = Catalog::item(&*store, item_id).unwrap();
    assert!(!item.captures.is_empty());
    let representation = item.captures[0].representations[0].id.to_string();
    assert!(!archive_paths_mentioning(root.path(), &representation).is_empty());
    let removed = Catalog::set_item_removed(&*store, item_id, item.revision, true).unwrap();
    let freed =
        Catalog::purge_removed_item(&*store, item_id, removed.revision, UserId::new()).unwrap();
    assert!(freed.freed_bytes > 0 && !freed.cleanup_pending);
    assert!(matches!(
        Catalog::item(&*store, item_id),
        Err(Error::NotFound)
    ));
    for id in [
        item_id.to_string(),
        item.captures[0].id.to_string(),
        representation,
    ] {
        assert_eq!(
            archive_paths_mentioning(root.path(), &id),
            Vec::<String>::new()
        );
    }
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert!(matches!(
        Catalog::item(&store, item_id),
        Err(Error::NotFound)
    ));
}

#[test]
fn an_entry_combined_and_then_separated_can_still_be_deleted() {
    let (root, store, actor, service, collection) = setup();
    let (left, right) = (
        admit_one_track(&service, &actor, collection.id),
        admit_one_track(&service, &actor, collection.id),
    );
    let grouped = combine(&service, &store, &actor, left, right);
    service
        .undo_album_group(&actor, grouped, &command())
        .unwrap();
    remove_and_purge(&service, &store, &actor, right);
    assert!(matches!(store.item(right), Err(Error::NotFound)));
    assert_eq!(
        rows_mentioning_outside_lookup_history(root.path(), &right.to_string()),
        Vec::<String>::new()
    );
    // The combine named the deleted entry, so it can no longer be undone.
    let refused = service.album_group_undo(&actor, grouped);
    assert!(
        matches!(&refused, Err(Error::Invalid(message)) if message.contains("permanently deleted")),
        "{refused:?}"
    );
    assert_eq!(store.item(left).unwrap().captures.len(), 1);
    drop(service);
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert!(matches!(Catalog::item(&store, right), Err(Error::NotFound)));
    assert_eq!(Catalog::item(&store, left).unwrap().captures.len(), 1);
}

#[test]
fn a_later_deletion_finishes_an_earlier_one_that_stopped_part_way() {
    let (root, store, actor, service, collection) = setup();
    let album = admit_one_track(&service, &actor, collection.id);
    let disc = store.item(album).unwrap().captures[0].id;
    let current = store.item(album).unwrap();
    drop(service);
    drop(store);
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
    let delete = |expected| {
        service.purge_item_files(
            &actor,
            album,
            collector_app::PurgeItemFiles {
                expected_revision: expected,
                captures: vec![disc],
                remove_copies: false,
            },
        )
    };
    assert!(delete(current.revision).unwrap().cleanup_pending);
    assert!(deletion_saved(&root, album));
    // Asking again finishes the earlier deletion first, saving the entry's
    // new revision, so its plan is never replaced while it still has work
    // left; since that was the whole request, it answers done.
    assert!(!delete(current.revision).unwrap().cleanup_pending);
    assert!(!deletion_saved(&root, album));
    let saved = Catalog::item(faulty.as_ref(), album).unwrap();
    assert!(saved.revision > current.revision);
    assert!(saved.captures.is_empty());
}

#[test]
fn deleting_files_can_keep_the_copy_record() {
    let (root, store, actor, service, collection) = setup();
    let album = admit_one_track(&service, &actor, collection.id);
    let copy = SpecimenId::new();
    let mut with_copy = store.item(album).unwrap();
    let expected = with_copy.revision;
    with_copy.specimens.push(Specimen {
        id: copy,
        label: "Owned copy".into(),
        condition: Condition::Good,
        ownership: Ownership::Owned,
        possession: Possession::Present,
        acquisition: None,
        components: vec![],
        loans: vec![],
        private_notes: None,
    });
    Catalog::save(store.as_ref(), with_copy, expected).unwrap();
    let mut capture = store.item(album).unwrap().captures[0].clone();
    let revision = capture.revision;
    capture.association.specimen_id = Some(copy);
    Catalog::save_capture(store.as_ref(), capture.clone(), revision).unwrap();
    let current = store.item(album).unwrap();
    service
        .purge_item_files(
            &actor,
            album,
            collector_app::PurgeItemFiles {
                expected_revision: current.revision,
                captures: vec![capture.id],
                remove_copies: false,
            },
        )
        .unwrap();
    let kept = store.item(album).unwrap();
    assert!(kept.captures.is_empty());
    assert!(kept.specimens.iter().any(|s| s.id == copy));
    assert_eq!(
        rows_mentioning_outside_lookup_history(root.path(), &capture.id.to_string()),
        Vec::<String>::new()
    );
    drop(service);
    drop(store);
    let store = reopen_and_rebuild(&root);
    assert!(
        Catalog::item(&store, album)
            .unwrap()
            .specimens
            .iter()
            .any(|s| s.id == copy)
    );
}

#[test]
fn embedded_purchase_cover_is_an_asset_without_blocking_on_unsupported_companions() {
    let (_root, store, actor, service, collection) = setup();
    let detail = admit_digital_test_package(
        &service,
        &actor,
        collection.id,
        &["embedded.flac", "unsupported.aac"],
        &[
            include_bytes!("../fixtures/digital-audio/embedded.flac"),
            b"preserved unsupported companion",
        ],
    );
    let item = detail.summary.target_item_id.unwrap();
    let shown = service.item_presented(&actor, item).unwrap();
    let artwork = shown
        .primary_artwork
        .expect("embedded cover published through normal Asset pipeline");
    assert_eq!(shown.title, "Purchased album");
    let mut bytes = Vec::new();
    service
        .asset_resource(&actor, collection.id, artwork, false, None)
        .unwrap()
        .reader
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, include_bytes!("../fixtures/digital-audio/cover.png"));
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, item)
            .unwrap()
            .iter()
            .filter(|row| row.primary_playback())
            .count(),
        1
    );
    assert_eq!(
        store.item(item).unwrap().captures[0].representations[0].files[1].visibility,
        Visibility::Curators
    );
}

#[test]
fn automatic_cover_selection_survives_restart_and_rejects_cancelled_or_superseded_claims() {
    let fixture = cover_art_review_fixture(vec![(
        "200 OK\r\nContent-Type: image/png",
        review_cover_image(),
    )]);
    let job = fixture
        .service
        .resolve_metadata(
            &fixture.actor,
            fixture.item.id,
            fixture.image_command.clone(),
            &command(),
        )
        .unwrap();
    assert!(fixture.service.run_next_job("artwork-upstream").unwrap());
    let claim = fixture
        .store
        .claim_job("artwork-selection", 30)
        .unwrap()
        .unwrap();
    assert_eq!(claim.id, job);
    let selection = RawJson::from_value(
        serde_json::json!({"query":"image","release_id":"22222222-2222-4222-8222-222222222222","image_id":"9001"}),
    );
    assert_eq!(
        fixture
            .store
            .metadata_artwork_selection(&claim, Some(&selection))
            .unwrap(),
        Some(selection.clone())
    );
    fixture.clock.advance(31);
    let fixture = fixture.reopen();
    assert!(
        fixture
            .store
            .metadata_artwork_selection(&claim, None)
            .is_err()
    );
    let current = fixture
        .store
        .claim_job("artwork-after-restart", 30)
        .unwrap()
        .unwrap();
    assert_eq!(current.id, job);
    let changed = RawJson::from_value(
        serde_json::json!({"query":"image","release_id":"22222222-2222-4222-8222-222222222222","image_id":"9002"}),
    );
    assert_eq!(
        fixture
            .store
            .metadata_artwork_selection(&current, Some(&changed))
            .unwrap(),
        Some(selection)
    );
    fixture
        .store
        .request_job_cancellation(job, fixture.actor.user_id)
        .unwrap();
    assert!(
        fixture
            .store
            .metadata_artwork_selection(&current, None)
            .is_err()
    );
}

/// Albums named only by their own files: typing a name over them (one album,
/// or the same artist on several the way "Edit selected" does) is the
/// answer, not a new question. Entries saved with the old question lose it
/// on the next start.
#[test]
fn typed_names_over_the_files_own_tags_do_not_ask() {
    use collector_app::{MetadataAuthorityChange, UpdateMetadataAuthorityCommand};
    let (root, store, actor, service, collection) = setup();
    let bytes = include_bytes!("../fixtures/digital-matching/01.flac");
    let albums = (0..3)
        .map(|_| {
            admit_digital_test_package(&service, &actor, collection.id, &["01.flac"], &[bytes])
                .summary
                .target_item_id
                .unwrap()
        })
        .collect::<Vec<_>>();
    let conflict = |service: &CollectionService, item| {
        service
            .metadata_review(&actor, item)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::MANUAL_CONFLICT)
    };
    let listed_conflicts = |service: &CollectionService| {
        let mut query = review_query(collection.id);
        query.include_polish = true;
        service
            .metadata_care(&actor, query)
            .unwrap()
            .items
            .into_iter()
            .filter(|row| {
                row.reasons
                    .iter()
                    .any(|reason| reason.code == collector_app::review_reasons::MANUAL_CONFLICT)
            })
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    let edit = |item, title: Option<&str>, artist: Option<&str>| {
        let review = service.metadata_review(&actor, item).unwrap();
        // The only name proposed comes from the files themselves.
        assert_eq!(
            review
                .display
                .candidate
                .as_ref()
                .map(|c| c.provider.0.as_str()),
            Some(collector_modules::music::FILE_TAGS_PROVIDER_ID)
        );
        service
            .update_metadata_authority(
                &actor,
                item,
                UpdateMetadataAuthorityCommand {
                    expected_revision: review.revision,
                    change: MetadataAuthorityChange::SetAlbumOverrides {
                        title: title.map(Into::into),
                        artist: artist.map(Into::into),
                        digital_source: None,
                    },
                },
                &command(),
            )
            .unwrap();
    };
    // "Edit selected": one artist across two albums.
    for item in &albums[..2] {
        edit(*item, None, Some("Typed artist"));
    }
    // One album edited on its own, title and artist.
    edit(albums[2], Some("Typed album"), Some("Other artist"));
    for item in &albums {
        assert!(!conflict(&service, *item));
        let typed = service.metadata_review(&actor, *item).unwrap();
        assert!(
            typed
                .authority
                .field_overrides
                .iter()
                .any(|field| field.field == collector_core::MetadataField::Subtitle),
            "the typed artist is kept"
        );
    }
    assert_eq!(listed_conflicts(&service), Vec::<ItemId>::new());

    // A catalog saved while the old rule held still lists the question.
    let reopen = || {
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        (store, service)
    };
    drop(service);
    drop(store);
    // One start seals the catalog, so the next one reuses it as saved.
    drop(reopen());
    let catalog = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    catalog
        .execute(
            "UPDATE metadata_health SET reasons=?,needs_attention=1 WHERE item_id=?",
            rusqlite::params![
                serde_json::to_string(&[collector_app::review_reasons::MANUAL_CONFLICT]).unwrap(),
                albums[0].to_string()
            ],
        )
        .unwrap();
    // Sealed as it was saved, so the next start reuses it rather than
    // building every row again.
    catalog
        .execute(
            "UPDATE catalog_checkpoint SET epoch=(SELECT epoch FROM catalog_index_state)",
            [],
        )
        .unwrap();
    drop(catalog);
    let (store, service) = reopen();
    assert!(store.catalog_reused_at_startup());
    assert_eq!(listed_conflicts(&service), vec![albums[0]]);
    drop(service);
    drop(store);
    // The once-per-catalog pass for the new rule works every saved reason
    // out again.
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    private
        .execute(
            "DELETE FROM settings WHERE key LIKE 'metadata_health_reasons_v5%'",
            [],
        )
        .unwrap();
    drop(private);
    let (_store, service) = reopen();
    assert_eq!(listed_conflicts(&service), Vec::<ItemId>::new());
    assert!(!conflict(&service, albums[0]));
}

#[test]
fn guided_failed_file_analysis_retries_after_preservation_without_republishing() {
    preserved_file_analysis_retry(false, false);
}

#[test]
fn preserved_file_analysis_retry_rejects_changed_archived_bytes() {
    preserved_file_analysis_retry(true, false);
    if encoders::flac().is_some() {
        preserved_file_analysis_retry(true, true);
    }
}
#[test]
fn provider_workers_overlap_independent_services_and_bound_same_service_dispatch() {
    use collector_modules::music::*;
    let (_root, store, actor, base, collection) = setup();
    let (entered, received) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let provider = Arc::new(GatedIndependentProvider {
        entered,
        release: std::sync::Mutex::new(wait),
    });
    let service = base
        .with_streaming_provider(ModuleId(ACOUSTID_PROVIDER_ID.into()), provider.clone())
        .unwrap()
        .with_streaming_provider(ModuleId(MUSICBRAINZ_PROVIDER_ID.into()), provider)
        .unwrap();
    let mut jobs = Vec::new();
    for (name, operation, query) in [
        (
            MUSICBRAINZ_PROVIDER_ID,
            MUSICBRAINZ_ACQUIRE_OPERATION,
            serde_json::json!({"kind":"search","query":"one","offset":0,"refresh":false}),
        ),
        (
            MUSICBRAINZ_PROVIDER_ID,
            MUSICBRAINZ_ACQUIRE_OPERATION,
            serde_json::json!({"kind":"search","query":"two","offset":0,"refresh":false}),
        ),
        (
            ACOUSTID_PROVIDER_ID,
            ACOUSTID_ACQUIRE_OPERATION,
            serde_json::json!({"duration":12,"fingerprint":"AQAA"}),
        ),
    ] {
        let mut input = shared_provider_input(&collection, "independent");
        input.request.provider = ModuleId(name.into());
        input.request.operation = OperationId::new(operation).unwrap();
        input.request.query = RawJson::from_value(query);
        jobs.push(
            service
                .enqueue_catalog_acquisition(&actor, input, &command())
                .unwrap(),
        );
    }
    thread::scope(|scope| {
        let a = scope.spawn(|| service.run_next_job("independent-sites"));
        let b = scope.spawn(|| service.run_next_job("independent-sites"));
        let first = received.recv_timeout(Duration::from_secs(5)).unwrap();
        let second = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(
            first, second,
            "same-site limiter waits must not occupy all provider slots"
        );
        assert!(
            store.claim_job("independent-sites", 30).unwrap().is_none(),
            "the second request to the same service must wait"
        );
        release.send(()).unwrap();
        release.send(()).unwrap();
        assert!(a.join().unwrap().unwrap());
        assert!(b.join().unwrap().unwrap());
    });
    // Release the remaining same-site request and finish each owning workflow.
    release.send(()).unwrap();
    provider_drain(&service);
    for job in jobs {
        assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    }
}

/// The states the Library or an entry flags are reasons on that entry, read
/// from the classification table; superseded failures are not; and the
/// Library marks exactly the rows Review lists under Needs you for a
/// curator, and none for a viewer.
#[test]
fn warning_states_follow_the_classification_table() {
    use collector_app::review_states::{Class, State, classify};
    let (_root, store, actor, service, collection) = setup();
    let entry = |title: &str| {
        let mut inventory = item(collection.id);
        inventory.title = title.into();
        save_inventory(&service, &actor, inventory, Revision(0))
            .unwrap()
            .id
    };
    let run = |item: ItemId, kind: &str, fail: bool| {
        let id = JobId::new();
        store
            .enqueue_job(JobSpec {
                id,
                user_id: actor.user_id,
                collection_id: Some(collection.id),
                item_id: Some(item),
                kind: kind.into(),
                phase: "queued".into(),
                total_units: 1,
                request: serde_json::json!({}),
                frozen_input: None,
            })
            .unwrap();
        let claim = store.claim_job("warning-states", 30).unwrap().unwrap();
        assert_eq!(claim.id, id);
        if fail {
            store
                .fail_job(claim.id, &claim.claim_token, "the network went away")
                .unwrap();
        } else {
            store
                .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
                .unwrap();
        }
    };
    let lookup = entry("Failed lookup");
    run(lookup, "metadata_resolution", true);
    let check = entry("Failed check");
    run(check, "accuraterip_check", true);
    let matching = entry("Failed matching");
    run(matching, "digital_album_matching", true);
    let replaced = entry("Failed, then fixed");
    run(replaced, "accuraterip_check", true);
    std::thread::sleep(Duration::from_millis(1100));
    run(replaced, "accuraterip_check", false);
    let failed = State::Job {
        state: JobState::Failed,
        superseded: false,
    };
    let superseded = State::Job {
        state: JobState::Failed,
        superseded: true,
    };
    assert_eq!(
        classify(failed),
        Class::NeedsPerson(collector_app::review_reasons::WORK_FAILED)
    );
    assert!(matches!(classify(superseded), Class::Fact(_)));
    for (item, expected) in [
        (lookup, collector_app::review_reasons::LOOKUP_FAILED),
        (check, collector_app::review_reasons::WORK_FAILED),
        (matching, collector_app::review_reasons::WORK_FAILED),
    ] {
        let review = service.metadata_review(&actor, item).unwrap();
        let reason = review
            .review_reasons
            .iter()
            .find(|reason| reason.code == expected)
            .unwrap_or_else(|| panic!("{expected:?} missing: {:?}", review.review_reasons));
        // Raw error text is a detail, never the sentence.
        assert!(
            !reason.sentence.contains("the network went away"),
            "{}",
            reason.sentence
        );
        assert_eq!(reason.detail.as_deref(), Some("the network went away"));
        assert_eq!(
            reason.ways_out[0].action,
            collector_modules::review::actions::RETRY
        );
        assert!(reason.job_id.is_some());
        assert_views_agree(&service, &actor, collection.id, item);
    }
    assert!(
        !service
            .metadata_review(&actor, replaced)
            .unwrap()
            .review_reasons
            .iter()
            .any(|reason| reason.code == collector_app::review_reasons::WORK_FAILED),
        "a superseded failure is not a reason"
    );
    // The Library marks exactly the rows Review lists under Needs you.
    let library = |principal: &Principal| {
        service
            .library_entries_for_listener(
                principal,
                BrowseQuery {
                    limit: Some(200),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
            .items
            .into_iter()
            .filter(|row| row.needs_you.is_some())
            .map(|row| row.id)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let review = service
        .metadata_care(&actor, review_query(collection.id))
        .unwrap()
        .items
        .into_iter()
        .map(|row| row.id)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(review.contains(&lookup) && review.contains(&check) && !review.contains(&replaced));
    assert_eq!(library(&actor), review);
    // A viewer never sees curators' reasons on Library rows.
    let viewer_id = store
        .create_user("attention-viewer", "a long viewer password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    assert!(library(&viewer).is_empty());
    // A collection is only offered the reasons its type uses.
    let options = service
        .review_reason_options(&actor, Some(collection.id))
        .unwrap()
        .into_iter()
        .flat_map(|group| group.reasons)
        .map(|option| option.code)
        .collect::<Vec<_>>();
    assert!(options.contains(&collector_app::review_reasons::DISCS_NEED_NUMBERS));
    assert!(!options.contains(&collector_modules::games::NO_CATALOG));
}

#[test]
fn releasing_suggested_titles_goes_on_past_an_entry_that_fails() {
    let (root, store, actor, service, collection) = setup();
    let first: [Folder<'_>; 2] = [
        ("Night Songs (Disc 1)", &[("01 - Track 1.wav", WAV)]),
        ("Night Songs (Disc 2)", &[("01 - Track 1.wav", WAV)]),
    ];
    let second: [Folder<'_>; 2] = [
        ("Day Songs (Disc 1)", &[("01 - Track 1.wav", WAV)]),
        ("Day Songs (Disc 2)", &[("01 - Track 1.wav", WAV)]),
    ];
    let (broken_batch, broken, _) = import_folders_titled(
        &service,
        &store,
        &actor,
        collection.id,
        &first,
        true,
        Some("Night Songs"),
    );
    let (_, kept, _) = import_folders_titled(
        &service,
        &store,
        &actor,
        collection.id,
        &second,
        true,
        Some("Day Songs"),
    );
    // Both entries were made before the fix: the suggestion saved as typed.
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let make_legacy = |item: ItemId, title: &str| {
        private
            .execute(
                "UPDATE guided_ingest_intents SET bulk_context=json_remove(json_set(bulk_context,'$.manual_title',?1),'$.title_release_checked') WHERE target_item_id=?2",
                rusqlite::params![title, item.to_string()],
            )
            .unwrap();
    };
    make_legacy(broken[0], "Night Songs");
    make_legacy(kept[0], "Day Songs");
    let set = |item: ItemId, value: &str| {
        let revision = store
            .metadata_authority(collection.id, item)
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
    set(broken[0], "Night Songs");
    set(kept[0], "Day Songs");
    // The first batch's folder list can't be read: that entry fails, and the
    // other is still released in the same pass.
    let saved: String = private
        .query_row(
            "SELECT record FROM intake_members WHERE intake_id=? AND position=0",
            [broken_batch.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    private
        .execute(
            "UPDATE intake_members SET record='not json' WHERE intake_id=? AND position=0",
            [broken_batch.to_string()],
        )
        .unwrap();
    let pass = service.release_suggested_album_titles().unwrap();
    assert_eq!(pass.released, 1);
    assert_eq!(
        pass.failed
            .iter()
            .map(|(item, _)| *item)
            .collect::<Vec<_>>(),
        vec![broken[0]]
    );
    assert_eq!(typed_title(&store, collection.id, kept[0]), None);
    assert_eq!(
        typed_title(&store, collection.id, broken[0]).as_deref(),
        Some("Night Songs")
    );
    // Once it can be read, the failed entry is released on a later pass.
    private
        .execute(
            "UPDATE intake_members SET record=? WHERE intake_id=? AND position=0",
            rusqlite::params![saved, broken_batch.to_string()],
        )
        .unwrap();
    let pass = service.release_suggested_album_titles().unwrap();
    assert_eq!((pass.released, pass.failed.len()), (1, 0));
    assert_eq!(typed_title(&store, collection.id, broken[0]), None);

    // A pass cut short after the release but before its mark, then the
    // person types the name back: the release's key is already used, so
    // the title stays and the pass reports no failure.
    make_legacy(kept[0], "Day Songs");
    set(kept[0], "Day Songs");
    let pass = service.release_suggested_album_titles().unwrap();
    assert_eq!((pass.released, pass.failed.len()), (0, 0));
    assert_eq!(
        typed_title(&store, collection.id, kept[0]).as_deref(),
        Some("Day Songs")
    );

    // The importer then loses every role in the collection: the check is
    // settled with the title left, not retried on every pass. (The earlier
    // release's key is forgotten, so the pass gets as far as the access
    // check.)
    make_legacy(kept[0], "Day Songs");
    private
        .execute(
            "DELETE FROM command_receipts WHERE idempotency_key=?",
            [format!("release-suggested-title-{}", kept[0])],
        )
        .unwrap();
    private
        .execute(
            "DELETE FROM grants WHERE user_id=? AND collection_id=?",
            [actor.user_id.to_string(), collection.id.to_string()],
        )
        .unwrap();
    for _ in 0..2 {
        let pass = service.release_suggested_album_titles().unwrap();
        assert_eq!((pass.released, pass.failed.len()), (0, 0));
    }
    let checked: bool = private
        .query_row(
            "SELECT json_extract(bulk_context,'$.title_release_checked') IS NOT NULL FROM guided_ingest_intents WHERE target_item_id=?",
            [kept[0].to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(checked, "the check is marked done");
    assert_eq!(
        typed_title(&store, collection.id, kept[0]).as_deref(),
        Some("Day Songs")
    );
}

#[test]
fn a_release_that_changed_beyond_lengths_does_not_take_over_the_choice() {
    let (_root, store, actor, service, collection) = setup();
    let (item, discs) = cd_entry(&service, &store, &actor, collection.id, &[0]);
    let (_, id) = &discs[0];
    let old = boxed_release(&[&[id]], "1");
    choose_release(&service, &actor, item, &old);
    let chosen = service
        .metadata_view(&actor, item)
        .unwrap()
        .authority
        .selected_candidate;
    let mut fresh = boxed_release(&[&[id]], "2");
    fresh.media[0].tracks[0].length_ms = Some(1000);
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
                        identity: MetadataCandidateIdentity {
                            provider: ModuleId(
                                collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into(),
                            ),
                            provider_record_id: fresh.release_id.clone(),
                            provider_record_version: Some("renamed".into()),
                        },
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
    assert_eq!(
        service
            .metadata_view(&actor, item)
            .unwrap()
            .authority
            .selected_candidate,
        chosen,
        "a renamed release took over the person's choice"
    );
}

/// A lookup that found nothing asks for a name; typing one, or accepting
/// the entry as it is, settles it.
#[test]
fn a_lookup_that_found_nothing_is_settled_by_a_name_or_acceptance() {
    use collector_modules::review::{actions, reasons};
    let (_root, _store, actor, service, collection) = setup();
    let found_nothing = |name: &str| {
        let (_, item) = guided_folder_import(
            &service,
            &actor,
            collection.id,
            name,
            &[("01.wav", WAV)],
            (
                collector_app::IngestAnalysisPolicy::Automatic,
                IngestEnrichmentPolicy::None,
            ),
            None,
        );
        service
            .refresh_metadata(
                &actor,
                item,
                RefreshMetadataCommand {
                    source_import: None,
                    expected_revision: service.metadata_view(&actor, item).unwrap().revision,
                    observation: MetadataRefreshObservation {
                        id: ObservationId::new(),
                        outcome: MetadataRefreshOutcome::NoMatch,
                        candidates: vec![],
                        raw_observation: RawJson::from_value(
                            serde_json::json!({"fixture":"nothing found"}),
                        ),
                        observed_at: chrono::Utc::now(),
                    },
                },
                &command(),
            )
            .unwrap();
        drain_imports_and_library(&service);
        let reason = reason_on(&service, &actor, item, reasons::NO_MATCH).expect("no match");
        assert_eq!(reason.level, collector_app::ReviewLevel::Decision);
        assert_eq!(
            ways(&reason),
            [actions::SEARCH, actions::NAME_IT, actions::ACCEPT_AS_IS]
        );
        assert_views_agree(&service, &actor, collection.id, item);
        item
    };
    // "Type a name".
    let named = found_nothing("Named by hand");
    let record = service.metadata_view(&actor, named).unwrap();
    service
        .update_metadata_authority(
            &actor,
            named,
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
    assert!(reason_on(&service, &actor, named, reasons::NO_MATCH).is_none());
    assert_views_agree(&service, &actor, collection.id, named);
    // "Accept as is", which another edit doesn't undo.
    let accepted = found_nothing("Accepted");
    let review = service.metadata_review(&actor, accepted).unwrap();
    service
        .update_metadata_authority(
            &actor,
            accepted,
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
    assert!(reason_on(&service, &actor, accepted, reasons::NO_MATCH).is_none());
    assert_views_agree(&service, &actor, collection.id, accepted);
}

/// Every revision of one artwork shares its picture's path. A save whose
/// picture was already in place uses it instead of moving its own copy.
/// Stopping such a save at each step and reopening must keep the picture
/// the earlier revision lists.
#[test]
fn artwork_picture_shared_by_two_revisions_survives_each_stop_and_reopen() {
    use collector_store::PublicationFaultPoint as Point;
    for second_fault in [
        Point::BytesStaged,
        Point::PayloadPublished,
        Point::RevisionCommitted,
    ] {
        let (root, store, actor, service, collection) = setup();
        let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
        drop(service);
        drop(store);
        // The first fault leaves the artwork's revision 1 saved but its
        // staged picture behind, so the next entry save that changes the
        // artwork publishes that picture again.
        let faults = std::collections::VecDeque::from([Point::Completed, second_fault]);
        let faulted = Arc::new(
            Store::open_with_publication_fault(
                root.path().join("archive"),
                root.path().join("state"),
                Arc::new(FailInOrder(std::sync::Mutex::new(faults))),
            )
            .unwrap(),
        );
        let service = CollectionService::new(faulted.clone(), Arc::new(Registry::builtins()));
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let picture = encoded.into_inner();
        let _ = service.create_asset(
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
        );
        let mut current = Catalog::item(&*faulted, saved.id).unwrap();
        assert_eq!(current.assets.len(), 1, "{second_fault:?}");
        current.assets[0].alt_text = "Changed with the entry".into();
        let revision = current.revision;
        let _ = Catalog::save(&*faulted, current, revision);
        drop(service);
        drop(faulted);
        let reopened = Store::open(root.path().join("archive"), root.path().join("state"))
            .unwrap_or_else(|error| panic!("{second_fault:?}: reopen refused: {error:?}"));
        // Every artwork revision folder in the archive must have its picture.
        let revisions = files_named(&root.path().join("archive/collections"), "record.v3.json")
            .into_iter()
            .filter(|path| path.components().any(|part| part.as_os_str() == "assets"))
            .collect::<Vec<_>>();
        assert!(!revisions.is_empty(), "{second_fault:?}");
        for revision in revisions {
            let payload = revision
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .unwrap()
                .join("payload");
            let original = std::fs::read_dir(&payload)
                .unwrap_or_else(|error| {
                    panic!(
                        "{second_fault:?}: {} lost its pictures: {error}",
                        revision.display()
                    )
                })
                .filter_map(|entry| entry.ok())
                .find(|entry| entry.file_name().to_string_lossy().starts_with("original."))
                .unwrap_or_else(|| {
                    panic!("{second_fault:?}: {} lost its picture", revision.display())
                });
            assert_eq!(
                std::fs::read(original.path()).unwrap(),
                picture,
                "{second_fault:?}"
            );
        }
        AdministrationPort::reindex(&reopened).unwrap();
    }
}
