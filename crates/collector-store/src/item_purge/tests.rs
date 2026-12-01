use super::*;
use collector_app::{CollectionService, CommandContext, CreateCollectionCommand};

fn context() -> CommandContext {
    CommandContext::new(TransactionId::new().to_string()).unwrap()
}

/// Save a deletion's row as a crash in `phase` leaves it.
fn save_run(state: &Path, plan: &ItemPurgePlan, phase: Phase) {
    rusqlite::Connection::open(state.join("private.sqlite"))
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO item_purge_runs(item_id,collection_id,phase,plan,updated_at) VALUES(?,?,?,?,0)",
            params![
                plan.item_id.to_string(),
                plan.collection_id.to_string(),
                phase.name(),
                json(plan).unwrap()
            ],
        )
        .unwrap();
}

/// The phase of this entry's saved deletion, if there is one.
fn saved_run(state: &Path, item: ItemId) -> Option<String> {
    rusqlite::Connection::open(state.join("private.sqlite"))
        .unwrap()
        .query_row(
            "SELECT phase FROM item_purge_runs WHERE item_id=?",
            [item.to_string()],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

/// Whether a file holding exactly these bytes is anywhere in the archive.
fn stored(archive: &Path, bytes: &[u8]) -> bool {
    fn visit(path: &Path, bytes: &[u8]) -> bool {
        fs::read_dir(path).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, bytes)
            } else {
                fs::read(&path).unwrap() == bytes
            }
        })
    }
    visit(archive, bytes)
}

#[test]
fn startup_undoes_a_deletion_a_crash_interrupted_before_its_rows_went() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (id, kept) = {
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let session = store
            .login("owner", "a long test password", "setup")
            .unwrap()
            .1;
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let collection = service
            .create_collection(
                &session,
                CreateCollectionCommand {
                    name: "Music".into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &context(),
            )
            .unwrap();
        let entry = |title: &str| {
            let item = Item {
                purchase_orders: vec![],
                lifecycle: Default::default(),
                id: ItemId::new(),
                collection_id: collection.id,
                revision: Revision(0),
                title: title.into(),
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
                wishlist: true,
                captures: vec![],
                assets: vec![],
                metadata: MetadataState::default(),
                deleted: false,
                updated_at: Utc::now(),
            };
            Catalog::save(store.as_ref(), item, Revision(0)).unwrap()
        };
        let doomed = entry("Doomed");
        let kept = entry("Kept");
        let removed = store
            .change_item_removed(doomed.id, doomed.revision, true)
            .unwrap();
        // Crash after the plan was saved and the first folder moved.
        let plan = store
            .purge_plan(
                removed.id,
                removed.collection_id,
                Scope {
                    items: vec![removed.clone()],
                    captures: BTreeSet::new(),
                    specimens: BTreeSet::new(),
                    components: BTreeSet::new(),
                    kept: None,
                },
            )
            .unwrap();
        save_run(&state, &plan, Phase::Planned);
        let trash = archive.join(TRASH).join(doomed.id.to_string());
        fs::create_dir_all(&trash).unwrap();
        let (index, folder) = plan
            .folders
            .iter()
            .enumerate()
            .find(|(_, folder)| archive.join(folder).exists())
            .unwrap();
        fs::rename(archive.join(folder), trash.join(index.to_string())).unwrap();
        (doomed.id, kept.id)
    };
    let store = Store::open(&archive, &state).unwrap();
    // Nobody was told it worked, so it is undone, never finished.
    assert!(Catalog::item(&store, id).unwrap().deleted);
    assert!(Catalog::item(&store, kept).is_ok());
    assert!(!archive.join(TRASH).exists());
    assert!(saved_run(&state, id).is_none());
    store.reindex().unwrap();
    assert!(Catalog::item(&store, id).unwrap().deleted);
}

#[test]
fn deleting_an_entry_added_by_direct_upload_leaves_a_store_that_opens() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let upload = {
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        let user = store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let session = store
            .login("owner", "a long test password", "setup")
            .unwrap()
            .1;
        let actor = session.principal.clone();
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let collection = service
            .create_collection(
                &session,
                CreateCollectionCommand {
                    name: "Music".into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &context(),
            )
            .unwrap();
        let item = Item {
            purchase_orders: vec![],
            lifecycle: Default::default(),
            id: ItemId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            title: "Uploaded".into(),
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
            updated_at: Utc::now(),
        };
        let saved = Catalog::save(store.as_ref(), item, Revision(0)).unwrap();
        assert_eq!(user, actor.user_id);
        let bytes = b"uploaded bytes";
        let upload = service
            .create_upload(
                &actor,
                saved.id,
                saved.revision,
                vec![collector_app::UploadFile {
                    visibility: Default::default(),
                    name: "track.bin".into(),
                    bytes: ByteLength(bytes.len() as u64),
                    sha256: Some(Digest::sha256(bytes).hex),
                }],
                &context(),
            )
            .unwrap()
            .id;
        collector_app::ImportPort::upload_chunk(store.as_ref(), upload, 0, 0, bytes).unwrap();
        let committed = service.commit_upload(&actor, upload, &context()).unwrap();
        let removed = store
            .change_item_removed(committed.id, committed.revision, true)
            .unwrap();
        store
            .purge_removed_item(removed.id, removed.revision, UserId::new())
            .unwrap();
        upload
    };
    assert!(!state.join("uploads").join(upload.to_string()).exists());
    Store::open(&archive, &state).unwrap();
}

#[test]
fn startup_tolerates_upload_folders_whose_entry_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let purged = ItemId::new();
    {
        let store = Store::open(&archive, &state).unwrap();
        lock(&store.db)
            .unwrap()
            .execute(
                "INSERT INTO private.purged_items(item_id,collection_id,purged_at) VALUES(?,?,0)",
                params![purged.to_string(), CollectionId::new().to_string()],
            )
            .unwrap();
    }
    // Upload folders an older release left behind: one for an entry
    // deleted for good, one for an entry the catalog does not know.
    let orphan = |item_id: ItemId| {
        let id = JobId::new();
        let folder = state.join("uploads").join(id.to_string());
        fs::create_dir_all(&folder).unwrap();
        let upload = collector_app::Upload {
            id,
            user_id: UserId::new(),
            item_id,
            expected_revision: Revision(1),
            representation_id: RepresentationId::new(),
            capture_id: CaptureId::new(),
            files: vec![],
            offsets: vec![],
            state: JobState::Completed,
        };
        fs::write(
            folder.join("upload.json"),
            serde_json::to_vec(&upload).unwrap(),
        )
        .unwrap();
        folder
    };
    let (deleted, unknown) = (orphan(purged), orphan(ItemId::new()));
    Store::open(&archive, &state).unwrap();
    assert!(!deleted.exists());
    assert!(unknown.exists());
}

/// A store with one removed entry and a saved, unstarted plan to delete
/// it for good, as a crash right after the plan was written leaves.
fn pending_deletion(archive: &Path, state: &Path) -> (ItemId, ItemPurgePlan) {
    let store = Arc::new(Store::open(archive, state).unwrap());
    store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let session = store
        .login("owner", "a long test password", "setup")
        .unwrap()
        .1;
    let service = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    let collection = service
        .create_collection(
            &session,
            CreateCollectionCommand {
                name: "Music".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &context(),
        )
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Doomed".into(),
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
        wishlist: true,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState::default(),
        deleted: false,
        updated_at: Utc::now(),
    };
    let saved = Catalog::save(store.as_ref(), item, Revision(0)).unwrap();
    let removed = store
        .change_item_removed(saved.id, saved.revision, true)
        .unwrap();
    let plan = store
        .purge_plan(
            removed.id,
            removed.collection_id,
            Scope {
                items: vec![removed.clone()],
                captures: BTreeSet::new(),
                specimens: BTreeSet::new(),
                components: BTreeSet::new(),
                kept: None,
            },
        )
        .unwrap();
    save_run(state, &plan, Phase::Planned);
    (removed.id, plan)
}

#[test]
fn settling_a_deletion_at_startup_keeps_a_needed_rebuild() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (doomed, _) = pending_deletion(&archive, &state);
    // The saved catalog is stale, as after a catalog format change.
    index_checkpoint::open_catalog(&state)
        .unwrap()
        .execute("UPDATE catalog_checkpoint SET format=format-1", [])
        .unwrap();
    let store = Store::open(&archive, &state).unwrap();
    assert!(
        !store.catalog_reused_at_startup(),
        "a stale catalog must be rebuilt even when a deletion was settled first"
    );
    assert!(Catalog::item(&store, doomed).unwrap().deleted);
}

