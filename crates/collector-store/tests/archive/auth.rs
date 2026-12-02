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
fn collection_and_owner_grant_recover_as_one_retryable_effect() {
    for point in collection_recovery_points() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Store::open(&archive, &state).unwrap();
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        drop(store);
        let actor = Principal {
            user_id: user,
            administrator: true,
            device_id: None,
        };
        let faulted = Arc::new(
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
        let service = CollectionService::new(faulted.clone(), Arc::new(Registry::builtins()));
        let context = CommandContext::new("stable-collection-create").unwrap();
        assert!(
            service
                .create_collection(
                    &test_authentication(&actor),
                    typed_collection("Recovered collection"),
                    &context
                )
                .is_err()
        );
        drop(service);
        drop(faulted);

        let recovered = Arc::new(Store::open(&archive, &state).unwrap());
        let service = CollectionService::new(recovered.clone(), Arc::new(Registry::builtins()));
        let collection = service
            .create_collection(
                &test_authentication(&actor),
                typed_collection("Recovered collection"),
                &context,
            )
            .unwrap();
        assert_eq!(
            Catalog::role(&*recovered, user, collection.id).unwrap(),
            Role::Owner
        );
        assert_eq!(Catalog::collections(&*recovered, user).unwrap().len(), 1);
        let private = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
        assert_eq!(
            private
                .query_row("SELECT COUNT(*) FROM publication_recovery", [], |row| {
                    row.get::<_, u32>(0)
                })
                .unwrap(),
            0
        );
        drop(service);
        drop(recovered);

        let restored = Store::open(&archive, root.path().join("archive-only-state")).unwrap();
        assert!(Catalog::collections(&restored, user).unwrap().is_empty());
        assert!(matches!(
            Catalog::role(&restored, user, collection.id),
            Err(Error::Forbidden)
        ));
    }
}

#[test]
fn sigkill_collection_create_recovers_exactly_one_owner_grant() {
    use std::io::BufRead as _;
    for point in collection_recovery_points() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Store::open(&archive, &state).unwrap();
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        drop(store);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "subprocess_collection_create_worker",
                "--nocapture",
            ])
            .env("P01_COLLECTION_CHILD_ARCHIVE", &archive)
            .env("P01_COLLECTION_CHILD_STATE", &state)
            .env("P01_COLLECTION_CHILD_USER", user.to_string())
            .env("P01_COLLECTION_CHILD_POINT", format!("{point:?}"))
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
        child.wait().unwrap();

        let recovered = Arc::new(Store::open(&archive, &state).unwrap());
        let actor = Principal {
            user_id: user,
            administrator: true,
            device_id: None,
        };
        let service = CollectionService::new(recovered.clone(), Arc::new(Registry::builtins()));
        let collection = service
            .create_collection(
                &test_authentication(&actor),
                typed_collection("Terminated collection"),
                &CommandContext::new("terminated-collection-create").unwrap(),
            )
            .unwrap();
        assert_eq!(Catalog::collections(&*recovered, user).unwrap().len(), 1);
        assert_eq!(
            Catalog::role(&*recovered, user, collection.id).unwrap(),
            Role::Owner
        );
    }
}
#[test]
fn unavailable_journal_root_blocks_metadata_admission_and_restart_preserves_authority() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let change = |value: &str| UpdateMetadataAuthorityCommand {
        expected_revision: Revision(0),
        change: MetadataAuthorityChange::SetFieldOverride {
            field: MetadataField::Title,
            value: value.into(),
            language: None,
        },
    };
    let transactions = root.path().join("archive/.transactions");
    let retained = root.path().join("retained-transactions");
    std::fs::rename(&transactions, &retained).unwrap();
    std::fs::write(&transactions, b"fixture blocks journal storage").unwrap();
    let failed = command();
    assert!(matches!(
        service.update_metadata_authority(&actor, saved.id, change("Failed save"), &failed),
        Err(Error::Unavailable(_))
    ));
    std::fs::remove_file(&transactions).unwrap();
    std::fs::rename(retained, &transactions).unwrap();
    assert!(matches!(
        Catalog::item(store.as_ref(), saved.id),
        Err(Error::Unavailable(_))
    ));
    drop(service);
    drop(store);
    let store = Arc::new(
        Store::open_existing(root.path().join("archive"), root.path().join("state"), None).unwrap(),
    );
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let expected = service
        .update_metadata_authority(&actor, saved.id, change("Recovered save"), &command())
        .unwrap();
    let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
    let stale: i64 = private
        .query_row(
            "SELECT COUNT(*) FROM command_receipts WHERE idempotency_key=?",
            [failed.key()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stale, 0);
    drop(private);
    drop(service);
    drop(store);
    let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    assert_eq!(
        serde_json::to_value(
            ProcessingPort::metadata_authority(&reopened, collection.id, saved.id)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    AdministrationPort::reindex(&reopened).unwrap();
    let config = root.path().join("collector.toml");
    std::fs::write(&config, "# generated recovery fixture\n").unwrap();
    let backup = root.path().join("backup");
    reopened.backup(&backup, &config).unwrap();
    collector_store::validate_backup(&backup).unwrap();
}

#[test]
fn private_lock_prevents_two_servers_using_the_same_auth_state() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let first = Store::open(root.path().join("archive-one"), &state).unwrap();
    assert!(matches!(
        Store::open(root.path().join("archive-one"), &state),
        Err(Error::Unavailable(_))
    ));
    drop(first);
    Store::open(root.path().join("archive-one"), &state).unwrap();
    // Dropping the lock never authorizes attaching private state to another archive.
    assert!(Store::open(root.path().join("archive-two"), &state).is_err());
}

#[test]
fn recent_auth_expires_at_exact_boundary_and_activity_does_not_refresh_it() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock.clone(),
        )
        .unwrap(),
    );
    let user = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let (token, authenticated) = store
        .login("owner", "a sufficiently long password", "browser")
        .unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service
        .require_recent_authentication(&authenticated)
        .unwrap();

    clock.advance(299);
    let authenticated_again = service.authenticate(&token).unwrap();
    service
        .require_recent_authentication(&authenticated_again)
        .unwrap();
    assert_eq!(authenticated_again.principal.user_id, user);

    clock.advance(1);
    let still_same_authentication = service.authenticate(&token).unwrap();
    assert!(matches!(
        service.require_recent_authentication(&still_same_authentication),
        Err(Error::RecentAuthenticationRequired)
    ));
    assert_eq!(
        still_same_authentication.authenticated_at,
        authenticated.authenticated_at
    );
}

#[test]
fn recovery_code_replacement_and_concurrent_consumption_have_one_winner() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    let user = store
        .create_user("owner", "the original long password", true)
        .unwrap();
    let (old_token, authenticated) = store
        .login("owner", "the original long password", "old browser")
        .unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let first_batch = service.replace_recovery_codes(&authenticated).unwrap();
    let second_batch = service.replace_recovery_codes(&authenticated).unwrap();
    assert_eq!(first_batch.len(), 10);
    assert_eq!(second_batch.len(), 10);
    assert!(first_batch.iter().all(|code| code.len() == 40));
    assert!(
        store
            .consume_recovery_code(
                "owner",
                &first_batch[0],
                "an invalidated new password",
                "recovered browser"
            )
            .is_err()
    );

    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut workers = Vec::new();
    for password in ["first concurrent password", "second concurrent password"] {
        let store = store.clone();
        let barrier = barrier.clone();
        let code = second_batch[0].clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            store.consume_recovery_code("owner", &code, password, "recovered browser")
        }));
    }
    barrier.wait();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
    assert!(store.authenticate(&old_token).is_err());
    assert!(
        store
            .login("owner", "the original long password", "old password")
            .is_err()
    );
    assert!(
        store
            .consume_recovery_code(
                "owner",
                &second_batch[1],
                "another replacement password",
                "replay"
            )
            .is_err()
    );
    assert_eq!(store.sessions(user, None).unwrap().len(), 1);

    let first_won = store
        .login("owner", "first concurrent password", "verification")
        .is_ok();
    let second_won = store
        .login("owner", "second concurrent password", "verification")
        .is_ok();
    assert_ne!(first_won, second_won);

    for entry in std::fs::read_dir(&state).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(path).unwrap();
            for code in first_batch.iter().chain(second_batch.iter()) {
                assert!(
                    !bytes
                        .windows(code.len())
                        .any(|window| window == code.as_bytes())
                );
            }
        }
    }
}

#[test]
fn concurrent_passkey_counter_update_fails_stale_assertion_and_revocation_is_immediate() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let original = serde_json::json!({"credential": "synthetic", "counter": 7});
    store
        .insert_passkey(user, "synthetic-credential", original.clone())
        .unwrap();
    let stored = store.passkeys(user).unwrap().remove(0);
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut workers = Vec::new();
    for counter in [8, 9] {
        let store = store.clone();
        let barrier = barrier.clone();
        let stored = stored.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            store.complete_passkey_authentication(
                user,
                stored.view.id,
                stored.view.revision,
                stored.record,
                serde_json::json!({"credential": "synthetic", "counter": counter}),
                "passkey browser",
            )
        }));
    }
    barrier.wait();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(store.sessions(user, None).unwrap().len(), 1);

    let current = store.passkeys(user).unwrap().remove(0);
    store
        .revoke_passkey(user, current.view.id, current.view.revision)
        .unwrap();
    assert!(store.passkeys(user).unwrap().is_empty());
    assert!(
        store
            .complete_passkey_authentication(
                user,
                current.view.id,
                Revision(current.view.revision.0 + 1),
                current.record,
                serde_json::json!({"credential": "synthetic", "counter": 10}),
                "replayed browser",
            )
            .is_err()
    );
    assert_eq!(store.sessions(user, None).unwrap().len(), 1);
}

#[test]
fn account_search_pages_reach_later_users_and_exact_reads() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    for index in 0..7 {
        let username = format!("user-{index:02}");
        store
            .create_user(&username, "a sufficiently long password", index == 0)
            .unwrap();
    }
    let first = store.accounts_page("", None, 3).unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|account| account.username.as_str())
            .collect::<Vec<_>>(),
        vec!["user-00", "user-01", "user-02"]
    );
    let second = store
        .accounts_page("", first.next_cursor.as_deref(), 3)
        .unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|account| account.username.as_str())
            .collect::<Vec<_>>(),
        vec!["user-03", "user-04", "user-05"]
    );
    let third = store
        .accounts_page("", second.next_cursor.as_deref(), 3)
        .unwrap();
    assert_eq!(third.items.len(), 1);
    assert_eq!(third.items[0].username, "user-06");
    assert!(third.next_cursor.is_none());
    let target = store.account(third.items[0].id).unwrap();
    assert_eq!(target.username, "user-06");
    store
        .update_account(
            target.id,
            target.revision,
            "Later display name",
            true,
            false,
        )
        .unwrap();
    let matched = store.accounts_page("later DISPLAY", None, 3).unwrap();
    assert_eq!(matched.items.len(), 1);
    assert_eq!(matched.items[0].id, target.id);
}

#[test]
fn collection_search_pages_authorized_rows_and_filters_before_limit() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let owner = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let other = store
        .create_user("other", "a sufficiently long password", false)
        .unwrap();
    let mut created = Vec::new();
    for index in 0..8 {
        let collection = Catalog::create_collection(
            &store,
            owner,
            Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: format!("Shelf {index:02}"),
                created_at: chrono::Utc::now(),
                binding: CollectionBinding::Assigned {
                    module: ModuleId(
                        if index % 2 == 0 {
                            "org.junk.games"
                        } else {
                            "org.junk.music"
                        }
                        .into(),
                    ),
                },
            },
        )
        .unwrap();
        if index != 3 {
            Catalog::grant(
                &store,
                collection.id,
                other,
                if index % 2 == 0 {
                    Role::Curator
                } else {
                    Role::Viewer
                },
            )
            .unwrap();
        }
        created.push(collection);
    }
    let first = Catalog::collections_page(
        &store,
        other,
        "Shelf",
        None,
        2,
        Some(1),
        Some("org.junk.games"),
    )
    .unwrap();
    assert_eq!(first.items.len(), 2);
    let second = Catalog::collections_page(
        &store,
        other,
        "Shelf",
        first
            .next_cursor
            .as_deref()
            .map(str::parse)
            .transpose()
            .unwrap(),
        2,
        Some(1),
        Some("org.junk.games"),
    )
    .unwrap();
    assert_eq!(second.items.len(), 2);
    assert!(second.next_cursor.is_none());
    let ids: std::collections::HashSet<_> = first
        .items
        .iter()
        .chain(second.items.iter())
        .map(|value| value.id)
        .collect();
    assert_eq!(ids.len(), 4);
    assert!(!ids.contains(&created[3].id));
    assert!(
        Catalog::collections_page(&store, other, "Shelf 03", None, 50, None, None)
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn exact_collection_read_checks_grant_and_rejects_invalid_page_inputs() {
    let (_root, store, owner, service, collection) = setup();
    let outsider = Principal {
        user_id: store
            .create_user("outsider", "a sufficiently long password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert_eq!(
        service
            .presented_collection(&owner, collection.id)
            .unwrap()
            .id,
        collection.id
    );
    assert!(matches!(
        service.presented_collection(&outsider, collection.id),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        service.collections_page(&owner, "", Some("invalid"), 50, None, None),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        service.collections_page(&owner, "", None, 0, None, None),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        service.collections_page(&owner, "", None, 50, Some(3), None),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn personal_session_pages_preserve_current_marker_and_reject_bad_cursors() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let owner = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let other = store
        .create_user("other", "a sufficiently long password", false)
        .unwrap();
    let mut current = None;
    for index in 0..7 {
        let (_, authenticated) = store
            .login(
                "owner",
                "a sufficiently long password",
                &format!("Browser {index}"),
            )
            .unwrap();
        if index == 6 {
            current = authenticated.principal.device_id;
        }
    }
    store
        .login("other", "a sufficiently long password", "Other browser")
        .unwrap();
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = store
            .sessions_page(owner, current, cursor.as_deref(), 3)
            .unwrap();
        assert!(page.items.len() <= 3);
        seen.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 7);
    assert_eq!(seen.iter().filter(|session| session.current).count(), 1);
    assert_eq!(
        store
            .sessions_page(other, None, None, 3)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        store
            .sessions_page(owner, current, Some("malformed"), 3)
            .is_err()
    );
    for index in 0..7 {
        store
            .insert_passkey(
                owner,
                &format!("credential-{index}"),
                serde_json::json!({"counter":index}),
            )
            .unwrap();
    }
    let mut cursor = None;
    let mut passkeys = Vec::new();
    loop {
        let page = store.passkeys_page(owner, cursor.as_deref(), 3).unwrap();
        passkeys.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(passkeys.len(), 7);
    for index in 0..4 {
        let enrollment = store
            .start_enrollment(Some(owner), &format!("Device {index}"), "/pair")
            .unwrap();
        store
            .approve_enrollment(owner, &enrollment.user_code)
            .unwrap();
        store
            .complete_enrollment(enrollment.id, &enrollment.completion_secret)
            .unwrap();
    }
    let first_devices = store.native_devices_page(owner, None, 2).unwrap();
    let second_devices = store
        .native_devices_page(owner, first_devices.next_cursor.as_deref(), 2)
        .unwrap();
    assert_eq!(first_devices.items.len(), 2);
    assert_eq!(second_devices.items.len(), 2);
    assert!(second_devices.next_cursor.is_none());
    assert!(store.passkeys_page(owner, Some("malformed"), 3).is_err());
    assert!(
        store
            .native_devices_page(owner, Some("malformed"), 3)
            .is_err()
    );
}

#[test]
fn concurrent_last_authority_changes_cannot_both_commit() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let first = store
        .create_user("first", "a sufficiently long password", true)
        .unwrap();
    let second = store
        .create_user("second", "another sufficiently long password", true)
        .unwrap();
    let collection = store
        .create_collection(
            first,
            Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: "Guarded collection".into(),
                created_at: chrono::Utc::now(),
                binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
            },
        )
        .unwrap();
    Catalog::grant(&*store, collection.id, second, Role::Owner).unwrap();

    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut workers = Vec::new();
    for user in [first, second] {
        let store = store.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            store.update_account(user, Revision(1), "Demoted", true, false)
        }));
    }
    barrier.wait();
    let admin_results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(
        admin_results.iter().filter(|result| result.is_ok()).count(),
        1
    );
    assert!(
        store
            .accounts()
            .unwrap()
            .iter()
            .any(|account| account.enabled && account.administrator)
    );

    let grants = AccessPort::grants(&*store, collection.id, "", None, 50)
        .unwrap()
        .items;
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut workers = Vec::new();
    for grant in grants {
        let store = store.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            AccessPort::set_grant(
                &*store,
                UserId::new(),
                collection.id,
                grant.user_id,
                grant.revision,
                None,
            )
        }));
    }
    barrier.wait();
    let owner_results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(
        owner_results.iter().filter(|result| result.is_ok()).count(),
        1
    );
    assert_eq!(
        AccessPort::grants(&*store, collection.id, "", None, 50)
            .unwrap()
            .items
            .iter()
            .filter(|grant| grant.role == Role::Owner)
            .count(),
        1
    );
}

