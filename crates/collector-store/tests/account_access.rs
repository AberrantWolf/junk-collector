//! One account's access across every collection (Settings → Server →
//! Accounts), through the application service against a real store.
use collector_app::{
    AccountAccess, AccountAccessChange, AuthenticatedPrincipal, ChangeAccountAccess,
    CollectionService, CommandContext, CreateCollectionCommand, CredentialKind,
};
use collector_core::*;
use collector_modules::Registry;
use collector_store::Store;
use std::sync::Arc;

fn command() -> CommandContext {
    CommandContext::new(TransactionId::new().to_string()).unwrap()
}

fn recent(principal: &Principal) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal {
        principal: principal.clone(),
        credential_kind: CredentialKind::TestLocal,
        authenticated_at: chrono::Utc::now(),
    }
}

fn principal(user: UserId, administrator: bool) -> Principal {
    Principal {
        user_id: user,
        administrator,
        device_id: None,
    }
}

/// An administrator "owner" who owns Alpha, Beta and Gamma; "alex", who is
/// Owner of Alpha (with "owner"), Curator of Beta, Viewer of Gamma and the
/// only Owner of Delta; and "sam", an administrator with no role anywhere.
struct Fixture {
    root: tempfile::TempDir,
    store: Arc<Store>,
    service: CollectionService,
    owner: Principal,
    alex: Principal,
    sam: Principal,
    collections: [CollectionId; 4],
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let owner = principal(
            store
                .create_user("owner", "a long test password", true)
                .unwrap(),
            true,
        );
        let alex = principal(
            store
                .create_user("alex", "a long test password", false)
                .unwrap(),
            false,
        );
        let sam = principal(
            store
                .create_user("sam", "a long test password", true)
                .unwrap(),
            true,
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let create = |name: &str| {
            service
                .create_collection(
                    &recent(&owner),
                    CreateCollectionCommand {
                        name: name.into(),
                        module: ModuleId("org.junk.music".into()),
                    },
                    &command(),
                )
                .unwrap()
                .id
        };
        let collections = [
            create("Alpha"),
            create("Beta"),
            create("Gamma"),
            create("Delta"),
        ];
        for (collection, role) in
            collections
                .iter()
                .zip([Role::Owner, Role::Curator, Role::Viewer, Role::Owner])
        {
            service
                .grant(&recent(&owner), *collection, alex.user_id, role, &command())
                .unwrap();
        }
        // "owner" steps away from Delta, leaving alex its only Owner.
        let mine = service
            .grant_for_username(&owner, collections[3], "owner")
            .unwrap()
            .unwrap();
        service
            .set_grant(
                &recent(&owner),
                collections[3],
                "owner",
                mine.revision,
                None,
                &command(),
            )
            .unwrap();
        Self {
            root,
            store,
            service,
            owner,
            alex,
            sam,
            collections,
        }
    }

    fn reopened(self) -> Self {
        let Self {
            root,
            store,
            service,
            owner,
            alex,
            sam,
            collections,
        } = self;
        drop(service);
        drop(store);
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        Self {
            root,
            store,
            service,
            owner,
            alex,
            sam,
            collections,
        }
    }

    fn alex_access(&self) -> AccountAccess {
        self.service
            .account_access(&self.sam, self.alex.user_id, true)
            .unwrap()
    }

    /// Alex's roles as (collection name, role).
    fn alex_roles(&self) -> Vec<(String, Role)> {
        self.alex_access()
            .collections
            .into_iter()
            .map(|row| (row.name, row.role))
            .collect()
    }

    /// A change of alex's role in `collection` against the revision shown now.
    fn change(&self, collection: CollectionId, role: Option<Role>) -> AccountAccessChange {
        let row = self
            .alex_access()
            .collections
            .into_iter()
            .find(|row| row.collection_id == collection)
            .unwrap();
        AccountAccessChange {
            collection_id: collection,
            expected_revision: row.revision,
            role,
        }
    }