#[test]
fn a_deletion_hands_staged_folders_on_and_leaves_no_rows_about_its_jobs() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    pending_deletion(&archive, &state);
    // An entry with a finished job that still names a staged folder,
    // deleted for good the normal way.
    let store = Store::open(&archive, &state).unwrap();
    let collection: String = lock(&store.db)
        .unwrap()
        .query_row("SELECT id FROM collections", [], |row| row.get(0))
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.parse().unwrap(),
        revision: Revision(0),
        title: "Staged".into(),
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
        wishlist: true,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState::default(),
        deleted: false,
        updated_at: Utc::now(),
    };
    let saved = Catalog::save(&store, item, Revision(0)).unwrap();
    let job = JobId::new().to_string();
    {
        let db = lock(&store.db).unwrap();
        db.execute(
            "INSERT INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
             VALUES(?,?,?,?,'import_publication','completed','completed',1,1,1,0,0,'{}',0)",
            params![job, UserId::new().to_string(), collection, saved.id.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO private.import_publication_stages(job_id,import_revision,directory,stamps) VALUES(?,1,'left-behind','[]')",
            [&job],
        )
        .unwrap();
        // Rows other tables keep about the same job.
        db.execute(
            "INSERT INTO private.digital_children(parent,child) VALUES(?1,?2)",
            params![job, JobId::new().to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO private.digital_waits(parent,child) VALUES(?1,?2)",
            params![JobId::new().to_string(), job],
        )
        .unwrap();
        db.execute(
            "INSERT INTO private.game_direct_members(request_id,user_id,job_id) VALUES(?1,?2,?3)",
            params![JobId::new().to_string(), UserId::new().to_string(), job],
        )
        .unwrap();
    }
    let removed = store
        .change_item_removed(saved.id, saved.revision, true)
        .unwrap();
    store
        .purge_removed_item(removed.id, removed.revision, UserId::new())
        .unwrap();
    let retired: bool = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM private.retired_capture_stages WHERE directory='left-behind')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(retired);
    let left: i64 = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT (SELECT count(*) FROM private.digital_children WHERE parent=?1)
                  + (SELECT count(*) FROM private.digital_waits WHERE child=?1)
                  + (SELECT count(*) FROM private.game_direct_members WHERE job_id=?1)",
            [&job],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn a_deletion_that_cannot_be_undone_at_startup_does_not_stop_the_server() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (id, _) = pending_deletion(&archive, &state);
    // Something is in the way of the folder its undo clears.
    fs::create_dir_all(archive.join(TRASH)).unwrap();
    let blocker = archive.join(TRASH).join(id.to_string());
    fs::write(&blocker, b"in the way").unwrap();
    {
        let store = Store::open(&archive, &state).unwrap();
        // Not deleted yet, and not half deleted either.
        assert!(Catalog::item(&store, id).is_ok());
    }
    assert!(saved_run(&state, id).is_some());
    fs::remove_file(&blocker).unwrap();
    let store = Store::open(&archive, &state).unwrap();
    assert!(Catalog::item(&store, id).unwrap().deleted);
    assert!(saved_run(&state, id).is_none());
}

#[cfg(unix)]
#[test]
fn an_upload_folder_that_cannot_be_removed_does_not_stop_the_server() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let purged = ItemId::new();
    {
        let store = Store::open(&archive, &state).unwrap();
        lock(&store.db)
            .unwrap()
            .execute(
                "INSERT INTO private.purged_items(item_id,collection_id,purged_at) VALUES(?,?,0)",
                params![purged.to_string(), CollectionId::new().to_string()],
            )
            .unwrap();
    }
    let id = JobId::new();
    let folder = state.join("uploads").join(id.to_string());
    fs::create_dir_all(&folder).unwrap();
    let upload = collector_app::Upload {
        id,
        user_id: UserId::new(),
        item_id: purged,
        expected_revision: Revision(1),
        representation_id: RepresentationId::new(),
        capture_id: CaptureId::new(),
        files: vec![],
        offsets: vec![],
        state: JobState::Completed,
    };
    fs::write(
        folder.join("upload.json"),
        serde_json::to_vec(&upload).unwrap(),
    )
    .unwrap();
    // Its files can't be removed.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let opened = Store::open(&archive, &state);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    opened.unwrap();
    assert!(folder.exists());
    drop(Store::open(&archive, &state).unwrap());
    assert!(!folder.exists());
}

/// A store with one entry whose files came through a direct upload, so
/// it has an item folder, a capture folder and check results.
fn uploaded_entry(archive: &Path, state: &Path) -> (Arc<Store>, Item) {
    let store = Arc::new(Store::open(archive, state).unwrap());
    store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let session = store
        .login("owner", "a long test password", "setup")
        .unwrap()
        .1;
    let actor = session.principal.clone();
    let service = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    let collection = service
        .create_collection(
            &session,
            CreateCollectionCommand {
                name: "Music".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &context(),
        )
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Uploaded".into(),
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
        updated_at: Utc::now(),
    };
    let saved = Catalog::save(store.as_ref(), item, Revision(0)).unwrap();
    let bytes = b"uploaded bytes";
    let upload = service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![collector_app::UploadFile {
                visibility: Default::default(),
                name: "track.bin".into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &context(),
        )
        .unwrap()
        .id;
    collector_app::ImportPort::upload_chunk(store.as_ref(), upload, 0, 0, bytes).unwrap();
    let committed = service.commit_upload(&actor, upload, &context()).unwrap();
    (store, committed)
}

fn whole_entry_plan(store: &Store, item: &Item) -> ItemPurgePlan {
    let captures = lock(&store.db)
        .unwrap()
        .prepare("SELECT id FROM captures WHERE item_id=?")
        .unwrap()
        .query_map([item.id.to_string()], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<std::result::Result<BTreeSet<_>, _>>()
        .unwrap();
    store
        .purge_plan(
            item.id,
            item.collection_id,
            Scope {
                items: vec![item.clone()],
                captures,
                specimens: BTreeSet::new(),
                components: BTreeSet::new(),
                kept: None,
            },
        )
        .unwrap()
}

#[test]
fn restoring_an_entry_cancels_its_unfinished_permanent_deletion() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let id = {
        let (store, item) = uploaded_entry(&archive, &state);
        let removed = store
            .change_item_removed(item.id, item.revision, true)
            .unwrap();
        // A deletion that stopped before deleting anything, with one
        // folder already moved aside.
        let plan = whole_entry_plan(&store, &removed);
        save_run(&state, &plan, Phase::Planned);
        let trash = archive.join(TRASH).join(removed.id.to_string());
        fs::create_dir_all(&trash).unwrap();
        let (index, folder) = plan
            .folders
            .iter()
            .enumerate()
            .find(|(_, folder)| archive.join(folder).exists())
            .unwrap();
        fs::rename(archive.join(folder), trash.join(index.to_string())).unwrap();
        let moved = folder.clone();
        // The person changes their mind.
        let restored = store
            .change_item_removed(removed.id, removed.revision, false)
            .unwrap();
        assert!(!restored.deleted);
        assert!(saved_run(&state, removed.id).is_none());
        assert!(archive.join(&moved).exists());
        removed.id
    };
    let store = Store::open(&archive, &state).unwrap();
    let item = Catalog::item(&store, id).unwrap();
    assert!(!item.deleted);
    assert_eq!(item.captures.len(), 1);
}

#[test]
fn a_saved_deletion_the_entry_has_moved_on_from_is_dropped_at_startup() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let id = {
        let (store, item) = uploaded_entry(&archive, &state);
        let removed = store
            .change_item_removed(item.id, item.revision, true)
            .unwrap();
        let plan = whole_entry_plan(&store, &removed);
        // Restored and changed since, without going through this store
        // (an older release, say), so the plan is still on disk.
        let restored = store
            .change_item_removed(removed.id, removed.revision, false)
            .unwrap();
        save_run(&state, &plan, Phase::Planned);
        restored.id
    };
    let store = Store::open(&archive, &state).unwrap();
    assert!(!Catalog::item(&store, id).unwrap().deleted);
    assert!(saved_run(&state, id).is_none());
}

