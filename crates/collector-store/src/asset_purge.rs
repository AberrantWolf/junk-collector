//! Deleting one attachment for good: its catalog row, its saved revisions
//! and its stored files, so the space comes back.
//!
//! The order keeps one crash at any step safe:
//!
//! 1. One transaction deletes the attachment's catalog row and saves a run
//!    row naming the folders to remove (`private.asset_purges`). From then on
//!    nothing in the catalog points at the files.
//! 2. The files are removed. Removing them again is harmless.
//! 3. The run row is marked done. It stays, so a retried request can answer
//!    with what the first one freed.
//!
//! A crash after step 1 leaves a run that is not done; the next start
//! finishes it before the catalog is checked ([`settle_at_startup`]), and a
//! rebuild until then leaves its folders out (see `item_purge::HideRuns`),
//! so the attachment never comes back half there. A crash before step 1
//! changes nothing.
//!
//! Bytes another attachment's record still names are kept: only files
//! nothing else refers to are removed.
use super::*;
use std::collections::BTreeSet;

pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.asset_purges(asset_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL,
           plan TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0, freed INTEGER NOT NULL, updated_at INTEGER NOT NULL);",
    )
    .map_err(storage)
}

/// What one deletion removes. Paths are relative to the archive.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AssetPurgePlan {
    /// Folders that belong to this attachment alone.
    pub(crate) folders: Vec<String>,
    /// Files inside those folders that another record still names; they and
    /// the folders holding them stay.
    pub(crate) kept: Vec<String>,
}

struct Run {
    collection: String,
    plan: AssetPurgePlan,
    done: bool,
    freed: u64,
}

fn run(db: &Connection, asset: AssetId) -> Result<Option<Run>> {
    db.query_row(
        "SELECT collection_id,plan,done,freed FROM private.asset_purges WHERE asset_id=?",
        [asset.to_string()],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i64>(3)?,
            ))
        },
    )
    .optional()
    .map_err(storage)?
    .map(|(collection, plan, done, freed)| {
        Ok(Run {
            collection,
            plan: serde_json::from_str(&plan).map_err(storage)?,
            done,
            freed: u64::try_from(freed).unwrap_or(0),
        })
    })
    .transpose()
}

/// Folders of deletions not finished yet, which a rebuild must leave out.
pub(crate) fn unfinished_folders(db: &Connection) -> Result<Vec<String>> {
    let mut statement = db
        .prepare("SELECT plan FROM private.asset_purges WHERE done=0")
        .map_err(storage)?;
    let plans = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut folders = Vec::new();
    for plan in plans {
        let plan: AssetPurgePlan = serde_json::from_str(&plan).map_err(storage)?;
        folders.extend(plan.folders);
    }
    Ok(folders)
}

fn inside(path: &str, folder: &str) -> bool {
    Path::new(path).starts_with(Path::new(folder))
}

/// The folders an attachment's files live in: its own folder in the
/// collection, and for an older cover, the folder named by it inside its
/// entry's folder. A stored file anywhere else is left alone.
fn folders_of(
    archive: &Path,
    collection: &Path,
    record: &archive_v3::AssetRecordV3,
) -> Result<Vec<String>> {
    let id = record.asset.id.to_string();
    let own = relative(archive, &collection.join("assets").join(&id))?;
    let mut folders = vec![own.clone()];
    for payload in &record.legacy_payloads {
        publication::validate_relative_path(&payload.relative_path)?;
        if inside(&payload.relative_path, &own) {
            continue;
        }
        let mut parent = Path::new(&payload.relative_path).parent();
        while let Some(folder) = parent {
            if folder.file_name().is_some_and(|name| name == id.as_str()) {
                let folder = folder.to_string_lossy().into_owned();
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
                break;
            }
            parent = folder.parent();
        }
    }
    Ok(folders)
}