#[test]
fn collection_access_pages_search_authorized_grants_without_truncation() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let owner = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let collection = store
        .create_collection(
            owner,
            Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: "Paged access".into(),
                created_at: chrono::Utc::now(),
                binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
            },
        )
        .unwrap();
    for username in ["alpha", "bravo", "charlie", "delta", "echo"] {
        let user = store
            .create_user(username, "a sufficiently long password", false)
            .unwrap();
        Catalog::grant(&store, collection.id, user, Role::Viewer).unwrap();
    }
    let first = AccessPort::grants(&store, collection.id, "", None, 2).unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|grant| grant.username.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "bravo"]
    );
    let second =
        AccessPort::grants(&store, collection.id, "", first.next_cursor.as_deref(), 2).unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|grant| grant.username.as_str())
            .collect::<Vec<_>>(),
        vec!["charlie", "delta"]
    );
    let third =
        AccessPort::grants(&store, collection.id, "", second.next_cursor.as_deref(), 2).unwrap();
    assert_eq!(
        third
            .items
            .iter()
            .map(|grant| grant.username.as_str())
            .collect::<Vec<_>>(),
        vec!["echo", "owner"]
    );
    assert!(third.next_cursor.is_none());
    let filtered = AccessPort::grants(&store, collection.id, "HAR", None, 2).unwrap();
    assert_eq!(filtered.items.len(), 1);
    assert_eq!(filtered.items[0].username, "charlie");
}

#[test]
fn local_recovery_requires_exclusive_lock_and_preserves_grants() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let store = Store::open(&archive, &state).unwrap();
    let user = store
        .create_user("owner", "the original long password", true)
        .unwrap();
    let collection = store
        .create_collection(
            user,
            Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: "Preserved access".into(),
                created_at: chrono::Utc::now(),
                binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
            },
        )
        .unwrap();
    store.issue_session(user, "browser").unwrap();
    store
        .insert_passkey(
            user,
            "local-recovery-passkey",
            serde_json::json!({"counter": 0}),
        )
        .unwrap();
    assert!(matches!(
        Store::local_recover(
            &state,
            collector_app::LocalAccountSelector::Id(user),
            "the replacement password"
        ),
        Err(Error::Unavailable(_))
    ));
    drop(store);

    Store::local_recover(
        &state,
        collector_app::LocalAccountSelector::Id(user),
        "the replacement password",
    )
    .unwrap();
    let recovered = Store::open(&archive, &state).unwrap();
    assert!(
        recovered
            .login("owner", "the original long password", "old")
            .is_err()
    );
    let (_, actor) = recovered
        .login("owner", "the replacement password", "new")
        .unwrap();
    assert!(actor.principal.administrator);
    assert_eq!(
        Catalog::role(&recovered, user, collection.id).unwrap(),
        Role::Owner
    );
    assert!(recovered.passkeys(user).unwrap().is_empty());
}

#[test]
fn enrollment_terminal_states_wrong_user_and_issuance_race_are_enforced() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let clock = Arc::new(TestClock::new(1_800_100_000));
    let store = Arc::new(
        Store::open_with_clock(root.path().join("archive"), &state, clock.clone()).unwrap(),
    );
    let requested = store
        .create_user("requested", "a sufficiently long password", true)
        .unwrap();
    let wrong_user = store
        .create_user("wrong", "another sufficiently long password", false)
        .unwrap();

    let enrollment = store
        .start_enrollment(Some(requested), "Living-room client", "/pair")
        .unwrap();
    assert!(
        store
            .approve_enrollment(wrong_user, &enrollment.user_code)
            .is_err()
    );
    store
        .approve_enrollment(requested, &enrollment.user_code)
        .unwrap();
    assert!(
        store
            .complete_enrollment(enrollment.id, &"0".repeat(64))
            .is_err()
    );

    let barrier = Arc::new(std::sync::Barrier::new(3));
    let mut workers = Vec::new();
    for _ in 0..2 {
        let store = store.clone();
        let barrier = barrier.clone();
        let secret = enrollment.completion_secret.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            store.complete_enrollment(enrollment.id, &secret)
        }));
    }
    barrier.wait();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let issued = results.into_iter().find_map(Result::ok).unwrap();
    assert!(
        store
            .complete_enrollment(enrollment.id, &enrollment.completion_secret)
            .is_err()
    );

    let cancelled = store
        .start_enrollment(Some(requested), "Cancelled client", "/pair")
        .unwrap();
    store.cancel_enrollment(requested, cancelled.id).unwrap();
    assert!(matches!(
        store.approve_enrollment(requested, &cancelled.user_code),
        Err(Error::EnrollmentCancelled)
    ));
    assert!(matches!(
        store.complete_enrollment(cancelled.id, &cancelled.completion_secret),
        Err(Error::EnrollmentCancelled)
    ));

    let expired = store
        .start_enrollment(Some(requested), "Expired client", "/pair")
        .unwrap();
    clock.advance(600);
    assert!(matches!(
        store.approve_enrollment(requested, &expired.user_code),
        Err(Error::EnrollmentExpired)
    ));

    for entry in std::fs::read_dir(&state).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(path).unwrap();
            for secret in [&enrollment.completion_secret, &issued.credential] {
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes())
                );
            }
        }
    }
}

