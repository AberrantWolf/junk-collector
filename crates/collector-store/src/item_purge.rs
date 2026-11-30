//! Permanent deletion of library data: a whole removed entry, or chosen
//! originals (discs or purchases) of an entry that stays.
//!
//! A whole-entry deletion only runs on an entry that is already removed, so the
//! removal has already stopped its work. Deleting a combined album also deletes
//! the placeholder entries that were merged into it.
//!
//! Combining albums writes a combine record that names the exact files of every
//! entry involved, and startup checks that each still exists unchanged. A
//! deletion therefore retires every combine record that names a deleted file:
//! the record keeps only the surviving members, and its undo data is replaced
//! by a note that an entry was deleted, so that combine can no longer be undone.
//!
//! Each deletion has one row in `private.item_purge_runs`, holding its plan and
//! its phase. The row is the only record of where the deletion stands; every
//! caller decides what to do from it. See [`Phase`] for what each phase means
//! and what startup, a restore, a retry, a rebuild and an export do in it.
//!
//! Shared data stays: works, editions, snapshots, list entries (they show as a
//! removed entry), and analysis results that another dump's records point at.
use super::*;
use collector_app::{EntryDeletionAccess, ItemPurgeResult};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

/// Where older releases kept each deletion's plan as a file.
const JOURNALS: &str = "item-purges";
const TRASH: &str = ".purge";
const RETIRED: &str = "An entry in this combine was permanently deleted, so it can't be undone.";
const LEGACY: &str = "These files are stored in a way Collector does not recognise, so they were left alone. Nothing was deleted.";

/// Everything one deletion removes. Archive paths are relative to the archive root.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ItemPurgePlan {
    /// The entry the deletion was asked for.
    item_id: ItemId,
    collection_id: CollectionId,
    /// Entries deleted entirely; empty when only some originals go.
    items: Vec<String>,
    folders: Vec<String>,
    /// Combine records to retire.
    groups: Vec<String>,
    captures: Vec<String>,
    assets: Vec<String>,
    evidence: Vec<String>,
    recipes: Vec<String>,
    processing: Vec<String>,
    processing_groups: Vec<String>,
    imports: Vec<String>,
    jobs: Vec<String>,
    /// The surviving entry's new revision, when only some originals go.
    edit: Option<KeptEntryEdit>,
    /// Who asked for the deletion. Once the entry's rows are gone, this and
    /// `collection_id` are all an access check has left: the person who
    /// asked may finish it, and so may anyone who can curate the
    /// collection. Absent in deletions saved before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_by: Option<UserId>,
}

/// Where one deletion stands, as its row in `private.item_purge_runs` says.
/// Each phase is written right after the step that completes it; "rows
/// deleted" is written in the same transaction that deletes the rows. When
/// the deletion is done its row goes.
///
/// | Phase | What is true | Startup | Restore | Retry | Rebuild | Export |
/// |---|---|---|---|---|---|---|
/// | planned | Some folders may be moved aside; no record retired, no row deleted | undo | undo | undo, then plan again | hides the plan's folders | undo, or refuse |
/// | moved | Folders moved aside and records copied; some records may be retired | undo | undo | undo, then plan again | hides the plan's folders | undo, or refuse |
/// | rows deleted | The point of no return: rows gone, folders still aside | finish | not possible (no entry) | finish | hides the plan's folders | finish, or refuse |
/// | files removed | Folders and scratch gone; an entry that stays still lists them | finish | not possible for a whole entry | finish | hides the plan's folders | finish, or refuse |
///
/// "Undo" moves folders back, restores combine records exactly and forgets the
/// row; a deletion the person was told failed, or that a restore cancelled, is
/// never finished. "Finish" only goes forward. A plan file an older release
/// saved is always finished, never undone (see `convert_journals`); while
/// one waits, restoring its entry is refused and a new deletion of it
/// finishes it first or refuses. Neither
/// stops the server
/// starting: a step that fails again is logged and tried at the next start
/// or request, and meanwhile a rebuild leaves the deletion's folders out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Planned,
    Moved,
    RowsDeleted,
    FilesRemoved,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Moved => "moved",
            Self::RowsDeleted => "rows_deleted",
            Self::FilesRemoved => "files_removed",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            "planned" => Self::Planned,
            "moved" => Self::Moved,
            "rows_deleted" => Self::RowsDeleted,
            "files_removed" => Self::FilesRemoved,
            other => return Err(Error::Storage(format!("unknown deletion phase {other}"))),
        })
    }

    /// Before the point of no return: nothing is deleted yet.
    fn undoable(self) -> bool {
        matches!(self, Self::Planned | Self::Moved)
    }
}

struct Run {
    plan: ItemPurgePlan,
    phase: Phase,
    /// A rebuild left this deletion's folders out while it couldn't be
    /// undone, so the catalog needs rebuilding once it is.
    hidden: bool,
}

/// The saved deletions, or the one of this entry.
fn runs(db: &Connection, item: Option<ItemId>) -> Result<Vec<Run>> {
    let mut statement = db
        .prepare(
            "SELECT item_id,plan,phase,hidden FROM private.item_purge_runs
             WHERE ?1 IS NULL OR item_id=?1 ORDER BY item_id",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map([item.map(|id| id.to_string())], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut found = Vec::new();
    for (id, plan, phase, hidden) in rows {
        match serde_json::from_str(&plan)
            .map_err(storage)
            .and_then(|plan| Ok((plan, Phase::parse(&phase)?)))
        {
            Ok((plan, phase)) => found.push(Run {
                plan,
                phase,
                hidden,
            }),
            // Left alone, and the entry stays as the catalog says.
            Err(error) => {
                tracing::warn!(item = %id, %error, "a saved permanent deletion can't be read; leaving it alone")
            }
        }
    }
    Ok(found)
}

fn set_phase(db: &Connection, item: ItemId, phase: Phase) -> Result<()> {
    db.execute(
        "UPDATE private.item_purge_runs SET phase=?2,updated_at=?3 WHERE item_id=?1",
        params![item.to_string(), phase.name(), Utc::now().timestamp()],
    )
    .map_err(storage)?;
    Ok(())
}

fn record_failure(db: &Connection, item: ItemId, error: &Error) {
    if let Err(write) = db.execute(
        "UPDATE private.item_purge_runs SET failure=?2,updated_at=?3 WHERE item_id=?1",
        params![item.to_string(), error.to_string(), Utc::now().timestamp()],
    ) {
        tracing::warn!(%item, %write, "could not note why a permanent deletion stopped");
    }
}

/// Undo a deletion that hasn't passed the point of no return: move back what
/// it moved aside, restore its combine records and forget it.
fn undo(db: &Connection, archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
    roll_back(archive, plan)?;
    faults::point("entry.forget")?;
    db.execute(
        "DELETE FROM private.item_purge_runs WHERE item_id=? AND phase IN ('planned','moved')",
        [plan.item_id.to_string()],
    )
    .map_err(storage)?;
    Ok(())
}

fn roll_back(archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
    let trash = archive.join(TRASH).join(plan.item_id.to_string());
    if !trash.try_exists().map_err(storage)? {
        // Records are only retired once the folder holds their copies.
        return Ok(());
    }
    // Last moved, first back, stopping at a failure, so the folders still
    // aside are always the first ones the plan moves (migration markers
    // first, then the entry's own folders).
    for (index, folder) in plan.folders.iter().enumerate().rev() {
        publication::validate_relative_path(folder)?;
        let moved = trash.join(index.to_string());
        let source = archive.join(folder);
        if moved.try_exists().map_err(storage)? && !source.try_exists().map_err(storage)? {
            faults::point("entry.move_back")?;
            move_path(&moved, &source)?;
        }
    }
    // Combine records go back exactly as they were before retiring.
    for (index, record) in plan.groups.iter().enumerate() {
        let backup = trash.join(format!("group-{index}.json"));
        if !backup.try_exists().map_err(storage)? {
            continue;
        }
        let saved = fs::read(&backup).map_err(|error| fs_error("read", &backup, error))?;
        let path = archive.join(record);
        if fs::read(&path).ok().as_deref() != Some(saved.as_slice()) {
            faults::point("entry.restore_record")?;
            write_atomically(&path, &saved)?;
        }
        // A crash while retiring the record can leave its half-written copy.
        let partial = partial_path(&path);
        if partial.try_exists().map_err(storage)? {
            fs::remove_file(&partial).map_err(|error| fs_error("remove", &partial, error))?;
        }
    }
    // Everything is back; what is left (copies, a half-written file) goes.
    fs::remove_dir_all(&trash).map_err(|error| fs_error("remove", &trash, error))?;
    remove_empty_trash_root(archive)
}

fn partial_path(path: &Path) -> PathBuf {
    path.with_extension("json.partial")
}

/// Write a file whole or not at all. A failure leaves no temporary file; a
/// crash can, and the next write of the same file replaces it.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or(Error::Conflict)?;
    let temporary = partial_path(path);
    let written = (|| -> Result<()> {
        let mut file =
            File::create(&temporary).map_err(|error| fs_error("write", &temporary, error))?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| fs_error("write", &temporary, error))?;
        fs::rename(&temporary, path).map_err(|error| fs_error("replace", path, error))
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    sync_directory(parent)
}

fn remove_empty_trash_root(archive: &Path) -> Result<()> {
    let root = archive.join(TRASH);
    if root.try_exists().map_err(storage)? && fs::read_dir(&root).map_err(storage)?.next().is_none()
    {
        fs::remove_dir(&root).map_err(storage)?;
        sync_directory(archive)?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct KeptEntryEdit {
    captures: Vec<CaptureId>,
    specimens: Vec<SpecimenId>,
}

/// What a deletion covers.
struct Scope {
    /// Entries deleted entirely.
    items: Vec<Item>,
    captures: BTreeSet<String>,
    specimens: BTreeSet<String>,
    components: BTreeSet<String>,
    /// The entry that stays, when only some originals go.
    kept: Option<ItemId>,
}

pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.purged_items(item_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, purged_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS private.item_purge_runs(item_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL,
           phase TEXT NOT NULL CHECK(phase IN ('planned','moved','rows_deleted','files_removed')),
           plan TEXT NOT NULL, hidden INTEGER NOT NULL DEFAULT 0, failure TEXT, updated_at INTEGER NOT NULL);",
    )
    .map_err(storage)?;
    // A finished deletion keeps who asked for it and its plan, so a later
    // retry can check access and look for leftovers. Rows written before
    // these columns existed keep them empty: a retry then looks by the
    // entry's id alone.
    let columns = db
        .prepare("PRAGMA private.table_info(purged_items)")
        .map_err(storage)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    for (column, declaration) in [("requested_by", "TEXT"), ("plan", "TEXT")] {
        if !columns.iter().any(|name| name == column) {
            db.execute_batch(&format!(
                "ALTER TABLE private.purged_items ADD COLUMN {column} {declaration};"
            ))
            .map_err(storage)?;
        }
    }
    // The same for a finished deletion of chosen originals of an entry that
    // stays, one row per original. Deletions finished before it existed
    // have none, so a retry of one is still not found.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.purged_captures(capture_id TEXT PRIMARY KEY,
           item_id TEXT NOT NULL, collection_id TEXT NOT NULL, purged_at INTEGER NOT NULL,
           requested_by TEXT, plan TEXT NOT NULL);",
    )
    .map_err(storage)
}

