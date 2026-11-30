//! A collection Owner's access changes (Settings → People) are written to the
//! security audit log with the change, through the application service
//! against a real store.
use collector_app::{
    AuthenticatedPrincipal, CollectionService, CommandContext, CreateCollectionCommand,
    CredentialKind,
};
use collector_core::*;
use collector_modules::Registry;
use collector_store::Store;
use serde_json::{Value, json};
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

/// "owner", an administrator, made and owns one collection; "alex" and
/// "robin" have no role in it yet and are not administrators.
struct Fixture {
    root: tempfile::TempDir,
    service: CollectionService,
    owner: Principal,
    alex: Principal,
    robin: Principal,
    collection: CollectionId,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let user = |name: &str, administrator: bool| {
            principal(
                store
                    .create_user(name, "a long test password", administrator)
                    .unwrap(),
                administrator,
            )
        };
        let (owner, alex, robin) = (
            user("owner", true),
            user("alex", false),
            user("robin", false),
        );
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        let collection = service
            .create_collection(
                &recent(&owner),
                CreateCollectionCommand {
                    name: "Shared".into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &command(),
            )
            .unwrap()
            .id;
        Self {
            root,
            service,
            owner,
            alex,
            robin,
            collection,
        }
    }

    fn private(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.root.path().join("state/private.sqlite")).unwrap()
    }

    /// Every `collection_access_changed` entry, oldest first.
    fn audit(&self) -> Vec<Value> {
        let private = self.private();
        let mut statement = private
            .prepare("SELECT user_id,metadata FROM security_audit WHERE event='collection_access_changed' ORDER BY created_at,rowid")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .map(|row| {
                let (user, metadata) = row.unwrap();
                let mut entry: Value = serde_json::from_str(&metadata).unwrap();
                entry["user_id"] = json!(user);
                entry
            })
            .collect()
    }

    /// The entry expected when `by` changes `whose` role from `old` to `new`.
    fn entry(
        &self,
        by: &Principal,
        whose: &Principal,
        old: Option<Role>,
        new: Option<Role>,
    ) -> Value {
        json!({
            "user_id": whose.user_id.to_string(),
            "by": by.user_id.to_string(),
            "collection_id": self.collection.to_string(),
            "old_role": old,
            "new_role": new,
        })
    }

    /// Change `username`'s role as `by` through the People command.
    fn set(
        &self,
        by: &Principal,
        username: &str,
        expected: u64,
        role: Option<Role>,
        key: &CommandContext,
    ) -> Result<Option<collector_app::GrantView>> {
        self.service.set_grant(
            &recent(by),
            self.collection,
            username,
            Revision(expected),
            role,
            key,
        )
    }

    fn role_of(&self, username: &str) -> Option<Role> {
        self.service
            .grant_for_username(&self.owner, self.collection, username)
            .unwrap()
            .map(|grant| grant.role)
    }
}

#[test]
fn giving_changing_and_removing_access_are_each_audited() {
    let fixture = Fixture::new();
    // The collection's creation is not a People change.
    assert!(fixture.audit().is_empty());
    let owner = &fixture.owner;
    let alex = &fixture.alex;

    fixture
        .set(owner, "alex", 0, Some(Role::Viewer), &command())
        .unwrap();
    fixture
        .set(owner, "alex", 1, Some(Role::Curator), &command())
        .unwrap();
    fixture.set(owner, "alex", 2, None, &command()).unwrap();

    assert_eq!(fixture.role_of("alex"), None);
    assert_eq!(
        fixture.audit(),
        [
            fixture.entry(owner, alex, None, Some(Role::Viewer)),
            fixture.entry(owner, alex, Some(Role::Viewer), Some(Role::Curator)),
            fixture.entry(owner, alex, Some(Role::Curator), None),
        ]
    );
}

#[test]
fn granting_by_account_id_is_audited_too() {
    let fixture = Fixture::new();
    fixture
        .service
        .grant(
            &recent(&fixture.owner),
            fixture.collection,
            fixture.robin.user_id,
            Role::Curator,
            &command(),
        )
        .unwrap();
    assert_eq!(
        fixture.audit(),
        [fixture.entry(&fixture.owner, &fixture.robin, None, Some(Role::Curator))]
    );
}

#[test]
fn a_second_owner_s_change_records_who_made_it() {
    let fixture = Fixture::new();
    fixture
        .set(&fixture.owner, "alex", 0, Some(Role::Owner), &command())
        .unwrap();
    fixture
        .set(&fixture.alex, "robin", 0, Some(Role::Viewer), &command())
        .unwrap();
    assert_eq!(
        fixture.audit()[1],
        fixture.entry(&fixture.alex, &fixture.robin, None, Some(Role::Viewer))
    );
}

#[test]
fn refused_changes_write_nothing() {
    let fixture = Fixture::new();
    let owner = &fixture.owner;
    fixture
        .set(owner, "alex", 0, Some(Role::Viewer), &command())
        .unwrap();
    let before = fixture.audit();

    // A stale revision.
    assert!(matches!(
        fixture.set(owner, "alex", 0, Some(Role::Curator), &command()),
        Err(Error::Conflict)
    ));
    // Removing the only Owner.
    assert!(matches!(
        fixture.set(owner, "owner", 1, None, &command()),
        Err(Error::LastOwner)
    ));
    // Someone without the Owner role.
    assert!(matches!(
        fixture.set(&fixture.alex, "robin", 0, Some(Role::Viewer), &command()),
        Err(Error::Forbidden)
    ));
    // A name that is no account.
    assert!(matches!(
        fixture.set(owner, "nobody", 0, Some(Role::Viewer), &command()),
        Err(Error::UnknownAccount)
    ));

    assert_eq!(fixture.audit(), before);
    assert_eq!(fixture.role_of("alex"), Some(Role::Viewer));
    assert_eq!(fixture.role_of("owner"), Some(Role::Owner));
    assert_eq!(fixture.role_of("robin"), None);
}

#[test]
fn a_retried_command_writes_one_entry() {
    let fixture = Fixture::new();
    let key = command();
    let first = fixture
        .set(&fixture.owner, "alex", 0, Some(Role::Viewer), &key)
        .unwrap()
        .unwrap();
    let again = fixture
        .set(&fixture.owner, "alex", 0, Some(Role::Viewer), &key)
        .unwrap()
        .unwrap();
    assert_eq!(again.revision, first.revision);
    assert_eq!(fixture.role_of("alex"), Some(Role::Viewer));
    assert_eq!(fixture.audit().len(), 1);
}

#[test]
fn a_change_whose_audit_entry_cannot_be_written_is_not_saved() {
    let fixture = Fixture::new();
    // Make the audit insert fail inside the change's transaction.
    fixture
        .private()
        .execute_batch(
            "CREATE TRIGGER refuse_audit BEFORE INSERT ON security_audit BEGIN SELECT RAISE(ABORT,'audit refused'); END;",
        )
        .unwrap();
    assert!(
        fixture
            .set(&fixture.owner, "alex", 0, Some(Role::Viewer), &command())
            .is_err()
    );
    fixture
        .private()
        .execute_batch("DROP TRIGGER refuse_audit;")
        .unwrap();
    assert_eq!(fixture.role_of("alex"), None);
    assert!(fixture.audit().is_empty());
    // With the audit log writable again, the same change goes through.
    fixture
        .set(&fixture.owner, "alex", 0, Some(Role::Viewer), &command())
        .unwrap();
    assert_eq!(fixture.audit().len(), 1);
}