#[cfg(unix)]
#[test]
fn a_deletion_failing_on_a_later_folder_leaves_the_entry_whole() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, item) = uploaded_entry(&archive, &state);
    let removed = store
        .change_item_removed(item.id, item.revision, true)
        .unwrap();
    let evidence = Catalog::evidence(store.as_ref(), removed.id).unwrap().len();
    assert!(evidence > 0);
    // The entry's own folder can move; its capture folder can't.
    let collection = archive.join(
        lock(&store.db)
            .unwrap()
            .query_row("SELECT path FROM collections", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
    );
    let captures = collection.join("captures");
    fs::set_permissions(&captures, fs::Permissions::from_mode(0o555)).unwrap();
    let result = store.purge_removed_item(removed.id, removed.revision, UserId::new());
    fs::set_permissions(&captures, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    // Nothing was deleted, everything is back in place, nothing is armed.
    let still = Catalog::item(store.as_ref(), removed.id).unwrap();
    assert_eq!(still.captures.len(), 1);
    assert!(saved_run(&state, removed.id).is_none());
    assert!(!archive.join(TRASH).exists());
    drop(store);
    let store = Store::open(&archive, &state).unwrap();
    store.reindex().unwrap();
    assert_eq!(Catalog::item(&store, removed.id).unwrap().captures.len(), 1);
    assert_eq!(
        Catalog::evidence(&store, removed.id).unwrap().len(),
        evidence
    );
}

/// Two uploaded entries, Left and Right, in one collection, joined by a
/// combine record that names a file of each (as an undone combine does),
/// with Right removed and ready to be deleted for good.
struct Pair {
    _root: tempfile::TempDir,
    archive: PathBuf,
    state: PathBuf,
    left: ItemId,
    right: ItemId,
    /// The combine record and its bytes before any deletion.
    record: PathBuf,
    original: Vec<u8>,
    evidence: usize,
    /// The person who made both entries, and their collection.
    owner: Principal,
    collection: CollectionId,
}

fn upload_into(
    store: &Arc<Store>,
    service: &CollectionService,
    actor: &Principal,
    collection: CollectionId,
    title: &str,
) -> Item {
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection,
        revision: Revision(0),
        title: title.into(),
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
        updated_at: Utc::now(),
    };
    let saved = Catalog::save(store.as_ref(), item, Revision(0)).unwrap();
    let bytes = title.as_bytes();
    let upload = service
        .create_upload(
            actor,
            saved.id,
            saved.revision,
            vec![collector_app::UploadFile {
                visibility: Default::default(),
                name: "track.bin".into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &context(),
        )
        .unwrap()
        .id;
    collector_app::ImportPort::upload_chunk(store.as_ref(), upload, 0, 0, bytes).unwrap();
    service.commit_upload(actor, upload, &context()).unwrap()
}

fn latest_revision(archive: &Path, store: &Store, item: ItemId) -> PathBuf {
    // Revisions can sit in a folder named by title and id, or by id alone.
    let collection: String = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT c.path FROM collections c JOIN items i ON i.collection_id=c.id WHERE i.id=?",
            [item.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let id = item.to_string();
    let mut revisions = fs::read_dir(archive.join(collection).join("items"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            name == id || name.ends_with(&format!("--{id}"))
        })
        .flat_map(|folder| {
            fs::read_dir(folder.join("revisions"))
                .into_iter()
                .flatten()
                .map(|entry| entry.unwrap().path())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    revisions.sort_by_key(|path| path.file_name().unwrap().to_owned());
    revisions.pop().unwrap()
}

fn combined_pair() -> Pair {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (left, right, record, collection_id) = {
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let session = store
            .login("owner", "a long test password", "setup")
            .unwrap()
            .1;
        let actor = session.principal.clone();
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let collection = service
            .create_collection(
                &session,
                CreateCollectionCommand {
                    name: "Music".into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &context(),
            )
            .unwrap();
        let left = upload_into(&store, &service, &actor, collection.id, "Left");
        let right = upload_into(&store, &service, &actor, collection.id, "Right");
        // The record: Left's latest revision points at it, and it names
        // a file of Right's.
        let collection_path: String = lock(&store.db)
            .unwrap()
            .query_row("SELECT path FROM collections", [], |row| row.get(0))
            .unwrap();
        let transaction = TransactionId::new();
        let record_relative = format!("{collection_path}/publication-groups/{transaction}.json");
        let left_revision = latest_revision(&archive, &store, left.id);
        let marker = left_revision.join("group.json");
        fs::write(
            &marker,
            serde_json::to_vec(&serde_json::json!({
                "manifest": record_relative,
                "transaction_id": transaction,
            }))
            .unwrap(),
        )
        .unwrap();
        let right_revision = latest_revision(&archive, &store, right.id);
        let mut right_files = fs::read_dir(&right_revision)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        right_files.sort();
        let member = |path: &Path| {
            serde_json::json!({
                "path": relative(&archive, path).unwrap(),
                "sha256": Digest::sha256(&fs::read(path).unwrap()).hex,
            })
        };
        let manifest = serde_json::json!({
            "schema_version": 1,
            "transaction_id": transaction,
            "collection_id": collection.id,
            "members": [member(&marker), member(&right_files[0])],
            "decision": {"undo": "fixture"},
        });
        let record = archive.join(&record_relative);
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        (left.id, right.id, record, (collection.id, actor))
    };
    let (collection_id, owner) = collection_id;
    // Reopen so the catalog is rebuilt with the record in place, then
    // remove Right.
    let store = Store::open(&archive, &state).unwrap();
    let current = Catalog::item(&store, right).unwrap();
    store
        .change_item_removed(right, current.revision, true)
        .unwrap();
    let evidence = Catalog::evidence(&store, right).unwrap().len();
    assert!(evidence > 0);
    let original = fs::read(&record).unwrap();
    Pair {
        _root: root,
        archive,
        state,
        left,
        right,
        record,
        original,
        evidence,
        owner,
        collection: collection_id,
    }
}

impl Pair {
    fn open(&self) -> Store {
        Store::open(&self.archive, &self.state).unwrap()
    }

    /// Right is whole: rows, files, check results and combine undo.
    fn whole(&self, store: &Store) -> bool {
        let Ok(right) = Catalog::item(store, self.right) else {
            return false;
        };
        assert!(right.deleted);
        assert_eq!(right.captures.len(), 1);
        assert_eq!(
            Catalog::evidence(store, self.right).unwrap().len(),
            self.evidence
        );
        assert_eq!(
            fs::read(&self.record).unwrap(),
            self.original,
            "combine undo changed"
        );
        assert!(Catalog::item(store, self.left).is_ok());
        assert!(stored(&self.archive.join("collections"), b"Right"));
        true
    }

    /// Right is fully gone, and the record keeps only Left.
    fn gone(&self, store: &Store) {
        assert!(matches!(
            Catalog::item(store, self.right),
            Err(Error::NotFound)
        ));
        assert!(Catalog::item(store, self.left).is_ok());
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(&self.record).unwrap()).unwrap();
        assert_eq!(record["members"].as_array().unwrap().len(), 1);
        assert!(Catalog::evidence(store, self.right).unwrap().is_empty());
        assert!(!stored(&self.archive.join("collections"), b"Right"));
        assert!(stored(&self.archive, b"Left"));
    }

    /// Nothing is left that nothing will finish.
    fn clean(&self) {
        assert!(
            !self.archive.join(TRASH).exists(),
            "a folder was left in .purge"
        );
        assert_eq!(
            saved_run(&self.state, self.right),
            None,
            "a deletion was left"
        );
    }

    fn purge(&self, store: &Store) -> Result<ItemPurgeResult> {
        let right = Catalog::item(store, self.right)?;
        store.purge_removed_item(right.id, right.revision, self.owner.user_id)
    }
}

/// Step boundaries, in order. Up to and including `entry.unlist` the
/// deletion has not passed the point of no return.
const BOUNDARIES: &[&str] = &[
    "entry.plan_write",
    "entry.move",
    "entry.moved",
    "entry.retire",
    "entry.unlist",
    "entry.trash_remove",
    "entry.files_removed",
    "entry.kept_save",
    "entry.done",
];

fn before_rows(point: &str) -> bool {
    BOUNDARIES.iter().position(|name| *name == point)
        <= BOUNDARIES.iter().position(|name| *name == "entry.unlist")
}

/// Delete Right with a fault at `point`, as a live request, then
/// restart, and check it ends whole or gone as the phase says, and no
/// data is lost either way.
fn fault_case(point: &'static str, mode: faults::Mode) {
    eprintln!("fault case {point} {mode:?}");
    let pair = combined_pair();
    let store = pair.open();
    faults::arm(&[(point, 1, mode)]);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pair.purge(&store)));
    assert!(faults::disarm().contains(&point), "{point} was not reached");
    let whole = before_rows(point);
    match &outcome {
        // After the point of no return the person is told the entry is
        // deleted and that the rest is still to do.
        Ok(Ok(result)) if !whole => {
            assert!(result.cleanup_pending, "{point}");
            pair.gone(&store);
        }
        Ok(Ok(_)) => panic!("{point}: the fault didn't stop the deletion"),
        // A failure before the point of no return is undone at once.
        Ok(Err(_)) if whole => {
            assert!(pair.whole(&store), "{point}");
            pair.clean();
        }
        Ok(Err(error)) => panic!("{point}: a deletion that happened was reported as {error}"),
        Err(_) => {}
    }
    drop(store);
    let store = pair.open();
    assert_eq!(pair.whole(&store), whole, "{point}");
    if !whole {
        pair.gone(&store);
    }
    pair.clean();
    store.reindex().unwrap();
    assert_eq!(pair.whole(&store), whole, "{point}: rebuild disagrees");
    if whole {
        // A later deletion works.
        pair.purge(&store).unwrap();
        pair.gone(&store);
        pair.clean();
    }
}

#[test]
fn a_fault_at_each_step_of_an_entry_deletion_leaves_it_whole_or_gone() {
    for point in ["entry.move", "entry.unlist", "entry.trash_remove"] {
        for mode in [faults::Mode::Fail, faults::Mode::Crash] {
            fault_case(point, mode);
        }
    }
}

/// Delete the one original of an entry that stays, with a fault at
/// `point`, then restart.
fn kept_fault_case(point: &'static str, mode: faults::Mode) {
    eprintln!("kept fault case {point} {mode:?}");
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (id, capture, evidence) = {
        let (store, item) = uploaded_entry(&archive, &state);
        let evidence = Catalog::evidence(store.as_ref(), item.id).unwrap().len();
        assert!(evidence > 0);
        (item.id, item.captures[0].id, evidence)
    };
    let store = Store::open(&archive, &state).unwrap();
    let item = Catalog::item(&store, id).unwrap();
    faults::arm(&[(point, 1, mode)]);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.purge_item_files(id, item.revision, &[capture], false, UserId::new(), false)
    }));
    assert!(faults::disarm().contains(&point), "{point} was not reached");
    let whole = before_rows(point);
    let check = |store: &Store| {
        let item = Catalog::item(store, id).unwrap();
        let left = Catalog::evidence(store, id).unwrap().len();
        if whole {
            assert_eq!(item.captures.len(), 1, "{point}");
            assert_eq!(left, evidence, "{point}");
            assert!(stored(&archive.join("collections"), b"uploaded bytes"));
        } else {
            assert!(item.captures.is_empty(), "{point}");
            assert_eq!(left, 0, "{point}");
            assert!(!stored(&archive.join("collections"), b"uploaded bytes"));
        }
    };
    match &outcome {
        Ok(Ok(result)) if !whole => {
            assert!(result.cleanup_pending, "{point}");
            check(&store);
        }
        Ok(Ok(_)) => panic!("{point}: the fault didn't stop the deletion"),
        Ok(Err(_)) if whole => check(&store),
        Ok(Err(error)) => panic!("{point}: a deletion that happened was reported as {error}"),
        Err(_) => {}
    }
    drop(store);
    let store = Store::open(&archive, &state).unwrap();
    check(&store);
    assert_eq!(saved_run(&state, id), None, "{point}");
    assert!(!archive.join(TRASH).exists(), "{point}");
    store.reindex().unwrap();
    check(&store);
}