#[test]
fn revisions_recover_unknown_module_data_and_do_not_restore_grants() {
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
    registry.register(Box::new(UnknownStampsModule)).unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(registry));
    let collection = service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Stamps".into(),
                module: ModuleId("org.example.stamps".into()),
            },
            &command(),
        )
        .unwrap();
    let mut value = item(collection.id);
    value.domain = ModuleData {
        module: ModuleId("org.example.stamps".into()),
        schema_version: 4,
        payload: RawJson::from_json(
            r#"{"nullable":null,"nested":[1,{"color":"blue"}],"number":1e+02}"#,
        )
        .unwrap(),
    };
    let saved = save_inventory(&service, &actor, value, Revision(0)).unwrap();
    let mut edited = saved.clone();
    edited.title = "Updated".into();
    save_inventory(&service, &actor, edited, saved.revision).unwrap();
    assert!(matches!(
        save_inventory(&service, &actor, saved.clone(), saved.revision),
        Err(Error::Conflict)
    ));
    drop(service);
    drop(store);
    std::fs::remove_file(root.path().join("state/catalog.sqlite")).unwrap();
    let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
    let restored = store.item(saved.id).unwrap();
    assert_eq!(restored.title, "Updated");
    assert_eq!(restored.domain.payload, saved.domain.payload);
    assert_eq!(restored.revision, Revision(2));
    drop(store);
    let foreign = Store::open(root.path().join("archive"), root.path().join("new-state")).unwrap();
    assert_eq!(foreign.item(saved.id).unwrap().title, "Updated");
    assert!(matches!(
        foreign.role(actor.user_id, collection.id),
        Err(Error::Forbidden)
    ));
}
#[test]
fn viewer_redaction_and_cross_collection_access() {
    let (_root, store, _owner, service, collection) = setup();
    let viewer_id = store
        .create_user("viewer", "another long password", false)
        .unwrap();
    let stranger_id = store
        .create_user("stranger", "another long password", false)
        .unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    let stranger = Principal {
        user_id: stranger_id,
        administrator: false,
        device_id: None,
    };
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let mut value = item(collection.id);
    value.specimens.push(Specimen {
        id: SpecimenId::new(),
        label: "Copy 1".into(),
        condition: Condition::Good,
        ownership: Ownership::Owned,
        possession: Possession::Lent,
        components: vec![],
        acquisition: Some(Acquisition {
            date: None,
            cost: Some(Money {
                minor_units: 4500,
                currency: CurrencyCode::new("JPY").unwrap(),
            }),
            source: Some("Private seller".into()),
            coordinates: None,
        }),
        private_notes: Some("private".into()),
        loans: vec![Loan {
            id: LoanId::new(),
            contact: "Private contact".into(),
            lent_at: chrono::Utc::now().date_naive(),
            due_at: None,
            returned_at: None,
        }],
    });
    let saved = Catalog::save(&*store, value, Revision(0)).unwrap();
    let public = service.item_presented(&viewer, saved.id).unwrap();
    assert!(public.specimens[0].acquisition.is_none());
    assert!(public.specimens[0].loans.is_none());
    assert!(public.specimens[0].private_notes.is_none());
    assert!(service.item_presented(&stranger, saved.id).is_err());
    assert!(
        service
            .browse_presented(&stranger, BrowseQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    assert!(save_inventory(&service, &viewer, saved.clone(), saved.revision).is_err());
}

#[test]
fn pagination_and_fts_do_not_cross_grants() {
    let (_root, _store, actor, service, collection) = setup();
    for title in ["Golden Sun", "Golden Axe", "Other"] {
        let mut v = item(collection.id);
        v.title = title.into();
        save_inventory(&service, &actor, v, Revision(0)).unwrap();
    }
    let first = service
        .browse_presented(
            &actor,
            BrowseQuery {
                listening_only: false,
                search: Some("Golden".into()),
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert!(first.next_cursor.is_some());
    let second = service
        .browse_presented(
            &actor,
            BrowseQuery {
                listening_only: false,
                search: Some("Golden".into()),
                limit: Some(1),
                cursor: first.next_cursor,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_ne!(first.items[0].id, second.items[0].id);
    assert!(second.next_cursor.is_none());
}
#[test]
fn revoked_browser_session_and_recovery_code_password_replacement() {
    let (_root, store, actor, service, _collection) = setup();
    let (token, device) = service
        .login("owner", "a long test password", "test")
        .unwrap();
    assert_eq!(
        service.authenticate(&token).unwrap().principal.user_id,
        actor.user_id
    );
    service
        .revoke_session(&device, device.principal.device_id.unwrap(), &command())
        .unwrap();
    assert!(service.authenticate(&token).is_err());
    let (token, _) = service
        .login("owner", "a long test password", "test")
        .unwrap();
    let (_, authenticated) = service
        .login("owner", "a long test password", "recovery setup")
        .unwrap();
    let codes = service.replace_recovery_codes(&authenticated).unwrap();
    store
        .consume_recovery_code("owner", &codes[0], "new long password", "recovered")
        .unwrap();
    assert!(service.authenticate(&token).is_err());
    assert!(
        service
            .login("owner", "a long test password", "test")
            .is_err()
    );
    assert!(service.login("owner", "new long password", "test").is_ok());
}

#[test]
fn inbox_cleanup_changed_sources_corrupt_archive_and_new_files_never_authorize_deletion() {
    for scenario in ["changed-source", "corrupt-archive", "new-file", "symlink"] {
        let (root, store, actor, service, id, source) = inbox_cleanup_fixture();
        let cleanup = request_cleanup(&service, &actor, id, &source);
        match scenario {
            "changed-source" => {
                std::fs::write(source.join("one.bin"), b"changed! first original!").unwrap();
            }
            "corrupt-archive" => {
                let path =
                    find_file_with_bytes(&root.path().join("archive"), b"preserved first original")
                        .unwrap();
                std::fs::write(path, b"damaged archive payload").unwrap();
            }
            "new-file" => {
                std::fs::write(source.join("new.txt"), b"unimported meaningful data").unwrap();
            }
            "symlink" => {
                #[cfg(unix)]
                {
                    std::fs::remove_file(source.join("one.bin")).unwrap();
                    std::os::unix::fs::symlink(
                        source.join("nested/two.bin"),
                        source.join("one.bin"),
                    )
                    .unwrap();
                }
                #[cfg(not(unix))]
                {
                    continue;
                }
            }
            _ => unreachable!(),
        }
        assert!(service.run_next_job("refuse-unsafe-cleanup").unwrap());
        let status = store.inbox_cleanup_status(id).unwrap().unwrap();
        assert_eq!(status.state, JobState::Failed, "{scenario}: {status:?}");
        assert_eq!(status.removed_bytes, ByteLength(0));
        assert!(source.join("nested/two.bin").exists());
        assert!(service.retry_job(&actor, cleanup, &command()).is_err());
        if scenario == "changed-source" {
            std::fs::write(source.join("one.bin"), b"preserved first original").unwrap();
            assert_ne!(request_cleanup(&service, &actor, id, &source), cleanup);
            assert!(service.run_next_job("retry-restored-source").unwrap());
            assert!(store.inbox_cleanup_status(id).unwrap().unwrap().completed);
        }
    }
}

#[test]
fn inbox_cleanup_fences_pending_imports_cancellation_and_lost_authority() {
    let (_root, store, actor, service, id, source) = inbox_cleanup_fixture();
    let collection = store.import_record(id).unwrap().view.collection_id;
    let pending = start_cleanup_fixture_import(&service, &actor, collection, &source).unwrap();
    assert!(
        service
            .request_inbox_cleanup(
                &actor,
                id,
                collector_app::CleanupInboxCommand {
                    source_is_idle: true
                },
                &command(),
                |_| Ok(source.to_str().unwrap().into())
            )
            .is_err()
    );
    service
        .ensure_guided_inbox_staging(pending, source.to_str().unwrap())
        .unwrap();
    for _ in 0..12 {
        if !service.run_next_job("finish-sibling-import").unwrap() {
            break;
        }
    }
    let job = request_cleanup(&service, &actor, id, &source);
    assert!(start_cleanup_fixture_import(&service, &actor, collection, &source).is_err());
    service.cancel_job(&actor, job, &command()).unwrap();
    assert!(!service.run_next_job("cancelled-cleanup").unwrap());
    assert!(source.join("one.bin").is_file());
    request_cleanup(&service, &actor, id, &source);
    let peer = store
        .create_user("another-owner", "another long test password", true)
        .unwrap();
    store.grant(collection, peer, Role::Owner).unwrap();
    store
        .grant(collection, actor.user_id, Role::Viewer)
        .unwrap();
    assert!(service.run_next_job("revoked-cleanup").unwrap());
    assert!(source.join("one.bin").is_file());
    assert_eq!(
        store.inbox_cleanup_status(id).unwrap().unwrap().state,
        JobState::Failed
    );
}

#[test]
fn inbox_dispatch_borrows_idle_capacity_and_keeps_cancelling_claims_accounted() {
    for kind in ["import_staging", "import_analysis"] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("archive"), root.path().join("state"))
            .unwrap()
            .with_job_settings(collector_app::JobSettings {
                processing_workers: 2,
                copy_workers: 2,
            })
            .unwrap();
        let enqueue = |kind: &str| {
            let id = JobId::new();
            let user = UserId::new();
            store
                .enqueue_job(JobSpec {
                    id,
                    user_id: user,
                    collection_id: None,
                    item_id: None,
                    kind: kind.into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({}),
                    frozen_input: None,
                })
                .unwrap();
            (id, user)
        };
        for _ in 0..3 {
            enqueue(kind);
        }
        let first = store.claim_job("same-process", 30).unwrap().unwrap();
        let second = store.claim_job("same-process", 30).unwrap().unwrap();
        assert_eq!(first.kind, kind);
        assert_eq!(
            second.kind, kind,
            "idle capacity remains usable by either lane"
        );
        let opposite = if kind == "import_staging" {
            "import_analysis"
        } else {
            "import_staging"
        };
        let (waiting, _) = enqueue(opposite);
        store
            .request_job_cancellation(first.id, first.user_id)
            .unwrap();
        assert!(
            store.claim_job("same-process", 30).unwrap().is_none(),
            "cancellation retains capacity until acknowledged"
        );
        store
            .cancel_claimed_job(first.id, &first.claim_token)
            .unwrap();
        let resumed = store.claim_job("same-process", 30).unwrap().unwrap();
        assert_eq!(
            resumed.id, waiting,
            "new opposite-lane demand gets the next released slot"
        );
    }
}

#[test]
fn nested_identity_cannot_be_reused_across_collections() {
    let (_root, store, actor, service, collection) = setup();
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
    second.collection_id = service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Other"),
            &command(),
        )
        .unwrap()
        .id;
    Catalog::save(&*store, first, Revision(0)).unwrap();
    assert!(matches!(
        Catalog::save(&*store, second, Revision(0)),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn guided_optional_provider_failure_preserves_master_and_manual_title_authority() {
    let (_root, store, actor, service, collection) = setup();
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
                        package_name: "automatic.cue".into(),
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
                enrichment: IngestEnrichmentPolicy::Automatic,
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
    let target = service
        .ingest_detail(&actor, id)
        .unwrap()
        .summary
        .target_item_id
        .unwrap();
    let mut edited = store.item(target).unwrap();
    edited.title = "My manual album title".into();
    store.save(edited.clone(), edited.revision).unwrap();
    assert!(service.run_next_job("guided-analysis").unwrap());
    assert!(service.run_next_job("guided-publication").unwrap());
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(detail.import.phase, ImportPhase::Published, "{detail:?}");
    assert!(detail.steps.iter().any(|step| step.step == "workflow"
        && step.message.is_some()
        && step.state == collector_app::IngestStepState::Failed));
    // A published import with a failed step needs the user, but as a reason
    // on the entry it went into: it is not listed again as an import, nor as
    // cleanly added or still running.
    let listed = |status| {
        service
            .ingest_page(
                &actor,
                collector_app::IngestListFilter {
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
            .iter()
            .any(|summary| summary.import_id == id)
    };
    assert!(!listed(collector_app::IngestListStatus::Attention));
    assert!(!listed(collector_app::IngestListStatus::Added));
    assert!(!listed(collector_app::IngestListStatus::Active));
    let failed = service
        .metadata_review(&actor, target)
        .unwrap()
        .review_reasons
        .into_iter()
        .find(|reason| reason.code == collector_app::review_reasons::IMPORT_FAILED)
        .expect("the stopped import is a reason on its entry");
    assert_eq!(failed.import_id, Some(id));
    assert_eq!(failed.level, collector_app::ReviewLevel::Decision);
    assert!(
        ways(&failed).contains(&collector_modules::review::actions::OPEN_IMPORT),
        "{:?}",
        failed.ways_out
    );
    assert_views_agree(&service, &actor, collection.id, target);
    let presented = service.item_presented(&actor, target).unwrap();
    assert_eq!(presented.title, "My manual album title");
    assert_eq!(
        store
            .capture(detail.summary.capture_id)
            .unwrap()
            .representations[0]
            .role,
        RepresentationRole::PreservationMaster
    );
    let retried = service
        .retry_ingest(
            &actor,
            id,
            collector_app::RetryIngestCommand { job_id: None },
            &command(),
        )
        .unwrap();
    assert_eq!(retried.import.phase, ImportPhase::Published);
    assert!(retried.steps.iter().any(|step| step.step == "workflow"
        && step.message.is_some()
        && step.state == collector_app::IngestStepState::Failed));
    let capture_before = store.capture(detail.summary.capture_id).unwrap();
    let optional_job = JobId::new();
    store
        .enqueue_job(JobSpec {
            id: optional_job,
            user_id: actor.user_id,
            collection_id: Some(collection.id),
            item_id: Some(target),
            kind: "catalog_acquisition".into(),
            phase: "queued".into(),
            total_units: 0,
            request: serde_json::json!({"import_id": id}),
            frozen_input: None,
        })
        .unwrap();
    service
        .cancel_job(&actor, optional_job, &command())
        .unwrap();
    assert_eq!(
        service.ingest_detail(&actor, id).unwrap().summary.outcome,
        collector_app::IngestStepState::Cancelled,
        "generic cancellation must not leave a guided provider workflow active forever"
    );
    let cancelled = service
        .cancel_ingest(&actor, id, retried.import.revision, &command())
        .unwrap();
    assert_eq!(cancelled.import.phase, ImportPhase::Published);
    assert_eq!(
        cancelled.summary.outcome,
        collector_app::IngestStepState::Cancelled
    );
    // Stopping the import for good from its page clears the reason.
    assert!(
        reason_on(
            &service,
            &actor,
            target,
            collector_app::review_reasons::IMPORT_FAILED
        )
        .is_none()
    );
    assert_eq!(
        serde_json::to_value(store.capture(detail.summary.capture_id).unwrap()).unwrap(),
        serde_json::to_value(capture_before).unwrap()
    );
    assert!(matches!(
        service.retry_ingest(
            &actor,
            id,
            collector_app::RetryIngestCommand { job_id: None },
            &command()
        ),
        Err(Error::Conflict)
    ));
}

#[test]
fn guided_automatic_enrichment_applies_provider_title_and_front_art_without_manual_authority() {
    let (_root, store, actor, service, collection) = setup();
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
    service
        .stage_provisional_import_chunk(&actor, id, 0, 0, cue)
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, id, 1, 0, &pcm)
        .unwrap();
    assert!(service.run_next_job("guided-provider-analysis").unwrap());
    let analysis = service
        .ingest_detail(&actor, id)
        .unwrap()
        .import
        .analysis_job_id
        .unwrap();
    let observation = store
        .provisional_observations(id)
        .unwrap()
        .into_iter()
        .find(|value| value.id == ObservationId(analysis.0))
        .unwrap();
    let payload: serde_json::Value = observation.typed_result.payload.parse().unwrap();
    let disc_id = payload["observations"][0]["disc_ids"]["musicbrainz"]
        .as_str()
        .unwrap();
    let release_id = "00000000-0000-4000-8000-000000000011";
    let mb_body = format!(
        r#"{{"releases":[{{"id":"{release_id}","title":"Automatic provider title","artist-credit":[{{"name":"Provider Artist","artist":{{"id":"00000000-0000-4000-8000-000000000012","name":"Provider Artist"}}}}],"text-representation":{{"language":"eng","script":"Latn"}},"media":[{{"id":"00000000-0000-4000-8000-000000000099","track-count":1,"discs":[{{"id":"{disc_id}","offset-count":1,"sectors":1000,"offsets":[150]}}]}}],"release-group":{{"id":"00000000-0000-4000-8000-000000000013","title":"Group"}}}}],"count":1}}"#
    )
    .into_bytes();
    let mb_server =
        metadata_fixture_server(vec![("200 OK\r\nContent-Type: application/json", mb_body)]);
    let musicbrainz = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "junk-collector-test/0.1 (test@example.invalid)",
            &mb_server.origin,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([90, 40, 10]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let art = encoded.into_inner();
    let caa_listing = format!(
        r#"{{"release":"https://musicbrainz.org/release/{release_id}","images":[{{"id":"12344","front":true,"approved":true,"types":["Front","Booklet"]}},{{"id":"12345","front":true,"back":false,"approved":true,"types":["Front"],"comment":"","edit":1}},{{"id":"12346","front":true,"approved":true,"types":["Front"]}}]}}"#
    )
    .into_bytes();
    let caa_server = metadata_fixture_server(vec![
        (
            "400 Bad Request\r\nContent-Type: text/plain",
            b"retry me".to_vec(),
        ),
        ("200 OK\r\nContent-Type: application/json", caa_listing),
        ("200 OK\r\nContent-Length: 61037975", vec![]),
        ("200 OK\r\nContent-Length: 10000", vec![]),
        ("200 OK\r\nContent-Type: image/png", art.clone()),
    ]);
    let cover_art = Arc::new(
        CoverArtArchiveProvider::with_test_origins(
            "junk-collector-test/0.1 (test@example.invalid)",
            &caa_server.origin,
            &[caa_server.origin.as_str()],
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let service = service
        .with_streaming_provider(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            Arc::new(collector_app::BoundedProviderAdapter(musicbrainz.clone())),
        )
        .unwrap()
        .with_catalog_parser(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            musicbrainz,
        )
        .unwrap()
        .with_streaming_provider(
            ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
            cover_art.clone(),
        )
        .unwrap()
        .with_catalog_parser(
            ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
            cover_art.clone(),
        )
        .unwrap()
        .with_artwork_source(cover_art);
    assert!(service.run_next_job("guided-provider-publication").unwrap());
    provider_drain(&service);
    let requests = mb_server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("/ws/2/discid/"))
    );
    assert!(requests.iter().all(|request| !request.contains("260919")
        && !request.contains("134632")
        && !request.contains("disk7")));
    drop(requests);
    assert!(
        !service
            .run_next_job("guided-provider-art-listing-failure")
            .unwrap()
    );
    let artwork_job = service
        .ingest_detail(&actor, id)
        .unwrap()
        .steps
        .into_iter()
        .find(|step| step.step == "artwork")
        .and_then(|step| step.job_id)
        .unwrap();
    service
        .retry_ingest(
            &actor,
            id,
            collector_app::RetryIngestCommand {
                job_id: Some(artwork_job),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert!(!service.run_next_job("guided-provider-art-image").unwrap());
    assert!(!service.run_next_job("guided-provider-finished").unwrap());
    let target = service
        .ingest_detail(&actor, id)
        .unwrap()
        .summary
        .target_item_id
        .unwrap();
    let revision = store
        .metadata_authority(collection.id, target)
        .unwrap()
        .unwrap()
        .revision;
    let mut intent = store.guided_ingest_intent(id).unwrap().unwrap();
    intent.settled = false;
    store.save_guided_ingest_intent(intent).unwrap();
    service.resume_guided_ingests().unwrap();
    assert_eq!(
        store
            .metadata_authority(collection.id, target)
            .unwrap()
            .unwrap()
            .revision,
        revision,
        "reconciliation must not reapply already-observed metadata after artwork"
    );
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(
        detail.summary.outcome,
        collector_app::IngestStepState::Succeeded,
        "{:?}",
        detail
    );
    assert!(detail.steps.iter().any(|step| {
        step.step == "metadata" && step.state == collector_app::IngestStepState::Succeeded
    }));
    assert!(detail.steps.iter().any(|step| {
        step.step == "artwork" && step.state == collector_app::IngestStepState::Succeeded
    }));
    let target = detail.summary.target_item_id.unwrap();
    assert_eq!(store.item(target).unwrap().title, "260919 134632 disk7");
    let metadata = service.metadata_view(&actor, target).unwrap();
    assert_eq!(metadata.display.title.value, "Automatic provider title");
    let artwork = metadata.display.artwork.unwrap();
    assert_eq!(
        store.asset_state(artwork).unwrap().asset.file.digest,
        Digest::sha256(&art)
    );
    assert!(metadata.authority.field_overrides.is_empty());
    assert!(metadata.authority.artwork_choice.is_none());
    let requests = caa_server.requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        5,
        "selection must survive continuations without repeated probes"
    );
    assert!(requests[2].starts_with(&format!("HEAD /release/{release_id}/12345 ")));
    assert!(requests[3].starts_with(&format!("HEAD /release/{release_id}/12346 ")));
    assert!(requests[4].starts_with(&format!("GET /release/{release_id}/12346 ")));
}

#[test]
fn stopped_backup_restore_preserves_archive_accounts_authority_loans_and_pending_scratch() {
    let (root, store, actor, service, collection) = setup();
    let owner_session = store
        .login("owner", "a long test password", "restore rehearsal")
        .unwrap()
        .1;
    let viewer = store
        .create_user("restore-viewer", "another long password", false)
        .unwrap();
    service
        .grant(
            &owner_session,
            collection.id,
            viewer,
            Role::Viewer,
            &command(),
        )
        .unwrap();

    let mut value = item(collection.id);
    value.specimens.push(Specimen {
        id: SpecimenId::new(),
        label: "Loaned copy".into(),
        condition: Condition::Good,
        ownership: Ownership::Owned,
        possession: Possession::Lent,
        components: vec![],
        acquisition: None,
        private_notes: Some("retain private inventory".into()),
        loans: vec![Loan {
            id: LoanId::new(),
            contact: "Trusted friend".into(),
            lent_at: chrono::Utc::now().date_naive(),
            due_at: None,
            returned_at: None,
        }],
    });
    let saved = Catalog::save(&*store, value, Revision(0)).unwrap();
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Manual restore title".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    let saved = store.item(saved.id).unwrap();
    let mut unknown = item(collection.id);
    unknown.domain = ModuleData {
        module: ModuleId("org.junk.music".into()),
        schema_version: 900,
        payload: RawJson::from_json(r#"{"future":{"nested":[1,"retained"]}}"#).unwrap(),
    };
    let unknown = Catalog::save(&*store, unknown, Revision(0)).unwrap();
    let original = b"synthetic stopped-server rehearsal original";
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "master.bin".into(),
                bytes: ByteLength(original.len() as u64),
                sha256: Some(Digest::sha256(original).hex),
            }],
            &command(),
        )
        .unwrap();
    service
        .upload_chunk(&actor, upload.id, 0, 0, original)
        .unwrap();
    service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();

    let pending = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "restore-pending".into(),
                },
                files: vec![UploadFile {
                    visibility: Default::default(),
                    name: "pending.bin".into(),
                    bytes: ByteLength(4),
                    sha256: Some(Digest::sha256(b"data").hex),
                }],
                association: CaptureAssociation::default(),
                expected_item_revision: None,
            },
            &command(),
        )
        .unwrap();
    let pending = service
        .stage_provisional_import_chunk(&actor, pending.id, 0, 0, b"da")
        .unwrap();
    assert_eq!(pending.files[0].received_bytes, ByteLength(2));

    let server_id = store.server_id().unwrap();
    let account_names = store
        .accounts()
        .unwrap()
        .into_iter()
        .map(|account| account.username)
        .collect::<Vec<_>>();
    let evidence_records = serde_json::to_value(store.evidence(saved.id).unwrap()).unwrap();
    let authority =
        serde_json::to_value(store.metadata_authority(collection.id, saved.id).unwrap()).unwrap();
    let loans = serde_json::to_value(store.item(saved.id).unwrap().specimens).unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    let config = root.path().join("collector.toml");
    std::fs::write(
        &config,
        format!("archive = {archive:?}\nstate = {state:?}\n"),
    )
    .unwrap();
    let backup = root.path().join("backup");
    store.backup(&backup, &config).unwrap();
    drop(service);
    drop(store);

    let restore = root.path().join("isolated-restore");
    std::fs::create_dir(&restore).unwrap();
    let restored_archive = restore.join("archive");
    let restored_state = restore.join("state");
    let restored_config = restore.join("collector.toml");
    let configuration = format!("archive = {restored_archive:?}\nstate = {restored_state:?}\n");
    collector_store::restore_backup(
        &backup,
        &restored_archive,
        &restored_state,
        &restored_config,
        configuration.as_bytes(),
        collector_app::RestoreScope::Full,
    )
    .unwrap();
    assert_eq!(
        tree_hashes(&restored_archive),
        tree_hashes(&backup.join("archive"))
    );
    assert_eq!(
        tree_hashes(&restored_state),
        tree_hashes(&backup.join("state"))
    );

    let restored = Arc::new(Store::open(&restored_archive, &restored_state).unwrap());
    assert_eq!(restored.server_id().unwrap(), server_id);
    assert_eq!(
        restored
            .accounts()
            .unwrap()
            .into_iter()
            .map(|account| account.username)
            .collect::<Vec<_>>(),
        account_names
    );
    restored
        .login("owner", "a long test password", "restored owner")
        .unwrap();
    restored
        .login("restore-viewer", "another long password", "restored viewer")
        .unwrap();
    assert_eq!(
        Catalog::role(&*restored, viewer, collection.id).unwrap(),
        Role::Viewer
    );

    assert_eq!(
        serde_json::to_value(restored.item(unknown.id).unwrap().domain).unwrap(),
        serde_json::to_value(&unknown.domain).unwrap()
    );
    assert_eq!(
        serde_json::to_value(restored.item(saved.id).unwrap().specimens).unwrap(),
        loans
    );
    assert_eq!(
        serde_json::to_value(
            restored
                .metadata_authority(collection.id, saved.id)
                .unwrap()
        )
        .unwrap(),
        authority
    );
    let restored_service = CollectionService::new(restored.clone(), Arc::new(Registry::builtins()));
    assert_eq!(
        resource_bytes(
            restored_service
                .representation(&actor, saved.id, upload.representation_id, 0)
                .unwrap()
        ),
        original
    );
    assert_eq!(
        serde_json::to_value(restored.evidence(saved.id).unwrap()).unwrap(),
        evidence_records
    );
    let resumed = restored_service
        .provisional_import(&actor, pending.id)
        .unwrap();
    assert_eq!(resumed.files[0].received_bytes, ByteLength(2));
    let completed = restored_service
        .stage_provisional_import_chunk(&actor, pending.id, 0, 2, b"ta")
        .unwrap();
    assert_eq!(completed.phase, ImportPhase::Analyzing);
    assert_eq!(completed.files[0].digest, Some(Digest::sha256(b"data")));
    drop(restored_service);
    drop(restored);
    let independent_archive = root.path().join("independent-archive");
    let independent_state = root.path().join("independent-state");
    let independent_config = root.path().join("independent.toml");
    let configuration =
        format!("archive = {independent_archive:?}\nstate = {independent_state:?}\n");
    collector_store::restore_backup(
        &backup,
        &independent_archive,
        &independent_state,
        &independent_config,
        configuration.as_bytes(),
        collector_app::RestoreScope::ArchiveOnly,
    )
    .unwrap();
    assert!(!independent_state.join("private.sqlite").exists());
    let independent = Arc::new(Store::open(&independent_archive, &independent_state).unwrap());
    assert_ne!(independent.server_id().unwrap(), server_id);
    assert_eq!(independent.user_count().unwrap(), 0);
    assert!(Catalog::role(&*independent, viewer, collection.id).is_err());
    let new_owner = independent
        .create_user("new-owner", "a fresh long password", true)
        .unwrap();
    assert!(Catalog::role(&*independent, new_owner, collection.id).is_err());
    collector_app::LocalOwnershipRecoveryService::new(independent.clone())
        .recover_owner(collection.id, "new-owner")
        .unwrap();
    assert_eq!(
        Catalog::role(&*independent, new_owner, collection.id).unwrap(),
        Role::Owner
    );
    assert_eq!(
        serde_json::to_value(independent.item(unknown.id).unwrap().domain).unwrap(),
        serde_json::to_value(&unknown.domain).unwrap()
    );
    assert_eq!(
        serde_json::to_value(
            independent
                .metadata_authority(collection.id, saved.id)
                .unwrap()
        )
        .unwrap(),
        authority
    );
}

#[test]
fn recipe_and_metadata_authority_are_validated_before_v4_publication() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let invalid_authority = MetadataAuthorityRecord {
        resolution_policy: 2,
        current_candidates: None,
        inventory: None,
        collection_id: collection.id,
        item_id: saved.id,
        revision: Revision(1),
        authority: MetadataAuthority {
            field_overrides: vec![
                MetadataFieldOverride {
                    field: MetadataField::Title,
                    value: "one".into(),
                    language: None,
                },
                MetadataFieldOverride {
                    field: MetadataField::Title,
                    value: "two".into(),
                    language: None,
                },
            ],
            ..Default::default()
        },
        observations: vec![],
        display: None,
        updated_at: chrono::Utc::now(),
    };
    assert!(matches!(
        store.publish_metadata_authority(TransactionId::new(), invalid_authority, None),
        Err(Error::Invalid(_))
    ));

    let imported = reviewed_unattached_import(&service, &actor, collection.id, "recipe-source");
    service
        .enqueue_import_publication(&actor, imported.id, &command())
        .unwrap();
    service.run_next_job("recipe-source").unwrap();
    let source = store
        .recorded_source(
            collection.id,
            PackageScope::Representation(imported.representation_id),
        )
        .unwrap();
    let recipe = ConversionRecipe {
        id: RecipeId::new(),
        version: 1,
        settings: ConversionSettings::Flac { level: 5 },
        source_fingerprint: source,
        tracks: vec![ConversionTrack {
            position: 1,
            start: PcmFrame(0),
            length: PcmFrame(2),
        }],
        encoder: "flac".into(),
        encoder_version: "1.5.0".into(),
        input_format: PcmSampleFormat {
            sample_rate: 44100,
            channels: 2,
            bits_per_sample: 16,
            signed: true,
            little_endian: true,
        },
        output_format: PcmSampleFormat {
            sample_rate: 44100,
            channels: 2,
            bits_per_sample: 16,
            signed: true,
            little_endian: true,
        },
        digest: Digest::sha256(b"not canonical"),
    };
    assert!(matches!(
        store.publish_recipe(JobId::new(), collection.id, recipe.clone()),
        Err(Error::Invalid(_))
    ));
    let sealed = recipe.seal().unwrap();
    store
        .publish_recipe(JobId::new(), collection.id, sealed.clone())
        .unwrap();
    assert_eq!(store.recipe(sealed.id).unwrap().digest, sealed.digest);

    let authority = MetadataAuthorityRecord {
        resolution_policy: 2,
        current_candidates: None,
        inventory: None,
        collection_id: collection.id,
        item_id: saved.id,
        revision: Revision(1),
        authority: MetadataAuthority {
            retained_unknown_fields: std::collections::BTreeMap::from([(
                "future-authority".into(),
                RawJson::from_json(r#"{"ordered":[2,1],"number":1e+02}"#).unwrap(),
            )]),
            ..Default::default()
        },
        observations: vec![],
        display: None,
        updated_at: chrono::Utc::now(),
    };
    store
        .publish_metadata_authority(TransactionId::new(), authority, None)
        .unwrap();
    AdministrationPort::reindex(&*store).unwrap();
    let db = rusqlite::Connection::open(_root.path().join("state/catalog.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM conversion_recipes", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM metadata_authorities", [], |row| row
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        1
    );
    let encoded: String = db
        .query_row("SELECT record FROM metadata_authorities", [], |row| {
            row.get(0)
        })
        .unwrap();
    let rebuilt: MetadataAuthorityRecord = serde_json::from_str(&encoded).unwrap();
    assert_eq!(
        rebuilt.authority.retained_unknown_fields["future-authority"].get(),
        r#"{"ordered":[2,1],"number":1e+02}"#
    );
}

#[test]
fn metadata_authority_refresh_selection_replay_and_reindex_preserve_manual_and_raw_history() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let japanese = MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId("org.example.musicbrainz".into()),
            provider_record_id: "release-ja".into(),
            provider_record_version: Some("2026-09-15".into()),
        },
        title: MetadataText {
            value: "強い候補".into(),
            language: Some(LanguageTag::new("ja").unwrap()),
        },
        subtitle: None,
        artwork: None,
        complete_identity: true,
        strength: MatchStrength::Identifier,
        provider_priority: 20,
        observation: RawJson::from_json(r#"{"unknown":null,"number":1e+02}"#).unwrap(),
    };
    let english = MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId("org.example.names".into()),
            provider_record_id: "name-en".into(),
            provider_record_version: None,
        },
        title: MetadataText {
            value: "English candidate".into(),
            language: Some(LanguageTag::new("en").unwrap()),
        },
        subtitle: None,
        artwork: None,
        complete_identity: false,
        strength: MatchStrength::Name,
        provider_priority: 1,
        observation: RawJson::from_json(r#"{"provider_extra":[2,1]}"#).unwrap(),
    };
    let refresh = RefreshMetadataCommand {
        source_import: None,
        expected_revision: Revision(0),
        observation: MetadataRefreshObservation {
            id: ObservationId::new(),
            outcome: MetadataRefreshOutcome::Candidates,
            candidates: vec![english.clone(), japanese.clone()],
            raw_observation: RawJson::from_json(
                r#"{"response":{"unknown":null,"number":1e+02},"ordered":[2,1]}"#,
            )
            .unwrap(),
            observed_at: chrono::Utc::now(),
        },
    };
    let first = service
        .refresh_metadata(&actor, saved.id, refresh, &command())
        .unwrap();
    assert_eq!(
        first.display.as_ref().unwrap().title.value,
        "風の歌",
        "the existing inventory title becomes manual authority"
    );

    let mut altered = japanese.clone();
    altered.title.value = "Silently replaced".into();
    assert!(matches!(
        service.refresh_metadata(
            &actor,
            saved.id,
            RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(1),
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![altered],
                    raw_observation: RawJson::from_json("{}").unwrap(),
                    observed_at: chrono::Utc::now(),
                }
            },
            &command()
        ),
        Err(Error::Conflict)
    ));

    let cleared = service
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
    assert_eq!(cleared.display.as_ref().unwrap().title.value, "強い候補");

    let selected = service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(2),
                change: MetadataAuthorityChange::SelectCandidate {
                    candidate: english.identity.clone(),
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        selected.display.as_ref().unwrap().title.value,
        "English candidate"
    );
    assert!(matches!(
        service.update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(2),
                change: MetadataAuthorityChange::ClearSelectedCandidate,
            },
            &command(),
        ),
        Err(Error::Conflict)
    ));

    let outage_context = command();
    let outage = RefreshMetadataCommand {
        source_import: None,
        expected_revision: Revision(3),
        observation: MetadataRefreshObservation {
            id: ObservationId::new(),
            outcome: MetadataRefreshOutcome::Unavailable,
            candidates: vec![],
            raw_observation: RawJson::from_json(r#"{"error":"offline","unknown":{"kept":true}}"#)
                .unwrap(),
            observed_at: chrono::Utc::now(),
        },
    };
    let after_outage = service
        .refresh_metadata(&actor, saved.id, outage.clone(), &outage_context)
        .unwrap();
    let replayed = service
        .refresh_metadata(&actor, saved.id, outage, &outage_context)
        .unwrap();
    assert_eq!(replayed.revision, after_outage.revision);
    assert_eq!(
        replayed.display.as_ref().unwrap().title.value,
        "English candidate",
        "a selected historical candidate survives a provider outage"
    );
    let changed_replay = RefreshMetadataCommand {
        source_import: None,
        expected_revision: Revision(3),
        observation: MetadataRefreshObservation {
            id: ObservationId::new(),
            outcome: MetadataRefreshOutcome::Unavailable,
            candidates: vec![],
            raw_observation: RawJson::from_json(r#"{"error":"different"}"#).unwrap(),
            observed_at: chrono::Utc::now(),
        },
    };
    let changed_replay =
        service.refresh_metadata(&actor, saved.id, changed_replay, &outage_context);
    assert!(
        matches!(changed_replay, Err(Error::IdempotencyConflict)),
        "changed replay returned {changed_replay:?}"
    );

    let curator_user = store
        .create_user("metadata-curator", "another long password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, curator_user, Role::Curator).unwrap();
    let curator = Principal {
        user_id: curator_user,
        administrator: false,
        device_id: None,
    };
    let curator_context = command();
    let curator_update = UpdateMetadataAuthorityCommand {
        expected_revision: Revision(4),
        change: MetadataAuthorityChange::SetFieldOverride {
            field: MetadataField::Subtitle,
            value: "Curator note".into(),
            language: Some(LanguageTag::new("en").unwrap()),
        },
    };
    service
        .update_metadata_authority(&curator, saved.id, curator_update.clone(), &curator_context)
        .unwrap();
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        curator_user,
        Revision(1),
        None,
    )
    .unwrap();
    assert!(matches!(
        service.update_metadata_authority(&curator, saved.id, curator_update, &curator_context,),
        Err(Error::NotFound)
    ));

    AdministrationPort::reindex(&*store).unwrap();
    let rebuilt = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(rebuilt.revision, Revision(5));
    assert_eq!(rebuilt.candidates.len(), 2);
    assert_eq!(rebuilt.display.title.value, "English candidate");
    assert_eq!(
        rebuilt
            .candidates
            .iter()
            .find(|candidate| candidate.identity == japanese.identity)
            .unwrap()
            .observation
            .get(),
        r#"{"unknown":null,"number":1e+02}"#
    );

    let authority_files = files_named(&root.path().join("archive"), "record.v4.json");
    assert!(authority_files.iter().any(|path| {
        std::fs::read_to_string(path).is_ok_and(|body| {
            body.contains(r#""number":1e+02"#) && body.contains(r#""ordered":[2,1]"#)
        })
    }));

    let stranger = Principal {
        user_id: store
            .create_user("metadata-stranger", "another long password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.update_metadata_authority(
            &stranger,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(5),
                change: MetadataAuthorityChange::ClearSelectedCandidate,
            },
            &command(),
        ),
        Err(Error::NotFound)
    ));

    let archive = root.path().join("archive");
    let state = root.path().join("state");
    drop(service);
    drop(store);
    let reopened = Arc::new(Store::open(archive, state).unwrap());
    let reopened_service = CollectionService::new(reopened, Arc::new(Registry::builtins()));
    let rebuilt = reopened_service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(rebuilt.revision, Revision(5));
    assert_eq!(rebuilt.display.title.value, "English candidate");
}