/// Stored paths inside `folder` that another attachment's record names, in
/// any collection. SQLite does the matching, so nothing is parsed per record.
/// An older import's files never sit in an attachment's folder: they live in
/// the `files` folder of the entry they were first saved with.
fn named_elsewhere(db: &Connection, asset: AssetId, folder: &str) -> Result<BTreeSet<String>> {
    let mut statement = db
        .prepare(
            "SELECT json_extract(p.value,'$.relative_path') FROM assets a, json_each(a.record,'$.legacy_payloads') p
             WHERE a.id<>?2 AND substr(json_extract(p.value,'$.relative_path'),1,length(?1)+1)=?1||'/'",
        )
        .map_err(storage)?;
    let mut named = BTreeSet::new();
    for path in statement
        .query_map(params![folder, asset.to_string()], |row| {
            row.get::<_, String>(0)
        })
        .map_err(storage)?
    {
        named.insert(path.map_err(storage)?);
    }
    Ok(named)
}

/// Whether any entry of the collection has this picture as its chosen cover.
fn chosen_as_cover(db: &Connection, collection: CollectionId, asset: AssetId) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM metadata_authorities WHERE collection_id=?
           AND json_extract(record,'$.authority.artwork_choice')=?)",
        [collection.to_string(), asset.to_string()],
        |row| row.get(0),
    )
    .map_err(storage)
}

fn plan(
    db: &Connection,
    archive: &Path,
    record: &archive_v3::AssetRecordV3,
) -> Result<AssetPurgePlan> {
    let collection = collection_path(db, archive, record.collection_id)?;
    let folders = folders_of(archive, &collection, record)?;
    let mut kept = BTreeSet::new();
    for folder in &folders {
        kept.extend(named_elsewhere(db, record.asset.id, folder)?);
    }
    Ok(AssetPurgePlan {
        folders,
        kept: kept.into_iter().collect(),
    })
}

