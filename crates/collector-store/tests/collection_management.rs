//! Listing, renaming and deleting whole collections through the application
//! service, against a real store.
use collector_app::{
    AuthenticatedPrincipal, CancelCollectionWorkCommand, Catalog, CollectionDeletionPreview,
    CollectionService, CollectionWorkKind, CommandContext, CreateCollectionCommand,
    CreateCollectionList, CredentialKind, DeleteCollectionCommand, ImportPort,
    RenameCollectionCommand,
};
use collector_core::*;
use collector_modules::Registry;
use collector_store::{Store, UploadFile};
use std::path::{Path, PathBuf};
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

struct Fixture {
    root: tempfile::TempDir,
    store: Arc<Store>,
    service: CollectionService,
    admin: Principal,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let service = CollectionService::new(store.clone(), Arc::new(Registry::builtins()));
        Self {
            root,
            store,
            service,
            admin: principal(user, true),
        }
    }

    fn reopened(self) -> Self {
        let Self {
            root,
            store,
            service,
            admin,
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
            admin,
        }
    }

    fn archive(&self) -> PathBuf {
        self.root.path().join("archive")
    }

    fn collection(&self, name: &str) -> Collection {
        self.service
            .create_collection(
                &recent(&self.admin),
                CreateCollectionCommand {
                    name: name.into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &command(),
            )
            .unwrap()
    }

    /// An entry with one stored file and a list that holds it.
    fn filled(&self, collection: CollectionId, bytes: &[u8]) -> Item {
        let item = Item {
            purchase_orders: vec![],
            lifecycle: Default::default(),
            id: ItemId::new(),
            collection_id: collection,
            revision: Revision(0),
            title: "Harbour Lights".into(),
            subtitle: String::new(),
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
            wishlist: false,
            captures: vec![],
            assets: vec![],
            metadata: MetadataState::default(),
            deleted: false,
            updated_at: chrono::Utc::now(),
        };
        let saved = self
            .service
            .save_item(&self.admin, item.id, item.into(), Revision(0), &command())
            .unwrap();
        let upload = self.start_upload(&self.admin, &saved, bytes);
        ImportPort::upload_chunk(&*self.store, upload, 0, 0, bytes).unwrap();
        let item = self
            .service
            .commit_upload(&self.admin, upload, &command())
            .unwrap();
        self.service
            .create_collection_list(
                &self.admin,
                collection,
                CreateCollectionList {
                    kind: Some(CollectionListKind::Items),
                    name: "Favourites".into(),
                },
                &command(),
            )
            .unwrap();
        item
    }

    fn start_upload(&self, actor: &Principal, item: &Item, bytes: &[u8]) -> JobId {
        self.service
            .create_upload(
                actor,
                item.id,
                item.revision,
                vec![UploadFile {
                    visibility: Default::default(),
                    name: "track.bin".into(),
                    bytes: ByteLength(bytes.len() as u64),
                    sha256: Some(Digest::sha256(bytes).hex),
                }],
                &command(),
            )
            .unwrap()
            .id
    }

    fn folder(&self, collection: CollectionId) -> Option<PathBuf> {
        std::fs::read_dir(self.archive().join("collections"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(&collection.to_string())
            })
    }

    fn managed(
        &self,
        actor: &Principal,
        administration: bool,
    ) -> Vec<collector_app::ManagedCollection> {
        self.service
            .managed_collections(actor, administration)
            .unwrap()
            .collections
    }

    fn delete(
        &self,
        actor: &Principal,
        collection: CollectionId,
        name: &str,
        entries: u64,
    ) -> Result<collector_app::CollectionDeletionResult> {
        self.service.delete_collection(
            &recent(actor),
            collection,
            DeleteCollectionCommand {
                confirm_name: name.into(),
                confirm_entry_count: entries,
            },
            true,
        )
    }

    /// Run the background removal of deleted collections' folders to the end.
    fn clean(&self) {
        assert!(
            !self
                .service
                .finish_collection_deletions(&|| false, true)
                .unwrap()
        );
    }

    fn preview(
        &self,
        actor: &Principal,
        collection: CollectionId,
        administration: bool,
    ) -> Result<CollectionDeletionPreview> {
        self.service
            .collection_deletion_preview(actor, collection, administration)
    }
}

fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push((
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(&path).unwrap(),
                ));
            }
        }
    }
    files.sort();
    files
}

fn user(f: &Fixture, name: &str, administrator: bool) -> Principal {
    principal(
        f.store
            .create_user(name, "a long test password", administrator)
            .unwrap(),
        administrator,
    )
}

#[test]
fn only_owners_and_reachable_administrators_may_rename_or_delete() {
    let f = Fixture::new();
    let collection = f.collection("Music");
    let curator = user(&f, "curator", false);
    let owner = user(&f, "second-owner", false);
    let other_admin = user(&f, "other-admin", true);
    let stranger = user(&f, "stranger", false);
    Catalog::grant(
        f.store.as_ref(),
        collection.id,
        curator.user_id,
        Role::Curator,
    )
    .unwrap();
    Catalog::grant(f.store.as_ref(), collection.id, owner.user_id, Role::Owner).unwrap();
    let rename = |actor: &Principal, name: &str, administration: bool| {
        let revision = Catalog::collection(f.store.as_ref(), collection.id)
            .unwrap()
            .revision;
        f.service.rename_collection(
            actor,
            collection.id,
            RenameCollectionCommand {
                expected_revision: revision,
                name: name.into(),
            },
            administration,
            &command(),
        )
    };

    // A curator sees the collection with the reason they can't manage it,
    // and without who has access.
    let listed = f.managed(&curator, true);
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].can_rename && !listed[0].can_delete);
    assert!(
        listed[0]
            .delete_unavailable
            .as_deref()
            .unwrap()
            .contains("Owner")
    );
    assert_eq!(listed[0].member_count, None);
    assert!(matches!(
        rename(&curator, "Taken over", true),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        f.delete(&curator, collection.id, "Music", 0),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        f.preview(&curator, collection.id, true),
        Err(Error::Forbidden)
    ));
    // Someone without a role sees nothing.
    assert!(f.managed(&stranger, true).is_empty());

    // An owner who is not an administrator may rename.
    let listed = f.managed(&owner, false);
    assert!(listed[0].can_rename && listed[0].can_delete);
    assert_eq!(listed[0].your_role, Some(Role::Owner));
    assert_eq!(listed[0].member_count, Some(3));
    assert_eq!(rename(&owner, "Records", false).unwrap().name, "Records");

    // An administrator without a role may act only where administration is
    // reachable.
    assert!(f.managed(&other_admin, false).is_empty());
    assert_eq!(f.managed(&other_admin, true)[0].your_role, None);
    assert!(matches!(
        rename(&other_admin, "Vinyl", false),
        Err(Error::Forbidden)
    ));
    assert_eq!(rename(&other_admin, "Vinyl", true).unwrap().name, "Vinyl");
    let deleted = f.delete(&other_admin, collection.id, "Vinyl", 0).unwrap();
    assert!(deleted.files_pending);

    // Asking again, say after a network error, gets the same answer, but only
    // for people who could have deleted it.
    let again = f.delete(&owner, collection.id, "Vinyl", 0).unwrap();
    assert_eq!(
        (
            again.collection_id,
            again.name.as_str(),
            again.deleted_entries
        ),
        (collection.id, "Vinyl", 0)
    );
    for actor in [&curator, &stranger] {
        assert!(matches!(
            f.delete(actor, collection.id, "Vinyl", 0),
            Err(Error::Forbidden)
        ));
    }
    f.clean();
    assert!(
        !f.delete(&owner, collection.id, "Vinyl", 0)
            .unwrap()
            .files_pending
    );
}