    fn apply(
        &self,
        changes: Vec<AccountAccessChange>,
        key: &CommandContext,
    ) -> Result<AccountAccess> {
        self.service.change_account_access(
            &recent(&self.sam),
            self.alex.user_id,
            ChangeAccountAccess { changes },
            true,
            key,
        )
    }
}

/// The security audit's record of administrator grant changes, as
/// (whose access, by whom, collection, old role, new role).
fn grant_audit(fixture: &Fixture) -> Vec<(String, serde_json::Value)> {
    let private =
        rusqlite::Connection::open(fixture.root.path().join("state/private.sqlite")).unwrap();
    let mut statement = private
        .prepare("SELECT user_id,metadata FROM security_audit WHERE event='collection_access_changed_by_administrator' ORDER BY created_at,rowid")
        .unwrap();
    let rows: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    rows.into_iter()
        .map(|(user, metadata)| (user, serde_json::from_str(&metadata).unwrap()))
        .collect()
}

fn roles(pairs: &[(&str, Role)]) -> Vec<(String, Role)> {
    pairs
        .iter()
        .map(|(name, role)| ((*name).to_owned(), *role))
        .collect()
}

#[test]
fn an_administrator_sees_every_collection_a_person_can_reach() {
    let fixture = Fixture::new();
    let access = fixture.alex_access();
    assert_eq!(access.account.username, "alex");
    assert_eq!(
        fixture.alex_roles(),
        roles(&[
            ("Alpha", Role::Owner),
            ("Beta", Role::Curator),
            ("Delta", Role::Owner),
            ("Gamma", Role::Viewer),
        ])
    );
    let only_owner: Vec<_> = access
        .collections
        .iter()
        .filter(|row| row.only_owner)
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(only_owner, ["Delta"]);
    assert_eq!(
        access.collections[0].type_label.as_deref(),
        Some("Music"),
        "rows carry the collection type's name"
    );

    // Seeing the grants is not seeing the entries: sam still has no role
    // in Delta, so Delta itself answers "not found".
    assert!(matches!(
        fixture
            .service
            .authorize(&fixture.sam, fixture.collections[3], Action::Browse),
        Err(Error::NotFound)
    ));
    // Someone with no roles has an empty list.
    assert!(
        fixture
            .service
            .account_access(&fixture.owner, fixture.sam.user_id, true)
            .unwrap()
            .collections
            .is_empty()
    );
    assert!(matches!(
        fixture
            .service
            .account_access(&fixture.sam, UserId::new(), true),
        Err(Error::NotFound)
    ));
}

#[test]
fn only_administrators_on_an_administration_listener_may_see_or_change_it() {
    let fixture = Fixture::new();
    // alex owns collections but is not a server administrator.
    assert!(matches!(
        fixture
            .service
            .account_access(&fixture.alex, fixture.owner.user_id, true),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        fixture
            .service
            .account_access(&fixture.alex, fixture.alex.user_id, true),
        Err(Error::Forbidden)
    ));
    let change = fixture.change(fixture.collections[1], None);
    assert!(matches!(
        fixture.service.change_account_access(
            &recent(&fixture.alex),
            fixture.alex.user_id,
            ChangeAccountAccess {
                changes: vec![change.clone()]
            },
            true,
            &command(),
        ),
        Err(Error::Forbidden)
    ));
    // An administrator on a listener without administration.
    assert!(matches!(
        fixture
            .service
            .account_access(&fixture.sam, fixture.alex.user_id, false),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        fixture.service.change_account_access(
            &recent(&fixture.sam),
            fixture.alex.user_id,
            ChangeAccountAccess {
                changes: vec![change]
            },
            false,
            &command(),
        ),
        Err(Error::Forbidden)
    ));
    assert_eq!(fixture.alex_access().collections.len(), 4);
}