/// The finished deletions that covered every one of these originals of this
/// entry, and who may retry them: None unless each original was deleted
/// from this entry by a finished deletion, and all by one person (or, for
/// some, nobody recorded).
fn finished_file_deletions(
    db: &Connection,
    item: ItemId,
    captures: &BTreeSet<CaptureId>,
) -> Result<Option<(Vec<ItemPurgePlan>, EntryDeletionAccess)>> {
    let mut plans = BTreeMap::new();
    let mut collection = None;
    let mut asked = BTreeSet::new();
    for capture in captures {
        let row = db
            .query_row(
                "SELECT collection_id,requested_by,plan FROM private.purged_captures
                 WHERE capture_id=? AND item_id=?",
                params![capture.to_string(), item.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(storage)?;
        let Some((collection_id, requested_by, plan)) = row else {
            return Ok(None);
        };
        collection = Some(collection_id.parse().map_err(storage)?);
        asked.insert(requested_by);
        let plan: ItemPurgePlan = serde_json::from_str(&plan).map_err(storage)?;
        plans.insert(json(&plan.captures)?, plan);
    }
    let Some(collection) = collection else {
        return Ok(None);
    };
    // Only one person may be named as having asked for all of them.
    let requested_by = match asked.into_iter().collect::<Vec<_>>().as_slice() {
        [Some(user)] => Some(user.parse().map_err(storage)?),
        _ => None,
    };
    Ok(Some((
        plans.into_values().collect(),
        EntryDeletionAccess {
            collection_id: collection,
            requested_by,
        },
    )))
}

/// Who asked for a finished deletion, and its plan, as its
/// `private.purged_items` row keeps them. None when the entry was never
/// deleted for good.
fn purged_record(db: &Connection, id: ItemId) -> Result<Option<PurgedRecord>> {
    let row = db
        .query_row(
            "SELECT collection_id,requested_by,plan FROM private.purged_items WHERE item_id=?",
            [id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(storage)?;
    let Some((collection, requested_by, plan)) = row else {
        return Ok(None);
    };
    let plan = plan.and_then(|plan| match serde_json::from_str::<ItemPurgePlan>(&plan) {
        Ok(plan) => Some(plan),
        Err(error) => {
            // Looked for by the entry's id alone instead.
            tracing::warn!(item = %id, %error, "the saved plan of a finished permanent deletion can't be read");
            None
        }
    });
    Ok(Some(PurgedRecord {
        collection_id: collection.parse().map_err(storage)?,
        requested_by: requested_by
            .map(|user| user.parse())
            .transpose()
            .map_err(storage)?,
        plan,
    }))
}

/// A finished deletion's `private.purged_items` row.
struct PurgedRecord {
    collection_id: CollectionId,
    /// Absent for deletions finished before it was recorded.
    requested_by: Option<UserId>,
    /// Absent for deletions finished before it was recorded, or unreadable.
    plan: Option<ItemPurgePlan>,
}

/// A permanently deleted entry's id must never be published again, for
/// example by a replayed command that would otherwise create it afresh.
pub(crate) fn was_purged(db: &Connection, id: ItemId) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM private.purged_items WHERE item_id=?)",
        [id.to_string()],
        |row| row.get(0),
    )
    .map_err(storage)
}

/// Plan files an older release saved in `state/item-purges`, as each file
/// with its plan and whether its files were already removed. A file that
/// can't be read is logged and skipped.
fn old_plans(state: &Path) -> Result<Vec<(PathBuf, ItemPurgePlan, bool)>> {
    let folder = state.join(JOURNALS);
    if !folder.try_exists().map_err(storage)? {
        return Ok(vec![]);
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(&folder).map_err(storage)? {
        let path = entry.map_err(storage)?.path();
        if path.extension().is_none_or(|value| value != "json") {
            continue;
        }
        let read = fs::read(&path)
            .map_err(storage)
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).map_err(storage))
            .and_then(|value| {
                let done = value["files_done"].as_bool().unwrap_or(false);
                Ok((
                    serde_json::from_value::<ItemPurgePlan>(value).map_err(storage)?,
                    done,
                ))
            });
        match read {
            Ok((plan, done)) => found.push((path, plan, done)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "an older saved permanent deletion can't be read; leaving it alone");
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// The plan file an older release saved that names this entry, as the entry
/// it was asked for or one merged into it, with that plan.
fn old_plan_naming(state: &Path, id: ItemId) -> Result<Option<(PathBuf, ItemPurgePlan)>> {
    let id_text = id.to_string();
    Ok(old_plans(state)?
        .into_iter()
        .find(|(_, plan, _)| plan.item_id == id || plan.items.contains(&id_text))
        .map(|(path, plan, _)| (path, plan)))
}

/// Turn plan files an older release saved into rows. That release retired
/// combine records before anything else and kept no copy, and it promised to
/// finish every saved plan at the next start, so an unfinished plan is
/// finished, never undone: its folders are moved aside, its records retired
/// and its rows deleted, as a new deletion does, and the row written with
/// the rows' deletion says "rows deleted". Each step is safe to repeat. A plan
/// that can't be finished yet stays as a file, is logged and is tried at the
/// next start; meanwhile a rebuild leaves its folders out. Returns the plans
/// left, each with why.
///
/// A plan whose entry also has a deletion saved as a row is left alone: the
/// two would share the entry's moved-aside folders, and finishing the old one
/// would write over the newer one's row. Restores and new deletions refuse
/// while an old plan names their entry, so this only guards against a state
/// nothing here makes.
fn convert_journals(db: &mut Connection, archive: &Path, state: &Path) -> Result<Vec<String>> {
    let mut left = Vec::new();
    for (path, plan, files_done) in old_plans(state)? {
        if !files_done && !runs(db, Some(plan.item_id))?.is_empty() {
            tracing::warn!(item = %plan.item_id, "an older saved permanent deletion names an entry with a newer saved deletion; leaving it alone");
            left.push(format!(
                "{} (an older release's saved deletion of an entry that has a newer saved deletion; with the server stopped, remove {} once that one is finished)",
                plan.item_id,
                path.display()
            ));
            continue;
        }
        if files_done {
            db.execute(
                "INSERT OR IGNORE INTO private.item_purge_runs(item_id,collection_id,phase,plan,updated_at) VALUES(?,?,?,?,?)",
                params![
                    plan.item_id.to_string(),
                    plan.collection_id.to_string(),
                    Phase::FilesRemoved.name(),
                    json(&plan)?,
                    Utc::now().timestamp()
                ],
            )
            .map_err(storage)?;
        } else {
            let finished = (|| -> Result<()> {
                move_aside(archive, &plan)?;
                for record in &plan.groups {
                    retire_combine_record(archive, record, &plan.folders)?;
                }
                unlist(db, archive, &plan)
            })();
            if let Err(error) = finished {
                tracing::warn!(item = %plan.item_id, %error, "could not finish an older saved permanent deletion yet; will retry at the next start");
                left.push(format!("{} ({error})", plan.item_id));
                continue;
            }
        }
        fs::remove_file(&path).map_err(|error| fs_error("remove", &path, error))?;
    }
    // A file that can't be read was logged and left alone by `old_plans`.
    let folder = state.join(JOURNALS);
    if folder.try_exists().map_err(storage)? {
        for entry in fs::read_dir(&folder).map_err(storage)? {
            let path = entry.map_err(storage)?.path();
            if path.extension().is_some_and(|value| value == "json")
                && serde_json::from_slice::<ItemPurgePlan>(&fs::read(&path).map_err(storage)?)
                    .is_err()
            {
                left.push(format!(
                    "{} (an older release's saved deletion that can't be read)",
                    path.display()
                ));
            }
        }
    }
    Ok(left)
}

/// Drop saved entry deletions in a collection that has itself been deleted,
/// with the folders they had moved aside; there is no entry left for them.
/// That includes plan files an older release saved. The caller holds the
/// archive writer.
pub(crate) fn forget_runs_in_collection(
    db: &Connection,
    archive: &Path,
    state: &Path,
    collection: CollectionId,
) -> Result<()> {
    // An older release's plans in it, with what they had moved aside.
    for (path, plan, _) in old_plans(state)? {
        if plan.collection_id == collection {
            let trash = archive.join(TRASH).join(plan.item_id.to_string());
            if trash.try_exists().map_err(storage)? {
                fs::remove_dir_all(&trash).map_err(|error| fs_error("remove", &trash, error))?;
            }
            fs::remove_file(&path).map_err(|error| fs_error("remove", &path, error))?;
        }
    }
    for run in runs(db, None)? {
        if run.plan.collection_id == collection {
            let trash = archive.join(TRASH).join(run.plan.item_id.to_string());
            if trash.try_exists().map_err(storage)? {
                fs::remove_dir_all(&trash).map_err(|error| fs_error("remove", &trash, error))?;
            }
        }
    }
    db.execute(
        "DELETE FROM private.item_purge_runs WHERE collection_id=?",
        [collection.to_string()],
    )
    .map_err(storage)?;
    remove_empty_trash_root(archive)
}

thread_local! {
    /// The archive and the folders (relative to it) of saved deletions a
    /// rebuild running on this thread leaves out.
    static HIDDEN: RefCell<Option<(PathBuf, Vec<String>)>> = const { RefCell::new(None) };
}

/// While alive, archive reads on this thread leave out the folders of every
/// saved deletion, wherever they are: a deletion that couldn't be finished or
/// undone yet must not stop a rebuild, and nothing it planned to delete may
/// show half there.
pub(crate) struct HideRuns {
    /// Evidence the deletions cover, which a surviving entry's last revision
    /// may still list.
    pub(crate) evidence: BTreeSet<String>,
    pub(crate) assets: BTreeSet<String>,
    /// Whether an undoable deletion is hidden: the catalog then needs
    /// rebuilding again once it is undone.
    pub(crate) undoable: bool,
}

impl HideRuns {
    pub(crate) fn new(db: &Connection, archive: &Path, state: &Path) -> Result<Self> {
        let runs = runs(db, None)?;
        let mut folders = Vec::new();
        let mut hidden = Self {
            evidence: BTreeSet::new(),
            assets: BTreeSet::new(),
            undoable: false,
        };
        for run in &runs {
            folders.extend(run.plan.folders.iter().cloned());
            hidden.evidence.extend(run.plan.evidence.iter().cloned());
            hidden.assets.extend(run.plan.assets.iter().cloned());
            if run.phase.undoable() {
                hidden.undoable = true;
                db.execute(
                    "UPDATE private.item_purge_runs SET hidden=1 WHERE item_id=?",
                    [run.plan.item_id.to_string()],
                )
                .map_err(storage)?;
            }
        }
        // An older release's plan that couldn't be finished yet.
        for (_, plan, _) in old_plans(state)? {
            folders.extend(plan.folders.iter().cloned());
            hidden.evidence.extend(plan.evidence.iter().cloned());
            hidden.assets.extend(plan.assets.iter().cloned());
        }
        // An attachment deletion whose files are not removed yet.
        folders.extend(crate::asset_purge::unfinished_folders(db)?);
        HIDDEN.with(|cell| *cell.borrow_mut() = Some((archive.to_path_buf(), folders)));
        Ok(hidden)
    }
}

impl Drop for HideRuns {
    fn drop(&mut self) {
        HIDDEN.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Whether a rebuild on this thread leaves this path out.
pub(crate) fn hidden(path: &Path) -> bool {
    HIDDEN.with(|cell| {
        let cell = cell.borrow();
        let Some((archive, folders)) = cell.as_ref() else {
            return false;
        };
        let Ok(relative) = path.strip_prefix(archive) else {
            return false;
        };
        folders
            .iter()
            .any(|folder| relative.starts_with(Path::new(folder)))
    })
}

/// Whether a saved entry deletion that can still be undone lists this
/// attachment. Its folder may be moved aside, and the undo would move it
/// back, so the attachment must not be deleted on its own meanwhile.
pub(crate) fn undoable_run_lists_asset(db: &Connection, asset: AssetId) -> Result<bool> {
    let asset = asset.to_string();
    Ok(runs(db, None)?
        .iter()
        .any(|run| run.phase.undoable() && run.plan.assets.contains(&asset)))
}

/// Settle saved deletions at startup, before the catalog is checked: undo
/// each one that hasn't passed the point of no return and finish the
/// removing of files of the rest. Never fails: a step that fails again is
/// logged and tried next time.
pub(crate) fn settle_at_startup(db: &mut Connection, archive: &Path, state: &Path) -> Result<()> {
    if let Err(error) = convert_journals(db, archive, state) {
        tracing::warn!(%error, "could not convert all older saved permanent deletions yet");
    }
    for run in runs(db, None)? {
        let item = run.plan.item_id;
        let result = if run.phase.undoable() {
            tracing::info!(%item, "undoing a permanent deletion that stopped before deleting anything");
            undo(db, archive, &run.plan)
        } else {
            tracing::info!(%item, "finishing a permanent deletion that stopped after deleting its rows");
            remove_files(db, archive, state, &run.plan, run.phase, &mut 0)
        };
        if let Err(error) = result {
            tracing::warn!(%item, %error, "could not settle a permanent deletion yet; will retry");
            record_failure(db, item, &error);
        }
    }
    Ok(())
}

impl Store {
    /// A person restored this entry: undo any saved deletion of it that
    /// hasn't deleted anything yet. The caller holds the archive writer.
    ///
    /// Refuses while an older release's plan to delete the whole entry still
    /// waits: that release retired the entry's combine records with no copy
    /// and promised to finish the plan, so it can't be undone, and restoring
    /// would let the next start delete an entry the person had restored.
    pub(crate) fn cancel_saved_purge(&self, id: ItemId) -> Result<()> {
        if let Some((_, plan)) = old_plan_naming(&self.state, id)?
            && plan.edit.is_none()
        {
            return Err(Error::Unavailable(
                "An older version of Collector started deleting this entry permanently and couldn't finish yet, so it can't be restored. That deletion finishes at the next start once what stopped it is fixed (often permissions or a full or unavailable disk).".into(),
            ));
        }
        let db = lock(&self.db)?;
        for run in runs(&db, Some(id))? {
            // Deleting chosen files of an entry that stays doesn't conflict
            // with restoring it, and a whole entry past the point of no
            // return has no rows left to restore.
            if run.plan.edit.is_some() || !run.phase.undoable() {
                continue;
            }
            undo(&db, &self.archive, &run.plan).map_err(|error| {
                record_failure(&db, id, &error);
                Error::Invalid(format!(
                    "An unfinished permanent deletion of this entry couldn't be undone, so it can't be restored yet: {error}"
                ))
            })?;
        }
        Ok(())
    }

    /// Settle an earlier deletion of this entry: undo it before the point of
    /// no return, or finish it after. Returns what finishing one did; a step
    /// that fails again leaves it saved and the result says clean-up is still
    /// to do. Takes the archive writer itself, and rebuilds the catalog when
    /// an undone deletion had been left out of a rebuild.
    fn settle_saved_purge(&self, id: ItemId) -> Result<Option<ItemPurgeResult>> {
        let (finished, rebuild) = {
            let _writer = lock(&self.writer)?;
            let _publication_gate = lock(&self.job_publication_gate)?;
            self.archive_guard.check()?;
            let Some(run) = runs(&*lock(&self.db)?, Some(id))?.pop() else {
                return Ok(None);
            };
            if run.phase.undoable() {
                let db = lock(&self.db)?;
                undo(&db, &self.archive, &run.plan).map_err(|error| {
                    record_failure(&db, id, &error);
                    Error::Invalid(format!(
                        "An earlier permanent deletion of this entry stopped before deleting anything and couldn't be undone yet, so nothing was deleted: {error}"
                    ))
                })?;
                (None, run.hidden)
            } else {
                let mut freed = 0;
                let removed = remove_files(
                    &*lock(&self.db)?,
                    &self.archive,
                    &self.state,
                    &run.plan,
                    run.phase,
                    &mut freed,
                );
                let finished = removed.and_then(|()| self.finish_kept_entry(&run.plan));
                if let Err(error) = &finished {
                    tracing::warn!(item = %id, %error, "an earlier permanent deletion is done but couldn't be cleaned up yet; it will be finished later");
                    record_failure(&*lock(&self.db)?, id, error);
                }
                (
                    Some(ItemPurgeResult {
                        freed_bytes: freed,
                        cleanup_pending: finished.is_err(),
                    }),
                    false,
                )
            }
        };
        if rebuild {
            self.reindex_catalog(false)?;
        }
        Ok(finished)
    }

    /// The entries with a saved deletion, which only a restart, a request or
    /// [`Store::finish_saved_purge`] settles. Only reads the table.
    pub(crate) fn saved_purges(&self) -> Result<Vec<ItemId>> {
        Ok(runs(&*lock(&self.db)?, None)?
            .into_iter()
            .map(|run| run.plan.item_id)
            .collect())
    }

    /// Settle one saved deletion while the server runs, so one whose
    /// clean-up failed finishes without waiting for a restart. It is settled
    /// as a new request for that entry would settle it, under the archive
    /// writer, so it can't interleave with a request. Returns whether it is
    /// settled.
    pub(crate) fn finish_saved_purge(&self, id: ItemId) -> Result<bool> {
        match self.settle_saved_purge(id) {
            Ok(Some(result)) => Ok(!result.cleanup_pending),
            Ok(None) => Ok(true),
            Err(error) => {
                tracing::warn!(item = %id, %error, "could not settle a saved permanent deletion yet; will retry");
                Ok(false)
            }
        }
    }

    /// Finish an older release's plan that names this entry before a new
    /// deletion of it starts, so the two never share its moved-aside folders.
    /// Refuses while that plan can't be finished.
    fn finish_old_plan_naming(&self, id: ItemId) -> Result<()> {
        let _writer = lock(&self.writer)?;
        let _publication_gate = lock(&self.job_publication_gate)?;
        if old_plan_naming(&self.state, id)?.is_none() {
            return Ok(());
        }
        self.archive_guard.check()?;
        let left = convert_journals(&mut *lock(&self.db)?, &self.archive, &self.state)?;
        if old_plan_naming(&self.state, id)?.is_some() {
            let id_text = id.to_string();
            let why = left
                .iter()
                .find(|line| line.contains(&id_text))
                .cloned()
                .unwrap_or_else(|| id_text.clone());
            return Err(Error::Unavailable(format!(
                "An older version of Collector started deleting this entry permanently and couldn't finish yet, so nothing more was deleted: {why}. Fix what stops it (often permissions or a full or unavailable disk), then try again."
            )));
        }
        Ok(())
    }

    /// Settle every saved deletion, as before an export. Returns those left.
    pub(crate) fn settle_saved_purges(&self) -> Result<Vec<String>> {
        // An older release's plan files first: finishing one writes its row.
        let mut left = {
            let _writer = lock(&self.writer)?;
            let _publication_gate = lock(&self.job_publication_gate)?;
            self.archive_guard.check()?;
            let mut db = lock(&self.db)?;
            convert_journals(&mut db, &self.archive, &self.state)?
        };
        let ids = runs(&*lock(&self.db)?, None)?
            .into_iter()
            .map(|run| run.plan.item_id)
            .collect::<Vec<_>>();
        for id in ids {
            match self.settle_saved_purge(id) {
                Err(error) => left.push(format!("{id} ({error})")),
                Ok(Some(result)) if result.cleanup_pending => {
                    let failure: Option<String> = lock(&self.db)?
                        .query_row(
                            "SELECT failure FROM private.item_purge_runs WHERE item_id=?",
                            [id.to_string()],
                            |row| row.get(0),
                        )
                        .optional()
                        .map_err(storage)?
                        .flatten();
                    left.push(format!(
                        "{id} ({})",
                        failure.as_deref().unwrap_or("its clean-up failed again")
                    ));
                }
                Ok(_) => {}
            }
        }
        Ok(left)
    }

    /// Permanently delete a removed entry and the data it owns, including the
    /// placeholders of entries merged into it, for `requester`. The caller
    /// has checked the actor may write the collection, or, once the rows are
    /// gone, may finish this deletion.
    pub(crate) fn purge_removed_item(
        &self,
        id: ItemId,
        expected: Revision,
        requester: UserId,
    ) -> Result<ItemPurgeResult> {
        self.finish_old_plan_naming(id)?;
        let finished = self.settle_saved_purge(id)?;
        let _writer = lock(&self.writer)?;
        let _publication_gate = lock(&self.job_publication_gate)?;
        self.archive_guard.check()?;
        let item = match Catalog::item(self, id) {
            Err(Error::NotFound) => {
                return match finished {
                    // A retried request whose deletion only had to be finished.
                    Some(result) => Ok(result),
                    // A retry after the deletion finished (by the first
                    // request, the background worker or a restart): remove
                    // anything it left behind.
                    None => self.sweep_finished_deletion(id),
                };
            }
            other => other?,
        };
        refuse_while_cleaning_up(finished.as_ref())?;
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        if !item.deleted {
            return Err(Error::Invalid(
                "Remove the entry before deleting it permanently.".into(),
            ));
        }
        if item.lifecycle.merged_into.is_some() {
            return Err(Error::Invalid(
                "This entry was merged into another album. Delete its files from that album."
                    .into(),
            ));
        }
        let mut items = vec![item.clone()];
        let merged = strings(
            &*lock(&self.db)?,
            "SELECT id FROM items WHERE deleted=1 AND json_extract(record,'$.lifecycle.merged_into')=?1 ORDER BY id",
            &id.to_string(),
        )?;
        for source in merged {
            items.push(Catalog::item(self, source.parse().map_err(storage)?)?);
        }
        let mut specimens = BTreeSet::new();
        let mut components = BTreeSet::new();
        for entry in &items {
            for specimen in &entry.specimens {
                specimens.insert(specimen.id.to_string());
                components.extend(specimen.components.iter().map(|c| c.id.to_string()));
            }
        }
        let captures = {
            let db = lock(&self.db)?;
            let mut all = BTreeSet::new();
            for entry in &items {
                all.extend(strings(
                    &db,
                    "SELECT id FROM captures WHERE item_id=?1",
                    &entry.id.to_string(),
                )?);
            }
            all
        };
        let mut plan = self.purge_plan(
            id,
            item.collection_id,
            Scope {
                items,
                captures,
                specimens,
                components,
                kept: None,
            },
        )?;
        plan.requested_by = Some(requester);
        self.run_plan(plan)
    }

    /// Permanently delete chosen originals of an entry that stays, with their
    /// saved formats, covers and check results. `remove_copies` also deletes
    /// the physical copy records those originals came from, when no remaining
    /// original belongs to them.
    ///
    /// With `retry_only` (someone allowed only because they asked for an
    /// earlier deletion of these originals) it never starts a new deletion:
    /// it refuses if any of them is still on the entry.
    pub(crate) fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
        retry_only: bool,
    ) -> Result<ItemPurgeResult> {
        self.finish_old_plan_naming(id)?;
        let finished = self.settle_saved_purge(id)?;
        let _writer = lock(&self.writer)?;
        let _publication_gate = lock(&self.job_publication_gate)?;
        self.archive_guard.check()?;
        let item = Catalog::item(self, id)?;
        let chosen = captures.iter().copied().collect::<BTreeSet<_>>();
        if chosen.is_empty() {
            return Err(Error::Invalid("Choose the files to delete.".into()));
        }
        let owned = strings(
            &*lock(&self.db)?,
            "SELECT id FROM captures WHERE item_id=?1",
            &id.to_string(),
        )?;
        // A retry whose files are already gone deletes nothing more, so the
        // entry's revision, which finishing changed, doesn't matter.
        if chosen
            .iter()
            .all(|capture| !owned.contains(&capture.to_string()))
        {
            // Its deletion only had to be finished.
            if let Some(result) = finished {
                return Ok(result);
            }
            // It was already finished: remove anything it left behind.
            let found = finished_file_deletions(&*lock(&self.db)?, id, &chosen)?;
            if let Some((plans, _)) = found {
                return self.sweep_finished_file_deletions(id, plans);
            }
        }
        if retry_only {
            // The person may not delete files here now.
            return Err(Error::Forbidden);
        }
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        if item.lifecycle.merged_into.is_some() {
            return Err(Error::Invalid(
                "This entry was merged into another album. Delete its files from that album."
                    .into(),
            ));
        }
        let mut specimens = BTreeSet::new();
        let mut components = BTreeSet::new();
        refuse_while_cleaning_up(finished.as_ref())?;
        for capture in &chosen {
            if !owned.contains(&capture.to_string()) {
                return Err(Error::NotFound);
            }
            if !remove_copies {
                continue;
            }
            let Some(specimen) = Catalog::capture(self, *capture)?.association.specimen_id else {
                continue;
            };
            // A copy stays while another of its originals stays.
            let shared = owned
                .iter()
                .filter(|other| !chosen.iter().any(|c| c.to_string() == **other))
                .map(|other| Catalog::capture(self, other.parse().map_err(storage)?))
                .collect::<Result<Vec<_>>>()?
                .iter()
                .any(|other| other.association.specimen_id == Some(specimen));
            if shared {
                continue;
            }
            let copy = item
                .specimens
                .iter()
                .find(|value| value.id == specimen)
                .ok_or(Error::Conflict)?;
            if copy.loans.iter().any(|loan| loan.returned_at.is_none()) {
                return Err(Error::Invalid(
                    "A copy these files came from is on loan. Return it before deleting its record."
                        .into(),
                ));
            }
            specimens.insert(specimen.to_string());
            components.extend(copy.components.iter().map(|c| c.id.to_string()));
        }
        let mut plan = self.purge_plan(
            id,
            item.collection_id,
            Scope {
                items: vec![],
                captures: chosen.iter().map(ToString::to_string).collect(),
                specimens,
                components,
                kept: Some(id),
            },
        )?;
        plan.requested_by = Some(requester);
        self.run_plan(plan)
    }

    /// What a request needs to check access to a deletion whose entry's rows
    /// are already gone, so it can finish it or, once it is finished, look
    /// for leftovers. None when the entry was never deleted for good.
    pub(crate) fn entry_deletion_access(&self, id: ItemId) -> Result<Option<EntryDeletionAccess>> {
        let db = lock(&self.db)?;
        if let Some(run) = runs(&db, Some(id))?.pop() {
            return Ok((!run.phase.undoable()).then_some(EntryDeletionAccess {
                collection_id: run.plan.collection_id,
                requested_by: run.plan.requested_by,
            }));
        }
        Ok(purged_record(&db, id)?.map(|record| EntryDeletionAccess {
            collection_id: record.collection_id,
            requested_by: record.requested_by,
        }))
    }

    /// What a request needs to check access to a deletion of chosen
    /// originals of an entry that stays, once those originals are gone, so
    /// it can finish it or, once it is finished, look for leftovers. None
    /// unless every one of them was deleted from this entry that way.
    pub(crate) fn file_deletion_access(
        &self,
        item: ItemId,
        captures: &[CaptureId],
    ) -> Result<Option<EntryDeletionAccess>> {
        let chosen = captures.iter().copied().collect::<BTreeSet<_>>();
        if chosen.is_empty() {
            return Ok(None);
        }
        let db = lock(&self.db)?;
        if let Some(run) = runs(&db, Some(item))?.pop()
            && run.plan.edit.is_some()
            && !run.phase.undoable()
            && chosen
                .iter()
                .all(|capture| run.plan.captures.contains(&capture.to_string()))
        {
            return Ok(Some(EntryDeletionAccess {
                collection_id: run.plan.collection_id,
                requested_by: run.plan.requested_by,
            }));
        }
        Ok(finished_file_deletions(&db, item, &chosen)?.map(|(_, access)| access))
    }

    /// Save the plan as a new deletion and run it. The caller holds the
    /// archive writer. Past the point of no return a failing step doesn't
    /// fail the request, since the deletion happened: the result says
    /// clean-up is still to do, and a retry or the next start finishes it.
    fn run_plan(&self, plan: ItemPurgePlan) -> Result<ItemPurgeResult> {
        let mut result = {
            let mut db = lock(&self.db)?;
            faults::point("entry.plan_write")?;
            let added = db
                .execute(
                    "INSERT INTO private.item_purge_runs(item_id,collection_id,phase,plan,updated_at) VALUES(?,?,?,?,?)
                     ON CONFLICT(item_id) DO NOTHING",
                    params![
                        plan.item_id.to_string(),
                        plan.collection_id.to_string(),
                        Phase::Planned.name(),
                        json(&plan)?,
                        Utc::now().timestamp()
                    ],
                )
                .map_err(storage)?;
            if added == 0 {
                // Another deletion of this entry started meanwhile.
                return Err(Error::Conflict);
            }
            delete_files(&mut db, &self.archive, &self.state, &plan)?
        };
        if !result.cleanup_pending
            && let Err(error) = self.finish_kept_entry(&plan)
        {
            tracing::warn!(item = %plan.item_id, %error, "deleted files of an entry but couldn't save the entry yet; it will be finished later");
            record_failure(&*lock(&self.db)?, plan.item_id, &error);
            result.cleanup_pending = true;
        }
        Ok(result)
    }

    /// The last step for an entry that stays: save it without the deleted
    /// originals' history and copy records, then forget the deletion. Safe
    /// to repeat. The caller holds the archive writer.
    fn finish_kept_entry(&self, plan: &ItemPurgePlan) -> Result<()> {
        let Some(edit) = &plan.edit else {
            return Ok(());
        };
        let mut item = Catalog::item(self, plan.item_id)?;
        item.specimens
            .retain(|specimen| !edit.specimens.contains(&specimen.id));
        item.lifecycle
            .historical_captures
            .retain(|capture| !edit.captures.contains(capture));
        // Always saved, so the new revision also stops listing the deleted
        // check results. Repeating it only adds a revision.
        faults::point("entry.kept_save")?;
        let expected = item.revision;
        self.publish_under_writer(item, expected, vec![])?;
        faults::point("entry.done")?;
        lock(&self.db)?
            .execute(
                "DELETE FROM private.item_purge_runs WHERE item_id=?",
                [plan.item_id.to_string()],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The last step of deletions of chosen files that startup finished,
    /// once the store is open. One that can't finish now waits for the next
    /// start or deletion of that entry; rebuilds leave its files out.
    pub(crate) fn finish_interrupted_kept_entries(&self) -> Result<()> {
        let _writer = lock(&self.writer)?;
        let finished = runs(&*lock(&self.db)?, None)?
            .into_iter()
            .filter(|run| run.phase == Phase::FilesRemoved);
        for run in finished {
            if let Err(error) = self.finish_kept_entry(&run.plan) {
                tracing::warn!(item = %run.plan.item_id, %error, "could not yet save an entry after deleting some of its files");
                record_failure(&*lock(&self.db)?, run.plan.item_id, &error);
            }
        }
        Ok(())
    }

    fn purge_plan(
        &self,
        item_id: ItemId,
        collection_id: CollectionId,
        scope: Scope,
    ) -> Result<ItemPurgePlan> {
        let db = lock(&self.db)?;
        let collection = collection_path(&db, &self.archive, collection_id)?;
        let relative_folder = |path: &Path| relative(&self.archive, path);
        let items = scope
            .items
            .iter()
            .map(|item| item.id.to_string())
            .collect::<BTreeSet<_>>();
        let mut folders = Vec::new();
        for item in &scope.items {
            let id = item.id.to_string();
            let path: String = db
                .query_row("SELECT path FROM items WHERE id=?", [&id], |row| row.get(0))
                .map_err(storage)?;
            folders.push(path);
            // An entry first saved under its title can have later revisions in
            // a folder named by its id alone; both belong to it.
            for entry in fs::read_dir(collection.join("items")).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == id || name.ends_with(&format!("--{id}")) {
                    folders.push(relative_folder(&entry.path())?);
                }
            }
            let authority = collection.join("metadata_authorities").join(&id);
            if authority.try_exists().map_err(storage)? {
                folders.push(relative_folder(&authority)?);
            }
        }

        let item_folders = folders.clone();
        // An archive upgraded from an older layout keeps one marker per entry
        // revision, and startup checks every marker's entry still exists. They
        // go first, so a crash part way never leaves a marker without its entry.
        let mut markers = Vec::new();
        let migrations = self.archive.join(".archive-migrations");
        if migrations.try_exists().map_err(storage)? {
            for step in fs::read_dir(&migrations).map_err(storage)? {
                let records = step.map_err(storage)?.path().join("records");
                if !records.is_dir() {
                    continue;
                }
                for marker in fs::read_dir(&records).map_err(storage)? {
                    let marker = marker.map_err(storage)?.path();
                    let name = marker
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    if name.is_some_and(|name| {
                        name.ends_with(".done")
                            && items.iter().any(|id| name.starts_with(&format!("{id}-")))
                    }) {
                        markers.push(relative_folder(&marker)?);
                    }
                }
            }
        }
        markers.sort();
        folders.splice(0..0, markers);
        let captures = scope.captures.iter().cloned().collect::<Vec<_>>();
        let mut representations = BTreeSet::new();
        let mut capture_representations = BTreeMap::new();
        for capture in &captures {
            let capture = Catalog::capture(self, capture.parse().map_err(storage)?)?;
            representations.extend(capture.representations.iter().map(|r| r.id.to_string()));
            capture_representations.insert(
                capture.id.to_string(),
                capture
                    .representations
                    .iter()
                    .map(|r| r.id.to_string())
                    .collect::<Vec<_>>(),
            );
            folders.push(relative_folder(
                &collection.join("captures").join(capture.id.to_string()),
            )?);
        }
        // Older imports kept their original files in `files/<representation>`
        // inside the folder of the entry they were first saved with. Those go
        // with that entry's folder, or on their own when that entry stays.
        let legacy = {
            let mut statement = db
                .prepare(
                    "SELECT capture_id,item_id,relative_path FROM legacy_payload_locators
                     WHERE item_id IN (SELECT value FROM json_each(?1)) OR capture_id IN (SELECT value FROM json_each(?2))",
                )
                .map_err(storage)?;
            statement
                .query_map(params![json(&items)?, json(&captures)?], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        for (capture, root, relative_path) in legacy {
            let Some(representations) = capture_representations.get(&capture) else {
                // Another entry's files are stored in a folder this removes.
                let owner = Catalog::capture(self, capture.parse().map_err(storage)?)?
                    .association
                    .item_id;
                let title: Option<String> = match owner {
                    Some(owner) => db
                        .query_row(
                            "SELECT json_extract(record,'$.title') FROM items WHERE id=?",
                            [owner.to_string()],
                            |row| row.get(0),
                        )
                        .optional()
                        .map_err(storage)?,
                    None => None,
                };
                return Err(Error::Invalid(format!(
                    "Files of “{}” were first saved with this entry and are still stored in its folder. Delete those files from “{0}” first, or keep this entry removed.",
                    title.unwrap_or_else(|| "another entry".into())
                )));
            };
            if relative_path != "files" {
                return Err(Error::Invalid(LEGACY.into()));
            }
            if items.contains(&root) {
                continue;
            }
            let path: String = db
                .query_row("SELECT path FROM items WHERE id=?", [&root], |row| {
                    row.get(0)
                })
                .map_err(storage)?;
            for representation in representations {
                let folder = Path::new(&path).join("files").join(representation);
                if self.archive.join(&folder).try_exists().map_err(storage)? {
                    folders.push(folder.to_string_lossy().into_owned());
                }
            }
        }

        let mut assets = Vec::new();
        let mut statement = db
            .prepare("SELECT record FROM assets WHERE collection_id=? ORDER BY id")
            .map_err(storage)?;
        for record in statement
            .query_map([collection_id.to_string()], |row| row.get::<_, String>(0))
            .map_err(storage)?
        {
            let record: archive_v3::AssetRecordV3 =
                serde_json::from_str(&record.map_err(storage)?).map_err(storage)?;
            let owned = match &record.asset.subject {
                AssetSubject::Item { item_id } => items.contains(&item_id.to_string()),
                AssetSubject::Specimen { specimen_id } => {
                    scope.specimens.contains(&specimen_id.to_string())
                }
                AssetSubject::Component { component_id } => {
                    scope.components.contains(&component_id.to_string())
                }
                AssetSubject::Capture { capture_id } => {
                    scope.captures.contains(&capture_id.to_string())
                }
                AssetSubject::Work { .. } | AssetSubject::Edition { .. } => false,
            };
            if !owned {
                if record
                    .legacy_payloads
                    .iter()
                    .any(|payload| under(&payload.relative_path, &item_folders))
                {
                    return Err(Error::Invalid(
                        "A cover or image of another entry is still stored in this entry's folder, so it can only stay removed.".into(),
                    ));
                }
                continue;
            }
            assets.push(record.asset.id.to_string());
            folders.push(relative_folder(
                &collection.join("assets").join(record.asset.id.to_string()),
            )?);
            // Older covers keep their bytes in a folder named by the asset,
            // inside the entry's folder; it goes too.
            for payload in &record.legacy_payloads {
                let parent = Path::new(&payload.relative_path)
                    .parent()
                    .ok_or_else(|| Error::Invalid(LEGACY.into()))?;
                let id = record.asset.id.to_string();
                let named = parent.file_name().is_some_and(|name| name == id.as_str())
                    || (parent.file_name().is_some_and(|name| name == "payload")
                        && parent
                            .parent()
                            .and_then(Path::file_name)
                            .is_some_and(|name| name == id.as_str()));
                if !named {
                    return Err(Error::Invalid(LEGACY.into()));
                }
                folders.push(parent.to_string_lossy().into_owned());
            }
        }
        drop(statement);

        // Evidence about a deleted entry, or about only deleted files.
        let mut evidence = Vec::new();
        let mut statement = db
            .prepare("SELECT record FROM evidence WHERE collection_id=? ORDER BY id")
            .map_err(storage)?;
        for record in statement
            .query_map([collection_id.to_string()], |row| row.get::<_, String>(0))
            .map_err(storage)?
        {
            let record: archive_v3::EvidenceRecordV3 =
                serde_json::from_str(&record.map_err(storage)?).map_err(storage)?;
            let about_deleted_files = !record.representation_ids.is_empty()
                && record
                    .representation_ids
                    .iter()
                    .all(|r| representations.contains(&r.to_string()));
            let owned = match record.item_id {
                Some(owner) if items.contains(&owner.to_string()) => true,
                Some(owner) => Some(owner) == scope.kept && about_deleted_files,
                None => about_deleted_files,
            };
            if owned {
                evidence.push(record.id.to_string());
                folders.push(relative_folder(
                    &collection.join("evidence").join(record.id.to_string()),
                )?);
            }
        }
        drop(statement);

        let reps = json(&representations)?;
        let recipes = strings(
            &db,
            "SELECT id FROM conversion_recipes WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY id",
            &reps,
        )?;
        for recipe in &recipes {
            folders.push(relative_folder(
                &collection.join("conversion_recipes").join(recipe),
            )?);
        }

        let imports = {
            let mut statement = db
                .prepare(
                    "SELECT id FROM private.imports WHERE item_id IN (SELECT value FROM json_each(?1))
                       OR capture_id IN (SELECT value FROM json_each(?2))
                     UNION SELECT import_id FROM private.guided_ingest_intents
                       WHERE target_item_id IN (SELECT value FROM json_each(?1)) ORDER BY 1",
                )
                .map_err(storage)?;
            statement
                .query_map(params![json(&items)?, json(&captures)?], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        let unfinished: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.imports WHERE id IN (SELECT value FROM json_each(?1)) AND phase NOT IN ('published','cancelled'))",
                [json(&imports)?],
                |row| row.get(0),
            )
            .map_err(storage)?;

        // Jobs about what is deleted. A scan shared with another import stays.
        let jobs = {
            let mut statement = db
                .prepare(
                    "SELECT id,state FROM private.jobs j WHERE (j.item_id IN (SELECT value FROM json_each(?1))
                       OR json_extract(j.request,'$.import_id') IN (SELECT value FROM json_each(?2))
                       OR json_extract(j.request,'$.capture_id') IN (SELECT value FROM json_each(?3))
                       OR json_extract(j.request,'$.representation_id') IN (SELECT value FROM json_each(?4)))
                     AND NOT EXISTS(SELECT 1 FROM private.scan_requests r WHERE r.job_id=j.id
                       AND r.owner NOT IN (SELECT value FROM json_each(?1))
                       AND r.owner NOT IN (SELECT value FROM json_each(?2)))
                     ORDER BY id",
                )
                .map_err(storage)?;
            statement
                .query_map(
                    params![json(&items)?, json(&imports)?, json(&captures)?, reps],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        // Work on the surviving entry may be reading these files.
        let kept_busy: bool = match scope.kept {
            Some(kept) => db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM private.jobs WHERE item_id=? AND state IN ('queued','running','cancel_requested'))",
                    [kept.to_string()],
                    |row| row.get(0),
                )
                .map_err(storage)?,
            None => false,
        };
        if unfinished {
            return Err(Error::Invalid(
                "An import for these files is still open. Finish or cancel it in Imports first."
                    .into(),
            ));
        }
        if kept_busy
            || jobs.iter().any(|(_, state)| {
                matches!(state.as_str(), "queued" | "running" | "cancel_requested")
            })
        {
            return Err(Error::Conflict);
        }
        let jobs = jobs.into_iter().map(|(id, _)| id).collect::<Vec<_>>();

        // Analysis results of the deleted files. One result can be shared by
        // equivalent dumps; a shared group stays whole, so no other dump loses
        // the result it points at.
        let candidates = {
            let mut statement = db
                .prepare(
                    "SELECT id FROM processing_observations WHERE collection_id=?1 AND
                     ((source_scope='representation' AND source_id IN (SELECT value FROM json_each(?2)))
                      OR (source_scope='import' AND source_id IN (SELECT value FROM json_each(?3))))",
                )
                .map_err(storage)?;
            statement
                .query_map(
                    params![collection_id.to_string(), reps, json(&imports)?],
                    |row| row.get::<_, String>(0),
                )
                .map_err(storage)?
                .collect::<std::result::Result<BTreeSet<_>, _>>()
                .map_err(storage)?
        };
        let mut processing = Vec::new();
        let mut processing_groups = BTreeSet::new();
        for candidate in &candidates {
            let group: Option<String> = db
                .query_row(
                    "SELECT result_id FROM processing_members WHERE id=?",
                    [candidate],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            if let Some(group) = &group {
                let members = strings(
                    &db,
                    "SELECT id FROM processing_members WHERE result_id=?1",
                    group,
                )?;
                if !members.iter().all(|member| candidates.contains(member)) {
                    continue;
                }
                processing_groups.insert(group.clone());
            }
            processing.push(candidate.clone());
            for kind in ["processing_observations", "processing_occurrences"] {
                let folder = collection.join(kind).join(candidate);
                if folder.try_exists().map_err(storage)? {
                    folders.push(relative_folder(&folder)?);
                }
            }
        }

        let mut seen = BTreeSet::new();
        folders.retain(|folder| seen.insert(folder.clone()));
        for folder in &folders {
            publication::validate_relative_path(folder)?;
        }
        let groups = combine_records_naming(&self.archive, &collection, &folders)?;
        let edit = match scope.kept {
            Some(_) => Some(KeptEntryEdit {
                captures: scope
                    .captures
                    .iter()
                    .map(|id| id.parse().map_err(storage))
                    .collect::<Result<Vec<_>>>()?,
                specimens: scope
                    .specimens
                    .iter()
                    .map(|id| id.parse().map_err(storage))
                    .collect::<Result<Vec<_>>>()?,
            }),
            None => None,
        };
        Ok(ItemPurgePlan {
            item_id,
            collection_id,
            items: items.into_iter().collect(),
            folders,
            groups,
            captures,
            assets,
            evidence,
            recipes,
            processing,
            processing_groups: processing_groups.into_iter().collect(),
            imports,
            jobs,
            edit,
            requested_by: None,
        })
    }
}

/// What a finished deletion deleted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sweep {
    /// A whole entry (with any placeholders merged into it).
    WholeEntry,
    /// Chosen originals of an entry that stays: the entry, and anything
    /// named by its id, stay.
    ChosenFiles,
}

/// What a finished deletion left behind that provably belongs to the
/// entries it deleted.
struct Leftovers {
    /// The rows to delete, as plan lists. Its `folders` are the archive
    /// folders whose catalog file records are forgotten.
    rows: ItemPurgePlan,
    /// Archive folders that still exist, to move aside and remove.
    folders: Vec<String>,
    /// Scratch folders under the state folder.
    scratch: Vec<PathBuf>,
    /// What was found but can't be shown to be the deleted entries' own, so
    /// it stays. Logged.
    kept: Vec<String>,
    /// Imports kept because they are open or another entry's; their intent
    /// rows stay too.
    kept_imports: Vec<String>,
}

impl Store {
    /// A retry of a deletion that has already finished: look in the
    /// database and on disk for anything it left behind (a bug, an older
    /// release, or a crash), remove what provably belongs to the deleted
    /// entries, and answer success.
    ///
    /// What belongs to them: anything named by a deleted entry's id, which
    /// can never be used again; and rows and folders whose catalog row names
    /// a deleted entry or one of its originals. Some attachment, check result
    /// and job ids are worked out from their inputs, so another entry could
    /// have one with the same id: those are kept when another entry or an
    /// open import or running job uses them, and their folders are only
    /// removed when their own row says they are the deleted entry's.
    /// Anything kept is logged.
    ///
    /// A deletion saved by an older release that kept no plan is looked for
    /// by the entry's id alone. Reads only catalog rows, folder names and
    /// upload records, never file contents. The caller holds the archive
    /// writer and the job publication gate, has checked the archive guard,
    /// and has checked the person may retry this deletion.
    fn sweep_finished_deletion(&self, id: ItemId) -> Result<ItemPurgeResult> {
        let record = {
            let db = lock(&self.db)?;
            let Some(record) = purged_record(&db, id)? else {
                return Err(Error::NotFound);
            };
            // A placeholder deleted with its combined album is finished by
            // that album's own saved deletion, which the server retries.
            if runs(&db, None)?
                .iter()
                .any(|run| run.plan.items.contains(&id.to_string()))
            {
                return Ok(ItemPurgeResult {
                    freed_bytes: 0,
                    cleanup_pending: true,
                });
            }
            record
        };
        // The detail (paths, database text) is in the server log only.
        self.sweep(id, record.collection_id, record.plan, Sweep::WholeEntry)
            .map_err(|error| match error {
                // Already worded for people.
                Error::Busy(_) => error,
                _ => Error::Unavailable(
                    "The entry is deleted, but some of what it left behind couldn't be removed yet. Try again later; the server log says why.".into(),
                ),
            })
    }

    /// A retry of a finished deletion of chosen originals of an entry that
    /// stays: the same search for leftovers as for a whole entry, for each
    /// deletion that covered them, except that the entry itself and
    /// anything named by its id stay. The caller holds the archive writer
    /// and the job publication gate, has checked the archive guard, and has
    /// checked the person may retry this deletion.
    fn sweep_finished_file_deletions(
        &self,
        id: ItemId,
        plans: Vec<ItemPurgePlan>,
    ) -> Result<ItemPurgeResult> {
        let mut total = ItemPurgeResult {
            freed_bytes: 0,
            cleanup_pending: false,
        };
        for plan in plans {
            let swept = self
                .sweep(id, plan.collection_id, Some(plan), Sweep::ChosenFiles)
                .map_err(|error| match error {
                    // Already worded for people.
                    Error::Busy(_) => error,
                    _ => Error::Unavailable(
                        "These files are deleted, but some of what they left behind couldn't be removed yet. Try again later; the server log says why.".into(),
                    ),
                })?;
            total.freed_bytes += swept.freed_bytes;
        }
        Ok(total)
    }

    /// Find and remove one finished deletion's leftovers. Logs a failure.
    fn sweep(
        &self,
        id: ItemId,
        collection_id: CollectionId,
        plan: Option<ItemPurgePlan>,
        scope: Sweep,
    ) -> Result<ItemPurgeResult> {
        let found = self.find_leftovers(&*lock(&self.db)?, id, collection_id, plan, scope);
        found
            .and_then(|mut leftovers| {
                // Reading an upload's record takes the database lock itself.
                self.find_leftover_uploads(&mut leftovers)?;
                self.remove_leftovers(id, &leftovers)
            })
            .inspect_err(|error| {
                tracing::warn!(item = %id, %error, "could not remove everything a finished permanent deletion left behind");
            })
    }

    fn find_leftovers(
        &self,
        db: &Connection,
        id: ItemId,
        collection_id: CollectionId,
        plan: Option<ItemPurgePlan>,
        scope: Sweep,
    ) -> Result<Leftovers> {
        let plan = plan.unwrap_or_else(|| ItemPurgePlan {
            item_id: id,
            collection_id,
            items: vec![id.to_string()],
            folders: vec![],
            groups: vec![],
            captures: vec![],
            assets: vec![],
            evidence: vec![],
            recipes: vec![],
            processing: vec![],
            processing_groups: vec![],
            imports: vec![],
            jobs: vec![],
            edit: None,
            requested_by: None,
        });
        let mut kept = Vec::new();
        // Only entries this deletion recorded as deleted for good: their ids
        // are never used again. An entry that stays is never among them.
        let mut items = match scope {
            Sweep::WholeEntry => BTreeSet::from([id.to_string()]),
            Sweep::ChosenFiles => BTreeSet::new(),
        };
        for item in &plan.items {
            if was_purged(db, item.parse().map_err(storage)?)? {
                items.insert(item.clone());
            }
        }
        let items_json = json(&items)?;
        // Gone with the collection when it was deleted; that deletion
        // removes its folders.
        let collection = match collection_path(db, &self.archive, collection_id) {
            Ok(path) => Some(path),
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        let in_collection = |kind: &str, id: &str| -> Result<Option<String>> {
            collection
                .as_ref()
                .map(|path| relative(&self.archive, &path.join(kind).join(id)))
                .transpose()
        };
        let mut owned_folders = Vec::new();

        // The entries' own folders, named by their ids. Older imports kept
        // files, including another entry's, inside them, so whether each
        // goes is decided below, once what else points into it is known.
        let mut entry_folders = Vec::new();
        if let Some(collection) = &collection {
            let entries = collection.join("items");
            if entries.try_exists().map_err(storage)? {
                for entry in fs::read_dir(&entries).map_err(storage)? {
                    let entry = entry.map_err(storage)?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if let Some(item) = items
                        .iter()
                        .find(|id| name == **id || name.ends_with(&format!("--{id}")))
                    {
                        entry_folders.push((item.clone(), relative(&self.archive, &entry.path())?));
                    }
                }
            }
            for item in &items {
                owned_folders.push(relative(
                    &self.archive,
                    &collection.join("metadata_authorities").join(item),
                )?);
            }
        }
        let migrations = self.archive.join(".archive-migrations");
        if migrations.try_exists().map_err(storage)? {
            for step in fs::read_dir(&migrations).map_err(storage)? {
                let records = step.map_err(storage)?.path().join("records");
                if !records.is_dir() {
                    continue;
                }
                for marker in fs::read_dir(&records).map_err(storage)? {
                    let marker = marker.map_err(storage)?.path();
                    let name = marker
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if name.ends_with(".done")
                        && items.iter().any(|id| name.starts_with(&format!("{id}-")))
                    {
                        owned_folders.push(relative(&self.archive, &marker)?);
                    }
                }
            }
        }

        // Originals: their ids are made new for each import, so a row that
        // is gone can't belong to anything else.
        let mut capture_ids = plan.captures.iter().cloned().collect::<BTreeSet<_>>();
        capture_ids.extend(strings(
            db,
            "SELECT id FROM captures WHERE item_id IN (SELECT value FROM json_each(?1))",
            &items_json,
        )?);
        let mut captures = Vec::new();
        for capture in capture_ids {
            let owner: Option<Option<String>> = db
                .query_row(
                    "SELECT item_id FROM captures WHERE id=?",
                    [&capture],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            match owner {
                None => {}
                Some(Some(owner)) if items.contains(&owner) => {}
                _ => {
                    kept.push(format!(
                        "original {capture}, which the catalog doesn't show as the deleted entry's"
                    ));
                    continue;
                }
            }
            if let Some(folder) = in_collection("captures", &capture)? {
                owned_folders.push(folder);
            }
            captures.push(capture);
        }

        // Attachments: one's id can be worked out from its inputs, so its
        // folder goes only when its row names a deleted entry or original.
        let mut asset_ids = plan.assets.iter().cloned().collect::<BTreeSet<_>>();
        let mut asset_rows = BTreeMap::new();
        // Where each attachment keeps bytes the older way, inside an
        // entry's folder; one that stays keeps that folder.
        let mut asset_payloads = BTreeMap::new();
        // An attachment record that can't be read might keep bytes inside
        // any entry's folder.
        let mut unreadable_asset = false;
        {
            let mut statement = db
                .prepare("SELECT id,record FROM assets WHERE collection_id=?")
                .map_err(storage)?;
            let rows = statement
                .query_map([collection_id.to_string()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?;
            for (asset, record) in rows {
                let record: archive_v3::AssetRecordV3 = match serde_json::from_str(&record) {
                    Ok(record) => record,
                    Err(error) => {
                        tracing::warn!(item = %id, %asset, %error, "an attachment record can't be read; keeping it and every entry folder it might use");
                        kept.push(format!("attachment {asset}, whose record can't be read"));
                        unreadable_asset = true;
                        asset_rows.insert(asset, false);
                        continue;
                    }
                };
                asset_payloads.insert(
                    asset.clone(),
                    record
                        .legacy_payloads
                        .iter()
                        .map(|payload| payload.relative_path.clone())
                        .collect::<Vec<_>>(),
                );
                let owned = match &record.asset.subject {
                    AssetSubject::Item { item_id } => items.contains(&item_id.to_string()),
                    AssetSubject::Capture { capture_id } => {
                        captures.contains(&capture_id.to_string())
                    }
                    _ => false,
                };
                if owned {
                    asset_ids.insert(asset.clone());
                }
                asset_rows.insert(asset, owned);
            }
        }
        let mut assets = Vec::new();
        for asset in asset_ids {
            // A row in another collection is someone else's.
            let elsewhere: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets WHERE id=?1 AND collection_id<>?2)",
                    params![asset, collection_id.to_string()],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            match asset_rows.get(&asset) {
                Some(true) if !elsewhere => {
                    if let Some(folder) = in_collection("assets", &asset)? {
                        owned_folders.push(folder);
                    }
                }
                None if !elsewhere => {}
                _ => {
                    kept.push(format!("attachment {asset}, which another entry uses"));
                    continue;
                }
            }
            assets.push(asset);
        }

        // Check results: the same rule as attachments.
        let mut evidence_ids = plan.evidence.iter().cloned().collect::<BTreeSet<_>>();
        evidence_ids.extend(strings(
            db,
            "SELECT id FROM evidence WHERE item_id IN (SELECT value FROM json_each(?1))",
            &items_json,
        )?);
        let mut evidence = Vec::new();
        for record in evidence_ids {
            let owner: Option<Option<String>> = db
                .query_row(
                    "SELECT item_id FROM evidence WHERE id=?",
                    [&record],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            match owner {
                None => {}
                Some(Some(owner)) if items.contains(&owner) => {
                    if let Some(folder) = in_collection("evidence", &record)? {
                        owned_folders.push(folder);
                    }
                }
                _ => {
                    kept.push(format!("check result {record}, which another entry uses"));
                    continue;
                }
            }
            evidence.push(record);
        }

        // Saved-format recipes and analysis results name no entry, so only
        // rows the deletion already removed are forgotten again; any that
        // exist now stay.
        let mut gone = |table: &str, ids: &[String], what: &str| -> Result<Vec<String>> {
            let mut left = Vec::new();
            for value in ids {
                let exists: bool = db
                    .query_row(
                        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?)"),
                        [value],
                        |row| row.get(0),
                    )
                    .map_err(storage)?;
                if exists {
                    kept.push(format!("{what} {value}, which is in use"));
                } else {
                    left.push(value.clone());
                }
            }
            Ok(left)
        };
        let recipes = gone("conversion_recipes", &plan.recipes, "saved-format recipe")?;
        let processing = gone(
            "processing_observations",
            &plan.processing,
            "analysis result",
        )?;
        let processing = gone("processing_members", &processing, "analysis result")?;
        let processing_groups = gone(
            "processing_groups",
            &plan.processing_groups,
            "analysis group",
        )?;

        // Imports: an id is made new for each, so a gone row can't belong to
        // anything else. One that is still open stays.
        let mut import_ids = plan.imports.iter().cloned().collect::<BTreeSet<_>>();
        {
            let mut statement = db
                .prepare(
                    "SELECT id FROM private.imports WHERE item_id IN (SELECT value FROM json_each(?1))
                       OR capture_id IN (SELECT value FROM json_each(?2))
                     UNION SELECT import_id FROM private.guided_ingest_intents
                       WHERE target_item_id IN (SELECT value FROM json_each(?1))",
                )
                .map_err(storage)?;
            import_ids.extend(
                statement
                    .query_map(params![items_json, json(&captures)?], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(storage)?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(storage)?,
            );
        }
        let mut imports = Vec::new();
        // Kept imports keep their intent rows too.
        let mut kept_imports = Vec::new();
        for import in import_ids {
            let row: Option<(Option<String>, String, String)> = db
                .query_row(
                    "SELECT item_id,capture_id,phase FROM private.imports WHERE id=?",
                    [&import],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(storage)?;
            if let Some((item, capture, phase)) = row {
                let owned =
                    item.is_some_and(|item| items.contains(&item)) || captures.contains(&capture);
                if !owned || !matches!(phase.as_str(), "published" | "cancelled") {
                    kept.push(format!("import {import}, which is open or another entry's"));
                    kept_imports.push(import);
                    continue;
                }
            }
            imports.push(import);
        }

        // Jobs: some ids are worked out from their inputs, so a job that
        // exists now stays unless it is about a deleted entry, has stopped,
        // and shares no scan with other work.
        let mut job_ids = plan.jobs.iter().cloned().collect::<BTreeSet<_>>();
        job_ids.extend(strings(
            db,
            "SELECT id FROM private.jobs WHERE item_id IN (SELECT value FROM json_each(?1))",
            &items_json,
        )?);
        let mut jobs = Vec::new();
        for job in job_ids {
            let row: Option<(Option<String>, String)> = db
                .query_row(
                    "SELECT item_id,state FROM private.jobs WHERE id=?",
                    [&job],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(storage)?;
            let shared: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM private.scan_requests WHERE job_id=?1
                       AND owner NOT IN (SELECT value FROM json_each(?2))
                       AND owner NOT IN (SELECT value FROM json_each(?3)))",
                    params![job, items_json, json(&imports)?],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            let owned = match row {
                None => true,
                Some((item, state)) => {
                    item.is_some_and(|item| items.contains(&item))
                        && !matches!(state.as_str(), "queued" | "running" | "cancel_requested")
                }
            };
            if !owned || shared {
                kept.push(format!("job {job}, which is running or other work's"));
                continue;
            }
            jobs.push(job);
        }

        // Nothing that stays may point into a folder that goes, the same
        // refusals a new deletion's plan makes: another entry's originals
        // first saved with a deleted entry, kept in its folder, and an
        // attachment that stays (another entry's, or a shared work's or
        // edition's) whose bytes are kept in a folder the older way.
        let foreign_payloads = asset_payloads
            .iter()
            .filter(|(asset, _)| !assets.contains(asset))
            .flat_map(|(_, paths)| paths.iter().cloned())
            .collect::<Vec<_>>();
        let mut hosting = BTreeSet::new();
        {
            let mut statement = db
                .prepare(
                    "SELECT capture_id,item_id FROM legacy_payload_locators
                     WHERE item_id IN (SELECT value FROM json_each(?1))",
                )
                .map_err(storage)?;
            let rows = statement
                .query_map([&items_json], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?;
            for (capture, item) in rows {
                if !captures.contains(&capture) {
                    kept.push(format!(
                        "the folder of {item}, which still holds files of original {capture}"
                    ));
                    hosting.insert(item);
                }
            }
        }
        for (item, folder) in entry_folders {
            if unreadable_asset || hosting.contains(&item) {
                kept.push(format!("folder {folder}"));
                continue;
            }
            owned_folders.push(folder);
        }
        owned_folders.retain(|folder| {
            let used = foreign_payloads
                .iter()
                .any(|path| path == folder || under(path, std::slice::from_ref(folder)));
            if used {
                kept.push(format!(
                    "folder {folder}, which holds an attachment that stays"
                ));
            }
            !used
        });

        // Archive folders: those found to be the deleted entries' own, and
        // any the plan lists that are already gone, whose file records in
        // the catalog are stale either way.
        let mut index_folders = owned_folders.clone();
        for folder in &plan.folders {
            publication::validate_relative_path(folder)?;
            if !self.archive.join(folder).try_exists().map_err(storage)? {
                index_folders.push(folder.clone());
            }
        }
        let mut seen = BTreeSet::new();
        index_folders.retain(|folder| seen.insert(folder.clone()));
        let mut folders = Vec::new();
        for folder in &owned_folders {
            publication::validate_relative_path(folder)?;
            if self.archive.join(folder).try_exists().map_err(storage)? {
                folders.push(folder.clone());
            }
        }
        // A folder inside another one that goes needs no move of its own.
        let all = folders.clone();
        folders.retain(|folder| !under(folder, &all));

        let mut scratch = Vec::new();
        for import in &imports {
            let path = self.state.join("imports").join(import);
            if path.try_exists().map_err(storage)? {
                scratch.push(path);
            }
        }
        for job in &jobs {
            let path = self.state.join("uploads").join(job);
            if path.try_exists().map_err(storage)? {
                scratch.push(path);
            }
        }
        Ok(Leftovers {
            rows: ItemPurgePlan {
                item_id: id,
                collection_id,
                items: items.into_iter().collect(),
                folders: index_folders,
                groups: vec![],
                captures,
                assets,
                evidence,
                recipes,
                processing,
                processing_groups,
                imports,
                jobs,
                edit: None,
                requested_by: None,
            },
            folders,
            scratch,
            kept,
            kept_imports,
        })
    }

    /// Upload folders whose own record names a deleted entry. An upload's
    /// job id can be worked out from its inputs, so its record decides.
    fn find_leftover_uploads(&self, leftovers: &mut Leftovers) -> Result<()> {
        let uploads = self.state.join("uploads");
        if !uploads.try_exists().map_err(storage)? {
            return Ok(());
        }
        for entry in fs::read_dir(&uploads).map_err(storage)? {
            let path = entry.map_err(storage)?.path();
            let Some(job) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.parse::<JobId>().ok())
            else {
                continue;
            };
            if leftovers.scratch.contains(&path) || !path.join("upload.json").is_file() {
                continue;
            }
            match self.upload_record(job) {
                Ok(upload) if leftovers.rows.items.contains(&upload.item_id.to_string()) => {
                    leftovers.scratch.push(path);
                }
                Ok(_) => {}
                Err(error) => leftovers.kept.push(format!(
                    "upload {job}, whose record can't be read ({error})"
                )),
            }
        }
        Ok(())
    }

    /// Move the leftover folders aside, delete the leftover rows in one
    /// transaction, then remove what was moved aside and the scratch
    /// folders. A crash part way leaves only the deleted entries' rows or
    /// the moved-aside folders, which a rebuild never reads, for the next
    /// retry. The caller holds the archive writer.
    fn remove_leftovers(&self, id: ItemId, leftovers: &Leftovers) -> Result<ItemPurgeResult> {
        // The `.purge` folders this uses and removes. Checked under the same
        // writer hold that removes them: an entry that stays can have a new
        // deletion saved since the caller last looked (it released the
        // writer in between), and that deletion's folder may hold the
        // entry's live originals until it is undone.
        let trashes = leftovers
            .rows
            .items
            .iter()
            .cloned()
            .chain([id.to_string()])
            .collect::<BTreeSet<_>>();
        let names = |plan: &ItemPurgePlan| {
            trashes.contains(&plan.item_id.to_string())
                || plan.items.iter().any(|item| trashes.contains(item))
        };
        let saved = runs(&*lock(&self.db)?, None)?
            .iter()
            .any(|run| names(&run.plan))
            || old_plans(&self.state)?
                .iter()
                .any(|(_, plan, _)| names(plan));
        if saved {
            return Err(Error::Busy(
                "Another permanent deletion of this entry is still being settled, so nothing more was removed. Try again later.".into(),
            ));
        }
        let trash = self.archive.join(TRASH).join(id.to_string());
        if !leftovers.folders.is_empty() {
            fs::create_dir_all(&trash).map_err(|error| fs_error("create", &trash, error))?;
            let mut next = 0;
            for folder in &leftovers.folders {
                let target = loop {
                    let target = trash.join(format!("left-{next}"));
                    next += 1;
                    if !target.try_exists().map_err(storage)? {
                        break target;
                    }
                };
                faults::point("entry.sweep_move")?;
                move_path(&self.archive.join(folder), &target)?;
            }
            sync_directory(&trash)?;
        }
        {
            let mut db = lock(&self.db)?;
            let archive_name = self
                .archive
                .canonicalize()
                .map_err(storage)?
                .to_string_lossy()
                .into_owned();
            let was_current = index_checkpoint::current(&db, &archive_name)?;
            let tx = db.transaction().map_err(storage)?;
            faults::point("entry.sweep_rows")?;
            delete_entry_rows(&tx, &leftovers.rows, &leftovers.kept_imports)?;
            index_checkpoint::reseal_if_current(&tx, &archive_name, was_current)?;
            tx.commit().map_err(storage)?;
        }
        let mut freed = 0;
        // Each folder only a saved deletion of that entry uses, and none is
        // saved: checked above, under this writer hold.
        for item in &trashes {
            let trash = self.archive.join(TRASH).join(item);
            if trash.try_exists().map_err(storage)? {
                freed += derivatives::directory_bytes(&trash)?;
                faults::point("entry.sweep_trash")?;
                fs::remove_dir_all(&trash).map_err(|error| fs_error("remove", &trash, error))?;
            }
        }
        remove_empty_trash_root(&self.archive)?;
        for scratch in &leftovers.scratch {
            if scratch.try_exists().map_err(storage)? {
                freed += derivatives::directory_bytes(scratch)?;
                fs::remove_dir_all(scratch).map_err(|error| fs_error("remove", scratch, error))?;
            }
        }
        for what in &leftovers.kept {
            tracing::info!(item = %id, "a finished permanent deletion's retry left {what}");
        }
        if freed > 0 {
            tracing::info!(item = %id, freed, "removed what a finished permanent deletion left behind");
        }
        Ok(ItemPurgeResult {
            freed_bytes: freed,
            cleanup_pending: false,
        })
    }
}

fn under(path: &str, folders: &[String]) -> bool {
    folders
        .iter()
        .any(|folder| path.starts_with(&format!("{folder}/")))
}

/// Combine (and combine-undo) records that name a file in these folders.
fn combine_records_naming(
    archive: &Path,
    collection: &Path,
    folders: &[String],
) -> Result<Vec<String>> {
    let records = collection.join("publication-groups");
    if !records.try_exists().map_err(storage)? {
        return Ok(vec![]);
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(&records).map_err(storage)? {
        let path = entry.map_err(storage)?.path();
        if path.extension().is_none_or(|value| value != "json") {
            continue;
        }
        let manifest: group_publication::GroupManifest =
            serde_json::from_slice(&fs::read(&path).map_err(storage)?).map_err(storage)?;
        if manifest
            .members
            .iter()
            .any(|member| under(&member.path, folders))
        {
            found.push(relative(archive, &path)?);
        }
    }
    found.sort();
    Ok(found)
}

/// Keep only the surviving members of a combine record and replace its undo
/// data. A record with no survivors is deleted. Safe to repeat.
fn retire_combine_record(archive: &Path, record: &str, folders: &[String]) -> Result<()> {
    publication::validate_relative_path(record)?;
    let path = archive.join(record);
    if !path.try_exists().map_err(storage)? {
        return Ok(());
    }
    let mut manifest: group_publication::GroupManifest =
        serde_json::from_slice(&fs::read(&path).map_err(|error| fs_error("read", &path, error))?)
            .map_err(storage)?;
    manifest
        .members
        .retain(|member| !under(&member.path, folders));
    let parent = path.parent().ok_or(Error::Conflict)?;
    faults::point("entry.retire")?;
    if manifest.members.is_empty() {
        fs::remove_file(&path).map_err(|error| fs_error("remove", &path, error))?;
        return sync_directory(parent);
    }
    manifest.decision = RawJson::from_value(serde_json::json!({ "retired": RETIRED }));
    write_atomically(
        &path,
        &serde_json::to_vec_pretty(&manifest).map_err(storage)?,
    )
}
/// The note a retired combine record carries instead of its undo data.
pub(crate) fn retired_combine(decision: &RawJson) -> Option<String> {
    decision
        .parse::<serde_json::Value>()
        .ok()?
        .get("retired")?
        .as_str()
        .map(str::to_owned)
}

fn json<T: Serialize>(values: &T) -> Result<String> {
    serde_json::to_string(values).map_err(storage)
}

fn strings(db: &Connection, sql: &str, value: &str) -> Result<Vec<String>> {
    let mut statement = db.prepare(sql).map_err(storage)?;
    statement
        .query_map([value], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)
}

/// Run a new deletion from its first phase. Up to the point of no return a
/// failure undoes it, so the person is told nothing was deleted and nothing
/// was; after it, a failure leaves the deletion for the next start or
/// request to finish, and the result says so.
fn delete_files(
    db: &mut Connection,
    archive: &Path,
    state: &Path,
    plan: &ItemPurgePlan,
) -> Result<ItemPurgeResult> {
    let reversible = (|| -> Result<()> {
        move_aside(archive, plan)?;
        faults::point("entry.moved")?;
        set_phase(db, plan.item_id, Phase::Moved)?;
        for record in &plan.groups {
            retire_combine_record(archive, record, &plan.folders)?;
        }
        faults::point("entry.unlist")?;
        // Deletes the rows and writes "rows deleted" in one transaction.
        unlist(db, archive, plan)
    })();
    if let Err(error) = reversible {
        // The row decides. Before the point of no return everything goes
        // back; if even that fails, the next start or request undoes it.
        let phase = runs(db, Some(plan.item_id))?.pop().map(|run| run.phase);
        if phase.is_none_or(Phase::undoable) {
            tracing::warn!(item = %plan.item_id, %error, "a permanent deletion failed before deleting anything; undoing it");
            if let Err(undo_error) = undo(db, archive, plan) {
                tracing::warn!(item = %plan.item_id, %undo_error, "could not undo a failed permanent deletion yet; the next start or request will");
                record_failure(db, plan.item_id, &undo_error);
            }
            return Err(error);
        }
    }
    let mut freed = 0;
    let removed = remove_files(db, archive, state, plan, Phase::RowsDeleted, &mut freed);
    if let Err(error) = &removed {
        tracing::warn!(item = %plan.item_id, %error, "a permanent deletion is done but its files couldn't all be removed yet; it will be finished later");
        record_failure(db, plan.item_id, error);
    }
    Ok(ItemPurgeResult {
        freed_bytes: freed,
        cleanup_pending: removed.is_err(),
    })
}

/// A new deletion must not start while an earlier one of the same entry is
/// still being cleaned up: its plan would replace one that has work left.
fn refuse_while_cleaning_up(finished: Option<&ItemPurgeResult>) -> Result<()> {
    if finished.is_some_and(|result| result.cleanup_pending) {
        return Err(Error::Busy(
            "An earlier permanent deletion of this entry is still being cleaned up, so nothing more was deleted. Try again later.".into(),
        ));
    }
    Ok(())
}

/// Move every folder into `.purge/<entry>`, then copy each combine record
/// there before it is retired. Safe to repeat.
fn move_aside(archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
    let trash = archive.join(TRASH).join(plan.item_id.to_string());
    fs::create_dir_all(&trash).map_err(|error| fs_error("create", &trash, error))?;
    for (index, folder) in plan.folders.iter().enumerate() {
        publication::validate_relative_path(folder)?;
        let source = archive.join(folder);
        let target = trash.join(index.to_string());
        if source.try_exists().map_err(storage)? && !target.try_exists().map_err(storage)? {
            faults::point("entry.move")?;
            move_path(&source, &target)?;
        }
    }
    sync_directory(&trash)?;
    for (index, record) in plan.groups.iter().enumerate() {
        let path = archive.join(record);
        let backup = trash.join(format!("group-{index}.json"));
        if path.try_exists().map_err(storage)? && !backup.try_exists().map_err(storage)? {
            write_atomically(
                &backup,
                &fs::read(&path).map_err(|error| fs_error("read", &path, error))?,
            )?;
        }
    }
    Ok(())
}

/// Past the point of no return: remove what was moved aside and the
/// scratch folders, then forget the deletion (an entry that stays is saved
/// first, by [`Store::finish_kept_entry`]). Safe to repeat. Adds the bytes
/// freed to `freed`, also when a later step fails.
fn remove_files(
    db: &Connection,
    archive: &Path,
    state: &Path,
    plan: &ItemPurgePlan,
    phase: Phase,
    freed: &mut u64,
) -> Result<()> {
    if phase == Phase::RowsDeleted {
        let trash = archive.join(TRASH).join(plan.item_id.to_string());
        if trash.try_exists().map_err(storage)? {
            let bytes = derivatives::directory_bytes(&trash)?;
            faults::point("entry.trash_remove")?;
            fs::remove_dir_all(&trash).map_err(|error| fs_error("remove", &trash, error))?;
            *freed += bytes;
        }
        // Leave no empty folder behind for backups to copy.
        remove_empty_trash_root(archive)?;
        // Scratch folders: an import's staging, and a direct upload's
        // folder, named by its job. Startup would otherwise find an upload
        // whose entry is gone.
        for (folder, ids) in [("imports", &plan.imports), ("uploads", &plan.jobs)] {
            for id in ids {
                let scratch = state.join(folder).join(id);
                if scratch.try_exists().map_err(storage)? {
                    fs::remove_dir_all(&scratch)
                        .map_err(|error| fs_error("remove", &scratch, error))?;
                }
            }
        }
        faults::point("entry.files_removed")?;
        set_phase(db, plan.item_id, Phase::FilesRemoved)?;
    }
    if plan.edit.is_none() {
        db.execute(
            "DELETE FROM private.item_purge_runs WHERE item_id=?",
            [plan.item_id.to_string()],
        )
        .map_err(storage)?;
    }
    Ok(())
}

/// Every row statement step one runs, in order. A test checks that every
/// table naming an entry, capture, import or job is deleted from here or
/// listed as kept on purpose.
pub(crate) fn entry_row_statements() -> Vec<String> {
    const ITEMS: &str = "(SELECT value FROM json_each(:items))";
    // Catalog rows. Deleting an item fires triggers that write fresh library
    // tokens for it, so its library rows go after it.
    vec![
        format!("DELETE FROM items WHERE id IN {ITEMS}"),
        format!("DELETE FROM search WHERE id IN {ITEMS}"),
        format!("DELETE FROM browse_items WHERE id IN {ITEMS}"),
        format!("DELETE FROM components WHERE item_id IN {ITEMS}"),
        "DELETE FROM captures WHERE id IN (SELECT value FROM json_each(:captures))".into(),
        "DELETE FROM legacy_payload_locators WHERE capture_id IN (SELECT value FROM json_each(:captures))".into(),
        "DELETE FROM assets WHERE id IN (SELECT value FROM json_each(:assets))".into(),
        "DELETE FROM evidence WHERE id IN (SELECT value FROM json_each(:evidence))".into(),
        "DELETE FROM conversion_recipes WHERE id IN (SELECT value FROM json_each(:recipes))".into(),
        "DELETE FROM processing_observations WHERE id IN (SELECT value FROM json_each(:processing))".into(),
        "DELETE FROM processing_members WHERE id IN (SELECT value FROM json_each(:processing))".into(),
        "DELETE FROM processing_groups WHERE id IN (SELECT value FROM json_each(:groups))".into(),
        format!("DELETE FROM metadata_authorities WHERE id IN {ITEMS}"),
        format!("DELETE FROM metadata_refreshes WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM metadata_candidates WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM metadata_health WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM review_derived WHERE item_id IN {ITEMS}"),
        // A separation names its owner and both entries of the pair.
        format!("DELETE FROM album_group_separations WHERE owner_id IN {ITEMS} OR item_id IN {ITEMS} OR peer_id IN {ITEMS}"),
        format!("DELETE FROM metadata_language_display WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM album_group_members WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM music_search WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM library_entries WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM library_entry_attempts WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM library_entry_basics WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM library_track_entries WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM library_entry_versions WHERE item_id IN {ITEMS}"),
        "DELETE FROM entity_owners WHERE root_id IN (SELECT value FROM json_each(:roots))".into(),
        "DELETE FROM entity_references WHERE root_id IN (SELECT value FROM json_each(:roots))".into(),
        // Private rows: the imports, their work and history.
        format!("DELETE FROM private.guided_ingest_intents WHERE (target_item_id IN {ITEMS} AND import_id NOT IN (SELECT value FROM json_each(:kept_imports))) OR import_id IN (SELECT value FROM json_each(:imports))"),
        "DELETE FROM private.imports WHERE id IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.item_import_generations WHERE import_id IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.import_cleanup WHERE import_id IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.inbox_cleanup WHERE import_id IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.intake_members WHERE import_id IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.provisional_processing_observations WHERE import_id IN (SELECT value FROM json_each(:imports)) OR job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.scan_requests WHERE job_id IN (SELECT value FROM json_each(:jobs)) OR owner IN (SELECT value FROM json_each(:imports))".into(),
        "DELETE FROM private.scan_admissions WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.preparation_members WHERE batch_id IN (SELECT value FROM json_each(:jobs)) OR job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.derivative_direct_requests WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.game_direct_members WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.processing_jobs WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        // A staged import folder in `archive/.staging` is handed to the
        // retired list, which removes it, rather than forgotten.
        "INSERT OR IGNORE INTO private.retired_capture_stages(directory) SELECT directory FROM private.import_publication_stages WHERE job_id IN (SELECT value FROM json_each(:jobs)) AND directory IS NOT NULL".into(),
        "DELETE FROM private.import_publication_stages WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.item_job_generations WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.digital_checkpoints WHERE job_id IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.digital_children WHERE parent IN (SELECT value FROM json_each(:jobs)) OR child IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.digital_waits WHERE parent IN (SELECT value FROM json_each(:jobs)) OR child IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.acquisition_links WHERE owner_job IN (SELECT value FROM json_each(:jobs))".into(),
        "DELETE FROM private.acquisition_waits WHERE owner_job IN (SELECT value FROM json_each(:jobs))".into(),
        format!("DELETE FROM private.snapshot_bindings WHERE item_id IN {ITEMS} OR job_id IN (SELECT value FROM json_each(:jobs))"),
        "DELETE FROM private.work_history WHERE target IN (SELECT 'import:'||value FROM json_each(:imports) UNION SELECT 'job:'||value FROM json_each(:jobs))".into(),
        "DELETE FROM private.jobs WHERE id IN (SELECT value FROM json_each(:jobs))".into(),
        format!("DELETE FROM private.activity WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM private.bulk_library_members WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM private.game_scan_members WHERE item_id IN {ITEMS}"),
        format!("DELETE FROM private.library_dirty WHERE item_id IN {ITEMS}"),
        "DELETE FROM private.library_dirty_captures WHERE capture_id IN (SELECT value FROM json_each(:captures))".into(),
    ]
}

/// Delete the catalog and private rows in one transaction, then mark the
/// catalog checkpoint current again if it was current before, so the next
/// start can reuse it.
fn unlist(db: &mut Connection, archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
    let archive_name = archive
        .canonicalize()
        .map_err(storage)?
        .to_string_lossy()
        .into_owned();
    let was_current = index_checkpoint::current(db, &archive_name)?;
    let tx = db.transaction().map_err(storage)?;
    delete_entry_rows(&tx, plan, &[])?;
    if plan.edit.is_some() {
        // The surviving entry's track list and summaries no longer include
        // the deleted files.
        music_search::refresh(&tx, plan.item_id)?;
        tx.execute(
            "INSERT OR IGNORE INTO private.library_dirty(item_id) VALUES(?)",
            [plan.item_id.to_string()],
        )
        .map_err(storage)?;
    }
    for record in &plan.groups {
        let path = archive.join(record);
        if path.try_exists().map_err(storage)? {
            tx.execute(
                "UPDATE archive_index_files SET stamp=? WHERE path=?",
                params![index_checkpoint::stamp(&path)?, record],
            )
            .map_err(storage)?;
        } else {
            tx.execute("DELETE FROM archive_index_files WHERE path=?", [record])
                .map_err(storage)?;
        }
    }
    // Kept after the deletion's own row goes, so a retry can still check
    // access and look for leftovers.
    let saved_plan = json(plan)?;
    for item in &plan.items {
        tx.execute(
            "INSERT OR IGNORE INTO private.purged_items(item_id,collection_id,purged_at,requested_by,plan)
             VALUES(?,?,?,?,?)",
            params![
                item,
                plan.collection_id.to_string(),
                Utc::now().timestamp(),
                plan.requested_by.map(|user| user.to_string()),
                saved_plan
            ],
        )
        .map_err(storage)?;
    }
    if plan.edit.is_some() {
        for capture in &plan.captures {
            tx.execute(
                "INSERT OR IGNORE INTO private.purged_captures(capture_id,item_id,collection_id,purged_at,requested_by,plan)
                 VALUES(?,?,?,?,?,?)",
                params![
                    capture,
                    plan.item_id.to_string(),
                    plan.collection_id.to_string(),
                    Utc::now().timestamp(),
                    plan.requested_by.map(|user| user.to_string()),
                    saved_plan
                ],
            )
            .map_err(storage)?;
        }
    }
    // The point of no return, in the same transaction as the rows. An older
    // release's plan has no row yet, so it is written here.
    tx.execute(
        "INSERT INTO private.item_purge_runs(item_id,collection_id,phase,plan,updated_at) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(item_id) DO UPDATE SET phase=excluded.phase,updated_at=excluded.updated_at",
        params![
            plan.item_id.to_string(),
            plan.collection_id.to_string(),
            Phase::RowsDeleted.name(),
            saved_plan,
            Utc::now().timestamp()
        ],
    )
    .map_err(storage)?;
    index_checkpoint::reseal_if_current(&tx, &archive_name, was_current)?;
    tx.commit().map_err(storage)
}

/// Delete the rows naming what the plan lists, and the catalog's record of
/// the files under its folders. Every statement deletes by id, so running
/// it again finds nothing more to delete.
fn delete_entry_rows(tx: &Connection, plan: &ItemPurgePlan, kept_imports: &[String]) -> Result<()> {
    let values = [
        (":kept_imports", json(&kept_imports)?),
        (":items", json(&plan.items)?),
        (":captures", json(&plan.captures)?),
        (":assets", json(&plan.assets)?),
        (":evidence", json(&plan.evidence)?),
        (":recipes", json(&plan.recipes)?),
        (":processing", json(&plan.processing)?),
        (":groups", json(&plan.processing_groups)?),
        (":imports", json(&plan.imports)?),
        (":jobs", json(&plan.jobs)?),
        (":roots", {
            let mut roots = plan.items.clone();
            roots.extend(plan.captures.iter().cloned());
            roots.extend(plan.assets.iter().cloned());
            json(&roots)?
        }),
    ];
    let run = |sql: &str| -> Result<()> {
        // Bind only the names this statement uses; SQLite rejects the rest.
        let bound = values
            .iter()
            .filter(|(name, _)| sql.contains(name))
            .map(|(name, value)| (*name, value as &dyn rusqlite::ToSql))
            .collect::<Vec<_>>();
        tx.execute(sql, bound.as_slice()).map_err(storage)?;
        Ok(())
    };
    for sql in entry_row_statements() {
        run(&sql)?;
    }
    for folder in &plan.folders {
        tx.execute(
            "DELETE FROM archive_index_files WHERE path=?2 OR path LIKE ?1||'/%' ESCAPE '\\'",
            [
                folder
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_"),
                folder.clone(),
            ],
        )
        .map_err(storage)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
            let record_relative =
                format!("{collection_path}/publication-groups/{transaction}.json");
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
        for point in &BOUNDARIES[..7] {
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
        for point in BOUNDARIES {
            if matches!(*point, "entry.retire") {
                // This entry is in no combine.
                continue;
            }
            for mode in [faults::Mode::Fail, faults::Mode::Crash] {
                kept_fault_case(point, mode);
            }
        }
    }

    #[test]
    fn a_deletion_that_cannot_be_undone_yet_does_not_stop_a_rebuild() {
        let pair = combined_pair();
        let store = pair.open();
        // Folders moved aside but the combine record not yet retired, and
        // moving back fails too: the record names a file that isn't there.
        faults::arm(&[
            ("entry.retire", 1, faults::Mode::Fail),
            ("entry.move_back", 1, faults::Mode::Fail),
        ]);
        assert!(pair.purge(&store).is_err());
        faults::disarm();
        assert_eq!(saved_run(&pair.state, pair.right).as_deref(), Some("moved"));
        store.reindex().unwrap();
        assert!(Catalog::item(&store, pair.left).is_ok());
        drop(store);
        // A start with a stale catalog leaves it out too rather than failing.
        index_checkpoint::open_catalog(&pair.state)
            .unwrap()
            .execute("UPDATE catalog_checkpoint SET format=format-1", [])
            .unwrap();
        faults::arm(&[("entry.move_back", 1, faults::Mode::Fail)]);
        let store = pair.open();
        faults::disarm();
        assert!(Catalog::item(&store, pair.left).is_ok());
        drop(store);
        // The next start undoes it and rebuilds, so Right is whole again.
        let store = pair.open();
        assert!(!store.catalog_reused_at_startup());
        assert!(pair.whole(&store));
        pair.clean();
    }

    #[test]
    fn an_export_settles_a_stuck_deletion_first() {
        let pair = combined_pair();
        let store = pair.open();
        faults::arm(&[
            ("entry.unlist", 1, faults::Mode::Fail),
            ("entry.move_back", 1, faults::Mode::Fail),
        ]);
        assert!(pair.purge(&store).is_err());
        faults::disarm();
        assert!(pair.archive.join(TRASH).exists());
        let export = pair._root.path().join("export");
        store.export_archive(&export).unwrap();
        assert!(pair.whole(&store));
        pair.clean();
        assert!(stored(&export, b"Right"));
    }

    #[test]
    fn a_damaged_saved_deletion_from_an_older_release_does_not_stop_the_server() {
        let pair = combined_pair();
        let journals = pair.state.join(JOURNALS);
        fs::create_dir_all(&journals).unwrap();
        fs::write(journals.join(format!("{}.json", pair.right)), b"{ not json").unwrap();
        let store = pair.open();
        assert!(pair.whole(&store));
        assert!(journals.join(format!("{}.json", pair.right)).exists());
    }

    /// Leave the state an older release left when a deletion of Right
    /// stopped part way: Right's revision is a member of the combine too, as
    /// a real combine's is; the record was retired first with no copy kept;
    /// `moved` folders were then moved aside; and the plan file was saved.
    fn older_release_stopped(pair: &Pair, moved: usize) -> PathBuf {
        let store = pair.open();
        let right = Catalog::item(&store, pair.right).unwrap();
        let marker = latest_revision(&pair.archive, &store, pair.right).join("group.json");
        let mut record: serde_json::Value = serde_json::from_slice(&pair.original).unwrap();
        fs::write(
            &marker,
            serde_json::to_vec(&serde_json::json!({
                "manifest": relative(&pair.archive, &pair.record).unwrap(),
                "transaction_id": record["transaction_id"],
            }))
            .unwrap(),
        )
        .unwrap();
        record["members"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "path": relative(&pair.archive, &marker).unwrap(),
                "sha256": Digest::sha256(&fs::read(&marker).unwrap()).hex,
            }));
        fs::write(&pair.record, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
        let plan = whole_entry_plan(&store, &right);
        drop(store);
        assert_eq!(plan.groups.len(), 1);
        retire_combine_record(&pair.archive, &plan.groups[0], &plan.folders).unwrap();
        let trash = pair.archive.join(TRASH).join(pair.right.to_string());
        for (index, folder) in plan.folders.iter().enumerate().take(moved) {
            fs::create_dir_all(&trash).unwrap();
            fs::rename(pair.archive.join(folder), trash.join(index.to_string())).unwrap();
        }
        let journals = pair.state.join(JOURNALS);
        fs::create_dir_all(&journals).unwrap();
        let file = journals.join(format!("{}.json", pair.right));
        let mut saved = serde_json::to_value(&plan).unwrap();
        saved["files_done"] = false.into();
        fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
        file
    }

    #[test]
    fn an_older_release_s_unfinished_deletion_is_finished_not_undone() {
        for moved in [0, 1] {
            let pair = combined_pair();
            let file = older_release_stopped(&pair, moved);
            let store = pair.open();
            pair.gone(&store);
            pair.clean();
            assert!(!file.exists());
            store.reindex().unwrap();
            pair.gone(&store);
        }
    }

    #[test]
    fn an_older_release_s_deletion_that_cannot_finish_yet_does_not_stop_the_server() {
        let pair = combined_pair();
        let file = older_release_stopped(&pair, 0);
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let store = pair.open();
        assert!(faults::disarm().contains(&"entry.move"));
        // Left as it was, and a rebuild leaves it out rather than failing.
        assert!(file.exists());
        store.reindex().unwrap();
        assert!(Catalog::item(&store, pair.left).is_ok());
        // An export would carry Right's member marker without its record, so
        // it tries to finish the plan first and refuses while it can't.
        let export = pair._root.path().join("export");
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let refused = store.export_archive(&export);
        faults::disarm();
        assert!(
            matches!(&refused, Err(Error::Unavailable(message)) if message.contains(&pair.right.to_string())),
            "{refused:?}"
        );
        assert!(file.exists());
        // Once it can, the export finishes it and the archive opens.
        store.export_archive(&export).unwrap();
        pair.gone(&store);
        pair.clean();
        assert!(!file.exists());
        drop(store);
        let state = pair._root.path().join("export-state");
        Store::enroll_archive(export.join("archive"), &state, None).unwrap();
        let exported = Store::open(export.join("archive"), &state).unwrap();
        assert!(Catalog::item(&exported, pair.left).is_ok());
        drop(exported);
        let store = pair.open();
        pair.gone(&store);
    }

    /// An older release's plan that couldn't finish at startup still waits
    /// to delete the entry. Restoring the entry meanwhile is refused, so the
    /// plan never deletes an entry the person restored and kept editing.
    /// An older release's plan file for Right, saved before it changed
    /// anything in the archive, so the catalog is reused at the next start.
    fn older_release_plan_only(pair: &Pair) -> PathBuf {
        let store = pair.open();
        let right = Catalog::item(&store, pair.right).unwrap();
        let plan = whole_entry_plan(&store, &right);
        drop(store);
        let journals = pair.state.join(JOURNALS);
        fs::create_dir_all(&journals).unwrap();
        let file = journals.join(format!("{}.json", pair.right));
        let mut saved = serde_json::to_value(&plan).unwrap();
        saved["files_done"] = false.into();
        fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
        file
    }

    #[test]
    fn restoring_is_refused_while_an_older_release_s_deletion_waits() {
        let pair = combined_pair();
        let file = older_release_plan_only(&pair);
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let store = pair.open();
        faults::disarm();
        assert!(file.exists());
        let right = Catalog::item(&store, pair.right).unwrap();
        assert!(right.deleted);
        let restored = store.change_item_removed(pair.right, right.revision, false);
        assert!(
            matches!(&restored, Err(Error::Unavailable(_))),
            "{restored:?}"
        );
        assert!(Catalog::item(&store, pair.right).unwrap().deleted);
        drop(store);
        // The next start finishes what the older release promised.
        let store = pair.open();
        pair.gone(&store);
        pair.clean();
    }

    /// A new deletion of an entry an older release's plan still names
    /// finishes that plan first, and refuses while it can't, so the two
    /// never share the entry's moved-aside folders.
    #[test]
    fn a_new_deletion_finishes_an_older_release_s_waiting_plan_first() {
        let pair = combined_pair();
        let file = older_release_plan_only(&pair);
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let store = pair.open();
        faults::disarm();
        assert!(file.exists());
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let refused = pair.purge(&store);
        faults::disarm();
        assert!(
            matches!(&refused, Err(Error::Unavailable(_))),
            "{refused:?}"
        );
        assert!(file.exists());
        assert!(pair.whole(&store));
        let right = Catalog::item(&store, pair.right).unwrap();
        let finished = store.purge_removed_item(right.id, right.revision, pair.owner.user_id);
        assert!(finished.is_ok(), "{finished:?}");
        assert!(!file.exists());
        pair.gone(&store);
        pair.clean();
    }

    /// Deleting a collection drops an older release's waiting plans in it
    /// too, so they aren't retried forever and don't block exports.
    #[test]
    fn deleting_a_collection_forgets_an_older_release_s_waiting_plans_in_it() {
        let pair = combined_pair();
        let file = older_release_stopped(&pair, 0);
        faults::arm(&[("entry.move", 1, faults::Mode::Fail)]);
        let store = pair.open();
        faults::disarm();
        assert!(file.exists());
        let db = lock(&store.db).unwrap();
        forget_runs_in_collection(&db, &store.archive, &store.state, pair.collection).unwrap();
        drop(db);
        assert!(!file.exists());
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
}