#[test]
fn rename_keeps_identity_contents_and_access_across_restart_and_rebuild() {
    let mut f = Fixture::new();
    let collection = f.collection("Music");
    let other = f.collection("Games shelf");
    let item = f.filled(collection.id, b"original audio bytes");
    let folder = f.folder(collection.id).unwrap();
    let before = tree(&folder);
    let key = command();
    let request = RenameCollectionCommand {
        expected_revision: collection.revision,
        // A decomposed accent is stored composed, without the outer spaces.
        name: "  Cafe\u{301} Records  ".into(),
    };
    let renamed = f
        .service
        .rename_collection(&f.admin, collection.id, request.clone(), true, &key)
        .unwrap();
    assert_eq!(renamed.id, collection.id);
    assert_eq!(renamed.name, "Café Records");
    assert_eq!(renamed.revision, Revision(collection.revision.0 + 1));
    assert_eq!(renamed.entry_count, 1);
    assert_eq!(renamed.list_count, 1);
    // A retried request replays; a stale one is refused.
    assert_eq!(
        f.service
            .rename_collection(&f.admin, collection.id, request.clone(), true, &key)
            .unwrap()
            .revision,
        renamed.revision
    );
    assert!(matches!(
        f.service.rename_collection(
            &f.admin,
            collection.id,
            RenameCollectionCommand {
                expected_revision: collection.revision,
                name: "Other".into(),
            },
            true,
            &command(),
        ),
        Err(Error::Conflict)
    ));
    // Names that look the same as another collection, and empty names, are
    // refused the way creation refuses them.
    for name in [
        "games  SHELF",
        "Games\u{200B} shelf",
        "   ",
        "\u{200B}",
        "two\nlines",
        "evil\u{202E}txt",
    ] {
        assert!(matches!(
            f.service.rename_collection(
                &f.admin,
                collection.id,
                RenameCollectionCommand {
                    expected_revision: renamed.revision,
                    name: name.into(),
                },
                true,
                &command(),
            ),
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        f.service.create_collection(
            &recent(&f.admin),
            CreateCollectionCommand {
                name: "CAFÉ records".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &command(),
        ),
        Err(Error::Invalid(_))
    ));

    // The folder and everything in it stay; a name record is added.
    assert_eq!(f.folder(collection.id).unwrap(), folder);
    let after = tree(&folder);
    for file in &before {
        assert!(after.contains(file), "{} changed", file.0.display());
    }
    assert_eq!(after.len(), before.len() + 2);
    for reopen in [false, true] {
        if reopen {
            f = f.reopened();
        } else {
            f.store.reindex().unwrap();
        }
        let current = Catalog::collection(f.store.as_ref(), collection.id).unwrap();
        assert_eq!(current.name, "Café Records");
        assert_eq!(current.revision, renamed.revision);
        assert_eq!(
            Catalog::item(f.store.as_ref(), item.id)
                .unwrap()
                .captures
                .len(),
            1
        );
        assert_eq!(
            Catalog::role(f.store.as_ref(), f.admin.user_id, collection.id).unwrap(),
            Role::Owner
        );
        assert_eq!(
            Catalog::collection(f.store.as_ref(), other.id)
                .unwrap()
                .name,
            "Games shelf"
        );
    }
}

#[test]
fn delete_refuses_cheaply_first_and_asks_for_a_recent_sign_in_last() {
    let f = Fixture::new();
    let collection = f.collection("Music");
    let item = f.filled(collection.id, b"bytes");
    let stale = AuthenticatedPrincipal {
        authenticated_at: chrono::Utc::now() - chrono::Duration::hours(1),
        ..recent(&f.admin)
    };
    let delete = |who: &AuthenticatedPrincipal, name: &str, entries: u64| {
        f.service.delete_collection(
            who,
            collection.id,
            DeleteCollectionCommand {
                confirm_name: name.into(),
                confirm_entry_count: entries,
            },
            true,
        )
    };
    // A wrong name or a stale count is refused before asking to sign in again.
    assert!(matches!(delete(&stale, "music", 1), Err(Error::Invalid(_))));
    assert!(matches!(delete(&stale, "Music", 0), Err(Error::Conflict)));
    // So is running work.
    let current = Catalog::item(f.store.as_ref(), item.id).unwrap();
    let upload = f.start_upload(&f.admin, &current, b"more");
    let listed = f.managed(&f.admin, true);
    assert!(!listed[0].can_delete);
    assert!(listed[0].delete_unavailable.is_some());
    let Err(Error::Busy(message)) = delete(&stale, "Music", 1) else {
        panic!("deletion should wait for the upload");
    };
    assert!(message.contains("task in progress"), "{message}");
    ImportPort::upload_chunk(&*f.store, upload, 0, 0, b"more").unwrap();
    f.service
        .commit_upload(&f.admin, upload, &command())
        .unwrap();
    assert!(f.managed(&f.admin, true)[0].can_delete);
    assert!(matches!(
        delete(&stale, "Music", 1),
        Err(Error::RecentAuthenticationRequired)
    ));
    // The name compares in its composed form and without outer spaces.
    let result = delete(&recent(&f.admin), " Music ", 1).unwrap();
    assert_eq!(result.deleted_entries, 1);
    assert!(Catalog::collection(f.store.as_ref(), collection.id).is_err());
}

#[test]
fn an_owner_sees_and_cancels_work_someone_else_started() {
    let f = Fixture::new();
    let collection = f.collection("Music");
    let elsewhere = f.collection("Elsewhere");
    let curator = user(&f, "curator", false);
    let outsider = user(&f, "outsider", false);
    let admin = user(&f, "other-admin", true);
    Catalog::grant(
        f.store.as_ref(),
        collection.id,
        curator.user_id,
        Role::Curator,
    )
    .unwrap();
    Catalog::grant(
        f.store.as_ref(),
        elsewhere.id,
        outsider.user_id,
        Role::Owner,
    )
    .unwrap();
    let item = f.filled(collection.id, b"bytes");
    let current = Catalog::item(f.store.as_ref(), item.id).unwrap();
    let upload = f.start_upload(&curator, &current, b"more");

    let preview = f.preview(&f.admin, collection.id, true).unwrap();
    assert_eq!((preview.name.as_str(), preview.entry_count), ("Music", 1));
    assert_eq!((preview.list_count, preview.member_count), (1, 2));
    assert_eq!(preview.blockers.len(), 1);
    let blocker = &preview.blockers[0];
    assert_eq!(blocker.kind, CollectionWorkKind::Task);
    assert_eq!(blocker.started_by.as_deref(), Some("curator"));
    assert_eq!(blocker.title.as_deref(), Some("Harbour Lights"));
    assert!(blocker.can_cancel);
    // An administrator without a role sees the work, but not its names.
    let seen = f.preview(&admin, collection.id, true).unwrap();
    assert_eq!(seen.blockers[0].title, None);
    // Someone who manages another collection can neither see nor cancel it.
    let cancel = CancelCollectionWorkCommand {
        kind: blocker.kind,
        id: blocker.id.clone(),
    };
    for (actor, target) in [(&outsider, collection.id), (&curator, collection.id)] {
        assert!(matches!(
            f.preview(actor, target, false),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            f.service
                .cancel_collection_work(actor, target, cancel.clone(), false, &command()),
            Err(Error::Forbidden)
        ));
    }
    // Work can only be cancelled through the collection it belongs to:
    // through another one it isn't found, and nothing is cancelled.
    let elsewhere_view = f
        .service
        .cancel_collection_work(&outsider, elsewhere.id, cancel.clone(), false, &command())
        .unwrap();
    assert!(elsewhere_view.notice.is_some());
    assert_eq!(
        f.preview(&f.admin, collection.id, true)
            .unwrap()
            .blockers
            .len(),
        1
    );
    let after = f
        .service
        .cancel_collection_work(&f.admin, collection.id, cancel, true, &command())
        .unwrap();
    assert!(after.blockers.is_empty());
    assert!(matches!(
        f.service
            .upload(&curator, upload)
            .map(|upload| upload.state),
        Ok(JobState::Cancelled)
    ));
    f.delete(&f.admin, collection.id, "Music", 1).unwrap();
}

#[test]
fn delete_removes_the_collection_and_leaves_others_alone() {
    let mut f = Fixture::new();
    let doomed = f.collection("Music");
    let kept = f.collection("Games");
    let doomed_item = f.filled(doomed.id, b"doomed audio");
    let kept_item = f.filled(kept.id, b"kept audio");
    let removed = f
        .service
        .set_item_removed(
            &f.admin,
            doomed_item.id,
            Catalog::item(f.store.as_ref(), doomed_item.id)
                .unwrap()
                .revision,
            true,
            &command(),
        )
        .unwrap();
    assert!(removed.deleted);
    let second = f.filled(doomed.id, b"second doomed");
    let kept_folder = f.folder(kept.id).unwrap();
    let kept_files = tree(&kept_folder);
    let doomed_folder = f.folder(doomed.id).unwrap();
    let listed = f.managed(&f.admin, true);
    let shown = listed.iter().find(|c| c.id == doomed.id).unwrap();
    assert_eq!((shown.entry_count, shown.removed_entry_count), (1, 1));

    let result = f.delete(&f.admin, doomed.id, "Music", 1).unwrap();
    assert_eq!(result.deleted_entries, 2);
    assert_eq!(result.name, "Music");
    assert!(result.files_pending);
    // Gone from every list at once, even before its folder is removed, and
    // a rebuild does not bring it back.
    f.store.reindex().unwrap();
    assert!(matches!(
        Catalog::collection(f.store.as_ref(), doomed.id),
        Err(Error::NotFound)
    ));
    f.clean();

    for restart in [false, true] {
        if restart {
            f = f.reopened();
            f.store.reindex().unwrap();
        }
        assert!(!doomed_folder.exists());
        assert!(!f.archive().join(".purge").exists());
        assert!(matches!(
            Catalog::collection(f.store.as_ref(), doomed.id),
            Err(Error::NotFound)
        ));
        for id in [doomed_item.id, second.id] {
            assert!(matches!(
                Catalog::item(f.store.as_ref(), id),
                Err(Error::NotFound)
            ));
        }
        assert!(matches!(
            Catalog::role(f.store.as_ref(), f.admin.user_id, doomed.id),
            Err(Error::Forbidden)
        ));
        assert_eq!(tree(&kept_folder), kept_files);
        assert_eq!(
            Catalog::item(f.store.as_ref(), kept_item.id)
                .unwrap()
                .captures
                .len(),
            1
        );
        let listed = f.managed(&f.admin, true);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id, listed[0].list_count), (kept.id, 1));
        assert!(
            f.service
                .work_history(&f.admin, Default::default())
                .unwrap()
                .items
                .iter()
                .all(|entry| entry.collection_id != Some(doomed.id))
        );
        assert!(
            std::fs::read_dir(f.root.path().join("state").join("uploads"))
                .unwrap()
                .all(|entry| {
                    let path = entry.unwrap().path().join("upload.json");
                    !std::fs::read_to_string(path)
                        .unwrap_or_default()
                        .contains(&doomed_item.id.to_string())
                })
        );
    }
    // Nothing new can be granted on it.
    assert!(
        f.service
            .grant(
                &recent(&f.admin),
                doomed.id,
                f.admin.user_id,
                Role::Viewer,
                &command()
            )
            .is_err()
    );
    // The name is free again, and the last collection can go too.
    let again = f.collection("Music");
    assert_ne!(again.id, doomed.id);
    f.delete(&f.admin, again.id, "Music", 0).unwrap();
    f.delete(&f.admin, kept.id, "Games", 1).unwrap();
    f.clean();
    assert!(f.managed(&f.admin, true).is_empty());
    assert!(
        std::fs::read_dir(f.archive().join("collections"))
            .unwrap()
            .next()
            .is_none()
    );
    f = f.reopened();
    assert!(f.managed(&f.admin, true).is_empty());
    let fresh = f.collection("Fresh start");
    f.filled(fresh.id, b"new bytes");
    assert_eq!(f.managed(&f.admin, true)[0].entry_count, 1);
}