#[test]
fn an_administrator_changes_and_removes_roles_without_a_role_there() {
    let fixture = Fixture::new();
    let key = command();
    let changes = vec![
        fixture.change(fixture.collections[1], Some(Role::Viewer)),
        fixture.change(fixture.collections[2], None),
    ];
    let after = fixture.apply(changes.clone(), &key).unwrap();
    let expected = roles(&[
        ("Alpha", Role::Owner),
        ("Beta", Role::Viewer),
        ("Delta", Role::Owner),
    ]);
    assert_eq!(
        after
            .collections
            .iter()
            .map(|row| (row.name.clone(), row.role))
            .collect::<Vec<_>>(),
        expected
    );
    // Each change is in the security audit: whose access, by whom, where,
    // from what to what.
    let audit = grant_audit(&fixture);
    assert_eq!(audit.len(), 2);
    let alex = fixture.alex.user_id.to_string();
    let sam = fixture.sam.user_id.to_string();
    assert_eq!(
        audit,
        vec![
            (
                alex.clone(),
                serde_json::json!({"by": sam, "collection_id": fixture.collections[1].to_string(), "old_role": "curator", "new_role": "viewer"})
            ),
            (
                alex.clone(),
                serde_json::json!({"by": sam, "collection_id": fixture.collections[2].to_string(), "old_role": "viewer", "new_role": null})
            ),
        ]
    );
    // alex lost Gamma at once.
    assert!(matches!(
        fixture
            .service
            .authorize(&fixture.alex, fixture.collections[2], Action::Browse),
        Err(Error::NotFound)
    ));
    // A retry of the same request, even after a restart, answers again
    // without changing anything or reporting a conflict.
    let fixture = fixture.reopened();
    let replay = fixture.apply(changes.clone(), &key).unwrap();
    assert_eq!(replay.collections.len(), 3);
    assert_eq!(
        grant_audit(&fixture).len(),
        2,
        "a replay records nothing new"
    );
    assert_eq!(fixture.alex_roles(), expected);
    // The same key with a different request is refused.
    let mut different = changes;
    different[0].role = Some(Role::Owner);
    assert!(matches!(
        fixture.apply(different, &key),
        Err(Error::IdempotencyConflict)
    ));
    // Raising someone is a change too, and the only-Owner rule then lets
    // them step down elsewhere.
    fixture
        .apply(
            vec![fixture.change(fixture.collections[1], Some(Role::Owner))],
            &command(),
        )
        .unwrap();
    assert_eq!(fixture.alex_roles()[1], ("Beta".to_owned(), Role::Owner));
}

#[test]
fn the_only_owner_is_never_removed_and_a_refused_change_changes_nothing() {
    let mut fixture = Fixture::new();
    let delta = fixture.collections[3];
    let before = fixture.alex_roles();
    // Every collection at once, with the refused one at each position, and
    // the same for a role someone else changed meanwhile. Any refusal
    // happens after the earlier changes were written in the same
    // transaction; none of them may survive it, nor a restart after it.
    for refused in 0..4 {
        for stale in [false, true] {
            let mut changes: Vec<_> = fixture.collections[..3]
                .iter()
                .map(|collection| fixture.change(*collection, None))
                .collect();
            let problem = if stale {
                let mut change = fixture.change(fixture.collections[2], None);
                change.expected_revision = Revision(change.expected_revision.0 + 7);
                changes.retain(|other| other.collection_id != change.collection_id);
                changes.push(fixture.change(delta, Some(Role::Owner)));
                change
            } else {
                fixture.change(delta, Some(Role::Viewer))
            };
            changes.insert(refused.min(changes.len()), problem);
            let error = fixture.apply(changes, &command()).unwrap_err();
            if stale {
                assert!(matches!(error, Error::Conflict), "{error:?}");
            } else {
                assert!(matches!(error, Error::LastOwner), "{error:?}");
            }
            assert_eq!(fixture.alex_roles(), before);
        }
        fixture = fixture.reopened();
        assert_eq!(fixture.alex_roles(), before);
        assert!(
            grant_audit(&fixture).is_empty(),
            "a refused change leaves no audit entry"
        );
    }
    assert!(matches!(
        fixture.apply(vec![fixture.change(delta, None)], &command()),
        Err(Error::LastOwner)
    ));

    // Once Delta has another Owner, removing alex everywhere works.
    fixture
        .service
        .grant(
            &recent(&fixture.alex),
            delta,
            fixture.owner.user_id,
            Role::Owner,
            &command(),
        )
        .unwrap();
    let everything: Vec<_> = fixture
        .collections
        .iter()
        .map(|collection| fixture.change(*collection, None))
        .collect();
    assert!(
        fixture
            .apply(everything, &command())
            .unwrap()
            .collections
            .is_empty()
    );
}