#[test]
fn a_fault_at_each_step_of_deleting_files_of_an_entry_that_stays_leaves_it_whole_or_done() {
    for point in ["entry.unlist", "entry.kept_save"] {
        for mode in [faults::Mode::Fail, faults::Mode::Crash] {
            kept_fault_case(point, mode);
        }
    }
}

#[test]
fn a_retried_deletion_that_only_finished_an_earlier_one_succeeds() {
    let pair = combined_pair();
    let store = pair.open();
    faults::arm(&[("entry.trash_remove", 1, faults::Mode::Fail)]);
    assert!(pair.purge(&store).unwrap().cleanup_pending);
    faults::disarm();
    let right_revision = {
        // The entry's rows are gone; the request is repeated with what
        // the person last saw.
        pair.gone(&store);
        Revision(0)
    };
    assert!(
        store
            .purge_removed_item(pair.right, right_revision, pair.owner.user_id)
            .is_ok()
    );
    pair.clean();
}

/// A person with `role` in the pair's collection, or none.
fn person(store: &Store, pair: &Pair, name: &str, role: Option<Role>) -> Principal {
    store
        .create_user(name, "a long test password", false)
        .unwrap();
    let principal = store
        .login(name, "a long test password", "test")
        .unwrap()
        .1
        .principal;
    if let Some(role) = role {
        Catalog::grant(store, pair.collection, principal.user_id, role).unwrap();
    }
    principal
}

fn service(store: &Arc<Store>) -> CollectionService {
    CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    )
}

/// Delete Right as `actor`, with removing its files from disk failing,
/// so the rows are gone and the deletion is left to finish.
fn delete_leaving_clean_up(
    pair: &Pair,
    store: &Store,
    service: &CollectionService,
    actor: &Principal,
) {
    let revision = Catalog::item(store, pair.right).unwrap().revision;
    faults::arm(&[("entry.trash_remove", 1, faults::Mode::Fail)]);
    let result = service.purge_item(actor, pair.right, revision);
    faults::disarm();
    // The person is told it is deleted, and that clean-up is left.
    assert!(result.unwrap().cleanup_pending);
    assert_eq!(
        saved_run(&pair.state, pair.right).as_deref(),
        Some("rows_deleted")
    );
}

#[test]
fn the_person_who_asked_can_finish_a_deletion_after_its_rows_are_gone() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    let asker = person(&store, &pair, "asker", Some(Role::Curator));
    let stranger = person(&store, &pair, "stranger", None);
    let viewer = person(&store, &pair, "viewer", Some(Role::Viewer));
    delete_leaving_clean_up(&pair, &store, &service, &asker);
    pair.gone(&store);
    // Someone who can't curate the collection learns nothing, and
    // nothing is finished for them.
    for other in [&stranger, &viewer] {
        assert!(matches!(
            service.purge_item(other, pair.right, Revision(0)),
            Err(Error::NotFound)
        ));
    }
    assert!(pair.archive.join(TRASH).exists());
    // The asker may finish it even after losing curator access.
    Catalog::grant(store.as_ref(), pair.collection, asker.user_id, Role::Viewer).unwrap();
    let finished = service.purge_item(&asker, pair.right, Revision(0)).unwrap();
    assert!(!finished.cleanup_pending);
    assert!(finished.freed_bytes > 0);
    pair.clean();
    // Once it is finished, the asker may still retry and is told it is
    // done; others still learn nothing.
    assert!(
        !service
            .purge_item(&asker, pair.right, Revision(0))
            .unwrap()
            .cleanup_pending
    );
    for other in [&stranger, &viewer] {
        assert!(matches!(
            service.purge_item(other, pair.right, Revision(0)),
            Err(Error::NotFound)
        ));
    }
}

/// Delete Right as the owner, all the way through.
fn delete_finished(pair: &Pair, store: &Store, service: &CollectionService) {
    let revision = Catalog::item(store, pair.right).unwrap().revision;
    let result = service
        .purge_item(&pair.owner, pair.right, revision)
        .unwrap();
    assert!(!result.cleanup_pending);
    pair.gone(store);
    pair.clean();
}

/// Every file under the archive with the hash of its bytes.
fn archive_files(archive: &Path) -> BTreeMap<PathBuf, String> {
    fn visit(path: &Path, found: &mut BTreeMap<PathBuf, String>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, found);
            } else {
                found.insert(path.clone(), Digest::sha256(&fs::read(&path).unwrap()).hex);
            }
        }
    }
    let mut found = BTreeMap::new();
    visit(archive, &mut found);
    found
}