#[test]
fn metadata_provider_jobs_publish_art_before_refresh_and_preserve_manual_authority() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let release_id = "00000000-0000-4000-8000-000000000001";
    let mb_body = format!(
        r#"{{"releases":[{{"id":"{release_id}","title":"Provider title","artist-credit":[{{"name":"Provider Artist","artist":{{"id":"00000000-0000-4000-8000-000000000002","name":"Provider Artist"}}}}],"text-representation":{{"language":"eng","script":"Latn"}},"media":[{{"id":"00000000-0000-4000-8000-000000000099","track-count":1,"discs":[{{"id":"known-disc","offset-count":1,"sectors":1000,"offsets":[150]}}]}}],"release-group":{{"id":"00000000-0000-4000-8000-000000000003","title":"Group"}},"raw-number":1e+02}}],"count":1}}"#
    )
    .into_bytes();
    let mb_server = metadata_fixture_server(vec![
        ("200 OK\r\nContent-Type: application/json", mb_body),
        (
            "404 Not Found\r\nContent-Type: text/html",
            b"<html>Not found</html>".to_vec(),
        ),
    ]);
    let musicbrainz = Arc::new(
        MusicBrainzProvider::with_test_origin(
            "junk-collector-test/0.1 (test@example.invalid)",
            &mb_server.origin,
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
    let valid_art = encoded.into_inner();
    let caa_server = metadata_fixture_server(vec![
        ("200 OK\r\nContent-Type: image/png", valid_art.clone()),
        (
            "200 OK\r\nContent-Type: image/png",
            b"not an image".to_vec(),
        ),
    ]);
    let cover_art = Arc::new(
        CoverArtArchiveProvider::with_test_origins(
            "junk-collector-test/0.1 (test@example.invalid)",
            &caa_server.origin,
            &[caa_server.origin.as_str()],
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let service = service
        .with_streaming_provider(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            Arc::new(collector_app::BoundedProviderAdapter(musicbrainz.clone())),
        )
        .unwrap()
        .with_catalog_parser(
            ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
            musicbrainz,
        )
        .unwrap()
        .with_streaming_provider(
            ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
            cover_art.clone(),
        )
        .unwrap()
        .with_catalog_parser(
            ModuleId(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into()),
            cover_art,
        )
        .unwrap();

    let mb_context = command();
    let mb_job = service
        .enqueue_musicbrainz_metadata_acquisition(
            &actor,
            saved.id,
            collector_modules::music::MusicBrainzQuery::DiscId {
                disc_id: "known-disc".into(),
                refresh: true,
            },
            &mb_context,
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    assert_eq!(
        service
            .enqueue_musicbrainz_metadata_acquisition(
                &actor,
                saved.id,
                collector_modules::music::MusicBrainzQuery::DiscId {
                    disc_id: "known-disc".into(),
                    refresh: true
                },
                &mb_context
            )
            .unwrap(),
        mb_job
    );
    assert!(matches!(
        service.enqueue_musicbrainz_metadata_acquisition(
            &actor,
            saved.id,
            collector_modules::music::MusicBrainzQuery::Search {
                query: "different".into(),
                refresh: true
            },
            &mb_context
        ),
        Err(Error::IdempotencyConflict)
    ));
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, mb_job).unwrap().state,
        JobState::Completed
    );

    let art_job = service
        .enqueue_cover_art_acquisition(
            &actor,
            saved.id,
            collector_modules::music::CoverArtArchiveQuery::Image {
                release_id: release_id.into(),
                image_id: "12345".into(),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let provider_art = service
        .publish_provider_artwork(
            &actor,
            saved.id,
            PublishProviderArtworkCommand {
                snapshot_id: SnapshotId(art_job.0),
            },
            &command(),
        )
        .unwrap();
    assert!(!provider_art.deleted);
    assert_eq!(provider_art.asset.file.digest, Digest::sha256(&valid_art));

    let manual = service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id: saved.id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Manual cover".into(),
            },
            &valid_art,
            &command(),
        )
        .unwrap();
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetArtworkChoice {
                    asset_id: manual.id,
                },
            },
            &command(),
        )
        .unwrap();

    let refreshed = service
        .refresh_provider_metadata(
            &actor,
            saved.id,
            RefreshProviderMetadataCommand {
                expected_revision: Revision(1),
                snapshot_id: SnapshotId(mb_job.0),
                source_observation_id: None,
                artwork: vec![ProviderArtworkLink {
                    provider_record_id: release_id.into(),
                    asset_id: provider_art.asset.id,
                }],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        refreshed.display.as_ref().unwrap().title.value,
        "風の歌",
        "provider refresh cannot replace the inventory-derived manual title"
    );
    assert_eq!(
        refreshed.display.as_ref().unwrap().artwork,
        Some(manual.id),
        "automatic provider artwork cannot replace an explicit choice"
    );
    assert_eq!(refreshed.observations.len(), 1);
    assert_ne!(refreshed.observations[0].id.0, mb_job.0);
    assert!(
        refreshed.observations[0]
            .raw_observation
            .get()
            .contains("1e+02")
    );
    assert_eq!(
        refreshed.observations[0].candidates[0].artwork,
        Some(provider_art.asset.id)
    );
    assert!(
        refreshed.observations[0].candidates[0]
            .identity
            .provider_record_version
            .as_deref()
            .unwrap()
            .starts_with("sha256:")
    );

    let bad_job = service
        .enqueue_cover_art_acquisition(
            &actor,
            saved.id,
            collector_modules::music::CoverArtArchiveQuery::Image {
                release_id: release_id.into(),
                image_id: "67890".into(),
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    assert!(
        service
            .publish_provider_artwork(
                &actor,
                saved.id,
                PublishProviderArtworkCommand {
                    snapshot_id: SnapshotId(bad_job.0),
                },
                &command(),
            )
            .is_err()
    );
    assert_eq!(
        service
            .metadata_view(&actor, saved.id)
            .unwrap()
            .display
            .artwork,
        Some(manual.id),
        "failed artwork decoding leaves the previous active artwork usable"
    );

    let missing = service
        .enqueue_musicbrainz_metadata_acquisition(
            &actor,
            saved.id,
            collector_modules::music::MusicBrainzQuery::Search {
                query: "missing".into(),
                refresh: true,
            },
            &command(),
        )
        .unwrap();
    provider_drain(&service);
    let no_match = service
        .refresh_provider_metadata(
            &actor,
            saved.id,
            RefreshProviderMetadataCommand {
                expected_revision: Revision(2),
                snapshot_id: SnapshotId(missing.0),
                source_observation_id: None,
                artwork: vec![],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        no_match.observations[0].outcome,
        MetadataRefreshOutcome::NoMatch
    );
    assert_eq!(no_match.display.as_ref().unwrap().artwork, Some(manual.id));
    assert!(
        no_match.observations[0]
            .raw_observation
            .get()
            .contains(&missing.to_string())
    );

    // Equivalent historical response IDs do not create another no-data occurrence.
    let mut legacy = store
        .snapshot(SnapshotQuery {
            collection_id: collection.id,
            snapshot_id: SnapshotId(missing.0),
        })
        .unwrap();
    let mut payload = Vec::new();
    store
        .snapshot_bytes(SnapshotQuery {
            collection_id: collection.id,
            snapshot_id: legacy.id,
        })
        .unwrap()
        .read_to_end(&mut payload)
        .unwrap();
    legacy.id = SnapshotId::new();
    legacy.acquisition_key = None;
    let alias = legacy.id;
    let claim = snapshot_claim(&store, collection.id);
    store
        .publish_snapshot(
            &claim,
            legacy,
            &mut std::io::Cursor::new(payload),
            &mut || Ok(false),
        )
        .unwrap();
    store
        .complete_job(claim.id, &claim.claim_token, serde_json::json!({}))
        .unwrap();
    let unchanged = service
        .refresh_provider_metadata(
            &actor,
            saved.id,
            RefreshProviderMetadataCommand {
                expected_revision: no_match.revision,
                snapshot_id: alias,
                source_observation_id: None,
                artwork: vec![],
            },
            &command(),
        )
        .unwrap();
    assert_eq!(unchanged.revision, no_match.revision);
    assert_eq!(unchanged.observations, no_match.observations);

    AdministrationPort::reindex(&*store).unwrap();
    let rebuilt = service.metadata_view(&actor, saved.id).unwrap();
    assert_eq!(rebuilt.display.artwork, Some(manual.id));
    assert_eq!(rebuilt.candidates.len(), 1);
    assert!(
        files_named(&root.path().join("archive"), "record.v4.json")
            .iter()
            .any(|path| std::fs::read_to_string(path).is_ok_and(|body| body.contains("1e+02")))
    );
}

#[test]
fn revoked_curator_grant_before_import_commit_fails_without_publication() {
    let (_root, store, owner, service, collection) = setup();
    let curator_id = store
        .create_user("processing-curator", "a curator password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, curator_id, Role::Curator).unwrap();
    let curator = Principal {
        user_id: curator_id,
        administrator: false,
        device_id: None,
    };
    let reviewed = reviewed_unattached_import(&service, &curator, collection.id, "revoked-before");
    let job = service
        .enqueue_import_publication(&curator, reviewed.id, &command())
        .unwrap();
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        curator_id,
        Revision(1),
        None,
    )
    .unwrap();
    assert!(service.run_next_job("revoked-worker").unwrap());
    assert_eq!(service.job(&curator, job).unwrap().state, JobState::Failed);
    assert!(matches!(
        Catalog::capture(&*store, reviewed.capture_id),
        Err(Error::NotFound)
    ));
    assert!(service.collections(&owner).is_ok());
}

#[test]
fn revoked_grant_after_import_commit_does_not_block_reconciliation() {
    let (root, store, _owner, service, collection) = setup();
    let curator_id = store
        .create_user("post-commit-curator", "a curator password", false)
        .unwrap();
    Catalog::grant(&*store, collection.id, curator_id, Role::Curator).unwrap();
    let curator = Principal {
        user_id: curator_id,
        administrator: false,
        device_id: None,
    };
    let reviewed = reviewed_unattached_import(&service, &curator, collection.id, "revoked-after");
    let job = service
        .enqueue_import_publication(&curator, reviewed.id, &command())
        .unwrap();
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
    let crashing_service = CollectionService::new(crashing.clone(), Arc::new(Registry::builtins()));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crashing_service.run_next_job("old-worker")
        }))
        .is_err()
    );
    drop(crashing_service);
    drop(crashing);

    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    AccessPort::set_grant(
        &*reopened,
        UserId::new(),
        collection.id,
        curator_id,
        Revision(1),
        None,
    )
    .unwrap();
    let recovered = CollectionService::new(reopened.clone(), Arc::new(Registry::builtins()));
    assert!(recovered.run_next_job("new-worker").unwrap());
    assert_eq!(
        recovered.job(&curator, job).unwrap().state,
        JobState::Completed
    );
    assert!(Catalog::capture(&*reopened, reviewed.capture_id).is_ok());
}