/// Every file under `path`, relative to the archive.
fn files_under(archive: &Path, path: &Path, files: &mut Vec<String>) -> Result<()> {
    if !path.try_exists().map_err(storage)? {
        return Ok(());
    }
    if !path.is_dir() {
        files.push(relative(archive, path)?);
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(|error| fs_error("read", path, error))? {
        let entry = entry.map_err(storage)?;
        files_under(archive, &entry.path(), files)?;
    }
    Ok(())
}

/// The files a plan removes, and their size.
fn removed_files(archive: &Path, plan: &AssetPurgePlan) -> Result<(Vec<String>, u64)> {
    let mut files = Vec::new();
    for folder in &plan.folders {
        files_under(archive, &archive.join(folder), &mut files)?;
    }
    files.retain(|file| !plan.kept.contains(file));
    let mut bytes = 0;
    for file in &files {
        bytes += fs::symlink_metadata(archive.join(file))
            .map(|metadata| metadata.len())
            .unwrap_or(0);
    }
    Ok((files, bytes))
}

/// Remove what the plan removes. Safe to repeat.
fn remove(archive: &Path, plan: &AssetPurgePlan) -> Result<()> {
    for folder in &plan.folders {
        publication::validate_relative_path(folder)?;
        let path = archive.join(folder);
        if !path.try_exists().map_err(storage)? {
            continue;
        }
        faults::point("asset.remove")?;
        if !plan.kept.iter().any(|file| inside(file, folder)) {
            fs::remove_dir_all(&path).map_err(|error| fs_error("remove", &path, error))?;
        } else {
            let (files, _) = removed_files(
                archive,
                &AssetPurgePlan {
                    folders: vec![folder.clone()],
                    kept: plan.kept.clone(),
                },
            )?;
            for file in files {
                let file = archive.join(file);
                fs::remove_file(&file).map_err(|error| fs_error("remove", &file, error))?;
            }
            prune_empty(&path)?;
        }
        if let Some(parent) = path.parent() {
            sync_directory(parent)?;
        }
    }
    Ok(())
}

/// Remove empty folders under `path`, and `path` itself when it ends up empty.
fn prune_empty(path: &Path) -> Result<bool> {
    if !path.is_dir() {
        return Ok(false);
    }
    let mut empty = true;
    for entry in fs::read_dir(path).map_err(|error| fs_error("read", path, error))? {
        let entry = entry.map_err(storage)?;
        if !prune_empty(&entry.path())? {
            empty = false;
        }
    }
    if empty {
        fs::remove_dir(path).map_err(|error| fs_error("remove", path, error))?;
    }
    Ok(empty)
}

/// Finish a deletion whose rows are gone: remove its files and mark it done.
/// A rebuild may have put the row back from files still on disk; it goes
/// again.
fn finish(db: &Connection, archive: &Path, asset: AssetId, plan: &AssetPurgePlan) -> Result<()> {
    db.execute("DELETE FROM assets WHERE id=?", [asset.to_string()])
        .map_err(storage)?;
    remove(archive, plan)?;
    faults::point("asset.done")?;
    db.execute(
        "UPDATE private.asset_purges SET done=1,updated_at=? WHERE asset_id=?",
        params![Utc::now().timestamp(), asset.to_string()],
    )
    .map_err(storage)?;
    Ok(())
}

/// `finish`, logging a failure. The deletion has happened by then; asking
/// again, saving under the same id, or the next start finishes it.
fn finish_or_log(
    db: &Connection,
    archive: &Path,
    asset: AssetId,
    plan: &AssetPurgePlan,
) -> Result<()> {
    finish(db, archive, asset, plan).inspect_err(|error| {
        tracing::warn!(%asset, %error, "an attachment is deleted but its files couldn't all be removed yet; it will be finished later");
    })
}

/// Finish, at startup and before the catalog is checked, every deletion a
/// crash interrupted after its rows went. Never fails: one that fails again
/// is logged and tried at the next start or the next request for it.
pub(crate) fn settle_at_startup(db: &mut Connection, archive: &Path) -> Result<()> {
    let mut statement = db
        .prepare("SELECT asset_id,plan FROM private.asset_purges WHERE done=0")
        .map_err(storage)?;
    let runs = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(statement);
    for (asset, plan) in runs {
        tracing::info!(%asset, "finishing an attachment deletion that stopped after deleting its row");
        let result = (|| -> Result<()> {
            let plan: AssetPurgePlan = serde_json::from_str(&plan).map_err(storage)?;
            finish(db, archive, asset.parse().map_err(storage)?, &plan)
        })();
        if let Err(error) = result {
            tracing::warn!(%asset, %error, "could not finish an attachment deletion yet; will retry");
        }
    }
    Ok(())
}

impl Store {
    /// Finish an unfinished deletion of this id before anything is saved
    /// under it again. Some ids are worked out from their inputs (a fetched
    /// cover's is), so the same id can come back while the files of its
    /// deletion are still on disk; finishing that deletion later would remove
    /// the new attachment. Refuses the write while it can't be finished. The
    /// caller holds the archive writer.
    pub(crate) fn settle_asset_purge_under_writer(&self, asset: AssetId) -> Result<()> {
        let db = lock(&self.db)?;
        let Some(run) = run(&db, asset)? else {
            return Ok(());
        };
        if run.done {
            return Ok(());
        }
        finish(&db, &self.archive, asset, &run.plan).map_err(|error| {
            tracing::warn!(%asset, %error, "an earlier deletion of this attachment still can't remove its files");
            Error::Unavailable(
                "An earlier deletion of this attachment couldn't remove all its files yet, so nothing can be saved under it. Try again later, or restart the server."
                    .into(),
            )
        })
    }

    /// Finish every attachment deletion that removed its row but not all its
    /// files yet. Returns, for each one still not finished, its id and why.
    /// The caller holds the archive writer.
    pub(crate) fn finish_asset_purges_under_writer(&self) -> Result<Vec<String>> {
        self.archive_guard.check()?;
        let db = lock(&self.db)?;
        let ids = {
            let mut statement = db
                .prepare("SELECT asset_id FROM private.asset_purges WHERE done=0 ORDER BY asset_id")
                .map_err(storage)?;
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        let mut left = Vec::new();
        for id in ids {
            let result = (|| -> Result<()> {
                let asset: AssetId = id.parse().map_err(storage)?;
                let run = run(&db, asset)?.ok_or(Error::NotFound)?;
                finish_or_log(&db, &self.archive, asset, &run.plan)
            })();
            if let Err(error) = result {
                left.push(format!("{id} ({error})"));
            }
        }
        Ok(left)
    }

    /// The bytes deleting this attachment now would free, from the same plan
    /// the delete uses: file sizes only, and files another record still names
    /// are not counted.
    pub(crate) fn asset_purge_bytes(&self, asset: AssetId) -> Result<u64> {
        let record = self.asset_record_v3(asset)?;
        let db = lock(&self.db)?;
        let plan = plan(&db, &self.archive, &record)?;
        Ok(removed_files(&self.archive, &plan)?.1)
    }

    /// Delete one attachment for good and return the bytes freed. Refuses an
    /// attachment of another collection (as not found) or another version
    /// than `expected` (as a conflict). Asking again after it is deleted
    /// returns what the first request freed. Once the row is gone the
    /// deletion has happened: a failure removing its files after that is
    /// answered as success with the clean-up still pending, not as an error.
    /// The caller has checked the actor may curate the collection.
    pub(crate) fn purge_asset_record(
        &self,
        collection_id: CollectionId,
        asset: AssetId,
        expected: Revision,
    ) -> Result<collector_app::AssetPurgeResult> {
        let _writer = lock(&self.writer)?;
        self.archive_guard.check()?;
        {
            let db = lock(&self.db)?;
            if let Some(run) = run(&db, asset)? {
                let again: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM assets WHERE id=?)",
                        [asset.to_string()],
                        |row| row.get(0),
                    )
                    .map_err(storage)?;
                if run.done && again {
                    // Some ids are worked out from their inputs (a fetched
                    // cover's is), so a deleted attachment can be added again
                    // under the same id. The old run answers for nothing now.
                    db.execute(
                        "DELETE FROM private.asset_purges WHERE asset_id=?",
                        [asset.to_string()],
                    )
                    .map_err(storage)?;
                } else {
                    if run.collection != collection_id.to_string() {
                        return Err(Error::NotFound);
                    }
                    let cleanup_pending =
                        !run.done && finish_or_log(&db, &self.archive, asset, &run.plan).is_err();
                    return Ok(collector_app::AssetPurgeResult {
                        freed_bytes: run.freed,
                        cleanup_pending,
                    });
                }
            }
            if crate::item_purge::undoable_run_lists_asset(&db, asset)? {
                return Err(Error::Unavailable(
                    "A permanent deletion of this attachment's entry stopped part way and hasn't been undone yet, so nothing was deleted. Try again in a few minutes; the server undoes it in the background."
                        .into(),
                ));
            }
        }
        let record = self.asset_record_v3(asset)?;
        if record.collection_id != collection_id {
            return Err(Error::NotFound);
        }
        if record.revision != expected {
            return Err(Error::Conflict);
        }
        let mut db = lock(&self.db)?;
        // A picture an entry has chosen as its cover stays until another
        // cover is chosen, so deleting never leaves a choice behind. Choices
        // are saved under the writer lock held here, but the check that a
        // newly chosen picture still exists runs before that lock, so a
        // choice saved at the same moment as this delete can still name the
        // deleted picture. The entry then shows its automatic cover, since
        // presentation skips artwork that no longer exists.
        if chosen_as_cover(&db, collection_id, asset)? {
            return Err(Error::Invalid(
                "This picture is chosen as an entry's cover. On that entry's Identity tab, choose another cover or the automatic cover first, then delete it.".into(),
            ));
        }
        let plan = plan(&db, &self.archive, &record)?;
        let (files, freed) = removed_files(&self.archive, &plan)?;
        faults::point("asset.unlist")?;
        let archive_name = self
            .archive
            .canonicalize()
            .map_err(storage)?
            .to_string_lossy()
            .into_owned();
        let was_current = index_checkpoint::current(&db, &archive_name)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute("DELETE FROM assets WHERE id=?", [asset.to_string()])
            .map_err(storage)?;
        for file in &files {
            tx.execute("DELETE FROM archive_index_files WHERE path=?", [file])
                .map_err(storage)?;
        }
        tx.execute(
            "INSERT INTO private.asset_purges(asset_id,collection_id,plan,done,freed,updated_at) VALUES(?,?,?,0,?,?)",
            params![
                asset.to_string(),
                collection_id.to_string(),
                serde_json::to_string(&plan).map_err(storage)?,
                i64::try_from(freed).unwrap_or(i64::MAX),
                Utc::now().timestamp()
            ],
        )
        .map_err(storage)?;
        index_checkpoint::reseal_if_current(&tx, &archive_name, was_current)?;
        tx.commit().map_err(storage)?;
        let cleanup_pending = finish_or_log(&db, &self.archive, asset, &plan).is_err();
        Ok(collector_app::AssetPurgeResult {
            freed_bytes: freed,
            cleanup_pending,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector_app::{CollectionService, CommandContext, CreateCollectionCommand};

    fn context() -> CommandContext {
        CommandContext::new(TransactionId::new().to_string()).unwrap()
    }

    struct Fixture {
        _root: tempfile::TempDir,
        archive: PathBuf,
        state: PathBuf,
        collection: CollectionId,
        asset: AssetId,
        revision: Revision,
        item: ItemId,
    }

    /// A collection with one entry and one attached document.
    fn fixture(bytes: &[u8]) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let (archive, state) = (root.path().join("archive"), root.path().join("state"));
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let actor = store
            .login("owner", "a long test password", "setup")
            .unwrap()
            .1;
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let collection = service
            .create_collection(
                &actor,
                CreateCollectionCommand {
                    name: "Shelf".into(),
                    module: ModuleId("org.junk.music".into()),
                },
                &context(),
            )
            .unwrap();
        let item = Catalog::save(
            store.as_ref(),
            Item {
                purchase_orders: vec![],
                lifecycle: Default::default(),
                id: ItemId::new(),
                collection_id: collection.id,
                revision: Revision(0),
                title: "Album".into(),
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
            },
            Revision(0),
        )
        .unwrap();
        let asset = service
            .create_asset(
                &actor.principal,
                collector_app::CreateAssetCommand {
                    collection_id: collection.id,
                    subject: AssetSubject::Item { item_id: item.id },
                    kind: AssetKind::Document,
                    visibility: Visibility::Curators,
                    alt_text: "Receipt".into(),
                },
                bytes,
                &context(),
            )
            .unwrap();
        Fixture {
            _root: root,
            archive,
            state,
            collection: collection.id,
            asset: asset.id,
            revision: asset.revision,
            item: item.id,
        }
    }

    impl Fixture {
        fn open(&self) -> Store {
            Store::open(&self.archive, &self.state).unwrap()
        }
        fn folder(&self) -> PathBuf {
            let mut found = None;
            for entry in walk(&self.archive) {
                if entry.is_dir()
                    && entry
                        .file_name()
                        .is_some_and(|name| name == self.asset.to_string().as_str())
                {
                    found = Some(entry);
                }
            }
            found.expect("the attachment's folder")
        }
        /// The bytes freed, or an error; a deletion whose clean-up is
        /// still pending counts as an error here.
        fn purge(&self, store: &Store) -> Result<u64> {
            let result = store.purge_asset_record(self.collection, self.asset, self.revision)?;
            if result.cleanup_pending {
                return Err(Error::Unavailable("clean-up pending".into()));
            }
            Ok(result.freed_bytes)
        }
        /// The attachment is gone: no row, no files, nothing left to finish.
        fn gone(&self, store: &Store, bytes: &[u8]) {
            assert!(matches!(
                store.asset_state(self.asset),
                Err(Error::NotFound)
            ));
            assert!(!stored(&self.archive, bytes), "the file is still on disk");
            let unfinished: i64 = lock(&store.db)
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM private.asset_purges WHERE done=0",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(unfinished, 0, "a deletion was left unfinished");
        }
        /// The attachment is whole: its row and its file.
        fn whole(&self, store: &Store, bytes: &[u8]) -> bool {
            store
                .asset_state(self.asset)
                .is_ok_and(|state| !state.deleted)
                && stored(&self.archive, bytes)
        }
    }

    fn walk(path: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries {
                let path = entry.unwrap().path();
                paths.push(path.clone());
                if path.is_dir() {
                    paths.extend(walk(&path));
                }
            }
        }
        paths
    }

    fn stored(archive: &Path, bytes: &[u8]) -> bool {
        walk(archive)
            .into_iter()
            .any(|path| path.is_file() && fs::read(&path).unwrap() == bytes)
    }

    const RECEIPT: &[u8] = b"Receipt for the asset purge test: one record player, paid in full.\n";

    #[test]
    fn deleting_an_attachment_removes_its_file_from_disk() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        assert!(fixture.whole(&store, RECEIPT));
        let folder = fixture.folder();
        let freed = fixture.purge(&store).unwrap();
        assert!(freed >= RECEIPT.len() as u64, "freed {freed}");
        fixture.gone(&store, RECEIPT);
        assert!(!folder.exists(), "the attachment's folder is still there");
        // Asking again answers the same, and a rebuild doesn't bring it back.
        assert_eq!(fixture.purge(&store).unwrap(), freed);
        store.reindex().unwrap();
        fixture.gone(&store, RECEIPT);
        drop(store);
        fixture.gone(&fixture.open(), RECEIPT);
    }

    #[test]
    fn an_attachment_added_again_under_a_deleted_id_is_deleted_again() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        let freed = fixture.purge(&store).unwrap();
        // The same id comes back, as a fetched cover's worked-out id can.
        let again = b"Second receipt under the same id, a little longer than the first.\n";
        let state = store
            .create_asset(
                fixture.asset,
                collector_app::CreateAssetCommand {
                    collection_id: fixture.collection,
                    subject: AssetSubject::Item {
                        item_id: fixture.item,
                    },
                    kind: AssetKind::Document,
                    visibility: Visibility::Curators,
                    alt_text: "Receipt again".into(),
                },
                again,
                collector_app::AssetWriteContext::Manual,
            )
            .unwrap();
        assert!(stored(&fixture.archive, again));
        let freed_again = store
            .purge_asset_record(fixture.collection, fixture.asset, state.revision)
            .unwrap()
            .freed_bytes;
        assert!(freed_again >= again.len() as u64);
        assert_ne!(freed_again, freed, "the old answer was given");
        fixture.gone(&store, again);
    }

    /// A deletion that removed the row but not all its files is finished
    /// before anything is saved again under the same id, so finishing it
    /// later never removes the new attachment.
    #[test]
    fn an_attachment_added_again_while_its_deletion_is_unfinished_survives() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        faults::arm(&[("asset.remove", 1, faults::Mode::Fail)]);
        let _ = fixture.purge(&store);
        faults::disarm();
        let again = b"Second receipt under the same id, added before the clean-up.\n";
        store
            .create_asset(
                fixture.asset,
                collector_app::CreateAssetCommand {
                    collection_id: fixture.collection,
                    subject: AssetSubject::Item {
                        item_id: fixture.item,
                    },
                    kind: AssetKind::Document,
                    visibility: Visibility::Curators,
                    alt_text: "Receipt again".into(),
                },
                again,
                collector_app::AssetWriteContext::Manual,
            )
            .unwrap();
        assert!(fixture.whole(&store, again));
        assert!(!stored(&fixture.archive, RECEIPT), "the old file is left");
        drop(store);
        let store = fixture.open();
        assert!(fixture.whole(&store, again), "the new attachment is gone");
        store.reindex().unwrap();
        assert!(fixture.whole(&store, again), "a rebuild left it out");
    }

    /// An export carries no private state, so it must not copy the files of
    /// a deletion that hasn't finished: it finishes it first, or refuses.
    #[test]
    fn export_finishes_an_unfinished_deletion_or_refuses() {
        for finishes in [true, false] {
            let fixture = fixture(RECEIPT);
            let store = fixture.open();
            faults::arm(&[("asset.remove", 1, faults::Mode::Fail)]);
            let answer = store
                .purge_asset_record(fixture.collection, fixture.asset, fixture.revision)
                .unwrap();
            assert!(answer.cleanup_pending);
            let destination = fixture._root.path().join("export");
            if !finishes {
                faults::arm(&[("asset.remove", 1, faults::Mode::Fail)]);
                assert!(matches!(
                    store.export_archive(&destination),
                    Err(Error::Unavailable(_))
                ));
                faults::disarm();
                assert!(
                    !stored(&destination, RECEIPT),
                    "a deleted file was exported"
                );
                continue;
            }
            faults::disarm();
            store.export_archive(&destination).unwrap();
            assert!(
                !stored(&destination, RECEIPT),
                "a deleted file was exported"
            );
            fixture.gone(&store, RECEIPT);
        }
    }

    /// While an entry deletion that can still be undone has moved this
    /// attachment's folder aside, deleting the attachment would find nothing
    /// to remove, and the undo would bring it back. It is refused instead.
    #[test]
    fn deleting_waits_for_an_entry_deletion_that_moved_the_attachment_aside() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        let item = Catalog::item(&store, fixture.item).unwrap();
        let item = store
            .change_item_removed(item.id, item.revision, true)
            .unwrap();
        let owner = store
            .login("owner", "a long test password", "aside test")
            .unwrap()
            .1
            .principal
            .user_id;
        // The entry deletion fails after moving its folders aside, and so
        // does its undo, so it is left saved with the folders aside.
        faults::arm(&[
            ("entry.moved", 1, faults::Mode::Fail),
            ("entry.move_back", 1, faults::Mode::Fail),
        ]);
        assert!(
            store
                .purge_removed_item(item.id, item.revision, owner)
                .is_err()
        );
        let reached = faults::disarm();
        assert!(reached.contains(&"entry.move_back"), "{reached:?}");
        let refused = fixture.purge(&store);
        assert!(
            matches!(&refused, Err(Error::Unavailable(message)) if !message.contains("poisoned")),
            "{refused:?}"
        );
        drop(store);
        // The next start undoes the entry deletion; the attachment is whole
        // and can be deleted for real.
        let store = fixture.open();
        assert!(fixture.whole(&store, RECEIPT));
        fixture.purge(&store).unwrap();
        fixture.gone(&store, RECEIPT);
    }

    #[test]
    fn deleting_refuses_another_version_or_collection() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        assert!(matches!(
            store.purge_asset_record(
                fixture.collection,
                fixture.asset,
                Revision(fixture.revision.0 + 1)
            ),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            store.purge_asset_record(CollectionId::new(), fixture.asset, fixture.revision),
            Err(Error::NotFound)
        ));
        assert!(fixture.whole(&store, RECEIPT));
    }

    #[test]
    fn a_cover_chosen_for_an_entry_is_not_deleted_until_the_choice_changes() {
        let fixture = fixture(RECEIPT);
        let store = Arc::new(fixture.open());
        let actor = store
            .login("owner", "a long test password", "cover test")
            .unwrap()
            .1;
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let cover = service
            .create_asset(
                &actor.principal,
                collector_app::CreateAssetCommand {
                    collection_id: fixture.collection,
                    subject: AssetSubject::Item {
                        item_id: fixture.item,
                    },
                    kind: AssetKind::Cover,
                    visibility: Visibility::Shared,
                    alt_text: String::new(),
                },
                PNG,
                &context(),
            )
            .unwrap();
        let change = |change, expected| {
            service
                .update_metadata_authority(
                    &actor.principal,
                    fixture.item,
                    collector_app::UpdateMetadataAuthorityCommand {
                        expected_revision: expected,
                        change,
                    },
                    &context(),
                )
                .unwrap()
        };
        let chosen = change(
            collector_app::MetadataAuthorityChange::SetArtworkChoice { asset_id: cover.id },
            Revision(0),
        );
        assert!(matches!(
            store.purge_asset_record(fixture.collection, cover.id, cover.revision),
            Err(Error::Invalid(_))
        ));
        assert!(
            store
                .asset_state(cover.id)
                .is_ok_and(|state| !state.deleted)
        );
        change(
            collector_app::MetadataAuthorityChange::ClearArtworkChoice,
            chosen.revision,
        );
        store
            .purge_asset_record(fixture.collection, cover.id, cover.revision)
            .unwrap();
        assert!(matches!(store.asset_state(cover.id), Err(Error::NotFound)));
    }

    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5,
        0x1c, 0x0c, 0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64,
        0xf8, 0x0f, 0x00, 0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xe3, 0x66, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn a_file_another_record_still_names_stays_on_disk() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        // Another attachment names this one's stored file, as an older
        // release's records could.
        let own = fixture.folder();
        let shared = walk(&own)
            .into_iter()
            .find(|path| path.is_file() && fs::read(path).unwrap() == RECEIPT)
            .unwrap();
        let shared_relative = relative(&fixture.archive, &shared).unwrap();
        {
            let db = lock(&store.db).unwrap();
            let record: String = db
                .query_row(
                    "SELECT record FROM assets WHERE id=?",
                    [fixture.asset.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            let mut other: archive_v3::AssetRecordV3 = serde_json::from_str(&record).unwrap();
            other.asset.id = AssetId::new();
            other
                .legacy_payloads
                .retain(|payload| payload.role == "original");
            other.legacy_payloads[0].relative_path = shared_relative.clone();
            db.execute(
                "INSERT INTO assets(id,collection_id,revision,record,deleted) VALUES(?,?,?,?,0)",
                params![
                    other.asset.id.to_string(),
                    fixture.collection.to_string(),
                    other.revision.0,
                    serde_json::to_string(&other).unwrap()
                ],
            )
            .unwrap();
        }
        fixture.purge(&store).unwrap();
        assert!(matches!(
            store.asset_state(fixture.asset),
            Err(Error::NotFound)
        ));
        assert_eq!(
            fs::read(&shared).unwrap(),
            RECEIPT,
            "a shared file was removed"
        );
        // The rest of the attachment's folder (its saved revisions) is gone.
        assert!(
            walk(&own)
                .iter()
                .all(|path| path.is_dir() || *path == shared)
        );
    }

    /// Step boundaries of a deletion, in order.
    const BOUNDARIES: &[&str] = &["asset.unlist", "asset.remove", "asset.done"];

    #[test]
    fn a_fault_at_each_step_leaves_the_attachment_whole_or_gone_after_a_restart() {
        for point in BOUNDARIES {
            for mode in [faults::Mode::Fail, faults::Mode::Crash] {
                eprintln!("fault case {point} {mode:?}");
                let fixture = fixture(RECEIPT);
                let store = fixture.open();
                faults::arm(&[(point, 1, mode)]);
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    store.purge_asset_record(fixture.collection, fixture.asset, fixture.revision)
                }));
                assert!(faults::disarm().contains(point), "{point} was not reached");
                // Before the row goes, nothing changes and the answer is an
                // error; after, the answer is success with the clean-up
                // pending, and the deletion is finished, never undone.
                let before_rows = *point == "asset.unlist";
                match (&outcome, mode, before_rows) {
                    (Ok(Err(_)), faults::Mode::Fail, true) | (Err(_), faults::Mode::Crash, _) => {}
                    (Ok(Ok(result)), faults::Mode::Fail, false) => {
                        assert!(result.cleanup_pending, "{point}");
                        assert!(result.freed_bytes >= RECEIPT.len() as u64, "{point}");
                    }
                    _ => panic!("{point} {mode:?}: unexpected answer"),
                }
                drop(store);
                let store = fixture.open();
                if before_rows {
                    assert!(
                        fixture.whole(&store, RECEIPT),
                        "{point}: changed before the row went"
                    );
                    fixture.purge(&store).unwrap();
                }
                fixture.gone(&store, RECEIPT);
                store.reindex().unwrap();
                fixture.gone(&store, RECEIPT);
            }
        }
    }

    #[test]
    fn a_rebuild_before_an_interrupted_deletion_is_finished_leaves_it_out() {
        let fixture = fixture(RECEIPT);
        let store = fixture.open();
        faults::arm(&[("asset.remove", 1, faults::Mode::Fail)]);
        let answer = store
            .purge_asset_record(fixture.collection, fixture.asset, fixture.revision)
            .unwrap();
        assert!(answer.cleanup_pending);
        faults::disarm();
        store.reindex().unwrap();
        assert!(matches!(
            store.asset_state(fixture.asset),
            Err(Error::NotFound)
        ));
        // The next request finishes it.
        fixture.purge(&store).unwrap();
        fixture.gone(&store, RECEIPT);
    }
}