fn collection_folder(store: &Store) -> String {
    lock(&store.db)
        .unwrap()
        .query_row("SELECT path FROM collections", [], |row| row.get(0))
        .unwrap()
}

fn count(store: &Store, sql: &str, value: &str) -> i64 {
    lock(&store.db)
        .unwrap()
        .query_row(sql, [value], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_retry_after_the_deletion_finished_answers_done() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    let curator = person(&store, &pair, "curator", Some(Role::Curator));
    let stranger = person(&store, &pair, "stranger", None);
    let viewer = person(&store, &pair, "viewer", Some(Role::Viewer));
    delete_finished(&pair, &store, &service);
    // The first answer was lost, so the person asks again; so does a
    // curator from another tab.
    for actor in [&pair.owner, &curator] {
        let again = service.purge_item(actor, pair.right, Revision(0)).unwrap();
        assert!(!again.cleanup_pending);
        assert_eq!(again.freed_bytes, 0);
    }
    pair.gone(&store);
    pair.clean();
    // Nobody else learns the entry existed, and an id never deleted is
    // simply not found.
    for other in [&stranger, &viewer] {
        assert!(matches!(
            service.purge_item(other, pair.right, Revision(0)),
            Err(Error::NotFound)
        ));
    }
    assert!(matches!(
        service.purge_item(&pair.owner, ItemId::new(), Revision(0)),
        Err(Error::NotFound)
    ));
    // After a restart too.
    drop(service);
    drop(store);
    let store = Arc::new(pair.open());
    let again = super::tests::service(&store)
        .purge_item(&pair.owner, pair.right, Revision(0))
        .unwrap();
    assert!(!again.cleanup_pending);
}

#[test]
fn a_retry_after_the_deletion_finished_removes_what_it_left() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    delete_finished(&pair, &store, &service);
    // The imports and jobs the deletion covered, as its record keeps them.
    let plan: ItemPurgePlan = serde_json::from_str(
        &lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT plan FROM private.purged_items WHERE item_id=?",
                [pair.right.to_string()],
                |row| row.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    let mut scratch = plan
        .imports
        .iter()
        .map(|id| pair.state.join("imports").join(id))
        .chain(
            plan.jobs
                .iter()
                .map(|id| pair.state.join("uploads").join(id)),
        )
        .collect::<Vec<_>>();
    assert!(!scratch.is_empty());
    scratch.truncate(2);
    // What a bug or an older release could leave: a moved-aside folder,
    // an entry folder, an import's scratch folder, an original's row and
    // folder, and a row naming the entry.
    let collection = collection_folder(&store);
    let right = pair.right.to_string();
    let trash = pair.archive.join(TRASH).join(&right);
    fs::create_dir_all(trash.join("0")).unwrap();
    fs::write(trash.join("0/track.flac"), b"left in the trash").unwrap();
    let entry = pair
        .archive
        .join(&collection)
        .join("items")
        .join(format!("right--{right}"));
    fs::create_dir_all(entry.join("revisions/9")).unwrap();
    fs::write(entry.join("revisions/9/item.json"), b"{}").unwrap();
    for folder in &scratch {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("staged.flac"), b"staged").unwrap();
    }
    let capture = CaptureId::new().to_string();
    let capture_folder = pair
        .archive
        .join(&collection)
        .join("captures")
        .join(&capture);
    fs::create_dir_all(&capture_folder).unwrap();
    fs::write(capture_folder.join("payload.flac"), b"stray original").unwrap();
    {
        let db = lock(&store.db).unwrap();
        db.execute(
            "INSERT INTO captures(id,collection_id,revision,item_id,record) VALUES(?,?,1,?,'{}')",
            params![capture, pair.collection.to_string(), right],
        )
        .unwrap();
        db.execute(
            "INSERT OR IGNORE INTO private.library_dirty(item_id) VALUES(?)",
            [&right],
        )
        .unwrap();
    }
    let result = service
        .purge_item(&pair.owner, pair.right, Revision(0))
        .unwrap();
    assert!(!result.cleanup_pending);
    assert!(result.freed_bytes > 0);
    pair.gone(&store);
    pair.clean();
    assert!(!entry.exists());
    assert!(scratch.iter().all(|folder| !folder.exists()));
    assert!(!capture_folder.exists());
    assert_eq!(
        count(&store, "SELECT COUNT(*) FROM captures WHERE id=?", &capture),
        0
    );
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM private.library_dirty WHERE item_id=?",
            &right
        ),
        0
    );
    // The entry stays recorded as deleted for good.
    assert!(was_purged(&lock(&store.db).unwrap(), pair.right).unwrap());
}

#[test]
fn a_retry_of_an_old_deletion_with_no_saved_plan_looks_by_the_entry_alone() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    let curator = person(&store, &pair, "curator", Some(Role::Curator));
    let stranger = person(&store, &pair, "stranger", None);
    delete_finished(&pair, &store, &service);
    let right = pair.right.to_string();
    // As an older release recorded it: no requester, no plan.
    lock(&store.db)
        .unwrap()
        .execute(
            "UPDATE private.purged_items SET requested_by=NULL,plan=NULL WHERE item_id=?",
            [&right],
        )
        .unwrap();
    let trash = pair.archive.join(TRASH).join(&right);
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("left"), b"left").unwrap();
    lock(&store.db)
        .unwrap()
        .execute(
            "INSERT OR IGNORE INTO private.library_dirty(item_id) VALUES(?)",
            [&right],
        )
        .unwrap();
    assert!(matches!(
        service.purge_item(&stranger, pair.right, Revision(0)),
        Err(Error::NotFound)
    ));
    assert!(trash.exists());
    let result = service
        .purge_item(&curator, pair.right, Revision(0))
        .unwrap();
    assert!(!result.cleanup_pending);
    pair.clean();
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM private.library_dirty WHERE item_id=?",
            &right
        ),
        0
    );
}

#[test]
fn a_retry_after_the_deletion_finished_never_touches_another_entry() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    delete_finished(&pair, &store, &service);
    // As if an id the deletion recorded were now another entry's: its
    // saved plan names Left's original, Left's attachment and Left's
    // folders.
    let left = Catalog::item(store.as_ref(), pair.left).unwrap();
    let capture = left.captures[0].id.to_string();
    let collection = collection_folder(&store);
    let left_folder: String = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT path FROM items WHERE id=?",
            [pair.left.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    let asset: Option<String> = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT id FROM assets WHERE collection_id=? LIMIT 1",
            [pair.collection.to_string()],
            |row| row.get(0),
        )
        .optional()
        .unwrap();
    {
        let db = lock(&store.db).unwrap();
        db.execute(
            "UPDATE private.purged_items SET plan=json_insert(plan,
               '$.captures[#]',?2,
               '$.folders[#]',?3,
               '$.folders[#]',?4,
               '$.assets[#]',?5)
             WHERE item_id=?1",
            params![
                pair.right.to_string(),
                capture,
                format!("{collection}/captures/{capture}"),
                left_folder,
                asset.clone().unwrap_or_default()
            ],
        )
        .unwrap();
    }
    let before = archive_files(&pair.archive);
    let rows = |store: &Store| {
        (
            count(store, "SELECT COUNT(*) FROM captures WHERE id=?", &capture),
            count(
                store,
                "SELECT COUNT(*) FROM assets WHERE id=?",
                asset.as_deref().unwrap_or(""),
            ),
            count(
                store,
                "SELECT COUNT(*) FROM archive_index_files WHERE path LIKE ?||'/%'",
                &left_folder,
            ),
        )
    };
    let rows_before = rows(&store);
    assert_eq!(rows_before.0, 1);
    assert!(
        !service
            .purge_item(&pair.owner, pair.right, Revision(0))
            .unwrap()
            .cleanup_pending
    );
    assert_eq!(archive_files(&pair.archive), before);
    assert_eq!(rows(&store), rows_before);
    let left = Catalog::item(store.as_ref(), pair.left).unwrap();
    assert_eq!(left.captures.len(), 1);
    // And Left still opens whole after a restart.
    drop(service);
    drop(store);
    let store = pair.open();
    assert!(Catalog::item(&store, pair.left).is_ok());
    assert!(stored(&pair.archive, b"Left"));
}