#[test]
fn historical_domain_authority_rebuilds_without_rewriting_original_records() {
    let (root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    store
        .publish_metadata_authority(
            TransactionId::new(),
            MetadataAuthorityRecord {
                resolution_policy: 2,
                current_candidates: None,
                inventory: None,
                collection_id: collection.id,
                item_id: saved.id,
                revision: Revision(1),
                authority: MetadataAuthority::default(),
                observations: vec![],
                display: None,
                updated_at: chrono::Utc::now(),
            },
            None,
        )
        .unwrap();
    let path = files_named(&root.path().join("archive"), "record.v4.json").remove(0);
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["authority"]["field_overrides"] = serde_json::json!([
        {"field":"artist","value":"Original artist","language":"ja"},
        {"field":"platform","value":"Original platform","language":"en"}
    ]);
    let original = serde_json::to_vec_pretty(&record).unwrap();
    std::fs::write(&path, &original).unwrap();
    let manifest_path = path.with_file_name("manifest.v4.toml");
    let mut manifest: toml::Value =
        toml::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["record_sha256"] = toml::Value::String(Digest::sha256(&original).hex);
    std::fs::write(&manifest_path, toml::to_string(&manifest).unwrap()).unwrap();
    let original_manifest = std::fs::read(&manifest_path).unwrap();
    drop(service);
    drop(store);
    let rebuilt =
        Store::open(root.path().join("archive"), root.path().join("fresh-state")).unwrap();
    AdministrationPort::reindex(&rebuilt).unwrap();
    let db = rusqlite::Connection::open(root.path().join("fresh-state/catalog.sqlite")).unwrap();
    let body: String = db
        .query_row(
            "SELECT record FROM metadata_authorities WHERE id=?",
            [saved.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let decoded: MetadataAuthorityRecord = serde_json::from_str(&body).unwrap();
    assert!(decoded.authority.field_overrides.is_empty());
    assert!(decoded.authority.domain_overrides.is_none());
    assert_eq!(decoded.authority.preserved_field_overrides.len(), 2);
    assert_eq!(
        decoded.authority.preserved_field_overrides[0]
            .value()
            .unwrap()["language"],
        "ja"
    );
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert_eq!(std::fs::read(manifest_path).unwrap(), original_manifest);
}

#[test]
fn album_requests_from_another_curator_keep_job_details_private_and_respect_role_changes() {
    let (_root, store, actor, service, collection) = setup();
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
    let owner_batch = service
        .prepare_music_album(&actor, saved.id, request.clone(), &command())
        .unwrap();
    service.run_next_job("owner-admission").unwrap();
    for _ in 1..collector_app::MAX_ACTIVE_MUSIC_PREPARATION_BATCHES {
        service
            .prepare_music_album(&actor, saved.id, request.clone(), &command())
            .unwrap();
    }
    assert!(matches!(
        service.prepare_music_album(&actor, saved.id, request.clone(), &command()),
        Err(Error::Unavailable(_))
    ));
    service
        .cancel_music_preparation_batch(&actor, owner_batch.batch_id, &command())
        .unwrap();
    service
        .prepare_music_album(&actor, saved.id, request.clone(), &command())
        .unwrap();
    let oldest_live = service
        .music_preparation_batches(&actor, saved.id)
        .unwrap()
        .into_iter()
        .filter(|batch| !batch.cancelled_by_user)
        .min_by_key(|batch| (batch.created_at, batch.batch_id))
        .unwrap()
        .batch_id;
    let mut rolling = service.music_preparation_batches(&actor, saved.id).unwrap()[0].batch_id;
    for _ in 0..52 {
        service
            .cancel_music_preparation_batch(&actor, rolling, &command())
            .unwrap();
        rolling = service
            .prepare_music_album(&actor, saved.id, request.clone(), &command())
            .unwrap()
            .batch_id;
    }
    let history = service.music_preparation_batches(&actor, saved.id).unwrap();
    assert_eq!(history.len(), 50);
    assert!(
        history.iter().any(|batch| batch.batch_id == oldest_live),
        "cancelled shared history displaced unfinished work"
    );
    let user = store
        .create_user("other-curator", "a long other password", false)
        .unwrap();
    store.grant(collection.id, user, Role::Curator).unwrap();
    let curator = Principal {
        user_id: user,
        administrator: false,
        device_id: None,
    };
    let other_batch = service
        .prepare_music_album(&curator, saved.id, request, &command())
        .unwrap();
    assert_ne!(owner_batch.members[0].job_id, other_batch.members[0].job_id);
    assert!(matches!(
        service.music_preparation_batch(&curator, owner_batch.batch_id),
        Err(Error::NotFound)
    ));
    assert_eq!(
        service
            .music_preparation_batches(&curator, saved.id)
            .unwrap()
            .len(),
        1
    );
    AccessPort::set_grant(
        store.as_ref(),
        UserId::new(),
        collection.id,
        user,
        Revision(1),
        Some(Role::Viewer),
    )
    .unwrap();
    let view = service
        .music_preparation_batch(&curator, other_batch.batch_id)
        .unwrap();
    assert!(!view.can_cancel && !view.can_retry);
    assert!(matches!(
        service.cancel_music_preparation_batch(&curator, other_batch.batch_id, &command()),
        Err(Error::Forbidden)
    ));
}

#[test]
fn derivative_failed_validation_cancellation_and_revoked_authority_cannot_publish() {
    for mode in ["validation", "cancel", "revoke", "source"] {
        let (_root, store, actor, service, collection) = setup();
        let imported = derivative_import(&service, &actor, collection.id);
        let encoder = Arc::new(DerivativeFixtureEncoder::new());
        let service = service.with_audio_converter(encoder.clone());
        let job = service
            .prepare_music_derivative(
                &actor,
                imported.capture_id,
                derivative_command(&imported, 1),
                &command(),
            )
            .unwrap();
        match mode {
            "validation" => encoder.broken.store(true, Ordering::SeqCst),
            "cancel" => {
                let store = store.clone();
                let user = actor.user_id;
                *encoder.after_encode.lock().unwrap() = Some(Box::new(move || {
                    store.request_job_cancellation(job, user).unwrap()
                }));
            }
            "revoke" => {
                let other = store
                    .create_user("other-owner", "a long test password", false)
                    .unwrap();
                Catalog::grant(store.as_ref(), collection.id, other, Role::Owner).unwrap();
                let store = store.clone();
                let user = actor.user_id;
                *encoder.after_encode.lock().unwrap() = Some(Box::new(move || {
                    Catalog::grant(store.as_ref(), collection.id, user, Role::Viewer).unwrap()
                }));
            }
            "source" => {
                let store = store.clone();
                *encoder.after_encode.lock().unwrap() = Some(Box::new(move || {
                    let mut capture =
                        Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
                    let rev = capture.revision;
                    capture.representations[0].files[1].digest =
                        Digest::sha256(b"changed source record");
                    Catalog::save_capture(store.as_ref(), capture, rev).unwrap();
                }));
            }
            _ => unreachable!(),
        }
        service.run_next_job("derivative-denial").unwrap();
        assert_eq!(
            Catalog::capture(store.as_ref(), imported.capture_id)
                .unwrap()
                .representations
                .len(),
            1,
            "{mode}"
        );
        assert_eq!(
            service.job(&actor, job).unwrap().state,
            if mode == "cancel" {
                JobState::Cancelled
            } else {
                JobState::Failed
            }
        );
        if mode == "validation" {
            encoder.broken.store(false, Ordering::SeqCst);
            service.retry_job(&actor, job, &command()).unwrap();
            service.run_next_job("derivative-retry").unwrap();
            assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
        }
    }
}

#[test]
fn folder_discovery_is_authorized_disjoint_and_validates_paths() {
    let (_root, _store, actor, service, collection) = setup();
    let input = collector_app::DiscoverIngestCommand {
        directory: None,
        collection_id: collection.id,
        files: [
            "Dumps/disc1/disc.cue",
            "Dumps/disc1/disc.bin",
            "Dumps/disc2/disc.toc",
            "Dumps/disc2/disc.scram",
            "Dumps/disc2/disc.state",
            "Dumps/disc2/disc.subcode",
            "Dumps/readme.txt",
        ]
        .into_iter()
        .map(|name| UploadFile {
            visibility: Default::default(),
            name: name.into(),
            bytes: ByteLength(32),
            sha256: None,
        })
        .collect(),
    };
    // The one discovery path every importer uses.
    let discovered = service
        .discover_bulk_intake(&actor, input.clone(), &command())
        .unwrap();
    let page = service
        .intake_discovery_page(&actor, discovered.id, None, None)
        .unwrap();
    assert_eq!(page.unassigned_files.items, vec!["Dumps/readme.txt"]);
    assert_eq!(page.packages.items.len(), 2);
    assert_eq!(page.packages.items[0].files.len(), 2);
    assert_eq!(page.packages.items[1].files.len(), 4);
    assert!(
        page.packages
            .items
            .iter()
            .all(|package| package.anchors.len() == 1)
    );
    let outsider = Principal {
        user_id: UserId::new(),
        administrator: false,
        device_id: None,
    };
    assert!(
        service
            .discover_bulk_intake(&outsider, input.clone(), &command())
            .is_err()
    );
    let mut malicious = input.clone();
    malicious.files[0].name = "../outside.cue".into();
    assert!(
        service
            .discover_bulk_intake(&actor, malicious, &command())
            .is_err()
    );
    let mut duplicate = input;
    duplicate.files[1].name = "Dumps/disc1/DISC.CUE".into();
    assert!(
        service
            .discover_bulk_intake(&actor, duplicate, &command())
            .is_err()
    );
}

#[test]
fn history_filters_dismissal_clear_recovery_and_authorization() {
    use collector_app::{WorkHistoryAction as A, WorkHistoryCommand as C, WorkQuery, WorkTarget};
    let clock = Arc::new(TestClock::new(1_900_000_000));
    let (root, store, actor, service, collection) = setup_with_clock(Some(clock.clone()));
    let first = staged_import(&service, &actor, collection.id, "first package");
    clock.advance(10);
    let second = reviewed_unattached_import(&service, &actor, collection.id, "second package");
    let job = service
        .enqueue_import_publication(&actor, second.id, &command())
        .unwrap();
    service.run_next_job("publish").unwrap();
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    let q = WorkQuery {
        limit: Some(1),
        ..Default::default()
    };
    let page = service.work_history(&actor, q.clone()).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name, "second package");
    assert_eq!(page.items[0].status, "completed");
    let cursor = page.next_cursor.unwrap();
    clock.advance(10);
    let third = staged_import(&service, &actor, collection.id, "third package");
    let older = service
        .work_history(
            &actor,
            WorkQuery {
                cursor: Some(cursor),
                ..q
            },
        )
        .unwrap();
    assert_eq!(older.items[0].name, "first package");
    assert!(older.next_cursor.is_none());
    assert_eq!(
        service
            .work_history(
                &actor,
                WorkQuery {
                    search: "DISC.BIN".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .len(),
        3
    );
    assert_eq!(
        service
            .work_history(
                &actor,
                WorkQuery {
                    status: "needs_input".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .len(),
        2
    );
    assert!(
        service
            .work_history(
                &actor,
                WorkQuery {
                    search: "received_bytes".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .is_empty(),
        "search must match file names, not storage JSON field names"
    );
    let published = WorkTarget::Import(second.id);
    let dismiss = C {
        target: published.clone(),
        action: A::Dismiss,
    };
    let receipt = command();
    service
        .change_work_history(&actor, dismiss.clone(), &receipt)
        .unwrap();
    service
        .change_work_history(&actor, dismiss, &receipt)
        .unwrap();
    assert_eq!(
        service
            .work_history(&actor, WorkQuery::default())
            .unwrap()
            .items
            .len(),
        2
    );
    assert_eq!(
        service
            .work_history(
                &actor,
                WorkQuery {
                    archived: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .len(),
        1
    );
    // An entry's import history lists imports only, cleared or not.
    let imports = service
        .work_history(
            &actor,
            WorkQuery {
                kind: "import".into(),
                include_archived: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(imports.items.len(), 3);
    assert!(imports.items.iter().any(|entry| entry.archived));
    assert!(
        imports
            .items
            .iter()
            .all(|entry| matches!(entry.target, WorkTarget::Import(_)))
    );
    assert!(
        service
            .work_history(
                &actor,
                WorkQuery {
                    kind: "accuraterip_check".into(),
                    include_archived: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .items
            .is_empty()
    );
    assert!(Catalog::capture(&*store, second.capture_id).is_ok());
    assert!(
        service
            .change_work_history(
                &actor,
                C {
                    target: published.clone(),
                    action: A::Discard
                },
                &command()
            )
            .is_err()
    );
    service
        .change_work_history(
            &actor,
            C {
                target: published,
                action: A::Restore,
            },
            &command(),
        )
        .unwrap();
    let target = WorkTarget::Import(first.id);
    assert!(
        service
            .change_work_history(
                &actor,
                C {
                    target: target.clone(),
                    action: A::Dismiss
                },
                &command()
            )
            .is_err()
    );
    service
        .change_work_history(
            &actor,
            C {
                target: target.clone(),
                action: A::CancelAndClear,
            },
            &command(),
        )
        .unwrap();
    assert!(
        service
            .stage_provisional_import_chunk(&actor, first.id, 0, 0, b"data")
            .is_err()
    );
    assert!(
        service
            .enqueue_import_analysis(
                &actor,
                first.id,
                ModuleId("org.junk.music".into()),
                &command()
            )
            .is_err()
    );
    let user = store
        .create_user("another-work-user", "another very long password", false)
        .unwrap();
    store.grant(collection.id, user, Role::Curator).unwrap();
    let other = Principal {
        user_id: user,
        administrator: false,
        device_id: None,
    };
    assert!(
        service
            .work_history(&other, WorkQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    assert!(matches!(
        service.work_history_entry(&other, &target),
        Err(Error::NotFound)
    ));
    assert!(
        service
            .change_work_history(
                &other,
                C {
                    target: target.clone(),
                    action: A::Restore
                },
                &command()
            )
            .is_err()
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    service.resume_guided_ingests().unwrap();
    let cleared = service.work_history_entry(&actor, &target).unwrap();
    assert!(cleared.archived);
    assert!(!cleared.clear_pending);
    assert_eq!(cleared.reclaimed_bytes, 4);
    assert_eq!(cleared.pending_bytes, 0);
    assert!(
        !root
            .path()
            .join("state/imports")
            .join(first.id.to_string())
            .exists()
    );
    assert!(
        root.path()
            .join("state/imports")
            .join(third.id.to_string())
            .exists()
    );
    service
        .change_work_history(
            &actor,
            C {
                target,
                action: A::Restore,
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        service.provisional_import(&actor, first.id).unwrap().phase,
        ImportPhase::Cancelled
    );
    assert!(Catalog::capture(&*store, second.capture_id).is_ok());
    let failed_target = WorkTarget::Import(third.id);
    service
        .change_work_history(
            &actor,
            C {
                target: failed_target.clone(),
                action: A::CancelAndClear,
            },
            &command(),
        )
        .unwrap();
    let dir = root.path().join("state/imports").join(third.id.to_string());
    let retained = dir.with_extension("retained");
    std::fs::rename(&dir, &retained).unwrap();
    std::fs::write(&dir, b"blocked cleanup fixture").unwrap();
    service.resume_guided_ingests().unwrap();
    let failed = service.work_history_entry(&actor, &failed_target).unwrap();
    assert!(failed.clear_pending);
    assert!(!failed.archived);
    assert!(failed.cleanup_error.is_some());
    assert_eq!(failed.pending_bytes, 4);
    assert!(failed.actions.contains(&A::RetryCleanup));
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(&retained, &dir).unwrap();
    service
        .change_work_history(
            &actor,
            C {
                target: failed_target.clone(),
                action: A::RetryCleanup,
            },
            &command(),
        )
        .unwrap();
    service.resume_guided_ingests().unwrap();
    let settled = service.work_history_entry(&actor, &failed_target).unwrap();
    assert!(settled.archived);
    assert_eq!(settled.reclaimed_bytes, 4);
    let repeated = store.cleanup_import(third.id).unwrap();
    assert_eq!(repeated.reclaimed_bytes, ByteLength(4));
    assert_eq!(repeated.pending_bytes, ByteLength(0));
    assert_eq!(
        service
            .work_history_entry(&actor, &failed_target)
            .unwrap()
            .reclaimed_bytes,
        4
    );
    assert!(Catalog::capture(&*store, second.capture_id).is_ok());
    let retry_import = reviewed_unattached_import(&service, &actor, collection.id, "retry fence");
    let retry_job = service
        .enqueue_import_publication(&actor, retry_import.id, &command())
        .unwrap();
    let claim = store.claim_job("fixture", 60).unwrap().unwrap();
    assert_eq!(claim.id, retry_job);
    store
        .fail_job(claim.id, &claim.claim_token, "first failed attempt")
        .unwrap();
    let retry_target = WorkTarget::Import(retry_import.id);
    service
        .change_work_history(
            &actor,
            C {
                target: retry_target.clone(),
                action: A::Dismiss,
            },
            &command(),
        )
        .unwrap();
    assert!(service.retry_job(&actor, retry_job, &command()).is_err());
    service
        .change_work_history(
            &actor,
            C {
                target: retry_target,
                action: A::Restore,
            },
            &command(),
        )
        .unwrap();
    service.retry_job(&actor, retry_job, &command()).unwrap();
    service.run_next_job("restored retry").unwrap();
    assert_eq!(
        service.job(&actor, retry_job).unwrap().state,
        JobState::Completed
    );
}

#[test]
fn clean_reimport_reuses_validated_originals_preserves_authority_and_survives_restart() {
    let (root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    assert_eq!(original.captures.len(), 1);
    let old = &original.captures[0];
    let representation = &old.representations[0];
    let authority = service
        .update_metadata_authority(
            &actor,
            original.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "My chosen title".into(),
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
    );
    let request = StartIngestCommand {
        purchase: None,
        clean_reimport: Some(collector_app::CleanReimportOptions {
            replace_captures: vec![old.id],
            retained_representation: Some(representation.id),
            reset_metadata: false,
            reset_artwork: false,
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
    };
    let key = command();
    let accepted = service.start_ingest(&actor, request.clone(), &key).unwrap();
    let id = accepted.imports[0].import_id;
    assert_eq!(
        store.item(original.id).unwrap().captures[0].id,
        old.id,
        "old usable capture disappeared before replacement"
    );
    assert_eq!(
        service
            .item_presented(&actor, original.id)
            .unwrap()
            .reimport_import_id,
        Some(id),
        "a replacement under way is presented"
    );
    assert_eq!(
        service
            .start_ingest(&actor, request.clone(), &key)
            .unwrap()
            .imports[0]
            .import_id,
        id
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    drain_reimport(&service);
    let detail = service.ingest_detail(&actor, id).unwrap();
    assert_eq!(
        detail.import.phase,
        ImportPhase::Published,
        "{:?}",
        detail.summary
    );
    let replaced = store.item(original.id).unwrap();
    assert_eq!(replaced.captures.len(), 1);
    assert_ne!(replaced.captures[0].id, old.id);
    // The new import is named as a re-run of the saved originals, which
    // were first uploaded; nothing was uploaded this time.
    assert_eq!(
        service
            .item_presented(&actor, original.id)
            .unwrap()
            .captures[0]
            .origin,
        Some(collector_app::CaptureSource::SavedOriginals {
            first: Some(collector_app::FirstImportSource::Upload)
        })
    );
    assert_eq!(
        service
            .item_presented(&actor, original.id)
            .unwrap()
            .reimport_import_id,
        None,
        "a finished replacement is no longer presented as under way"
    );
    assert_eq!(
        replaced.captures[0].representations[0].files[0].digest,
        Digest::sha256(b"data")
    );
    assert_eq!(replaced.title, original.title);
    assert_eq!(replaced.wishlist, original.wishlist);
    assert_eq!(
        service
            .metadata_view(&actor, original.id)
            .unwrap()
            .display
            .title
            .value,
        "My chosen title"
    );
    assert!(store.capture(old.id).is_ok(), "historical originals lost");
    let mut media = service
        .representation(&actor, original.id, representation.id, 0)
        .unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut media.reader, &mut bytes).unwrap();
    assert_eq!(bytes, b"data");
    store.reindex().unwrap();
    assert_eq!(
        store.item(original.id).unwrap().captures[0].id,
        replaced.captures[0].id
    );
    assert_eq!(
        service.start_ingest(&actor, request, &key).unwrap().imports[0].import_id,
        id
    );
}

#[test]
fn clean_reimport_preserves_artwork_by_default_and_resets_only_explicit_authority() {
    let (_root, store, actor, service, collection) = setup();
    let original = reimport_original(&store, &service, &actor, collection.id);
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(24, 24, image::Rgb([12, 34, 56]))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let image_bytes = encoded.into_inner();
    let artwork = service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item {
                    item_id: original.id,
                },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Chosen cover".into(),
            },
            &image_bytes,
            &command(),
        )
        .unwrap();
    let authority = service
        .update_metadata_authority(
            &actor,
            original.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetArtworkChoice {
                    asset_id: artwork.id,
                },
            },
            &command(),
        )
        .unwrap();
    let original = store.item(original.id).unwrap();
    let mut request = reimport_retained_command(&service, &actor, &original);
    request
        .clean_reimport
        .as_mut()
        .unwrap()
        .expected_metadata_revision = authority.revision;
    service.start_ingest(&actor, request, &command()).unwrap();
    drain_reimport(&service);
    assert_eq!(
        service
            .metadata_view(&actor, original.id)
            .unwrap()
            .authority
            .artwork_choice,
        Some(artwork.id)
    );
    let mut request =
        reimport_retained_command(&service, &actor, &store.item(original.id).unwrap());
    let options = request.clean_reimport.as_mut().unwrap();
    options.expected_metadata_revision = authority.revision;
    options.reset_artwork = true;
    service.start_ingest(&actor, request, &command()).unwrap();
    drain_reimport(&service);
    store.reindex().unwrap();
    assert_eq!(
        service
            .metadata_view(&actor, original.id)
            .unwrap()
            .authority
            .artwork_choice,
        None
    );
    let late_art = ContentPort::create_asset(
        store.as_ref(),
        AssetId::new(),
        CreateAssetCommand {
            collection_id: collection.id,
            subject: AssetSubject::Item {
                item_id: original.id,
            },
            kind: AssetKind::Cover,
            visibility: Visibility::Shared,
            alt_text: "Late old provider image".into(),
        },
        &image_bytes,
        collector_app::AssetWriteContext::Item(collector_app::ItemEffectContext {
            item_id: original.id,
            generation: original.lifecycle.generation,
            source: collector_app::ItemEffectSource::Command,
        }),
    );
    assert!(
        matches!(late_art, Err(Error::Conflict)),
        "late artwork crossed the writer generation fence"
    );
    assert!(
        service
            .asset(&actor, original.id, artwork.id, false)
            .is_ok(),
        "reset deleted artwork bytes"
    );
}

#[test]
fn grouped_discs_keep_automatic_title_authority_through_failed_retry_and_reindex() {
    grouped_disc_publication_case(true, false, false, false);
}

#[test]
fn intake_group_rejects_mixed_automatic_and_manual_title_authority_before_admission() {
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
                automatic_metadata: true,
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
                    visibility: None,
                    name: "disc.bin".into(),
                    bytes: ByteLength(0),
                    sha256: None,
                }],
                anchor_file_index: None,
            },
            destination: IntakeDestination::AlbumGroup {
                key: "Album".into(),
                title: (position == 1).then(|| "Manual title".into()),
                copy_key: "Purchased copy A".into(),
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
}

#[test]
fn collection_lists_enforce_collection_roles_and_frozen_source_revisions() {
    use collector_app::{
        CollectionListChange as Change, CollectionListPort, CreateCollectionList, ListEntriesQuery,
        ListSourceRevision, UpdateCollectionList,
    };
    let (_root, store, actor, service, collection) = setup();
    let curator = Principal {
        user_id: store
            .create_user("list-curator", "another long password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    Catalog::grant(
        store.as_ref(),
        collection.id,
        curator.user_id,
        Role::Curator,
    )
    .unwrap();
    let list = service
        .create_collection_list(
            &curator,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Shared".into(),
            },
            &command(),
        )
        .unwrap();
    let album = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let imported = derivative_import(&service, &actor, collection.id);
    let mut capture = Catalog::capture(store.as_ref(), imported.capture_id).unwrap();
    let revision = capture.revision;
    capture.association.item_id = Some(album.id);
    Catalog::save_capture(store.as_ref(), capture, revision).unwrap();
    let appended = service
        .update_collection_list(
            &curator,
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
        .unwrap();
    let mut forged = store.collection_list(list.id).unwrap();
    forged.revision = Revision(appended.revision.0 + 1);
    assert!(matches!(
        store.publish_collection_list(
            curator.user_id,
            forged.clone(),
            appended.revision,
            vec![ListSourceRevision {
                item_id: album.id,
                item_revision: Revision(900),
                metadata_revision: Revision(0),
                captures: vec![]
            }]
        ),
        Err(Error::Conflict)
    ));
    Catalog::grant(store.as_ref(), collection.id, curator.user_id, Role::Viewer).unwrap();
    assert!(
        !service
            .collection_list_view(
                &curator,
                collection.id,
                list.id,
                ListEntriesQuery {
                    cursor: None,
                    limit: None
                }
            )
            .unwrap()
            .list
            .can_edit
    );
    assert!(matches!(
        store.publish_collection_list(curator.user_id, forged, appended.revision, vec![]),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        service.update_collection_list(
            &curator,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: appended.revision,
                change: Change::Delete
            },
            &command()
        ),
        Err(Error::Forbidden)
    ));
    let outsider = Principal {
        user_id: store
            .create_user("list-outsider", "another long password", false)
            .unwrap(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.collection_list_view(
            &outsider,
            collection.id,
            list.id,
            ListEntriesQuery {
                cursor: None,
                limit: None
            }
        ),
        Err(Error::NotFound)
    ));
    let other = service
        .create_collection(
            &store
                .login("owner", "a long test password", "lists")
                .unwrap()
                .1,
            typed_collection("Other"),
            &command(),
        )
        .unwrap();
    let foreign = save_inventory(&service, &actor, item(other.id), Revision(0)).unwrap();
    assert!(matches!(
        service.update_collection_list(
            &actor,
            collection.id,
            list.id,
            UpdateCollectionList {
                expected_revision: appended.revision,
                change: Change::Append {
                    item_id: foreign.id,
                    source_representation_id: None,
                    track_position: None
                }
            },
            &command()
        ),
        Err(Error::Forbidden)
    ));
}

#[test]
fn song_search_is_literal_unicode_paged_authorized_and_rebuilt_with_manual_metadata() {
    use collector_app::{MusicSearchQuery, UpdateMetadataAuthorityCommand};
    let (root, store, actor, service, collection) = setup();
    let mut inventory = item(collection.id);
    inventory.domain.payload =
        RawJson::from_value(serde_json::json!({"artist":"Ａｒｔｉｓｔ", "tracks":[
            {"position":1,"title":"Ｓｏｎｇ %_ Café","start":0,"length":588},
            {"position":2,"title":"Second song","start":588,"length":588}
        ]}));
    let saved = save_inventory(&service, &actor, inventory, Revision(0)).unwrap();
    let query = |search: &str, cursor: Option<String>, limit| MusicSearchQuery {
        search: Some(search.into()),
        cursor,
        limit: Some(limit),
    };
    let hit = service
        .music_search(
            &actor,
            collection.id,
            query("song %_ cafe\u{301}", None, 50),
        )
        .unwrap();
    assert_eq!(hit.items.len(), 1);
    assert_eq!(hit.items[0].song.item_id, saved.id);
    assert!(hit.items[0].sources.is_empty());
    let first = service
        .music_search(&actor, collection.id, query("song", None, 1))
        .unwrap();
    let second = service
        .music_search(
            &actor,
            collection.id,
            query("song", first.next_cursor.clone(), 1),
        )
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(second.items.len(), 1);
    assert_ne!(
        first.items[0].song.track_position,
        second.items[0].song.track_position
    );
    assert!(second.next_cursor.is_none());
    assert!(matches!(
        service.music_search(
            &actor,
            collection.id,
            query("different", first.next_cursor, 1)
        ),
        Err(Error::Invalid(_))
    ));
    let stranger = Principal {
        user_id: UserId::new(),
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        service.music_search(&stranger, collection.id, query("", None, 50)),
        Err(Error::NotFound)
    ));
    let authority = service.metadata_view(&actor, saved.id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            saved.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: authority.revision,
                change: MetadataAuthorityChange::SetDomainOverrides {
                    overrides: ModuleData {
                        module: ModuleId("org.junk.music".into()),
                        schema_version: 1,
                        payload: RawJson::from_value(serde_json::json!({"artist":"Manual Artist"})),
                    },
                },
            },
            &command(),
        )
        .unwrap();
    assert_eq!(
        service
            .music_search(&actor, collection.id, query("manual artist", None, 50))
            .unwrap()
            .items
            .len(),
        2
    );
    let mut edited = Catalog::item(store.as_ref(), saved.id).unwrap();
    let revision = edited.revision;
    edited.domain.payload = RawJson::from_value(
        serde_json::json!({"artist":"Later inventory artist", "tracks":[{"position":1,"title":"New song title","start":0,"length":588}]}),
    );
    save_inventory(&service, &actor, edited, revision).unwrap();
    assert_eq!(
        service
            .music_search(&actor, collection.id, query("new song title", None, 50))
            .unwrap()
            .items
            .len(),
        1
    );
    store.reindex().unwrap();
    assert_eq!(
        service
            .music_search(&actor, collection.id, query("new song title", None, 50))
            .unwrap()
            .items
            .len(),
        1
    );
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store, Arc::new(Registry::builtins()));
    assert_eq!(
        service
            .music_search(&actor, collection.id, query("new song title", None, 50))
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn unbound_enrollment_secret_gates_state_and_two_accounts_have_one_approval_winner() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Arc::new(
        Store::open_with_clock(
            root.path().join("archive"),
            root.path().join("state"),
            clock.clone(),
        )
        .unwrap(),
    );
    let first = store
        .create_user("first", "a sufficiently long password", true)
        .unwrap();
    let second = store
        .create_user("second", "a sufficiently long password", false)
        .unwrap();
    let pending = store.start_enrollment(None, "Phono", "/pair").unwrap();
    assert!(
        store
            .enrollment_status(pending.id, &"0".repeat(64), true)
            .is_err()
    );
    let waiting = store
        .enrollment_status(pending.id, &pending.completion_secret, false)
        .unwrap();
    assert_eq!(
        waiting.phase,
        collector_app::EnrollmentPhase::PendingApproval
    );
    assert_eq!(waiting.user_id, None);
    assert_eq!(
        store
            .preview_enrollment(second, &pending.user_code)
            .unwrap()
            .requested_label,
        "Phono"
    );
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let workers: Vec<_> = [first, second]
        .into_iter()
        .map(|user| {
            let store = store.clone();
            let barrier = barrier.clone();
            let code = pending.user_code.clone();
            thread::spawn(move || {
                barrier.wait();
                store.approve_enrollment(user, &code)
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let winner = results
        .into_iter()
        .find_map(Result::ok)
        .unwrap()
        .user_id
        .unwrap();
    let issued = store
        .complete_enrollment(pending.id, &pending.completion_secret)
        .unwrap();
    assert_eq!(issued.user_id, winner);
    assert_eq!(
        store
            .authenticate_native(&issued.credential)
            .unwrap()
            .principal
            .user_id,
        winner
    );
    assert_eq!(
        store
            .enrollment_status(pending.id, &pending.completion_secret, false)
            .unwrap()
            .phase,
        collector_app::EnrollmentPhase::Issued
    );
    let expiring = store.start_enrollment(None, "Expires", "/pair").unwrap();
    clock.advance(600);
    assert!(
        store
            .enrollment_status(expiring.id, &"0".repeat(64), true)
            .is_err()
    );
    assert_eq!(
        store
            .enrollment_status(expiring.id, &expiring.completion_secret, false)
            .unwrap()
            .phase,
        collector_app::EnrollmentPhase::Expired
    );
}

#[test]
fn password_change_receipt_retains_access_then_explicit_revocation_is_account_scoped() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let other = store
        .create_user("other", "a sufficiently long password", false)
        .unwrap();
    let (current, actor) = store
        .login("owner", "a sufficiently long password", "current")
        .unwrap();
    let (old, _) = store
        .login("owner", "a sufficiently long password", "other browser")
        .unwrap();
    store
        .insert_passkey(user, "retained-passkey", serde_json::json!({"counter":0}))
        .unwrap();
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    let codes = service.replace_recovery_codes(&actor).unwrap();
    let issue = |user| {
        let p = store.start_enrollment(Some(user), "App", "/pair").unwrap();
        store.approve_enrollment(user, &p.user_code).unwrap();
        store
            .complete_enrollment(p.id, &p.completion_secret)
            .unwrap()
    };
    let app = issue(user);
    let other_app = issue(other);
    let pending = store
        .start_enrollment(Some(user), "Pending", "/pair")
        .unwrap();
    let unbound = store.start_enrollment(None, "Unbound", "/pair").unwrap();
    let binding = store
        .password_change_binding(user, "binding-test", "a changed long password")
        .unwrap();
    assert!(binding.starts_with("$argon2id$"));
    assert_eq!(
        binding,
        store
            .password_change_binding(user, "binding-test", "a changed long password")
            .unwrap()
    );
    assert_ne!(
        binding,
        store
            .password_change_binding(user, "another-key", "a changed long password")
            .unwrap()
    );
    use argon2::PasswordVerifier;
    argon2::Argon2::default()
        .verify_password(
            b"a changed long password",
            &argon2::PasswordHash::new(&binding).unwrap(),
        )
        .unwrap();
    let expected = service.profile(&actor).unwrap().revision;
    let receipt = command();
    let next = service
        .change_password(
            &actor,
            expected,
            "a changed long password",
            "a changed long password",
            &receipt,
        )
        .unwrap();
    assert_eq!(
        service
            .change_password(
                &actor,
                expected,
                "a changed long password",
                "a changed long password",
                &receipt
            )
            .unwrap(),
        next
    );
    assert!(
        service
            .change_password(
                &actor,
                expected,
                "different long password",
                "different long password",
                &receipt
            )
            .is_err()
    );
    assert!(store.authenticate(&current).is_ok());
    assert!(store.authenticate(&old).is_ok());
    assert!(store.authenticate_native(&app.credential).is_ok());
    assert_eq!(store.passkeys(user).unwrap().len(), 1);
    assert!(
        store
            .login("owner", "a changed long password", "new password")
            .is_ok()
    );
    let revoke = command();
    service.revoke_other_access(&actor, &revoke).unwrap();
    service.revoke_other_access(&actor, &revoke).unwrap();
    assert!(store.authenticate(&current).is_ok());
    assert!(store.authenticate(&old).is_err());
    assert!(store.authenticate_native(&app.credential).is_err());
    assert!(store.authenticate_native(&other_app.credential).is_ok());
    assert_eq!(
        store
            .enrollment_status(pending.id, &pending.completion_secret, false)
            .unwrap()
            .phase,
        collector_app::EnrollmentPhase::Cancelled
    );
    assert_eq!(
        store
            .enrollment_status(unbound.id, &unbound.completion_secret, false)
            .unwrap()
            .phase,
        collector_app::EnrollmentPhase::PendingApproval
    );
    assert_eq!(store.passkeys(user).unwrap().len(), 1);
    // Recovery retains the passkey but replaces all browser/app access and the code batch.
    let replacement_app = issue(user);
    let (fresh, _) = store
        .consume_recovery_code("owner", &codes[0], "recovered long password", "recovered")
        .unwrap();
    assert!(store.authenticate(&fresh).is_ok());
    assert!(store.authenticate(&current).is_err());
    assert!(
        store
            .authenticate_native(&replacement_app.credential)
            .is_err()
    );
    assert!(store.authenticate_native(&other_app.credential).is_ok());
    assert_eq!(store.passkeys(user).unwrap().len(), 1);
    assert!(
        store
            .consume_recovery_code("owner", &codes[1], "recovered long password", "replay")
            .is_err()
    );
}

#[test]
fn stopped_account_lookup_and_username_recovery_preserve_authority_without_archive() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("archive");
    let state = root.path().join("state");
    assert!(Store::local_accounts(&state, None, 10).is_err());
    assert!(!state.exists());
    let store = Store::open(&archive, &state).unwrap();
    let owner = store
        .create_user("alpha", "a sufficiently long password", true)
        .unwrap();
    let disabled = store
        .create_user("beta", "a sufficiently long password", false)
        .unwrap();
    assert!(matches!(
        Store::local_accounts(&state, None, 10),
        Err(Error::Unavailable(_))
    ));
    drop(store);
    let db = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
    db.execute(
        "UPDATE users SET enabled=0 WHERE id=?",
        [disabled.to_string()],
    )
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(&archive).unwrap();
    let first = Store::local_accounts(&state, None, 1).unwrap();
    assert_eq!(first.items[0].id, owner);
    assert!(first.items[0].is_default);
    assert!(first.items[0].administrator);
    let second = Store::local_accounts(&state, first.next_cursor.as_deref(), 1).unwrap();
    assert_eq!(second.items[0].id, disabled);
    assert!(!second.items[0].enabled);
    assert!(
        Store::local_recover(
            &state,
            collector_app::LocalAccountSelector::Username("missing".into()),
            "replacement long password"
        )
        .is_err()
    );
    assert_eq!(
        Store::local_recover(
            &state,
            collector_app::LocalAccountSelector::Username("beta".into()),
            "replacement long password"
        )
        .unwrap(),
        disabled
    );
    let rows = Store::local_accounts(&state, None, 10).unwrap();
    assert!(!rows.items[1].enabled);
    assert!(!rows.items[1].administrator);
    assert!(rows.items[0].is_default);
    assert!(!archive.exists());
    let db = rusqlite::Connection::open(state.join("private.sqlite")).unwrap();
    db.execute_batch("PRAGMA user_version=99").unwrap();
    drop(db);
    assert!(matches!(
        Store::local_accounts(&state, None, 10),
        Err(Error::Unavailable(_))
    ));
    assert!(matches!(
        Store::local_recover(
            &state,
            collector_app::LocalAccountSelector::Id(owner),
            "replacement long password"
        ),
        Err(Error::Unavailable(_))
    ));
}

#[test]
fn viewer_rows_do_not_promote_an_alternate_when_the_preferred_file_is_private() {
    let (_root, store, actor, service, collection) = setup();
    let detail = admit_digital_test_package_with_review(
        &service,
        &actor,
        collection.id,
        &["01.flac", "02.mp3"],
        &[
            include_bytes!("../fixtures/digital-audio/01.flac"),
            include_bytes!("../fixtures/digital-audio/02.mp3"),
        ],
        |name| name.ends_with(".flac").then_some(Visibility::Curators),
        None,
    );
    let item = detail.summary.target_item_id.unwrap();
    let user_id = store
        .create_user("restricted-format-viewer", "long viewer password", false)
        .unwrap();
    store.grant(collection.id, user_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id,
        administrator: false,
        device_id: None,
    };
    let rows = service
        .recorded_music_track_availability(&viewer, item)
        .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row.primary_playback())
            .map(|row| (row.track_position, row.album_selection))
            .collect::<Vec<_>>(),
        [(2, collector_app::MusicAlbumSelection::Excluded)]
    );
    assert!(matches!(
        service.album_playback_snapshot(&viewer, item, None),
        Err(Error::Unavailable(_))
    ));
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
fn automatic_disc_grouping_accepts_coherent_release_variants_and_keeps_manual_authority() {
    let (_root, store, actor, service, collection) = setup();
    let (items, mut release) =
        automatic_group_sources(&store, &actor, &service, collection.id, &[5, 6]);
    automatic_group_metadata(&service, &actor, &items[0], &release);
    release.release_id = "22222222-2222-4222-8222-222222222222".into();
    release.title = "Soundtrack title in another language".into();
    automatic_group_metadata(&service, &actor, &items[1], &release);
    let record = store
        .metadata_authority(collection.id, items[1].id)
        .unwrap()
        .unwrap();
    service
        .update_metadata_authority(
            &actor,
            items[1].id,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "My soundtrack title".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    service.reconcile_automatic_album_groups().unwrap();
    let album = items
        .iter()
        .map(|item| store.item(item.id).unwrap())
        .find(|item| !item.deleted)
        .unwrap();
    assert_eq!(album.captures.len(), 2);
    assert_eq!(
        service.item_presented(&actor, album.id).unwrap().title,
        "My soundtrack title"
    );
    store.reindex().unwrap();
    assert_eq!(
        service.item_presented(&actor, album.id).unwrap().title,
        "My soundtrack title"
    );
}

#[test]
fn library_row_cache_reuses_compact_rows_and_fences_edits_roles_restart_and_reindex() {
    use collector_app::LibraryCarePort;
    let (root, store, actor, service, collection) = setup();
    let first = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let mut other = item(collection.id);
    other.title = "Unchanged peer".into();
    let peer = save_inventory(&service, &actor, other, Revision(0)).unwrap();
    let query = BrowseQuery {
        collection_id: Some(collection.id),
        ..Default::default()
    };
    rebuild_library_summaries(&service);
    let rows = service.library_entries(&actor, query.clone()).unwrap();
    assert_eq!(rows.items.len(), 2);
    let raw = serde_json::to_value(&rows).unwrap();
    for row in raw["items"].as_array().unwrap() {
        assert!(row.get("captures").is_none() && row.get("domain").is_none());
    }
    let db = rusqlite::Connection::open(root.path().join("state/catalog.sqlite")).unwrap();
    let namespace: String = db
        .query_row("SELECT namespace FROM library_entries LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let sources = store
        .library_entry_sources(actor.user_id, query.clone(), &namespace, "en", None, false)
        .unwrap();
    assert!(sources.items.iter().all(|source| source.cached.is_some()));
    let before = sources
        .items
        .into_iter()
        .find(|source| source.id == first.id)
        .unwrap();
    let stale = before.cached.unwrap();
    service
        .update_metadata_authority(
            &actor,
            first.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: Revision(0),
                change: MetadataAuthorityChange::SetFieldOverride {
                    field: MetadataField::Title,
                    value: "Manual library title".into(),
                    language: None,
                },
            },
            &command(),
        )
        .unwrap();
    let sources = store
        .library_entry_sources(actor.user_id, query.clone(), &namespace, "en", None, false)
        .unwrap();
    assert!(
        sources
            .items
            .iter()
            .find(|source| source.id == first.id)
            .unwrap()
            .cached
            .is_none()
    );
    assert!(
        sources
            .items
            .iter()
            .find(|source| source.id == peer.id)
            .unwrap()
            .cached
            .is_some()
    );
    assert!(
        !store
            .cache_library_entry(&namespace, "en", Role::Owner, &before.generation, &stale)
            .unwrap()
    );
    rebuild_library_summaries(&service);
    let rows = service.library_entries(&actor, query.clone()).unwrap();
    assert_eq!(
        rows.items
            .iter()
            .find(|row| row.id == first.id)
            .unwrap()
            .title,
        "Manual library title"
    );
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(2, 2, image::Rgb([12, 34, 56]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let asset = service
        .create_asset(
            &actor,
            CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id: first.id },
                kind: AssetKind::Cover,
                visibility: Visibility::Curators,
                alt_text: "Private cover".into(),
            },
            &png.into_inner(),
            &command(),
        )
        .unwrap();
    rebuild_library_summaries(&service);
    assert_eq!(
        service
            .library_entries(&actor, query.clone())
            .unwrap()
            .items
            .iter()
            .find(|row| row.id == first.id)
            .unwrap()
            .artwork
            .as_ref()
            .unwrap()
            .id,
        asset.id
    );
    let viewer_id = store
        .create_user("cached-library-viewer", "another long test password", false)
        .unwrap();
    store.grant(collection.id, viewer_id, Role::Viewer).unwrap();
    let viewer = Principal {
        user_id: viewer_id,
        administrator: false,
        device_id: None,
    };
    rebuild_library_summaries(&service);
    let viewer_rows = service.library_entries(&viewer, query.clone()).unwrap();
    assert!(
        viewer_rows
            .items
            .iter()
            .all(|row| !row.can_edit && row.artwork.is_none())
    );
    service
        .update_metadata_preferences(
            &actor,
            collector_app::UpdateMetadataPreferences {
                expected_revision: Revision(0),
                language: LanguageTag::new("ja").unwrap(),
            },
            &command(),
        )
        .unwrap();
    rebuild_library_summaries(&service);
    service.library_entries(&actor, query.clone()).unwrap();
    assert!(
        store
            .library_entry_sources(actor.user_id, query.clone(), &namespace, "ja", None, false)
            .unwrap()
            .items
            .iter()
            .all(|source| source.cached.is_some())
    );
    AccessPort::set_grant(
        &*store,
        UserId::new(),
        collection.id,
        viewer_id,
        Revision(1),
        None,
    )
    .unwrap();
    assert!(matches!(
        service.library_entries(&viewer, query.clone()),
        Err(Error::NotFound)
    ));
    drop(db);
    drop(service);
    drop(store);
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
    assert!(
        store
            .library_entry_sources(actor.user_id, query.clone(), &namespace, "ja", None, false)
            .unwrap()
            .items
            .iter()
            .all(|source| source.cached.is_some()),
        "restart lost unchanged cached rows"
    );
    rebuild_library_summaries(&service);
    assert_eq!(
        service
            .library_entries(&actor, query.clone())
            .unwrap()
            .items
            .len(),
        2
    );
    store.reindex().unwrap();
    assert!(
        store
            .library_entry_sources(actor.user_id, query.clone(), &namespace, "ja", None, false)
            .unwrap()
            .items
            .iter()
            .all(|source| source.cached.is_none())
    );
    rebuild_library_summaries(&service);
    let rows = service.library_entries(&actor, query).unwrap();
    assert_eq!(
        rows.items
            .iter()
            .find(|row| row.id == first.id)
            .unwrap()
            .title,
        "Manual library title"
    );
}

#[test]
fn archive_loss_at_each_import_publication_phase_retains_source_authority_and_retries() {
    let bytes = b"retained source while archive unavailable";
    for point in publication_points() {
        let (root, store, actor, service, collection) = setup();
        let (saved, upload) = ready_upload(&store, &actor, &service, collection.id, bytes);
        drop(service);
        drop(store);
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Store::open_with_publication_fault(
            &archive,
            &state,
            Arc::new(LoseArchiveIdentityOnce {
                archive: archive.clone(),
                point,
                lost: AtomicBool::new(false),
            }),
        )
        .unwrap();
        assert!(
            ImportPort::commit_upload(&store, upload.id).is_err(),
            "{point:?}"
        );
        let source = state
            .join("uploads")
            .join(upload.id.to_string())
            .join("0.part");
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        std::fs::rename(
            archive.join("fixture-disconnected-identity"),
            archive.join(".archive-identity"),
        )
        .unwrap();
        assert!(matches!(
            Catalog::item(&store, saved.id),
            Err(Error::Unavailable(_))
        ));
        drop(store);
        let recovered = Store::open_existing(&archive, &state, None).unwrap();
        let committed = ImportPort::commit_upload(&recovered, upload.id).unwrap();
        assert_eq!(committed.title, saved.title);
        assert_eq!(committed.captures[0].id, upload.capture_id);
        assert_eq!(Catalog::evidence(&recovered, saved.id).unwrap().len(), 1);
        assert_eq!(
            resource_bytes(
                ContentPort::representation(&recovered, saved.id, upload.representation_id, 0)
                    .unwrap()
            ),
            bytes
        );
        assert_eq!(std::fs::read(source).unwrap(), bytes);
    }
}

#[test]
fn wav_completion_retained_analysis_enriches_in_place_and_keeps_manual_authority() {
    let (_root, store, actor, service, collection) = setup();
    let saved = save_inventory(&service, &actor, item(collection.id), Revision(0)).unwrap();
    let mut original_with_suffix =
        include_bytes!("../fixtures/digital-audio/03-tagged.wav").to_vec();
    original_with_suffix.extend(b"LIST\xffuninterpreted trailer\xff");
    let bytes = original_with_suffix.as_slice();
    let import = service
        .create_provisional_import(
            &actor,
            CreateImportCommand {
                collection_id: collection.id,
                source: ImportSourceSummary {
                    kind: ImportSourceKind::Browser,
                    label: None,
                    package_name: "Retained legacy WAV".into(),
                },
                files: vec![UploadFile {
                    visibility: Some(Visibility::Shared),
                    name: "legacy.wav".into(),
                    bytes: ByteLength(bytes.len() as u64),
                    sha256: None,
                }],
                association: CaptureAssociation {
                    item_id: Some(saved.id),
                    ..Default::default()
                },
                expected_item_revision: Some(saved.revision),
            },
            &command(),
        )
        .unwrap();
    service
        .stage_provisional_import_chunk(&actor, import.id, 0, 0, bytes)
        .unwrap();
    let current = service.provisional_import(&actor, import.id).unwrap();
    let reviewed = service
        .review_provisional_import(
            &actor,
            import.id,
            ReviewImportCommand {
                expected_revision: current.revision,
                identity: ImportIdentityDecision::Unidentified,
                association: current.association,
                expected_item_revision: Some(saved.revision),
            },
            &command(),
        )
        .unwrap();
    service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    provider_drain(&service);
    let import = service.provisional_import(&actor, import.id).unwrap();
    assert_eq!(import.phase, ImportPhase::Published);
    let id = saved.id;
    let before = store.item(id).unwrap();
    assert!(
        service
            .recorded_music_track_availability(&actor, id)
            .unwrap()
            .is_empty()
    );
    let request = collector_app::StartProcessingCommand {
        operation: OperationId::new("org.junk.music.import-analysis").unwrap(),
        operation_version: 1,
        representation_id: import.representation_id,
        snapshot_id: None,
        selection: RawJson::from_value(serde_json::json!({})),
    };
    let key = command();
    let job = service
        .enqueue_processing_operation(&actor, import.capture_id, request.clone(), &key)
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, job).unwrap().state,
        JobState::Completed,
        "{:?}",
        service.job(&actor, job).unwrap()
    );
    assert_eq!(
        service
            .enqueue_processing_operation(&actor, import.capture_id, request.clone(), &key)
            .unwrap(),
        job
    );
    let rows = service
        .recorded_music_track_availability(&actor, id)
        .unwrap()
        .into_iter()
        .filter(|row| row.primary_playback())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "WAV title");
    let artwork = service.item_presented(&actor, id).unwrap().primary_artwork;
    assert!(artwork.is_some());
    let review = service.metadata_review(&actor, id).unwrap();
    service
        .update_metadata_authority(
            &actor,
            id,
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
    let job = service
        .enqueue_processing_operation(&actor, import.capture_id, request, &command())
        .unwrap();
    provider_drain(&service);
    assert_eq!(
        service.job(&actor, job).unwrap().state,
        JobState::Completed,
        "{:?}",
        service.job(&actor, job).unwrap()
    );
    let warnings = service
        .capture_processing_summaries(
            &actor,
            import.capture_id,
            import.representation_id,
            None,
            20,
        )
        .unwrap();
    assert!(!warnings.items.is_empty());
    assert!(warnings.items.iter().all(|s| s.limitations.len() == 1));
    let after = store.item(id).unwrap();
    assert_eq!(
        serde_json::to_value(&after.specimens).unwrap(),
        serde_json::to_value(&before.specimens).unwrap()
    );
    assert_eq!(after.captures.len(), before.captures.len());
    assert_eq!(
        after.captures[0].representations.len(),
        before.captures[0].representations.len()
    );
    assert_eq!(
        service.item_presented(&actor, id).unwrap().title,
        "My accepted album"
    );
    assert_eq!(
        service.item_presented(&actor, id).unwrap().primary_artwork,
        artwork
    );
    assert_eq!(
        resource_bytes(
            service
                .representation(&actor, id, import.representation_id, 0)
                .unwrap()
        ),
        bytes
    );
    store.reindex().unwrap();
    let warnings = service
        .capture_processing_summaries(
            &actor,
            import.capture_id,
            import.representation_id,
            None,
            20,
        )
        .unwrap();
    assert!(!warnings.items.is_empty());
    assert!(warnings.items.iter().all(|s| s.limitations.len() == 1));
    assert_eq!(
        service.item_presented(&actor, id).unwrap().title,
        "My accepted album"
    );
    assert_eq!(
        service
            .recorded_music_track_availability(&actor, id)
            .unwrap()[0]
            .title,
        "WAV title"
    );
}

#[test]
fn native_credential_renewal_rotates_with_grace_window_and_honors_revocation() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::new(1_800_000_000));
    let store = Store::open_with_clock(
        root.path().join("archive"),
        root.path().join("state"),
        clock.clone(),
    )
    .unwrap();
    let owner = store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let enroll = |label: &str| {
        let start = store.start_enrollment(Some(owner), label, "/pair").unwrap();
        store.approve_enrollment(owner, &start.user_code).unwrap();
        store
            .complete_enrollment(start.id, &start.completion_secret)
            .unwrap()
    };

    let issued = enroll("Trash Amp iOS");
    assert_eq!(
        issued.expires_at.timestamp(),
        1_800_000_000 + 30 * 24 * 60 * 60
    );

    // Advance 20 days and renew: same device_id, fresh 30-day TTL, revision unchanged.
    clock.advance(20 * 24 * 60 * 60);
    let renewed = store
        .renew_native_credential(owner, issued.device_id)
        .unwrap();
    assert_eq!(renewed.device_id, issued.device_id);
    assert_ne!(renewed.credential, issued.credential);
    assert_eq!(
        renewed.expires_at.timestamp(),
        1_800_000_000 + 50 * 24 * 60 * 60
    );
    let devices = store.native_devices(owner).unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, issued.device_id);
    assert_eq!(devices[0].revision, Revision(1));
    assert_eq!(devices[0].expires_at, renewed.expires_at);

    // The previous credential remains valid until its original 30-day expiry so an
    // interrupted renewal or locked mobile keychain can recover even hours/days later.
    clock.advance(5 * 24 * 60 * 60);
    assert!(store.authenticate_native(&renewed.credential).is_ok());
    assert!(store.authenticate_native(&issued.credential).is_ok());
    let recovered = store
        .renew_native_credential(owner, issued.device_id)
        .unwrap();
    assert_ne!(recovered.credential, renewed.credential);
    // A subsequent rotation overwrites the previous slot, so the oldest token is retired immediately.
    assert_eq!(
        store.authenticate_native(&issued.credential).unwrap_err(),
        Error::CredentialRevoked
    );

    // Once the previous credential's original expiry passes, it stops working while current stays valid.
    clock.advance(25 * 24 * 60 * 60 + 1);
    assert_eq!(
        store.authenticate_native(&renewed.credential).unwrap_err(),
        Error::CredentialRevoked
    );
    assert!(store.authenticate_native(&recovered.credential).is_ok());

    // Explicit revocation invalidates both current and grace-window hashes immediately.
    let before_revoke = store
        .renew_native_credential(owner, issued.device_id)
        .unwrap();
    store
        .revoke_native_device(owner, issued.device_id, Revision(1))
        .unwrap();
    assert_eq!(
        store
            .authenticate_native(&before_revoke.credential)
            .unwrap_err(),
        Error::CredentialRevoked
    );
    assert_eq!(
        store
            .authenticate_native(&recovered.credential)
            .unwrap_err(),
        Error::CredentialRevoked
    );
    assert!(matches!(
        store.renew_native_credential(owner, issued.device_id),
        Err(Error::CredentialRevoked)
    ));

    // revoke_other_access immediately invalidates both current and grace-window hashes.
    let second = enroll("Trash Amp Desktop");
    let second_renewed = store
        .renew_native_credential(owner, second.device_id)
        .unwrap();
    let (_, session_auth) = store.issue_session(owner, "owner browser").unwrap();
    store
        .revoke_other_access(owner, session_auth.principal.device_id.unwrap())
        .unwrap();
    assert_eq!(
        store.authenticate_native(&second.credential).unwrap_err(),
        Error::CredentialRevoked
    );
    assert_eq!(
        store
            .authenticate_native(&second_renewed.credential)
            .unwrap_err(),
        Error::CredentialRevoked
    );

    // Expired credentials cannot authenticate or renew.
    let third = enroll("Trash Amp iPad");
    clock.advance(30 * 24 * 60 * 60 + 1);
    assert_eq!(
        store.authenticate_native(&third.credential).unwrap_err(),
        Error::CredentialRevoked
    );
    assert!(matches!(
        store.renew_native_credential(owner, third.device_id),
        Err(Error::CredentialRevoked)
    ));

    // Disabling an account invalidates active native credentials and blocks renewal.
    let member = store
        .create_user("member", "another sufficiently long password", false)
        .unwrap();
    let member_start = store
        .start_enrollment(Some(member), "Member App", "/pair")
        .unwrap();
    store
        .approve_enrollment(member, &member_start.user_code)
        .unwrap();
    let member_cred = store
        .complete_enrollment(member_start.id, &member_start.completion_secret)
        .unwrap();
    let member_renewed = store
        .renew_native_credential(member, member_cred.device_id)
        .unwrap();
    store
        .update_account(member, Revision(1), "Disabled member", false, false)
        .unwrap();
    assert_eq!(
        store
            .authenticate_native(&member_cred.credential)
            .unwrap_err(),
        Error::CredentialRevoked
    );
    assert_eq!(
        store
            .authenticate_native(&member_renewed.credential)
            .unwrap_err(),
        Error::CredentialRevoked
    );
    assert!(matches!(
        store.renew_native_credential(member, member_cred.device_id),
        Err(Error::CredentialRevoked)
    ));
}