#[test]
fn a_change_names_existing_access_once_in_collections_that_exist() {
    let fixture = Fixture::new();
    let before = fixture.alex_roles();
    let beta = fixture.change(fixture.collections[1], None);
    for changes in [
        vec![],
        vec![beta.clone(), beta.clone()],
        // No role there yet: giving access stays with the collection's Owners.
        vec![AccountAccessChange {
            collection_id: fixture.collections[1],
            expected_revision: Revision(0),
            role: Some(Role::Owner),
        }],
    ] {
        assert!(matches!(
            fixture.apply(changes, &command()),
            Err(Error::Invalid(_))
        ));
    }
    // A collection that doesn't exist, after a real change: neither happens.
    let missing = AccountAccessChange {
        collection_id: CollectionId::new(),
        expected_revision: Revision(1),
        role: None,
    };
    assert!(matches!(
        fixture.apply(vec![beta, missing], &command()),
        Err(Error::NotFound)
    ));
    assert_eq!(fixture.alex_roles(), before);
}

/// This collection → People marks the only Owner from the server, by the
/// same count that refuses stepping down: enabled Owners only, whatever page
/// or search the list shows.
#[test]
fn the_people_list_says_who_is_the_only_owner() {
    let fixture = Fixture::new();
    let [alpha, _, _, delta] = fixture.collections;
    let only = |collection, search: &str| {
        fixture
            .service
            .grants(&fixture.alex, collection, search, None, 1)
            .unwrap()
            .items
            .into_iter()
            .map(|grant| (grant.username, grant.only_owner))
            .collect::<Vec<_>>()
    };
    // Alpha has two Owners, so neither is marked; one row per page still
    // says so.
    assert_eq!(only(alpha, "alex"), [("alex".to_owned(), false)]);
    assert_eq!(only(alpha, "own"), [("owner".to_owned(), false)]);
    // Delta's only Owner is marked, even when found by a search.
    let alex_only = || {
        fixture
            .service
            .grant_for_username(&fixture.alex, delta, "alex")
            .unwrap()
            .unwrap()
            .only_owner
    };
    assert!(alex_only());
    assert_eq!(only(delta, "ale"), [("alex".to_owned(), true)]);
    // With a second Owner, alex is no longer the only one.
    let pat = fixture
        .store
        .create_user("pat", "a long test password", false)
        .unwrap();
    fixture
        .service
        .grant(&recent(&fixture.alex), delta, pat, Role::Owner, &command())
        .unwrap();
    assert!(!alex_only());
    // A disabled second Owner doesn't count: the server still refuses alex
    // stepping down, and the list says so.
    let account = fixture.store.account(pat).unwrap();
    fixture
        .store
        .update_account(pat, account.revision, &account.display_name, false, false)
        .unwrap();
    assert!(alex_only());
    let alex = fixture
        .service
        .grant_for_username(&fixture.alex, delta, "alex")
        .unwrap()
        .unwrap();
    assert!(alex.only_owner);
    assert!(matches!(
        fixture.service.set_grant(
            &recent(&fixture.alex),
            delta,
            "alex",
            alex.revision,
            Some(Role::Curator),
            &command()
        ),
        Err(Error::LastOwner)
    ));
}