/// The folder a deleted entry left behind, under its collection.
fn leftover_entry_folder(pair: &Pair, store: &Store) -> PathBuf {
    pair.archive
        .join(collection_folder(store))
        .join("items")
        .join(format!("right--{}", pair.right))
}

#[test]
fn a_retry_keeps_a_leftover_entry_folder_holding_another_entry_s_originals() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    delete_finished(&pair, &store, &service);
    // Left's disc was first saved with Right, the older way: its files
    // sit in Right's folder, and its locator says so.
    let left = Catalog::item(store.as_ref(), pair.left).unwrap();
    let capture = left.captures[0].id.to_string();
    let representation = left.captures[0].representations[0].id.to_string();
    let folder = leftover_entry_folder(&pair, &store);
    let file = folder
        .join("files")
        .join(&representation)
        .join("track.flac");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"Left's exact original").unwrap();
    lock(&store.db)
        .unwrap()
        .execute(
            "INSERT INTO legacy_payload_locators(capture_id,item_id,relative_path) VALUES(?,?,'files')",
            params![capture, pair.right.to_string()],
        )
        .unwrap();
    let result = service
        .purge_item(&pair.owner, pair.right, Revision(0))
        .unwrap();
    assert!(!result.cleanup_pending);
    assert_eq!(fs::read(&file).unwrap(), b"Left's exact original");
    let locator: (String, String) = lock(&store.db)
        .unwrap()
        .query_row(
            "SELECT item_id,relative_path FROM legacy_payload_locators WHERE capture_id=?",
            [&capture],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(locator, (pair.right.to_string(), "files".into()));
    assert!(Catalog::item(store.as_ref(), pair.left).is_ok());
}

#[test]
fn an_unreadable_attachment_record_keeps_entry_folders_but_the_retry_goes_on() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    delete_finished(&pair, &store, &service);
    let folder = leftover_entry_folder(&pair, &store);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("kept"), b"might be an attachment's").unwrap();
    let trash = pair.archive.join(TRASH).join(pair.right.to_string());
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("left"), b"left").unwrap();
    lock(&store.db)
        .unwrap()
        .execute(
            "INSERT INTO assets(id,collection_id,revision,record,deleted) VALUES(?,?,1,'[\"not a record\"]',0)",
            params![AssetId::new().to_string(), pair.collection.to_string()],
        )
        .unwrap();
    let result = service
        .purge_item(&pair.owner, pair.right, Revision(0))
        .unwrap();
    assert!(!result.cleanup_pending);
    assert!(folder.join("kept").exists());
    assert!(!trash.exists());
}

#[test]
fn a_failed_retry_says_so_without_the_server_s_detail() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    delete_finished(&pair, &store, &service);
    let trash = pair.archive.join(TRASH).join(pair.right.to_string());
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("left"), b"left").unwrap();
    faults::arm(&[("entry.sweep_rows", 1, faults::Mode::Fail)]);
    let failed = service.purge_item(&pair.owner, pair.right, Revision(0));
    faults::disarm();
    let Err(Error::Unavailable(message)) = failed else {
        panic!("expected the retry to say it couldn't finish: {failed:?}");
    };
    assert!(!message.contains("injected"), "{message}");
    assert!(trash.exists());
    // Asking again finishes it.
    assert!(
        !service
            .purge_item(&pair.owner, pair.right, Revision(0))
            .unwrap()
            .cleanup_pending
    );
    assert!(!trash.exists());
}

#[test]
fn a_retry_never_removes_the_folder_of_a_deletion_saved_since_it_last_looked() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, service, owner, item) = two_disc_entry(&archive, &state);
    let (gone, live) = (item.captures[0].id, item.captures[1].id);
    delete_files(&service, &owner, &item, gone).unwrap();
    let (plans, _) =
        finished_file_deletions(&lock(&store.db).unwrap(), item.id, &BTreeSet::from([gone]))
            .unwrap()
            .unwrap();
    // Between the retry's first look and its clean-up, another request
    // started deleting the other disc, moved its files aside, then
    // failed and couldn't undo: the person was told nothing was
    // deleted, and the files wait in `.purge/<entry>` to be moved back.
    let mut parked = plans[0].clone();
    parked.captures = vec![live.to_string()];
    save_run(&state, &parked, Phase::Moved);
    let file = archive
        .join(TRASH)
        .join(item.id.to_string())
        .join("0")
        .join("track.bin");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"the other disc's exact original").unwrap();
    // The retry's clean-up, under the writer as the request holds it.
    let swept = {
        let _writer = lock(&store.writer).unwrap();
        store.sweep_finished_file_deletions(item.id, plans)
    };
    assert!(matches!(swept, Err(Error::Busy(_))), "{swept:?}");
    assert_eq!(fs::read(&file).unwrap(), b"the other disc's exact original");
}

#[test]
fn the_store_never_starts_a_new_deletion_for_someone_only_allowed_to_retry() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, _service, owner, item) = two_disc_entry(&archive, &state);
    let still_there = item.captures[1].id;
    assert!(matches!(
        store.purge_item_files(
            item.id,
            item.revision,
            &[still_there],
            false,
            owner.user_id,
            true
        ),
        Err(Error::Forbidden)
    ));
    assert_eq!(
        Catalog::item(store.as_ref(), item.id)
            .unwrap()
            .captures
            .len(),
        2
    );
}

#[test]
fn retries_refuse_on_a_read_only_collection_whoever_asks() {
    // Whole entry.
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    delete_finished(&pair, &store, &service(&store));
    let trash = pair.archive.join(TRASH).join(pair.right.to_string());
    fs::create_dir_all(&trash).unwrap();
    // With the collection's type not installed, its content is read-only.
    let read_only = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::default()),
    );
    assert!(matches!(
        read_only.purge_item(&pair.owner, pair.right, Revision(0)),
        Err(Error::Unavailable(_))
    ));
    assert!(trash.exists());

    // Chosen files, retried by the person who asked, who lost the role.
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, service, _owner, item) = two_disc_entry(&archive, &state);
    store
        .create_user("asker", "a long test password", false)
        .unwrap();
    let asker = store
        .login("asker", "a long test password", "test")
        .unwrap()
        .1
        .principal;
    Catalog::grant(
        store.as_ref(),
        item.collection_id,
        asker.user_id,
        Role::Curator,
    )
    .unwrap();
    let gone = item.captures[0].id;
    delete_files(&service, &asker, &item, gone).unwrap();
    Catalog::grant(
        store.as_ref(),
        item.collection_id,
        asker.user_id,
        Role::Viewer,
    )
    .unwrap();
    let trash = archive.join(TRASH).join(item.id.to_string());
    fs::create_dir_all(&trash).unwrap();
    let read_only = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::default()),
    );
    assert!(matches!(
        delete_files(&read_only, &asker, &item, gone),
        Err(Error::Unavailable(_))
    ));
    assert!(trash.exists());
    // With the type installed, the same retry works.
    assert!(delete_files(&service, &asker, &item, gone).is_ok());
    assert!(!trash.exists());
}

/// An entry with two uploaded originals, its owner and a service.
fn two_disc_entry(
    archive: &Path,
    state: &Path,
) -> (Arc<Store>, CollectionService, Principal, Item) {
    let (store, first) = uploaded_entry(archive, state);
    let actor = store
        .login("owner", "a long test password", "test")
        .unwrap()
        .1
        .principal;
    let service = service(&store);
    let bytes = b"second disc bytes";
    let upload = service
        .create_upload(
            &actor,
            first.id,
            first.revision,
            vec![collector_app::UploadFile {
                visibility: Default::default(),
                name: "disc2.bin".into(),
                bytes: ByteLength(bytes.len() as u64),
                sha256: Some(Digest::sha256(bytes).hex),
            }],
            &context(),
        )
        .unwrap()
        .id;
    collector_app::ImportPort::upload_chunk(store.as_ref(), upload, 0, 0, bytes).unwrap();
    let item = service.commit_upload(&actor, upload, &context()).unwrap();
    assert_eq!(item.captures.len(), 2);
    (store, service, actor, item)
}

fn delete_files(
    service: &CollectionService,
    actor: &Principal,
    item: &Item,
    capture: CaptureId,
) -> Result<ItemPurgeResult> {
    service.purge_item_files(
        actor,
        item.id,
        collector_app::PurgeItemFiles {
            expected_revision: item.revision,
            captures: vec![capture],
            remove_copies: false,
        },
    )
}

