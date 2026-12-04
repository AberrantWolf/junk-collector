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

mod execute;
mod sweep;
#[cfg(test)]
mod tests;

pub(super) use execute::*;

use super::*;
use collector_app::{EntryDeletionAccess, ItemPurgeResult};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

/// Where older releases kept each deletion's plan as a file.
pub(super) const JOURNALS: &str = "item-purges";
pub(super) const TRASH: &str = ".purge";
pub(super) const RETIRED: &str =
    "An entry in this combine was permanently deleted, so it can't be undone.";
pub(super) const LEGACY: &str = "These files are stored in a way Collector does not recognise, so they were left alone. Nothing was deleted.";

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
pub(super) enum Phase {
    Planned,
    Moved,
    RowsDeleted,
    FilesRemoved,
}

impl Phase {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Moved => "moved",
            Self::RowsDeleted => "rows_deleted",
            Self::FilesRemoved => "files_removed",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            "planned" => Self::Planned,
            "moved" => Self::Moved,
            "rows_deleted" => Self::RowsDeleted,
            "files_removed" => Self::FilesRemoved,
            other => return Err(Error::Storage(format!("unknown deletion phase {other}"))),
        })
    }

    /// Before the point of no return: nothing is deleted yet.
    pub(super) fn undoable(self) -> bool {
        matches!(self, Self::Planned | Self::Moved)
    }
}

pub(super) struct Run {
    pub(super) plan: ItemPurgePlan,
    pub(super) phase: Phase,
    /// A rebuild left this deletion's folders out while it couldn't be
    /// undone, so the catalog needs rebuilding once it is.
    pub(super) hidden: bool,
}

/// The saved deletions, or the one of this entry.
pub(super) fn runs(db: &Connection, item: Option<ItemId>) -> Result<Vec<Run>> {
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

pub(super) fn set_phase(db: &Connection, item: ItemId, phase: Phase) -> Result<()> {
    db.execute(
        "UPDATE private.item_purge_runs SET phase=?2,updated_at=?3 WHERE item_id=?1",
        params![item.to_string(), phase.name(), Utc::now().timestamp()],
    )
    .map_err(storage)?;
    Ok(())
}

pub(super) fn record_failure(db: &Connection, item: ItemId, error: &Error) {
    if let Err(write) = db.execute(
        "UPDATE private.item_purge_runs SET failure=?2,updated_at=?3 WHERE item_id=?1",
        params![item.to_string(), error.to_string(), Utc::now().timestamp()],
    ) {
        tracing::warn!(%item, %write, "could not note why a permanent deletion stopped");
    }
}

/// Undo a deletion that hasn't passed the point of no return: move back what
/// it moved aside, restore its combine records and forget it. `with_db` lets
/// runtime callers acquire the SQLite writer only for the final row delete.
pub(super) fn undo_with_db(
    mut with_db: impl FnMut(&dyn Fn(&Connection) -> Result<()>) -> Result<()>,
    archive: &Path,
    plan: &ItemPurgePlan,
) -> Result<()> {
    roll_back(archive, plan)?;
    faults::point("entry.forget")?;
    let id = plan.item_id.to_string();
    with_db(&|db| {
        db.execute(
            "DELETE FROM private.item_purge_runs WHERE item_id=? AND phase IN ('planned','moved')",
            [&id],
        )
        .map_err(storage)?;
        Ok(())
    })
}

pub(super) fn undo(db: &Connection, archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
    undo_with_db(|run| run(db), archive, plan)
}

pub(super) fn roll_back(archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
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

pub(super) fn partial_path(path: &Path) -> PathBuf {
    path.with_extension("json.partial")
}

/// Write a file whole or not at all. A failure leaves no temporary file; a
/// crash can, and the next write of the same file replaces it.
pub(super) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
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

pub(super) fn remove_empty_trash_root(archive: &Path) -> Result<()> {
    let root = archive.join(TRASH);
    if root.try_exists().map_err(storage)? && fs::read_dir(&root).map_err(storage)?.next().is_none()
    {
        fs::remove_dir(&root).map_err(storage)?;
        sync_directory(archive)?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct KeptEntryEdit {
    pub(super) captures: Vec<CaptureId>,
    pub(super) specimens: Vec<SpecimenId>,
}

/// What a deletion covers.
pub(super) struct Scope {
    /// Entries deleted entirely.
    pub(super) items: Vec<Item>,
    pub(super) captures: BTreeSet<String>,
    pub(super) specimens: BTreeSet<String>,
    pub(super) components: BTreeSet<String>,
    /// The entry that stays, when only some originals go.
    pub(super) kept: Option<ItemId>,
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
pub(super) fn finished_file_deletions(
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
pub(super) fn purged_record(db: &Connection, id: ItemId) -> Result<Option<PurgedRecord>> {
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
pub(super) struct PurgedRecord {
    pub(super) collection_id: CollectionId,
    /// Absent for deletions finished before it was recorded.
    pub(super) requested_by: Option<UserId>,
    /// Absent for deletions finished before it was recorded, or unreadable.
    pub(super) plan: Option<ItemPurgePlan>,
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
pub(super) fn old_plans(state: &Path) -> Result<Vec<(PathBuf, ItemPurgePlan, bool)>> {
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
pub(super) fn old_plan_naming(
    state: &Path,
    id: ItemId,
) -> Result<Option<(PathBuf, ItemPurgePlan)>> {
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
pub(super) fn convert_journals(
    db: &mut Connection,
    archive: &Path,
    state: &Path,
) -> Result<Vec<String>> {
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

pub(crate) use execute::retired_combine;