#[test]
fn a_retry_after_deleting_chosen_files_finished_answers_done() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, service, owner, item) = two_disc_entry(&archive, &state);
    let gone = item.captures[0].id;
    store
        .create_user("asker", "a long test password", false)
        .unwrap();
    let asker = store
        .login("asker", "a long test password", "test")
        .unwrap()
        .1
        .principal;
    Catalog::grant(
        store.as_ref(),
        item.collection_id,
        asker.user_id,
        Role::Curator,
    )
    .unwrap();
    let first = delete_files(&service, &asker, &item, gone).unwrap();
    assert!(!first.cleanup_pending);
    assert_eq!(saved_run(&state, item.id), None);
    // The first answer was lost; the same request comes again, with the
    // revision the person saw before the deletion.
    let again = delete_files(&service, &asker, &item, gone).unwrap();
    assert!(!again.cleanup_pending);
    assert_eq!(again.freed_bytes, 0);
    // The asker may retry after losing the role to delete files, and a
    // curator may retry someone else's.
    Catalog::grant(
        store.as_ref(),
        item.collection_id,
        asker.user_id,
        Role::Viewer,
    )
    .unwrap();
    assert!(delete_files(&service, &asker, &item, gone).is_ok());
    assert!(delete_files(&service, &owner, &item, gone).is_ok());
    let current = Catalog::item(store.as_ref(), item.id).unwrap();
    let other = current.captures[0].id;
    assert_ne!(other, gone);
    // A stranger learns nothing.
    store
        .create_user("stranger", "a long test password", false)
        .unwrap();
    let stranger = store
        .login("stranger", "a long test password", "test")
        .unwrap()
        .1
        .principal;
    assert!(matches!(
        delete_files(&service, &stranger, &item, gone),
        Err(Error::NotFound)
    ));
    // An original never deleted from it is still not found.
    assert!(matches!(
        delete_files(&service, &owner, &current, CaptureId::new()),
        Err(Error::NotFound)
    ));
    // After a restart too.
    drop(service);
    drop(store);
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    assert!(
        !delete_files(&super::tests::service(&store), &owner, &item, gone)
            .unwrap()
            .cleanup_pending
    );
    assert_eq!(
        Catalog::item(store.as_ref(), item.id)
            .unwrap()
            .captures
            .iter()
            .map(|capture| capture.id)
            .collect::<Vec<_>>(),
        vec![other]
    );
}

#[test]
fn a_retry_after_deleting_chosen_files_removes_leftovers_and_keeps_the_entry_s_other_files() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, service, owner, item) = two_disc_entry(&archive, &state);
    let gone = item.captures[0].id;
    let kept = item.captures[1].id;
    delete_files(&service, &owner, &item, gone).unwrap();
    let before = archive_files(&archive);
    let entry = Catalog::item(store.as_ref(), item.id).unwrap();
    // Leftovers: the moved-aside folder, the deleted original's folder
    // and a stray row about it.
    let collection = collection_folder(&store);
    let trash = archive.join(TRASH).join(item.id.to_string());
    fs::create_dir_all(trash.join("0")).unwrap();
    fs::write(trash.join("0/track.bin"), b"left in the trash").unwrap();
    let capture_folder = archive
        .join(&collection)
        .join("captures")
        .join(gone.to_string());
    fs::create_dir_all(&capture_folder).unwrap();
    fs::write(capture_folder.join("track.bin"), b"stray original").unwrap();
    lock(&store.db)
        .unwrap()
        .execute(
            "INSERT OR IGNORE INTO private.library_dirty_captures(capture_id) VALUES(?)",
            [gone.to_string()],
        )
        .unwrap();
    let result = delete_files(&service, &owner, &item, gone).unwrap();
    assert!(!result.cleanup_pending);
    assert!(result.freed_bytes > 0);
    assert!(!archive.join(TRASH).exists());
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM private.library_dirty_captures WHERE capture_id=?",
            &gone.to_string()
        ),
        0
    );
    // Everything else, the entry and its other original included, is
    // exactly as it was.
    assert_eq!(archive_files(&archive), before);
    let after = Catalog::item(store.as_ref(), item.id).unwrap();
    assert_eq!(after.revision, entry.revision);
    assert_eq!(
        after
            .captures
            .iter()
            .map(|capture| capture.id)
            .collect::<Vec<_>>(),
        vec![kept]
    );
    drop(service);
    drop(store);
    let store = Store::open(&archive, &state).unwrap();
    assert_eq!(Catalog::item(&store, item.id).unwrap().captures.len(), 1);
}

#[test]
fn a_curator_of_the_collection_can_finish_someone_else_s_deletion() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    let curator = person(&store, &pair, "curator", Some(Role::Curator));
    delete_leaving_clean_up(&pair, &store, &service, &pair.owner);
    assert!(
        !service
            .purge_item(&curator, pair.right, Revision(0))
            .unwrap()
            .cleanup_pending
    );
    pair.gone(&store);
    pair.clean();
}

#[test]
fn a_deletion_saved_without_who_asked_can_be_finished_by_a_curator_only() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    let service = service(&store);
    let stranger = person(&store, &pair, "stranger", None);
    delete_leaving_clean_up(&pair, &store, &service, &pair.owner);
    // As an older release saved it: no requester in the plan.
    lock(&store.db)
        .unwrap()
        .execute(
            "UPDATE private.item_purge_runs SET plan=json_remove(plan,'$.requested_by')",
            [],
        )
        .unwrap();
    assert!(matches!(
        service.purge_item(&stranger, pair.right, Revision(0)),
        Err(Error::NotFound)
    ));
    assert!(
        !service
            .purge_item(&pair.owner, pair.right, Revision(0))
            .unwrap()
            .cleanup_pending
    );
    pair.clean();
}

#[test]
fn a_deletion_left_unfinished_finishes_while_the_server_runs() {
    let pair = combined_pair();
    let store = Arc::new(pair.open());
    faults::arm(&[("entry.trash_remove", 1, faults::Mode::Fail)]);
    assert!(pair.purge(&store).unwrap().cleanup_pending);
    faults::disarm();
    assert_eq!(store.saved_purges().unwrap(), vec![pair.right]);
    // While the cause lasts it stays saved, to be tried again.
    faults::arm(&[("entry.trash_remove", 1, faults::Mode::Fail)]);
    assert!(!store.finish_saved_purge(pair.right).unwrap());
    faults::disarm();
    assert!(pair.archive.join(TRASH).exists());
    // Then it finishes with no restart, even alongside a person's retry.
    let background = {
        let store = store.clone();
        let id = pair.right;
        std::thread::spawn(move || store.finish_saved_purge(id).unwrap())
    };
    let retried = store.purge_removed_item(pair.right, Revision(0), pair.owner.user_id);
    assert!(background.join().unwrap());
    // Whichever finished it, the retry is told it is done.
    assert!(!retried.unwrap().cleanup_pending);
    pair.gone(&store);
    pair.clean();
    assert!(store.saved_purges().unwrap().is_empty());
}

#[test]
fn deleting_files_of_an_entry_that_stays_finishes_while_the_server_runs() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let (store, item) = uploaded_entry(&archive, &state);
    faults::arm(&[("entry.kept_save", 1, faults::Mode::Fail)]);
    let result = store
        .purge_item_files(
            item.id,
            item.revision,
            &[item.captures[0].id],
            false,
            UserId::new(),
            false,
        )
        .unwrap();
    faults::disarm();
    assert!(result.cleanup_pending);
    let before = Catalog::item(store.as_ref(), item.id).unwrap().revision;
    assert!(store.finish_saved_purge(item.id).unwrap());
    // The entry is saved again without the deleted files' history.
    let saved = Catalog::item(store.as_ref(), item.id).unwrap();
    assert!(saved.revision > before);
    assert!(saved.captures.is_empty());
    assert!(saved.lifecycle.historical_captures.is_empty());
    assert_eq!(saved_run(&state, item.id), None);
}

#[test]
fn a_failure_after_the_rows_are_gone_says_the_entry_was_deleted() {
    // Each step after the point of no return, as a failure: the request
    // succeeds and says clean-up is left; the next start finishes it.
    for point in ["entry.trash_remove", "entry.files_removed"] {
        let pair = combined_pair();
        let store = Arc::new(pair.open());
        let service = service(&store);
        let revision = Catalog::item(store.as_ref(), pair.right).unwrap().revision;
        faults::arm(&[(point, 1, faults::Mode::Fail)]);
        let result = service.purge_item(&pair.owner, pair.right, revision);
        faults::disarm();
        assert!(result.unwrap().cleanup_pending, "{point}");
        pair.gone(&store);
        drop(service);
        drop(store);
        let store = pair.open();
        pair.gone(&store);
        pair.clean();
    }
}

#[test]
fn deleting_an_entry_removes_its_rows_everywhere_and_leaves_its_siblings() {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let session = store
        .login("owner", "a long test password", "setup")
        .unwrap()
        .1;
    let actor = session.principal.clone();
    let service = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    let collection = service
        .create_collection(
            &session,
            CreateCollectionCommand {
                name: "Music".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &context(),
        )
        .unwrap()
        .id;
    let doomed = upload_into(&store, &service, &actor, collection, "Doomed");
    let sibling = upload_into(&store, &service, &actor, collection, "Sibling");
    let owner = actor.user_id.to_string();
    let mut tied = BTreeMap::<ItemId, Vec<String>>::new();
    for item in [&doomed, &sibling] {
        let capture = item.captures[0].id.to_string();
        let i = item.id.to_string();
        let job = JobId::new().to_string();
        let import = ImportId::new().to_string();
        tied.insert(
            item.id,
            vec![i.clone(), capture.clone(), job.clone(), import.clone()],
        );
        let db = lock(&store.db).unwrap();
        let run = |sql: &str, values: &[&str]| {
            db.execute(sql, rusqlite::params_from_iter(values))
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
        };
        let fresh = || JobId::new().to_string();
        let c = collection.to_string();
        run("INSERT INTO private.imports(id,user_id,revision,collection_id,source_kind,package_name,files,capture_id,representation_id,item_id,candidates,limitations,phase,created_at,updated_at)
             VALUES(?1,?2,1,?3,'browser','folder','[]',?4,?5,?6,'[]','[]','cancelled',1,1)", &[&import, &owner, &c, &fresh(), &fresh(), &i]);
        run("INSERT INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
             VALUES(?1,?2,?3,?4,'integrity_verification','completed','completed',1,1,1,1,1,json_object('import_id',?5),0)", &[&job, &owner, &c, &i, &import]);
        run(
            "INSERT INTO private.acquisition_links(owner_job,input_key,acquisition_job) VALUES(?1,?2,?1)",
            &[&job, &fresh()],
        );
        run(
            "INSERT INTO private.acquisition_waits(owner_job,acquisition_job) VALUES(?1,?1)",
            &[&job],
        );
        run(
            "INSERT INTO private.activity(user_id,item_id,record) VALUES(?1,?2,'{}')",
            &[&owner, &i],
        );
        run(
            "INSERT INTO private.derivative_direct_requests(job_id) VALUES(?1)",
            &[&job],
        );
        run(
            "INSERT INTO private.digital_checkpoints(job_id,record) VALUES(?1,'{}')",
            &[&job],
        );
        run(
            "INSERT INTO private.digital_children(parent,child) VALUES(?1,?2)",
            &[&job, &fresh()],
        );
        run(
            "INSERT INTO private.digital_waits(parent,child) VALUES(?2,?1)",
            &[&job, &fresh()],
        );
        run(
            "INSERT INTO private.game_scan_members(parent,item_id,representation_id,job_id) VALUES(?1,?2,?3,?1)",
            &[&job, &i, &fresh()],
        );
        run(
            "INSERT INTO private.game_direct_members(request_id,user_id,job_id) VALUES(?3,?2,?1)",
            &[&job, &owner, &fresh()],
        );
        run(
            "INSERT INTO private.guided_ingest_intents(import_id,user_id,plan_token,target_item_id,default_title,enrichment,created_at,updated_at) VALUES(?1,?2,'plan',?3,'Title','none',1,1)",
            &[&import, &owner, &i],
        );
        run(
            "INSERT INTO private.import_cleanup(import_id,requested_at) VALUES(?1,1)",
            &[&import],
        );
        run(
            "INSERT INTO private.inbox_cleanup(import_id,source_path,job_id,record) VALUES(?1,'folder',?2,'{}')",
            &[&import, &job],
        );
        run(
            "INSERT INTO private.intake_members(intake_id,position,file_count,import_id,record) VALUES(?2,0,1,?1,'{}')",
            &[&import, &fresh()],
        );
        run(
            "INSERT INTO private.item_import_generations(import_id,generation) VALUES(?1,0)",
            &[&import],
        );
        run(
            "INSERT OR IGNORE INTO private.item_job_generations(job_id,generation) VALUES(?1,0)",
            &[&job],
        );
        run(
            "INSERT OR IGNORE INTO private.library_dirty(item_id) VALUES(?1)",
            &[&i],
        );
        run(
            "INSERT OR IGNORE INTO private.library_dirty_captures(capture_id) VALUES(?1)",
            &[&capture],
        );
        run(
            "INSERT INTO private.preparation_members(batch_id,job_id) VALUES(?1,?2)",
            &[&job, &fresh()],
        );
        run(
            "INSERT INTO private.processing_jobs(job_id,frozen_input) VALUES(?1,'{}')",
            &[&job],
        );
        run(
            "INSERT INTO private.import_publication_stages(job_id,import_revision,directory,stamps) VALUES(?1,1,NULL,'[]')",
            &[&job],
        );
        run(
            "INSERT INTO private.provisional_processing_observations(observation_id,import_id,job_id,record) VALUES(?3,?1,?2,'{}')",
            &[&import, &job, &fresh()],
        );
        run(
            "INSERT INTO private.scan_admissions(job_id,scan_key) VALUES(?1,?2)",
            &[&job, &fresh()],
        );
        run(
            "INSERT INTO private.scan_requests(job_id,kind,owner) VALUES(?1,'item',?2)",
            &[&job, &i],
        );
        run(
            "INSERT INTO private.snapshot_bindings(job_id,snapshot_id,item_id,generation) VALUES(?1,'snap',?2,0)",
            &[&job, &i],
        );
        run(
            "INSERT INTO private.work_history(user_id,target,action) VALUES(?1,'job:'||?2,'dismiss')",
            &[&owner, &job],
        );
        run(
            "INSERT INTO private.bulk_library_members(batch_id,position,collection_id,item_id,state,record) VALUES(?1,0,?2,?3,'settled','{}')",
            &[&fresh(), &c, &i],
        );
    }
    let mentions = |needle: &str| -> Vec<String> {
        let db = lock(&store.db).unwrap();
        let mut found = Vec::new();
        for schema in ["main", "private"] {
            let tables = db
                .prepare(&format!("SELECT name FROM {schema}.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'search_%'"))
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            for table in tables {
                let columns = db
                    .prepare(&format!(
                        "SELECT name FROM pragma_table_info('{table}','{schema}')"
                    ))
                    .unwrap()
                    .query_map([], |row| row.get::<_, String>(0))
                    .unwrap()
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .unwrap();
                let condition = columns
                    .iter()
                    .map(|column| format!("instr(CAST(\"{column}\" AS TEXT),?1)>0"))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                let count: i64 = db
                    .query_row(
                        &format!("SELECT count(*) FROM {schema}.\"{table}\" WHERE {condition}"),
                        [needle],
                        |row| row.get(0),
                    )
                    .unwrap();
                if count > 0 {
                    found.push(table);
                }
            }
        }
        found
    };
    let before = tied[&sibling.id]
        .iter()
        .map(|id| mentions(id))
        .collect::<Vec<_>>();
    let removed = store
        .change_item_removed(
            doomed.id,
            Catalog::item(store.as_ref(), doomed.id).unwrap().revision,
            true,
        )
        .unwrap();
    store
        .purge_removed_item(removed.id, removed.revision, UserId::new())
        .unwrap();
    // Entry deletion keeps stored answers (a retry is refused because the
    // id is never reused) and records the deleted id.
    let kept = ["purged_items", "command_receipts", "command_outcomes"];
    for needle in &tied[&doomed.id] {
        let left = mentions(needle)
            .into_iter()
            .filter(|table| !kept.contains(&table.as_str()))
            .collect::<Vec<_>>();
        assert!(left.is_empty(), "{needle} is still named in {left:?}");
    }
    let after = tied[&sibling.id]
        .iter()
        .map(|id| mentions(id))
        .collect::<Vec<_>>();
    assert_eq!(after, before);
}
