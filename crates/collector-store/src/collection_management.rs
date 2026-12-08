//! Renaming and permanently deleting whole collections.
//!
//! A rename publishes a `collection_names/<collection>/revisions/<n>` record
//! beside the creation manifest. The manifest and the collection's folder name
//! keep the name the collection was created with; the folder name is only a
//! readable hint, and ids, not paths, identify everything.
//!
//! A deletion runs in two steps.
//!
//! Step one is a single SQLite transaction under the archive writer. It asks
//! the application's policy whether the caller, with their current role, may
//! delete the collection as confirmed, deletes every catalog and private row
//! the collection owns, records the deleted ids so they are never published
//! again, writes a security audit entry and saves the plan in
//! `private.collection_purges`. The request is answered when it commits.
//!
//! Step two is background work: it moves the collection's folder (and the
//! migration markers of its entries) into `archive/.purge/collection-<id>`
//! under the archive writer, then deletes that folder file by file with no
//! lock held, removes the collection's scratch folders and forgets the plan.
//! A failure leaves the plan for the next attempt.
//!
//! Until step two is done the collection stays invisible: a catalog rebuild
//! skips the folder of every deleted collection, and startup repeats step one
//! for every saved plan (the catalog and private databases can commit
//! separately after a crash) before it checks the catalog. If only the
//! catalog part of step one reached the disk, the next start finds the folder
//! still listed nowhere and rebuilds the catalog from it, so the collection
//! comes back whole.
use super::*;
use collector_app::{
    CollectionAccess, CollectionActivity, CollectionDeletionCounts, CollectionDeletionPolicy,
    CollectionDeletionResult, CollectionFacts, CollectionManagementPort, CollectionRemoval,
    CollectionWork, CollectionWorkKind, PurgedCollection,
};
use std::collections::{BTreeMap, BTreeSet};

const TRASH: &str = ".purge";
const NAMES: &str = "collection_names";

/// The collection a job belongs to: its own column, its request, or its
/// entry. `j` is the alias of the job row.
fn job_collection(j: &str) -> String {
    format!(
        "coalesce({j}.collection_id, json_extract({j}.request,'$.collection_id'),
         (SELECT collection_id FROM items WHERE id={j}.item_id))"
    )
}
const ACTIVE: &str = "('queued','running','cancel_requested')";

/// Queued or running work that is listed on its own: not an open import's
/// step (the import is listed), not a several-folder import or a batch over
/// many entries (listed apart), and not a step of a running parent job in the
/// same collection (counted under the parent).
fn active_task() -> String {
    let parent = job_collection("p");
    let own = job_collection("j");
    format!(
        "j.state IN {ACTIVE}
         AND j.kind NOT IN ('bulk_intake','bulk_library')
         AND NOT EXISTS(SELECT 1 FROM private.imports oi WHERE oi.id=json_extract(j.request,'$.import_id')
                        AND oi.phase NOT IN ('published','cancelled'))
         AND NOT EXISTS(SELECT 1 FROM private.jobs p WHERE p.state IN {ACTIVE} AND {parent}={own} AND p.id IN (
               SELECT batch_id FROM private.preparation_members WHERE job_id=j.id
               UNION SELECT parent FROM private.digital_children WHERE child=j.id
               UNION SELECT parent FROM private.game_scan_members WHERE job_id=j.id))
         AND NOT EXISTS(SELECT 1 FROM private.bulk_library_members m JOIN private.bulk_library b ON b.id=m.batch_id
                        WHERE m.job_id=j.id AND b.state IN ('accepted','cancelling'))"
    )
}

/// Running steps of a parent job.
const CHILDREN: &str = "(SELECT count(*) FROM private.jobs c WHERE c.state IN ('queued','running','cancel_requested') AND c.id IN (
    SELECT job_id FROM private.preparation_members WHERE batch_id=j.id
    UNION SELECT child FROM private.digital_children WHERE parent=j.id
    UNION SELECT job_id FROM private.game_scan_members WHERE parent=j.id))";
/// A check whose result another import or request also waits for. Cancelling
/// it here only withdraws one request; it keeps running for the others.
const SHARED_SCAN: &str = "(EXISTS(SELECT 1 FROM private.scan_admissions a WHERE a.job_id=j.id)
    AND EXISTS(SELECT 1 FROM private.scan_requests r WHERE r.job_id=j.id
               AND NOT (r.kind='direct' AND r.owner=j.user_id)))";
const OPEN_IMPORT: &str = "phase NOT IN ('published','cancelled')";

/// An import that a running import of several folders admitted is counted
/// under that folder import, not listed on its own. `i` is the alias of the
/// import row.
fn outside_running_intake(i: &str) -> String {
    format!(
        "NOT EXISTS(SELECT 1 FROM private.intake_members im JOIN private.intake_sessions s ON s.id=im.intake_id
                    WHERE im.import_id={i}.id AND s.state IN ('accepted','cancelling'))"
    )
}
const RUNNING_INTAKE: &str = "state IN ('accepted','cancelling')";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CollectionPurgePlan {
    collection_id: CollectionId,
    name: String,
    /// The collection's folder, relative to the archive root.
    folder: String,
    /// Migration markers of its entries, relative to the archive root.
    markers: Vec<String>,
    entries: u64,
}

/// What `private.purged_collections` keeps about a deleted collection.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct PurgedRecord {
    deleted_entries: u64,
    owners: Vec<UserId>,
}

pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.purged_collections(collection_id TEXT PRIMARY KEY, name TEXT NOT NULL, purged_at INTEGER NOT NULL, record TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS private.collection_purge_imports(collection_id TEXT NOT NULL, import_id TEXT NOT NULL, PRIMARY KEY(collection_id,import_id));
         CREATE TABLE IF NOT EXISTS private.collection_purges(collection_id TEXT PRIMARY KEY, record TEXT NOT NULL,
           failure TEXT, failed_at INTEGER, last_tried_at INTEGER, attempts INTEGER NOT NULL DEFAULT 0, next_attempt_at INTEGER);",
    )
    .map_err(storage)
}

/// Forgetting a collection's job history looks these up by job, a page at a
/// time. Runs once every private table exists.
pub(crate) fn install_indexes(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS private.work_history_by_target ON work_history(target);
         CREATE INDEX IF NOT EXISTS private.game_scan_members_by_item ON game_scan_members(item_id);
         CREATE INDEX IF NOT EXISTS private.game_scan_members_by_job ON game_scan_members(job_id);
         CREATE INDEX IF NOT EXISTS private.provisional_observations_by_import ON provisional_processing_observations(import_id);
         CREATE INDEX IF NOT EXISTS private.provisional_observations_by_job ON provisional_processing_observations(job_id);
         CREATE INDEX IF NOT EXISTS private.digital_waits_by_parent ON digital_waits(parent);
         CREATE INDEX IF NOT EXISTS private.digital_waits_by_child ON digital_waits(child);
         CREATE INDEX IF NOT EXISTS private.acquisition_waits_by_owner ON acquisition_waits(owner_job);
         CREATE INDEX IF NOT EXISTS private.game_direct_members_by_job ON game_direct_members(job_id);",
    )
    .map_err(storage)
}

/// The messages admission guards raise; [`storage`] turns them into plain
/// refusals.
pub(crate) const DELETED_COLLECTION: &str = "collector: collection was deleted";
pub(crate) const MISSING_COLLECTION: &str = "collector: collection does not exist";

/// Refuse new work, grants and suggestions for a collection that no longer
/// exists, or never did, inside the transaction that would add them. A
/// request admitted just before a deletion committed can then never leave
/// rows for a collection that is gone. These are triggers of the write
/// connection, so they can look across the catalog and private databases.
pub(crate) fn install_admission_guards(db: &Connection) -> Result<()> {
    let mut sql = String::new();
    for (table, collection, applies) in [
        ("imports", "NEW.collection_id", "1"),
        ("intake_sessions", "NEW.collection_id", "1"),
        ("intake_discoveries", "NEW.collection_id", "1"),
        ("bulk_library_members", "NEW.collection_id", "1"),
        ("purchase_suggestions", "NEW.collection_id", "1"),
        ("grants", "NEW.collection_id", "1"),
        ("active_game_catalogs", "NEW.collection_id", "1"),
        ("active_catalog_snapshots", "NEW.collection_id", "1"),
        ("jobs", "NEW.collection_id", "NEW.collection_id IS NOT NULL"),
        (
            "mail_connections",
            "json_extract(NEW.record,'$.collection_id')",
            "1",
        ),
    ] {
        let deleted =
            format!("{collection} IN (SELECT collection_id FROM private.purged_collections)");
        let absent =
            format!("NOT EXISTS(SELECT 1 FROM main.collections c WHERE c.id={collection})");
        sql.push_str(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS admit_{table}_deleted BEFORE INSERT ON private.{table}
             WHEN {applies} AND {deleted} BEGIN SELECT RAISE(ABORT,'{DELETED_COLLECTION}'); END;
             CREATE TEMP TRIGGER IF NOT EXISTS admit_{table}_missing BEFORE INSERT ON private.{table}
             WHEN {applies} AND {absent} AND NOT {deleted} BEGIN SELECT RAISE(ABORT,'{MISSING_COLLECTION}'); END;"
        ));
    }
    db.execute_batch(&sql).map_err(storage)
}

impl TypedArchiveEntity for CollectionNameRevision {
    const KIND: &'static str = "collection_name";
    fn archive_id(&self) -> String {
        self.collection_id.to_string()
    }
    fn archive_collection(&self) -> CollectionId {
        self.collection_id
    }
    fn archive_revision(&self) -> Revision {
        self.revision
    }
}

/// Apply the latest rename, if any, to a collection read from its creation
/// manifest and binding revision.
pub(crate) fn apply_latest_name(dir: &Path, collection: &mut Collection) -> Result<()> {
    let mut names = read_latest_records::<CollectionNameRevision>(&dir.join(NAMES), collection.id)?;
    if names.len() > 1 {
        return Err(Error::Storage(
            "collection has ambiguous name records".into(),
        ));
    }
    if let Some(name) = names.pop() {
        name.validate()?;
        if name.revision <= collection.revision {
            return Err(Error::Storage(
                "collection name revision does not follow its creation manifest".into(),
            ));
        }
        collection.revision = name.revision;
        collection.name = name.name;
    }
    Ok(())
}

/// Ids of collections deleted for good. Their folders may still exist while
/// step two is pending; a rebuild must never read them.
pub(crate) fn purged_ids(db: &Connection) -> Result<BTreeSet<String>> {
    let mut statement = db
        .prepare("SELECT collection_id FROM private.purged_collections")
        .map_err(storage)?;
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<_, _>>()
        .map_err(storage)
}

/// Whether a folder under `collections/` belongs to a deleted collection.
/// The id in its `collection.toml` decides, not the folder's name.
pub(crate) fn is_purged_folder(folder: &Path, purged: &BTreeSet<String>) -> bool {
    #[derive(Deserialize)]
    struct Manifest {
        id: String,
    }
    if purged.is_empty() {
        return false;
    }
    fs::read_to_string(folder.join("collection.toml"))
        .ok()
        .and_then(|text| toml::from_str::<Manifest>(&text).ok())
        .is_some_and(|manifest| purged.contains(&manifest.id))
}

fn facts(db: &Connection, only: Option<CollectionId>, limit: u32) -> Result<Vec<CollectionFacts>> {
    let mut statement = db
        .prepare(
            "SELECT c.record,
              (SELECT count(*) FROM items i WHERE i.collection_id=c.id AND i.deleted=0),
              (SELECT count(*) FROM items i WHERE i.collection_id=c.id AND i.deleted=1
                 AND json_extract(i.record,'$.lifecycle.merged_into') IS NULL),
              (SELECT count(*) FROM collection_lists l WHERE l.collection_id=c.id AND l.deleted=0),
              (SELECT count(*) FROM private.grants g WHERE g.collection_id=c.id)
             FROM collections c WHERE (?1 IS NULL OR c.id=?1) ORDER BY c.id LIMIT ?2",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map(
            params![only.map(|id| id.to_string()), i64::from(limit)],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .map_err(storage)?;
    rows.map(|row| {
        let (record, entries, removed, lists, members) = row.map_err(storage)?;
        Ok(CollectionFacts {
            collection: serde_json::from_str(&record).map_err(storage)?,
            entry_count: entries as u64,
            removed_entry_count: removed as u64,
            list_count: lists as u64,
            member_count: members as u64,
        })
    })
    .collect()
}

fn one_fact(db: &Connection, id: CollectionId) -> Result<CollectionFacts> {
    facts(db, Some(id), 1)?.pop().ok_or(Error::NotFound)
}

/// Unfinished work by collection. With `only`, just that collection.
fn activity(
    db: &Connection,
    only: Option<CollectionId>,
) -> Result<BTreeMap<CollectionId, CollectionActivity>> {
    let only = only.map(|id| id.to_string());
    let mut result = BTreeMap::<CollectionId, CollectionActivity>::new();
    type Count = fn(&mut CollectionActivity, u64);
    let queries: [(&str, Count); 4] = [
        (
            &format!("SELECT collection_id,count(*) FROM private.imports WHERE {OPEN_IMPORT} AND {} AND (?1 IS NULL OR collection_id=?1) GROUP BY collection_id", outside_running_intake("imports")),
            |a, n| a.open_imports = n,
        ),
        (
            &format!("SELECT collection_id,count(*) FROM private.intake_sessions WHERE {RUNNING_INTAKE} AND (?1 IS NULL OR collection_id=?1) GROUP BY collection_id"),
            |a, n| a.folder_imports = n,
        ),
        (
            "SELECT m.collection_id,count(DISTINCT b.id) FROM private.bulk_library b JOIN private.bulk_library_members m ON m.batch_id=b.id
             WHERE b.state IN ('accepted','cancelling') AND (?1 IS NULL OR m.collection_id=?1) GROUP BY m.collection_id",
            |a, n| a.batches = n,
        ),
        (
            &format!("SELECT {} AS owner,count(*) FROM private.jobs j WHERE {}
                      AND owner IS NOT NULL AND (?1 IS NULL OR owner=?1) GROUP BY owner",
                      job_collection("j"), active_task()),
            |a, n| a.tasks = n,
        ),
    ];
    for (sql, set) in queries {
        let mut statement = db.prepare(sql).map_err(storage)?;
        let rows = statement
            .query_map([&only], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(storage)?;
        for row in rows {
            let (collection, count) = row.map_err(storage)?;
            let collection = collection.parse().map_err(storage)?;
            set(result.entry(collection).or_default(), count as u64);
        }
    }
    Ok(result)
}

fn timestamp(seconds: i64) -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp(seconds, 0).unwrap_or_default()
}

fn work(db: &Connection, id: CollectionId) -> Result<Vec<CollectionWork>> {
    let id = id.to_string();
    let mut work = Vec::new();
    struct Row {
        id: String,
        detail: String,
        title: Option<String>,
        user: String,
        name: Option<String>,
        started: i64,
        stopping: bool,
        steps: i64,
        flag: bool,
        via_batch: Option<String>,
        waiting: bool,
    }
    let read = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Row> {
        Ok(Row {
            id: row.get(0)?,
            detail: row.get(1)?,
            title: row.get(2)?,
            user: row.get(3)?,
            name: row.get(4)?,
            started: row.get(5)?,
            stopping: row.get(6)?,
            steps: row.get(7)?,
            flag: row.get(8)?,
            via_batch: row.get(9)?,
            waiting: row.get(10)?,
        })
    };
    // Columns: id, detail, title, who, username, started, stopping, running
    // steps, and a flag (uploaded files for an import, shared for a task).
    for (kind, sql) in [
        (
            CollectionWorkKind::Import,
            format!(
                "SELECT i.id,i.phase,i.package_name,i.user_id,u.username,i.created_at,0,
                        (SELECT count(*) FROM private.jobs j WHERE j.user_id=i.user_id
                           AND json_extract(j.request,'$.import_id')=i.id AND j.state IN ('queued','running','cancel_requested')),
                        i.source_kind='browser',NULL,0
                 FROM private.imports i LEFT JOIN private.users u ON u.id=i.user_id
                 WHERE i.collection_id=?1 AND i.{OPEN_IMPORT} AND {} ORDER BY i.created_at,i.id",
                outside_running_intake("i")
            ),
        ),
        (
            CollectionWorkKind::FolderImport,
            format!(
                "SELECT s.id,s.state,NULL,s.user_id,u.username,coalesce(j.created_at,0),s.state='cancelling',
                        (SELECT count(*) FROM private.intake_members im JOIN private.imports x ON x.id=im.import_id
                         WHERE im.intake_id=s.id AND x.phase NOT IN ('published','cancelled')),0,NULL,0
                 FROM private.intake_sessions s LEFT JOIN private.users u ON u.id=s.user_id
                 LEFT JOIN private.jobs j ON j.id=s.id
                 WHERE s.collection_id=?1 AND s.{RUNNING_INTAKE} ORDER BY s.id"
            ),
        ),
        (
            CollectionWorkKind::Batch,
            "SELECT b.id,coalesce(json_extract(b.record,'$.summary.kind'),''),NULL,b.user_id,u.username,
                    coalesce(j.created_at,0),b.state='cancelling',
                    (SELECT count(*) FROM private.bulk_library_members m WHERE m.batch_id=b.id AND m.state IN ('ready','queued','running')),0,NULL,0
             FROM private.bulk_library b LEFT JOIN private.users u ON u.id=b.user_id
             LEFT JOIN private.jobs j ON j.id=b.id
             WHERE b.state IN ('accepted','cancelling')
               AND EXISTS(SELECT 1 FROM private.bulk_library_members m WHERE m.batch_id=b.id AND m.collection_id=?1)
             ORDER BY b.id"
                .to_owned(),
        ),
        (
            CollectionWorkKind::Task,
            format!(
                "SELECT j.id,j.kind,it.title,j.user_id,u.username,j.created_at,j.state='cancel_requested',
                        {CHILDREN},{SHARED_SCAN},
                        (SELECT b.id||' '||b.user_id FROM private.preparation_members m JOIN private.jobs b ON b.id=m.batch_id
                         WHERE m.job_id=j.id AND b.cancellation_requested=0 AND b.state<>'cancelled' ORDER BY b.id LIMIT 1),
                        j.state='queued'
                 FROM private.jobs j LEFT JOIN private.users u ON u.id=j.user_id
                 LEFT JOIN items it ON it.id=j.item_id
                 WHERE {} AND {}=?1 ORDER BY j.created_at,j.id",
                active_task(),
                job_collection("j")
            ),
        ),
    ] {
        let mut statement = db.prepare(&sql).map_err(storage)?;
        let rows = statement.query_map([&id], read).map_err(storage)?;
        for row in rows {
            let row = row.map_err(storage)?;
            let collections = if kind == CollectionWorkKind::Batch {
                let mut members = db
                    .prepare("SELECT DISTINCT collection_id FROM private.bulk_library_members WHERE batch_id=?")
                    .map_err(storage)?;
                members
                    .query_map([&row.id], |row| row.get::<_, String>(0))
                    .map_err(storage)?
                    .map(|value| value.map_err(storage)?.parse().map_err(storage))
                    .collect::<Result<Vec<_>>>()?
            } else {
                vec![]
            };
            work.push(CollectionWork {
                kind,
                id: row.id,
                detail: row.detail,
                title: row.title,
                started_by: row.user.parse().map_err(storage)?,
                started_by_name: row.name,
                started_at: timestamp(row.started),
                stopping: row.stopping,
                collections,
                steps: row.steps as u64,
                uploaded: kind == CollectionWorkKind::Import && row.flag,
                shared: kind == CollectionWorkKind::Task && row.flag,
                via_batch: row
                    .via_batch
                    .as_deref()
                    .and_then(|value| value.split_once(' '))
                    .map(|(batch, owner)| Ok::<_, Error>((batch.parse().map_err(storage)?, owner.parse().map_err(storage)?)))
                    .transpose()?,
                waiting: kind == CollectionWorkKind::Task && row.waiting,
            });
        }
    }
    Ok(work)
}

fn access(db: &Connection, collection: CollectionId, user: UserId) -> Result<CollectionAccess> {
    let role: Option<i64> = db
        .query_row(
            "SELECT role FROM private.grants WHERE collection_id=? AND user_id=?",
            params![collection.to_string(), user.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let administrator: bool = db
        .query_row(
            "SELECT coalesce((SELECT administrator AND enabled FROM private.users WHERE id=?),0)",
            [user.to_string()],
            |row| row.get(0),
        )
        .map_err(storage)?;
    Ok(CollectionAccess {
        role: match role {
            Some(0) => Some(Role::Viewer),
            Some(1) => Some(Role::Curator),
            Some(2) => Some(Role::Owner),
            _ => None,
        },
        administrator,
    })
}

fn purged(db: &Connection, id: CollectionId) -> Result<Option<PurgedCollection>> {
    let row: Option<(String, String, bool)> = db
        .query_row(
            "SELECT name,record,EXISTS(SELECT 1 FROM private.collection_purges p WHERE p.collection_id=c.collection_id)
             FROM private.purged_collections c WHERE collection_id=?",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((name, record, files_pending)) = row else {
        return Ok(None);
    };
    let record: PurgedRecord = serde_json::from_str(&record).map_err(storage)?;
    Ok(Some(PurgedCollection {
        collection_id: id,
        name,
        deleted_entries: record.deleted_entries,
        owners: record.owners,
        files_pending,
    }))
}

fn strings(db: &Connection, sql: &str, value: &str) -> Result<Vec<String>> {
    let mut statement = db.prepare(sql).map_err(storage)?;
    statement
        .query_map([value], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)
}

/// Saved plans, and the ids (with the reason) of any that can't be read.
/// The collection of an unreadable plan stays hidden, because its id is
/// recorded as deleted; it is shown as being removed with a problem, and
/// exports wait while it exists.
/// The plans that could be read, and (id, reason) for those that couldn't.
type ReadPlans = (Vec<CollectionPurgePlan>, Vec<(String, String)>);

fn read_plans(db: &Connection) -> Result<ReadPlans> {
    let mut statement = db
        .prepare(
            "SELECT collection_id,record FROM private.collection_purges ORDER BY collection_id",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut plans = Vec::new();
    let mut unreadable = Vec::new();
    for (id, record) in rows {
        match serde_json::from_str(&record) {
            Ok(plan) => plans.push(plan),
            Err(error) => unreadable.push((id, error.to_string())),
        }
    }
    Ok((plans, unreadable))
}

fn saved_plans(db: &Connection) -> Result<Vec<CollectionPurgePlan>> {
    Ok(read_plans(db)?.0)
}

/// What a removal failure caused by an unreadable plan says.
pub(crate) const UNREADABLE_PLAN: &str = "its removal plan can't be read";

/// Where a deleted collection's leftover files are, relative to the archive.
fn location(archive: &Path, plan: &CollectionPurgePlan) -> String {
    let trash = format!("{TRASH}/collection-{}", plan.collection_id);
    if archive.join(&trash).is_dir() {
        trash
    } else {
        plan.folder.clone()
    }
}

/// The wait before retrying a removal that failed `attempts` times in a row:
/// doubling from 2 seconds, at most 5 minutes.
fn retry_delay(attempts: u32) -> i64 {
    2_i64.saturating_mul(1 << attempts.min(8)).min(300)
}

/// UUID-shaped words in a stored answer, in lowercase.
fn uuid_words(text: &str) -> impl Iterator<Item = String> + '_ {
    // Words are split at anything that can't be part of an id, so an id
    // inside a longer word ("x<id>") doesn't count.
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| {
            word.len() == 36
                && word
                    .char_indices()
                    .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) == (c == '-'))
        })
        .map(str::to_ascii_lowercase)
}

impl CollectionManagementPort for Store {
    fn collection_facts(&self, limit: u32) -> Result<Vec<CollectionFacts>> {
        facts(&*self.read_db()?, None, limit)
    }

    fn collection_fact(&self, collection: CollectionId) -> Result<CollectionFacts> {
        one_fact(&*self.read_db()?, collection)
    }

    fn all_collections(&self) -> Result<Vec<Collection>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare("SELECT record FROM collections ORDER BY id")
            .map_err(storage)?;
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .map(|record| serde_json::from_str(&record.map_err(storage)?).map_err(storage))
            .collect()
    }

    fn collection_activity(&self) -> Result<BTreeMap<CollectionId, CollectionActivity>> {
        activity(&*self.read_db()?, None)
    }

    fn collection_deletion_counts(
        &self,
        collection: CollectionId,
    ) -> Result<CollectionDeletionCounts> {
        self.read_db()?
            .query_row(
                "SELECT (SELECT count(*) FROM private.imports WHERE collection_id=?1),
                        (SELECT count(*) FROM captures c, json_each(c.record,'$.representations') r
                           WHERE c.collection_id=?1 AND json_extract(r.value,'$.role')<>'preservation_master'),
                        (SELECT count(*) FROM assets WHERE collection_id=?1 AND deleted=0)",
                [collection.to_string()],
                |row| {
                    Ok(CollectionDeletionCounts {
                        import_count: row.get::<_, i64>(0)? as u64,
                        extra_format_count: row.get::<_, i64>(1)? as u64,
                        attachment_count: row.get::<_, i64>(2)? as u64,
                    })
                },
            )
            .map_err(storage)
    }

    fn collection_work(&self, collection: CollectionId) -> Result<Vec<CollectionWork>> {
        work(&*self.read_db()?, collection)
    }

    fn collections_being_removed(&self) -> Result<Vec<CollectionRemoval>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare(
                "SELECT c.collection_id,c.name,c.purged_at,c.record,p.record,p.failure,p.failed_at,p.last_tried_at
                 FROM private.collection_purges p JOIN private.purged_collections c USING(collection_id)
                 ORDER BY c.purged_at,c.collection_id",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (id, name, deleted, record, plan, failure, failed, tried) = row.map_err(storage)?;
            let owners = serde_json::from_str::<PurgedRecord>(&record)
                .map(|record| record.owners)
                .unwrap_or_default();
            Ok(match serde_json::from_str::<CollectionPurgePlan>(&plan) {
                Ok(plan) => CollectionRemoval {
                    collection_id: id.parse().map_err(storage)?,
                    name,
                    deleted_at: timestamp(deleted),
                    owners,
                    location: location(&self.archive, &plan),
                    failure,
                    failed_at: failed.map(timestamp),
                    last_tried_at: tried.map(timestamp),
                },
                Err(error) => CollectionRemoval {
                    collection_id: id.parse().map_err(storage)?,
                    name,
                    deleted_at: timestamp(deleted),
                    owners,
                    location: format!("{TRASH}/collection-{id}"),
                    failure: Some(format!("{UNREADABLE_PLAN}: {error}")),
                    failed_at: Some(timestamp(deleted)),
                    last_tried_at: tried.map(timestamp),
                },
            })
        })
        .collect()
    }

    fn purged_collection(&self, collection: CollectionId) -> Result<Option<PurgedCollection>> {
        purged(&*self.read_db()?, collection)
    }

    fn rename_collection(
        &self,
        expected: Revision,
        revision: CollectionNameRevision,
    ) -> Result<Collection> {
        revision.validate()?;
        let _writer = lock(&self.writer)?;
        self.archive_guard.check()?;
        let (current, path): (String, String) = lock(&self.db)?
            .query_row(
                "SELECT record,path FROM collections WHERE id=?",
                [revision.collection_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        let collection: Collection = serde_json::from_str(&current).map_err(storage)?;
        if collection.revision != expected || expected.0.checked_add(1) != Some(revision.revision.0)
        {
            return Err(Error::Conflict);
        }
        if matches!(collection.binding, CollectionBinding::LegacyUnassigned) {
            return Err(Error::Invalid(collector_app::UNASSIGNED_TYPE.into()));
        }
        let renamed = Collection {
            revision: revision.revision,
            name: revision.name.clone(),
            ..collection.clone()
        };
        let scoped = self.with_command_result(&renamed)?;
        let directory = self.archive.join(&path);
        let transaction = publish_v3_revision(
            &scoped,
            V3RevisionTarget {
                collection: &directory,
                directory_kind: NAMES,
                entity_id: collection.id.to_string(),
                collection_id: collection.id,
                expected,
                revision: revision.revision,
            },
            revision,
            vec![],
        )?;
        {
            let mut db = lock(&self.db)?;
            let tx = db.transaction().map_err(storage)?;
            let updated = tx
                .execute(
                    "UPDATE collections SET record=? WHERE id=? AND record=?",
                    params![
                        serde_json::to_string(&renamed).map_err(storage)?,
                        renamed.id.to_string(),
                        current
                    ],
                )
                .map_err(storage)?;
            if updated != 1 {
                return Err(Error::Conflict);
            }
            self.record_command(&tx, &renamed)?;
            tx.commit().map_err(storage)?;
        }
        finish_v3_publication(self, transaction)?;
        Ok(renamed)
    }

    fn purge_collection(
        &self,
        collection: CollectionId,
        actor: UserId,
        policy: &dyn CollectionDeletionPolicy,
    ) -> Result<CollectionDeletionResult> {
        let _writer = lock(&self.writer)?;
        let _publication_gate = lock(&self.job_publication_gate)?;
        self.archive_guard.check()?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        // A deletion that already committed answers again; its saved plan is
        // never replaced.
        if let Some(done) = purged(&tx, collection)? {
            return Ok(CollectionDeletionResult {
                collection_id: done.collection_id,
                name: done.name,
                deleted_entries: done.deleted_entries,
                files_pending: done.files_pending,
            });
        }
        let facts = one_fact(&tx, collection)?;
        let busy = activity(&tx, Some(collection))?
            .remove(&collection)
            .unwrap_or_default();
        policy.check(&facts, &busy, access(&tx, collection, actor)?)?;
        let plan = self.collection_purge_plan(&tx, &facts)?;
        faults::point("collection.unlist")?;
        unlist(&tx, &self.archive, &plan, Some(actor))?;
        faults::point("collection.commit")?;
        tx.commit().map_err(storage)?;
        Ok(CollectionDeletionResult {
            collection_id: collection,
            name: plan.name,
            deleted_entries: plan.entries,
            files_pending: true,
        })
    }

    fn finish_collection_purges(
        &self,
        stop: &dyn Fn() -> bool,
        ignore_retry_delay: bool,
    ) -> Result<bool> {
        let plans = saved_plans(&*lock(&self.db)?)?;
        let mut remaining = false;
        let now = Utc::now().timestamp();
        for plan in plans {
            if stop() {
                return Ok(true);
            }
            // Each collection waits out its own retry delay, so one failing
            // removal never holds up another.
            let due: bool = lock(&self.db)?
                .query_row(
                    "SELECT coalesce(next_attempt_at,0)<=? FROM private.collection_purges WHERE collection_id=?",
                    params![now, plan.collection_id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?
                .unwrap_or(false);
            if !due && !ignore_retry_delay {
                remaining = true;
                continue;
            }
            match self.remove_collection_files(&plan, stop) {
                Ok(true) => {}
                Ok(false) => remaining = true,
                Err(error) => {
                    remaining = true;
                    self.record_removal_failure(&plan, &error)?;
                }
            }
        }
        // An unreadable plan can't be finished; it stays reported.
        if !read_plans(&*lock(&self.db)?)?.1.is_empty() {
            remaining = true;
        }
        Ok(remaining)
    }
}

impl Store {
    /// Keep the latest failure with the plan, for the Settings page, and log
    /// it only when it differs from the last one, so a lasting problem does
    /// not fill the log.
    fn record_removal_failure(&self, plan: &CollectionPurgePlan, error: &Error) -> Result<()> {
        let message = error.to_string();
        let now = Utc::now().timestamp();
        let db = lock(&self.db)?;
        let (previous, attempts): (Option<String>, u32) = db
            .query_row(
                "SELECT failure,attempts FROM private.collection_purges WHERE collection_id=?",
                [plan.collection_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or((None, 0));
        let changed = previous.as_deref() != Some(message.as_str());
        if changed {
            tracing::warn!(collection = %plan.collection_id, location = %location(&self.archive, plan), %error, "could not yet remove a deleted collection's files; will retry");
        }
        // `failed_at` is when this problem began; `last_tried_at` the latest try.
        db.execute(
            "UPDATE private.collection_purges SET failure=?1,
               failed_at=CASE WHEN ?2 THEN ?3 ELSE coalesce(failed_at,?3) END,
               last_tried_at=?3, attempts=attempts+1, next_attempt_at=?3+?4
             WHERE collection_id=?5",
            params![
                message,
                changed,
                now,
                retry_delay(attempts),
                plan.collection_id.to_string()
            ],
        )
        .map_err(storage)?;
        Ok(())
    }

    /// Remove stored answers to earlier requests that name the deleted
    /// collection or one of its entries, one pass over them in small pages,
    /// holding the write connection only for each page. A retried request is
    /// refused anyway, because the deleted ids are never published again.
    fn forget_stored_answers(
        &self,
        collection: CollectionId,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let mut names = strings(
            &*self.read_db()?,
            "SELECT item_id FROM private.purged_items WHERE collection_id=?1",
            &collection.to_string(),
        )?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
        names.insert(collection.to_string());
        for (table, unfinished) in [
            ("command_receipts", "state='in_progress'"),
            ("command_outcomes", "0"),
        ] {
            let mut after = 0_i64;
            loop {
                if stop() {
                    return Ok(false);
                }
                let page = {
                    let db = self.read_db()?;
                    let mut statement = db
                        .prepare(&format!(
                            "SELECT rowid,coalesce(result,'') FROM private.{table}
                             WHERE rowid>? AND NOT ({unfinished}) ORDER BY rowid LIMIT 500"
                        ))
                        .map_err(storage)?;
                    statement
                        .query_map([after], |row| {
                            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                        })
                        .map_err(storage)?
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .map_err(storage)?
                };
                let Some((last, _)) = page.last() else { break };
                after = *last;
                let doomed = page
                    .iter()
                    .filter(|(_, result)| uuid_words(result).any(|word| names.contains(&word)))
                    .map(|(rowid, _)| *rowid)
                    .collect::<Vec<_>>();
                if !doomed.is_empty() {
                    let db = lock(&self.db)?;
                    let mut delete = db
                        .prepare(&format!("DELETE FROM private.{table} WHERE rowid=?"))
                        .map_err(storage)?;
                    for rowid in doomed {
                        delete.execute([rowid]).map_err(storage)?;
                    }
                }
            }
        }
        Ok(true)
    }

    /// Install the admission guards on the write connection.
    pub(crate) fn guard_collection_admission(&self) -> Result<()> {
        install_admission_guards(&*lock(&self.db)?)
    }

    fn collection_purge_plan(
        &self,
        db: &Connection,
        facts: &CollectionFacts,
    ) -> Result<CollectionPurgePlan> {
        let id = facts.collection.id.to_string();
        let folder: String = db
            .query_row("SELECT path FROM collections WHERE id=?", [&id], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        if !safe_collection_recovery_path(&folder) {
            return Err(Error::Storage(
                "collection folder is not directly inside the archive's collections folder".into(),
            ));
        }
        let items = strings(db, "SELECT id FROM items WHERE collection_id=?1", &id)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        // An archive upgraded from an older layout keeps one marker per entry
        // revision, named `<entry id>-<revision>.done`, and startup checks
        // every marker's entry still exists.
        let mut markers = Vec::new();
        let migrations = self.archive.join(".archive-migrations");
        if !items.is_empty() && migrations.try_exists().map_err(storage)? {
            for step in fs::read_dir(&migrations).map_err(storage)? {
                let records = step.map_err(storage)?.path().join("records");
                if !records.is_dir() {
                    continue;
                }
                for marker in fs::read_dir(&records).map_err(storage)? {
                    let marker = marker.map_err(storage)?.path();
                    let owner = marker
                        .file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| name.strip_suffix(".done"))
                        .and_then(|name| name.rsplit_once('-'))
                        .map(|(owner, _)| owner);
                    if owner.is_some_and(|owner| items.contains(owner)) {
                        markers.push(relative(&self.archive, &marker)?);
                    }
                }
            }
        }
        markers.sort();
        Ok(CollectionPurgePlan {
            collection_id: facts.collection.id,
            name: facts.collection.name.clone(),
            folder,
            markers,
            entries: facts.entry_count + facts.removed_entry_count,
        })
    }

    /// Step two for one plan. Returns false when stopped early.
    fn remove_collection_files(
        &self,
        plan: &CollectionPurgePlan,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let trash = {
            let _writer = lock(&self.writer)?;
            move_aside(&self.archive, plan)?
        };
        faults::point("collection.tree")?;
        if !remove_tree(&trash, stop)? {
            return Ok(false);
        }
        {
            // Another deletion may be filling `.purge` while it holds the
            // writer, so the empty root goes only under the writer.
            let _writer = lock(&self.writer)?;
            let root = self.archive.join(TRASH);
            if root.try_exists().map_err(storage)?
                && fs::read_dir(&root).map_err(storage)?.next().is_none()
            {
                faults::point("collection.trash_root")?;
                fs::remove_dir(&root).map_err(|error| fs_error("remove", &root, error))?;
                sync_directory(&self.archive)?;
            }
        }
        if !self.forget_job_history(plan.collection_id, stop)? {
            return Ok(false);
        }
        let imports = strings(
            &*self.read_db()?,
            "SELECT import_id FROM private.collection_purge_imports WHERE collection_id=?1",
            &plan.collection_id.to_string(),
        )?;
        for import in &imports {
            let scratch = self.state.join("imports").join(import);
            if scratch.try_exists().map_err(storage)? {
                faults::point("collection.scratch")?;
                if !remove_tree(&scratch, stop)? {
                    return Ok(false);
                }
            }
        }
        faults::point("collection.answers")?;
        if !self.forget_stored_answers(plan.collection_id, stop)? {
            return Ok(false);
        }
        // Entry deletions inside this collection that never finished: their
        // plans go, and every folder one of its entries had moved aside, with
        // or without a plan still pointing at it.
        {
            let entries = strings(
                &*self.read_db()?,
                "SELECT item_id FROM private.purged_items WHERE collection_id=?1",
                &plan.collection_id.to_string(),
            )?;
            let _writer = lock(&self.writer)?;
            faults::point("collection.entry_plans")?;
            item_purge::forget_runs_in_collection(
                &*lock(&self.db)?,
                &self.archive,
                &self.state,
                plan.collection_id,
            )?;
            for entry in entries {
                let moved = self.archive.join(TRASH).join(entry);
                if moved.try_exists().map_err(storage)? {
                    fs::remove_dir_all(&moved)
                        .map_err(|error| fs_error("remove", &moved, error))?;
                }
            }
            // Only the deleted ids are remembered: what the entries'
            // finished deletions kept so a retry could find leftovers
            // (folder names with titles, who asked) has nothing left to find.
            {
                let db = lock(&self.db)?;
                db.execute(
                    "UPDATE private.purged_items SET plan=NULL,requested_by=NULL WHERE collection_id=?1",
                    [plan.collection_id.to_string()],
                )
                .map_err(storage)?;
                db.execute(
                    "DELETE FROM private.purged_captures WHERE collection_id=?1",
                    [plan.collection_id.to_string()],
                )
                .map_err(storage)?;
            }
            let root = self.archive.join(TRASH);
            if root.try_exists().map_err(storage)?
                && fs::read_dir(&root).map_err(storage)?.next().is_none()
            {
                fs::remove_dir(&root).map_err(|error| fs_error("remove", &root, error))?;
                sync_directory(&self.archive)?;
            }
        }
        faults::point("collection.plan_remove")?;
        let db = lock(&self.db)?;
        db.execute(
            "DELETE FROM private.collection_purge_imports WHERE collection_id=?",
            [plan.collection_id.to_string()],
        )
        .map_err(storage)?;
        db.execute(
            "DELETE FROM private.collection_purges WHERE collection_id=?",
            [plan.collection_id.to_string()],
        )
        .map_err(storage)?;
        Ok(true)
    }

    /// Remove the deleted collection's job history and what hangs off it, a
    /// page at a time with the write connection held only for each page. Jobs
    /// are found by the collection they name, the deleted entries they
    /// name, or the deleted imports they belong to; nothing shows or acts on
    /// them in the meantime, because they all point at a deleted collection.
    fn forget_job_history(
        &self,
        collection: CollectionId,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let id = collection.to_string();
        let items = strings(
            &*self.read_db()?,
            "SELECT item_id FROM private.purged_items WHERE collection_id=?1",
            &id,
        )?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
        let imports = strings(
            &*self.read_db()?,
            "SELECT import_id FROM private.collection_purge_imports WHERE collection_id=?1",
            &id,
        )?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
        let mut after = 0_i64;
        loop {
            if stop() {
                return Ok(false);
            }
            type JobRow = (
                i64,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            );
            let page: Vec<JobRow> = {
                let db = self.read_db()?;
                let mut statement = db
                    .prepare(
                        "SELECT rowid,id,collection_id,item_id,json_extract(request,'$.collection_id'),json_extract(request,'$.import_id')
                         FROM private.jobs WHERE rowid>? ORDER BY rowid LIMIT 2000",
                    )
                    .map_err(storage)?;
                statement
                    .query_map([after], |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    })
                    .map_err(storage)?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(storage)?
            };
            let Some((last, ..)) = page.last() else { break };
            after = *last;
            let doomed = page
                .into_iter()
                .filter(|(_, _, own, item, named, import)| {
                    own.as_deref() == Some(id.as_str())
                        || named.as_deref() == Some(id.as_str())
                        || item.as_ref().is_some_and(|item| items.contains(item))
                        || import
                            .as_ref()
                            .is_some_and(|import| imports.contains(import))
                })
                .map(|(_, job, ..)| job)
                .collect::<Vec<_>>();
            if doomed.is_empty() {
                continue;
            }
            faults::point("collection.jobs")?;
            {
                let mut db = lock(&self.db)?;
                let tx = db.transaction().map_err(storage)?;
                tx.execute_batch(
                    "CREATE TEMP TABLE IF NOT EXISTS purge_jobs(id TEXT PRIMARY KEY); DELETE FROM temp.purge_jobs;",
                )
                .map_err(storage)?;
                for job in &doomed {
                    tx.execute("INSERT OR IGNORE INTO temp.purge_jobs VALUES(?)", [job])
                        .map_err(storage)?;
                }
                for sql in JOB_ROWS {
                    tx.execute(sql, []).map_err(storage)?;
                }
                tx.execute_batch("DELETE FROM temp.purge_jobs;")
                    .map_err(storage)?;
                tx.commit().map_err(storage)?;
            }
            // A direct upload's scratch folder is named by its job.
            for job in &doomed {
                let scratch = self.state.join("uploads").join(job);
                if scratch.try_exists().map_err(storage)? {
                    faults::point("collection.scratch")?;
                    if !remove_tree(&scratch, stop)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
}

/// Move the folder and markers into the collection's trash folder. Safe to
/// repeat. The caller holds the archive writer.
fn move_aside(archive: &Path, plan: &CollectionPurgePlan) -> Result<PathBuf> {
    let trash = archive
        .join(TRASH)
        .join(format!("collection-{}", plan.collection_id));
    fs::create_dir_all(&trash).map_err(|error| fs_error("create", &trash, error))?;
    // Markers first, so a crash part way never leaves a marker whose entry
    // is gone.
    let moves = plan
        .markers
        .iter()
        .enumerate()
        .map(|(index, marker)| (marker.clone(), format!("marker-{index}")))
        .chain(std::iter::once((
            plan.folder.clone(),
            "collection".to_owned(),
        )));
    for (relative_path, target) in moves {
        publication::validate_relative_path(&relative_path)?;
        let source = archive.join(&relative_path);
        let target = trash.join(target);
        if source.try_exists().map_err(storage)? && !target.try_exists().map_err(storage)? {
            faults::point("collection.move")?;
            move_path(&source, &target)?;
        }
    }
    sync_directory(&trash)?;
    Ok(trash)
}

/// Delete a folder one entry at a time, without following links. Returns
/// false when `stop` asked to stop; what is left is deleted next time.
fn remove_tree(path: &Path, stop: &dyn Fn() -> bool) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(fs_error("look at", path, error)),
    };
    if !metadata.is_dir() {
        fs::remove_file(path).map_err(|error| fs_error("remove", path, error))?;
        return Ok(true);
    }
    for entry in fs::read_dir(path).map_err(|error| fs_error("read", path, error))? {
        if stop() {
            return Ok(false);
        }
        if !remove_tree(&entry.map_err(storage)?.path(), stop)? {
            return Ok(false);
        }
    }
    fs::remove_dir(path).map_err(|error| fs_error("remove", path, error))?;
    Ok(true)
}

/// Repeat step one for every saved plan and move folders aside, before the
/// catalog is checked at startup. A folder that can't be moved now stays;
/// rebuilds skip it and background work retries.
pub(crate) fn finish_interrupted(db: &mut Connection, archive: &Path) -> Result<()> {
    let plans = match saved_plans(db) {
        Ok(plans) => plans,
        Err(error) => {
            tracing::warn!(%error, "saved collection deletion plans can't be read; their folders stay hidden");
            return Ok(());
        }
    };
    for plan in plans {
        tracing::info!(collection = %plan.collection_id, "finishing an interrupted collection deletion");
        // The catalog and private parts of one transaction can commit
        // separately after a crash, so the rows are deleted again.
        let repeated = (|| -> Result<()> {
            let tx = db.transaction().map_err(storage)?;
            unlist(&tx, archive, &plan, None)?;
            tx.commit().map_err(storage)
        })();
        if let Err(error) = repeated {
            tracing::warn!(collection = %plan.collection_id, %error, "could not repeat the first step of a collection deletion; its folder stays hidden");
        }
        if let Err(error) = move_aside(archive, &plan) {
            tracing::warn!(collection = %plan.collection_id, %error, "could not yet move a deleted collection's folder aside; will retry");
        }
        // A removal that was failing before the restart is named once here,
        // since background work logs only changes.
        let failure: Option<String> = db
            .query_row(
                "SELECT failure FROM private.collection_purges WHERE collection_id=?",
                [plan.collection_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten();
        if let Some(failure) = failure {
            tracing::warn!(collection = %plan.collection_id, location = %location(archive, &plan), %failure, "a deleted collection's files are still waiting to be removed");
        }
    }
    Ok(())
}

/// Every catalog and private table that holds rows for a collection, and how
/// to find them. Deleting an item fires triggers that write fresh library
/// tokens for it, so its library rows come after it. A test checks that
/// every table with a collection, entry, import or job column is named here.
const COLLECTION_ROWS: &[&str] = &[
    // Catalog rows.
    "DELETE FROM items WHERE collection_id=?1",
    "DELETE FROM search WHERE id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM browse_items WHERE collection_id=?1",
    "DELETE FROM components WHERE collection_id=?1",
    "DELETE FROM legacy_payload_locators WHERE item_id IN (SELECT id FROM temp.purge_items) OR capture_id IN (SELECT id FROM temp.purge_captures)",
    "DELETE FROM captures WHERE collection_id=?1",
    "DELETE FROM assets WHERE collection_id=?1",
    "DELETE FROM evidence WHERE collection_id=?1",
    "DELETE FROM conversion_recipes WHERE collection_id=?1",
    "DELETE FROM processing_members WHERE id IN (SELECT id FROM temp.purge_observations)",
    "DELETE FROM processing_observations WHERE collection_id=?1",
    // A result shared with another collection's dumps stays.
    "DELETE FROM processing_groups WHERE id IN (SELECT id FROM temp.purge_groups)
       AND NOT EXISTS(SELECT 1 FROM processing_members m WHERE m.result_id=processing_groups.id)",
    "DELETE FROM metadata_authorities WHERE collection_id=?1",
    "DELETE FROM metadata_refreshes WHERE collection_id=?1",
    "DELETE FROM metadata_refresh_ids WHERE collection_id=?1",
    "DELETE FROM metadata_candidates WHERE collection_id=?1",
    "DELETE FROM metadata_health WHERE collection_id=?1",
    "DELETE FROM review_derived WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM album_group_separations WHERE owner_id IN (SELECT id FROM temp.purge_items) OR item_id IN (SELECT id FROM temp.purge_items) OR peer_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM metadata_language_display WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM album_group_members WHERE collection_id=?1",
    "DELETE FROM music_credits WHERE collection_id=?1",
    "DELETE FROM music_search WHERE collection_id=?1",
    "DELETE FROM works WHERE collection_id=?1",
    "DELETE FROM editions WHERE collection_id=?1",
    "DELETE FROM collection_lists WHERE collection_id=?1",
    "DELETE FROM snapshots WHERE collection_id=?1",
    "DELETE FROM collections WHERE id=?1",
    "DELETE FROM entity_owners WHERE collection_id=?1",
    "DELETE FROM entity_references WHERE collection_id=?1",
    "DELETE FROM library_entries WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM library_entry_attempts WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM library_entry_basics WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM library_track_entries WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM library_entry_versions WHERE item_id IN (SELECT id FROM temp.purge_items)",
    // Attachment deletions: their folders go with the collection's.
    "DELETE FROM private.asset_purges WHERE collection_id=?1",
    // Finished deletions of chosen files: their entries go with it.
    "DELETE FROM private.purged_captures WHERE collection_id=?1",
    // Private rows: imports, their work and history.
    "DELETE FROM private.guided_ingest_intents WHERE target_item_id IN (SELECT id FROM temp.purge_items) OR import_id IN (SELECT id FROM temp.purge_imports)",
    "DELETE FROM private.item_import_generations WHERE import_id IN (SELECT id FROM temp.purge_imports)",
    "DELETE FROM private.import_cleanup WHERE import_id IN (SELECT id FROM temp.purge_imports)",
    "DELETE FROM private.inbox_cleanup WHERE import_id IN (SELECT id FROM temp.purge_imports)",
    "DELETE FROM private.intake_members WHERE import_id IN (SELECT id FROM temp.purge_imports) OR intake_id IN (SELECT id FROM temp.purge_intakes)",
    "DELETE FROM private.intake_sessions WHERE collection_id=?1",
    "DELETE FROM private.intake_discovery_pages WHERE id IN (SELECT id FROM temp.purge_discoveries)",
    "DELETE FROM private.intake_discoveries WHERE collection_id=?1",
    "DELETE FROM private.provisional_processing_observations WHERE import_id IN (SELECT id FROM temp.purge_imports)",
    "DELETE FROM private.scan_requests WHERE owner IN (SELECT id FROM temp.purge_imports) OR owner IN (SELECT id FROM temp.purge_items)",
    // A staged import folder in `archive/.staging` is handed to the retired
    // list, which removes it, rather than forgotten.
    "DELETE FROM private.snapshot_bindings WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM private.game_scan_members WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM private.work_history WHERE target IN (SELECT 'import:'||id FROM temp.purge_imports)",
    "DELETE FROM private.imports WHERE collection_id=?1",
    "DELETE FROM private.activity WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM private.library_dirty WHERE item_id IN (SELECT id FROM temp.purge_items)",
    "DELETE FROM private.library_dirty_captures WHERE capture_id IN (SELECT id FROM temp.purge_captures)",
    // Email receipts suggested for this collection, and the mail connection
    // that delivers them here. The mail profile itself stays and can be
    // connected to another collection.
    "DELETE FROM private.purchase_suggestions WHERE collection_id=?1",
    "DELETE FROM private.mail_connections WHERE json_extract(record,'$.collection_id')=?1",
    "DELETE FROM private.active_game_catalogs WHERE collection_id=?1",
    "DELETE FROM private.active_catalog_snapshots WHERE collection_id=?1",
    "DELETE FROM private.settings WHERE key='cd_settings:'||?1",
    "DELETE FROM private.publication_recovery WHERE transaction_id=?1",
    "DELETE FROM private.grant_revisions WHERE collection_id=?1",
    "DELETE FROM private.grants WHERE collection_id=?1",
];

/// A job's history and everything keyed by its id, for the jobs in
/// `temp.purge_jobs`. The background step runs it a page at a time; step one
/// runs it only for batches over many entries that this collection alone
/// made up.
const JOB_ROWS: &[&str] = &[
    "DELETE FROM private.inbox_cleanup WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.provisional_processing_observations WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.scan_requests WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.scan_admissions WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.preparation_members WHERE batch_id IN (SELECT id FROM temp.purge_jobs) OR job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.derivative_direct_requests WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.processing_jobs WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    // A staged import folder in `archive/.staging` is handed to the retired
    // list, which removes it, rather than forgotten.
    "INSERT OR IGNORE INTO private.retired_capture_stages(directory) SELECT directory FROM private.import_publication_stages WHERE job_id IN (SELECT id FROM temp.purge_jobs) AND directory IS NOT NULL",
    "DELETE FROM private.import_publication_stages WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.item_job_generations WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.digital_checkpoints WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.digital_children WHERE parent IN (SELECT id FROM temp.purge_jobs) OR child IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.digital_waits WHERE parent IN (SELECT id FROM temp.purge_jobs) OR child IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.acquisition_links WHERE owner_job IN (SELECT id FROM temp.purge_jobs) OR acquisition_job IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.acquisition_waits WHERE owner_job IN (SELECT id FROM temp.purge_jobs) OR acquisition_job IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.snapshot_bindings WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.game_scan_members WHERE job_id IN (SELECT id FROM temp.purge_jobs) OR parent IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.game_direct_members WHERE job_id IN (SELECT id FROM temp.purge_jobs)",
    "DELETE FROM private.work_history WHERE target IN (SELECT 'job:'||id FROM temp.purge_jobs)",
    "DELETE FROM private.jobs WHERE id IN (SELECT id FROM temp.purge_jobs)",
];

/// Every statement step one runs, in order: first gathering what the
/// collection owns into temporary tables, then [`COLLECTION_ROWS`].
/// (`archive_index_files` rows are deleted by path afterwards.)
pub(crate) fn collection_row_statements() -> Vec<String> {
    let mut statements: Vec<String> = vec![

        "INSERT OR IGNORE INTO temp.purge_items SELECT id FROM items WHERE collection_id=?1".to_owned(),
        "INSERT OR IGNORE INTO temp.purge_captures SELECT id FROM captures WHERE collection_id=?1".into(),
        "INSERT OR IGNORE INTO temp.purge_imports SELECT id FROM private.imports WHERE collection_id=?1".into(),
        // Kept until the background step has removed their jobs and folders.
        "INSERT OR IGNORE INTO private.collection_purge_imports(collection_id,import_id) SELECT ?1,id FROM temp.purge_imports".into(),
        "INSERT OR IGNORE INTO temp.purge_intakes SELECT id FROM private.intake_sessions WHERE collection_id=?1".into(),
        "INSERT OR IGNORE INTO temp.purge_discoveries SELECT id FROM private.intake_discoveries WHERE collection_id=?1".into(),
        "INSERT OR IGNORE INTO temp.purge_observations SELECT id FROM processing_observations WHERE collection_id=?1".into(),
        "INSERT OR IGNORE INTO temp.purge_groups SELECT result_id FROM processing_members WHERE id IN (SELECT id FROM temp.purge_observations)".into(),
        "INSERT OR IGNORE INTO temp.purge_batches SELECT batch_id FROM private.bulk_library_members WHERE collection_id=?1".into(),
        "DELETE FROM private.bulk_library_members WHERE collection_id=?1".into(),
        // A batch over many entries that only touched this collection goes too.
        "INSERT OR IGNORE INTO temp.purge_jobs SELECT id FROM private.jobs WHERE id IN (SELECT id FROM temp.purge_batches)
           AND NOT EXISTS(SELECT 1 FROM private.bulk_library_members m WHERE m.batch_id=private.jobs.id)".into(),
        "DELETE FROM private.bulk_library WHERE id IN (SELECT id FROM temp.purge_batches)
           AND NOT EXISTS(SELECT 1 FROM private.bulk_library_members m WHERE m.batch_id=private.bulk_library.id)".into(),
    ];
    statements.extend(COLLECTION_ROWS.iter().map(|sql| (*sql).to_owned()));
    statements.extend(JOB_ROWS.iter().map(|sql| (*sql).to_owned()));
    statements
}

/// Step one: delete every catalog and private row the collection owns and
/// save the plan, in the caller's transaction. Safe to repeat. `actor` is
/// recorded in the security audit log the first time.
fn unlist(
    tx: &rusqlite::Transaction<'_>,
    archive: &Path,
    plan: &CollectionPurgePlan,
    actor: Option<UserId>,
) -> Result<()> {
    let id = plan.collection_id.to_string();
    let archive_name = archive
        .canonicalize()
        .map_err(storage)?
        .to_string_lossy()
        .into_owned();
    let was_current = index_checkpoint::current(tx, &archive_name)?;
    const TEMP: [&str; 9] = [
        "purge_items",
        "purge_captures",
        "purge_imports",
        "purge_jobs",
        "purge_intakes",
        "purge_discoveries",
        "purge_observations",
        "purge_groups",
        "purge_batches",
    ];
    for table in TEMP {
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE IF NOT EXISTS {table}(id TEXT PRIMARY KEY); DELETE FROM temp.{table};"
        ))
        .map_err(storage)?;
    }
    let run = |sql: &str| -> Result<()> {
        let bound = if sql.contains("?1") {
            vec![&id as &dyn rusqlite::ToSql]
        } else {
            vec![]
        };
        tx.execute(sql, bound.as_slice()).map_err(storage)?;
        Ok(())
    };
    // Owners are recorded so a repeated request gets the same answer.
    let owners = strings(
        tx,
        "SELECT user_id FROM private.grants WHERE collection_id=?1 AND role=2 ORDER BY user_id",
        &id,
    )?
    .into_iter()
    .map(|user| user.parse().map_err(storage))
    .collect::<Result<Vec<UserId>>>()?;
    for sql in collection_row_statements() {
        run(&sql)?;
    }
    let now = Utc::now().timestamp();
    tx.execute(
        "INSERT OR IGNORE INTO private.purged_items(item_id,collection_id,purged_at) SELECT id,?,? FROM temp.purge_items",
        params![id, now],
    )
    .map_err(storage)?;
    for path in std::iter::once(&plan.folder).chain(&plan.markers) {
        tx.execute(
            "DELETE FROM archive_index_files WHERE path=?2 OR path LIKE ?1||'/%' ESCAPE '\\'",
            [
                path.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_"),
                path.clone(),
            ],
        )
        .map_err(storage)?;
    }
    let record = PurgedRecord {
        deleted_entries: plan.entries,
        owners,
    };
    let first = tx
        .execute(
            "INSERT OR IGNORE INTO private.purged_collections VALUES(?,?,?,?)",
            params![
                id,
                plan.name,
                now,
                serde_json::to_string(&record).map_err(storage)?
            ],
        )
        .map_err(storage)?
        == 1;
    if first && let Some(actor) = actor {
        auth::insert_security_audit(
            tx,
            Some(actor),
            "collection_deleted",
            serde_json::json!({
                "collection_id": plan.collection_id,
                "name": plan.name,
                "entries": plan.entries,
            }),
            now,
        )?;
    }
    // A saved plan is never replaced.
    faults::point("collection.plan_write")?;
    tx.execute(
        "INSERT INTO private.collection_purges(collection_id,record) VALUES(?,?)
         ON CONFLICT(collection_id) DO NOTHING",
        params![id, serde_json::to_string(plan).map_err(storage)?],
    )
    .map_err(storage)?;
    for table in TEMP {
        tx.execute_batch(&format!("DELETE FROM temp.{table};"))
            .map_err(storage)?;
    }
    index_checkpoint::reseal_if_current(tx, &archive_name, was_current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector_app::{CollectionService, CommandContext, CreateCollectionCommand};

    fn context() -> CommandContext {
        CommandContext::new(TransactionId::new().to_string()).unwrap()
    }

    /// A store with two collections, each holding one entry.
    fn fixture(root: &Path) -> (CollectionId, CollectionId, ItemId) {
        let store = Arc::new(Store::open(root.join("archive"), root.join("state")).unwrap());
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
        let create = |name: &str| {
            service
                .create_collection(
                    &session,
                    CreateCollectionCommand {
                        name: name.into(),
                        module: ModuleId("org.junk.music".into()),
                    },
                    &context(),
                )
                .unwrap()
                .id
        };
        let (doomed, kept) = (create("Doomed"), create("Kept"));
        let entry = |collection| {
            let item = Item {
                purchase_orders: vec![],
                lifecycle: Default::default(),
                id: ItemId::new(),
                collection_id: collection,
                revision: Revision(0),
                title: "Entry".into(),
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
            Catalog::save(store.as_ref(), item, Revision(0)).unwrap().id
        };
        entry(doomed);
        (doomed, kept, entry(kept))
    }

    fn plan_for(store: &Store, doomed: CollectionId) -> CollectionPurgePlan {
        let db = lock(&store.db).unwrap();
        let facts = one_fact(&db, doomed).unwrap();
        store.collection_purge_plan(&db, &facts).unwrap()
    }

    fn step_one(store: &Store, plan: &CollectionPurgePlan) {
        let mut db = lock(&store.db).unwrap();
        let tx = db.transaction().unwrap();
        unlist(&tx, &store.archive, plan, None).unwrap();
        tx.commit().unwrap();
    }

    fn folders(archive: &Path) -> usize {
        fs::read_dir(archive.join("collections")).unwrap().count()
    }

    /// Simulate a crash at some point of a deletion, then restart.
    fn crash_then_restart(root: &Path, crash: impl FnOnce(&Store, CollectionPurgePlan)) {
        let (doomed, kept, kept_item) = fixture(root);
        {
            let store = Store::open(root.join("archive"), root.join("state")).unwrap();
            let plan = plan_for(&store, doomed);
            crash(&store, plan);
        }
        let archive = root.join("archive");
        let store = Store::open(&archive, root.join("state")).unwrap();
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        for _ in 0..2 {
            assert!(matches!(
                Catalog::collection(&store, doomed),
                Err(Error::NotFound)
            ));
            assert!(Catalog::collection(&store, kept).is_ok());
            assert!(Catalog::item(&store, kept_item).is_ok());
            assert!(!archive.join(TRASH).exists());
            assert_eq!(folders(&archive), 1);
            assert!(saved_plans(&lock(&store.db).unwrap()).unwrap().is_empty());
            store.reindex().unwrap();
        }
    }

    #[test]
    fn startup_finishes_a_deletion_whose_rows_went_but_whose_folder_stayed() {
        let root = tempfile::tempdir().unwrap();
        crash_then_restart(root.path(), |store, plan| step_one(store, &plan));
    }

    #[test]
    fn startup_finishes_a_deletion_whose_private_part_committed_alone() {
        // The private database committed (plan saved, grants gone) but the
        // catalog one did not.
        let root = tempfile::tempdir().unwrap();
        crash_then_restart(root.path(), |store, plan| {
            lock(&store.db)
                .unwrap()
                .execute(
                    "INSERT INTO private.collection_purges(collection_id,record) VALUES(?,?)",
                    params![
                        plan.collection_id.to_string(),
                        serde_json::to_string(&plan).unwrap()
                    ],
                )
                .unwrap();
        });
    }

    #[test]
    fn startup_finishes_a_deletion_whose_folder_was_moved_aside() {
        let root = tempfile::tempdir().unwrap();
        crash_then_restart(root.path(), |store, plan| {
            step_one(store, &plan);
            move_aside(&store.archive, &plan).unwrap();
        });
    }

    #[test]
    fn a_crash_where_only_the_catalog_committed_keeps_the_whole_collection() {
        // The catalog database commits before the private one. If only the
        // catalog part reached the disk, nothing may be lost: no plan was
        // saved, so the folder is still the truth and the catalog is rebuilt
        // from it, with the grants and imports the private part kept.
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, _) = fixture(root.path());
        let state = root.path().join("state");
        let archive = root.path().join("archive");
        let saved = tempfile::tempdir().unwrap();
        let private_files = || {
            fs::read_dir(&state)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("private.sqlite")
                })
                .collect::<Vec<_>>()
        };
        for file in private_files() {
            fs::copy(&file, saved.path().join(file.file_name().unwrap())).unwrap();
        }
        {
            let store = Store::open(&archive, &state).unwrap();
            let plan = plan_for(&store, doomed);
            step_one(&store, &plan);
        }
        for file in private_files() {
            fs::remove_file(file).unwrap();
        }
        for file in fs::read_dir(saved.path()).unwrap() {
            let file = file.unwrap().path();
            fs::copy(&file, state.join(file.file_name().unwrap())).unwrap();
        }
        let store = Store::open(&archive, &state).unwrap();
        store.finish_collection_purges(&|| false, true).unwrap();
        let owner = lock(&store.db)
            .unwrap()
            .query_row("SELECT id FROM private.users", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
            .parse()
            .unwrap();
        for id in [doomed, kept] {
            assert!(Catalog::collection(&store, id).is_ok());
            assert_eq!(Catalog::role(&store, owner, id).unwrap(), Role::Owner);
        }
        let entries: i64 = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM items WHERE collection_id=?",
                [doomed.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(entries, 1);
        assert_eq!(folders(&archive), 2);
    }

    #[test]
    fn a_folder_that_cannot_be_removed_stays_invisible_and_is_retried() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, _) = fixture(root.path());
        let archive = root.path().join("archive");
        let state = root.path().join("state");
        let store = Store::open(&archive, &state).unwrap();
        let plan = plan_for(&store, doomed);
        step_one(&store, &plan);
        // Block the move by putting a file where the trash folder goes.
        fs::create_dir_all(archive.join(TRASH)).unwrap();
        let blocker = archive.join(TRASH).join(format!("collection-{doomed}"));
        fs::write(&blocker, b"in the way").unwrap();
        assert!(store.finish_collection_purges(&|| false, true).unwrap());
        for _ in 0..2 {
            store.reindex().unwrap();
            assert!(matches!(
                Catalog::collection(&store, doomed),
                Err(Error::NotFound)
            ));
            assert!(Catalog::collection(&store, kept).is_ok());
        }
        drop(store);
        // Startup goes on while the folder can't be moved, but an export,
        // which carries no record of the deletion, waits.
        let store = Store::open(&archive, &state).unwrap();
        assert!(matches!(
            Catalog::collection(&store, doomed),
            Err(Error::NotFound)
        ));
        let export = root.path().join("export");
        assert!(matches!(
            store.export_archive(&export),
            Err(Error::Unavailable(_))
        ));
        assert!(!export.exists());
        fs::remove_file(&blocker).unwrap();
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        assert_eq!(folders(&archive), 1);
        assert!(!archive.join(TRASH).exists());
        store.export_archive(&export).unwrap();
    }

    #[test]
    fn background_removal_stops_when_asked_and_resumes() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, _, _) = fixture(root.path());
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let plan = plan_for(&store, doomed);
        step_one(&store, &plan);
        let calls = std::cell::Cell::new(0);
        let stop_after_two = || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        };
        assert!(
            store
                .finish_collection_purges(&stop_after_two, true)
                .unwrap()
        );
        assert_eq!(saved_plans(&lock(&store.db).unwrap()).unwrap().len(), 1);
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        assert!(saved_plans(&lock(&store.db).unwrap()).unwrap().is_empty());
    }

    #[test]
    fn new_work_for_a_deleted_collection_is_refused_where_it_is_admitted() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, _) = fixture(root.path());
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let plan = plan_for(&store, doomed);
        step_one(&store, &plan);
        let user = UserId::new().to_string();
        let insert = |collection: CollectionId| {
            lock(&store.db).unwrap().execute(
                "INSERT INTO private.grants(collection_id,user_id,role,revision) VALUES(?,?,0,1)",
                params![collection.to_string(), user],
            )
        };
        let refused = storage(insert(doomed).unwrap_err());
        assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");
        insert(kept).unwrap();
        // The store also never creates a collection again under a deleted id.
        let again = Collection {
            id: doomed,
            revision: Revision(1),
            name: "Doomed".into(),
            created_at: Utc::now(),
            binding: CollectionBinding::Assigned {
                module: ModuleId("org.junk.music".into()),
            },
        };
        assert!(matches!(
            Catalog::create_collection(&store, UserId::new(), again),
            Err(Error::Conflict)
        ));
    }

    /// Tables neither deletion removes rows from, and why.
    const NOT_OWNED: &[(&str, &str)] = &[
        (
            "archive_index_files",
            "rows are removed by archive path after the row statements",
        ),
        ("catalog_checkpoint", "one row for the whole catalog"),
        ("catalog_index_state", "one row for the whole catalog"),
        ("library_clock", "a server-wide change counter"),
        ("library_cursor_clock", "a server-wide change counter"),
        ("metadata_read_clock", "a server-wide change counter"),
        (
            "search_config",
            "internal to the search index; `search` is deleted from",
        ),
        (
            "search_content",
            "internal to the search index; `search` is deleted from",
        ),
        (
            "search_data",
            "internal to the search index; `search` is deleted from",
        ),
        (
            "search_docsize",
            "internal to the search index; `search` is deleted from",
        ),
        (
            "search_idx",
            "internal to the search index; `search` is deleted from",
        ),
        (
            "audio_fingerprint_cache",
            "keyed by audio digest and shared by every collection",
        ),
        ("users", "accounts belong to the server"),
        ("sessions", "accounts belong to the server"),
        ("passkeys", "accounts belong to the server"),
        ("native_credentials", "accounts belong to the server"),
        ("enrollments", "accounts belong to the server"),
        ("recovery_batches", "accounts belong to the server"),
        ("recovery_codes", "accounts belong to the server"),
        ("recovery_prompts", "accounts belong to the server"),
        ("metadata_preferences", "accounts belong to the server"),
        ("security_audit", "the audit log is never trimmed"),
        (
            "purged_items",
            "remembers deleted entry ids so they are never published again",
        ),
        ("purged_collections", "remembers deleted collection ids"),
        (
            "purged_captures",
            "an entry deletion of chosen files writes it so a retry can find its leftovers; a collection deletion removes its rows",
        ),
        (
            "collection_purges",
            "holds the plan until the folder is gone",
        ),
        (
            "collection_purge_imports",
            "a deleted collection's import ids, until the background step is done",
        ),
        (
            "retired_capture_stages",
            "a deletion adds staged folders here to be removed",
        ),
        (
            "item_purge_runs",
            "an entry deletion's own row, removed when it is done; a collection deletion removes its entries' rows in the background",
        ),
    ];

    /// Tables a collection deletion clears in its background step instead.
    const IN_THE_BACKGROUND: &[(&str, &str)] = &[
        (
            "command_receipts",
            "matched by id in one pass, outside the locks",
        ),
        (
            "command_outcomes",
            "matched by id in one pass, outside the locks",
        ),
    ];

    /// Tables a whole collection owns but one entry does not, and why an
    /// entry deletion leaves them.
    const COLLECTION_ONLY: &[(&str, &str)] = &[
        ("collections", "the collection itself"),
        (
            "asset_purges",
            "a deleted attachment's own row; an entry deletion leaves it, as the attachment is already gone",
        ),
        (
            "collection_lists",
            "lists stay; deleted entries show as removed in them",
        ),
        ("works", "works and editions are shared by entries"),
        ("editions", "works and editions are shared by entries"),
        ("snapshots", "catalog snapshots belong to the collection"),
        ("grants", "access belongs to the collection"),
        ("grant_revisions", "access belongs to the collection"),
        (
            "intake_sessions",
            "an import of several folders belongs to the collection",
        ),
        (
            "intake_discoveries",
            "an import of several folders belongs to the collection",
        ),
        (
            "intake_discovery_pages",
            "an import of several folders belongs to the collection",
        ),
        (
            "purchase_suggestions",
            "email receipts belong to the collection",
        ),
        (
            "mail_connections",
            "email connections belong to the collection",
        ),
        (
            "active_game_catalogs",
            "game catalogs belong to the collection",
        ),
        (
            "active_catalog_snapshots",
            "game catalogs belong to the collection",
        ),
        (
            "bulk_library",
            "a batch spans entries; one entry leaving does not end it",
        ),
        ("settings", "per-collection settings"),
        (
            "publication_recovery",
            "only collection creation keeps recovery records here",
        ),
        (
            "command_receipts",
            "an entry's retried request is refused because its id is never reused",
        ),
        (
            "command_outcomes",
            "an entry's retried request is refused because its id is never reused",
        ),
        ("guided_ingest_intents", "deleted by import or target entry"),
    ];

    /// Tables in both databases that `statements` never delete from and
    /// that aren't listed in `kept`.
    fn uncovered(statements: &[String], kept: &[&[(&str, &str)]]) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let db = lock(&store.db).unwrap();
        let deleted_from = statements
            .iter()
            .filter_map(|sql| sql.trim().strip_prefix("DELETE FROM "))
            .map(|rest| {
                let name = rest.split_whitespace().next().unwrap();
                name.strip_prefix("private.").unwrap_or(name).to_owned()
            })
            .collect::<BTreeSet<_>>();
        let mut missing = Vec::new();
        for schema in ["main", "private"] {
            let tables = strings(
                &db,
                &format!("SELECT name FROM {schema}.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND ?1=?1 ORDER BY name"),
                "",
            )
            .unwrap();
            for table in tables {
                let listed = kept
                    .iter()
                    .any(|list| list.iter().any(|(name, _)| *name == table));
                if !listed && !deleted_from.contains(&table) {
                    missing.push(format!("{schema}.{table}"));
                }
            }
        }
        missing
    }

    #[test]
    fn both_deletions_cover_every_table_in_both_databases() {
        let collection = uncovered(
            &collection_row_statements(),
            &[NOT_OWNED, IN_THE_BACKGROUND],
        );
        assert!(
            collection.is_empty(),
            "collection deletion misses {collection:#?}"
        );
        let entry = uncovered(
            &item_purge::entry_row_statements(),
            &[NOT_OWNED, COLLECTION_ONLY],
        );
        assert!(entry.is_empty(), "entry deletion misses {entry:#?}");
    }

    #[test]
    fn the_coverage_check_notices_a_missing_delete() {
        for table in ["private.grants", "private.imports", "captures", "assets"] {
            let statements = collection_row_statements()
                .into_iter()
                .filter(|sql| !sql.trim().starts_with(&format!("DELETE FROM {table} ")))
                .collect::<Vec<_>>();
            let missing = uncovered(&statements, &[NOT_OWNED, IN_THE_BACKGROUND]);
            let short = table.strip_prefix("private.").unwrap_or(table);
            assert!(
                missing
                    .iter()
                    .any(|name| name.ends_with(&format!(".{short}"))),
                "removing the delete for {table} went unnoticed"
            );
        }
    }

    #[test]
    fn after_a_deletion_no_row_anywhere_names_what_was_deleted() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, kept_item) = fixture(root.path());
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let session = store
            .login("owner", "a long test password", "again")
            .unwrap()
            .1;
        let owner = session.principal.clone();
        // Some of everything: an uploaded file, a list, another member.
        let doomed_item: ItemId = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT id FROM items WHERE collection_id=?",
                [doomed.to_string()],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
            .parse()
            .unwrap();
        for collection in [doomed, kept] {
            let item = if collection == doomed {
                doomed_item
            } else {
                kept_item
            };
            let current = Catalog::item(store.as_ref(), item).unwrap();
            let bytes = b"stored bytes";
            let upload = service
                .create_upload(
                    &owner,
                    current.id,
                    current.revision,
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
            service.commit_upload(&owner, upload, &context()).unwrap();
            service
                .create_collection_list(
                    &owner,
                    collection,
                    collector_app::CreateCollectionList {
                        kind: Some(CollectionListKind::Items),
                        name: "Favourites".into(),
                    },
                    &context(),
                )
                .unwrap();
            let member = store
                .create_user(
                    if collection == doomed {
                        "member-one"
                    } else {
                        "member-two"
                    },
                    "a long test password",
                    false,
                )
                .unwrap();
            Catalog::grant(store.as_ref(), collection, member, Role::Viewer).unwrap();
        }
        // A row in every private table the deletion removes from, for both
        // collections, tied the way real rows are: by collection, entry,
        // capture, import or job.
        let owner_id = owner.user_id.to_string();
        // Every id tied to each collection, so each row can be checked.
        let mut tied = BTreeMap::<CollectionId, Vec<String>>::new();
        for collection in [doomed, kept] {
            let item = if collection == doomed {
                doomed_item
            } else {
                kept_item
            };
            let capture: String = lock(&store.db)
                .unwrap()
                .query_row(
                    "SELECT id FROM captures WHERE item_id=?",
                    [item.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            let timestamp = Utc::now();
            let import = collector_app::ProvisionalImportPort::create_import(
                store.as_ref(),
                collector_app::ImportRecord {
                    user_id: owner.user_id,
                    view: collector_app::ImportView {
                        id: ImportId::new(),
                        revision: 1,
                        collection_id: collection,
                        source: collector_app::ImportSourceSummary {
                            kind: collector_app::ImportSourceKind::Inbox,
                            label: Some("Music drop".into()),
                            package_name: "folder".into(),
                        },
                        files: vec![collector_app::ImportDeclaredFile {
                            album_selected: None,
                            album_disc_position: None,
                            album_display_position: None,
                            visibility: Default::default(),
                            name: "track01.bin".into(),
                            bytes: ByteLength(4),
                            received_bytes: ByteLength(0),
                            digest: None,
                        }],
                        capture_id: CaptureId::new(),
                        representation_id: RepresentationId::new(),
                        association: CaptureAssociation::default(),
                        expected_item_revision: None,
                        candidates: vec![],
                        limitations: vec![],
                        review: None,
                        analysis_job_id: None,
                        phase: collector_app::ImportPhase::Cancelled,
                        created_at: timestamp,
                        updated_at: timestamp,
                    },
                },
            )
            .unwrap()
            .view
            .id
            .to_string();
            let job = JobId::new().to_string();
            let intake = JobId::new().to_string();
            let discovery = JobId::new().to_string();
            let c = collection.to_string();
            let i = item.to_string();
            tied.insert(
                collection,
                vec![
                    c.clone(),
                    i.clone(),
                    capture.clone(),
                    import.clone(),
                    job.clone(),
                    intake.clone(),
                    discovery.clone(),
                ],
            );
            let db = lock(&store.db).unwrap();
            let run = |sql: &str, values: &[&str]| {
                db.execute(sql, rusqlite::params_from_iter(values))
                    .unwrap_or_else(|error| panic!("{sql}: {error}"));
            };
            let fresh = || JobId::new().to_string();
            run("INSERT INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
                 VALUES(?1,?2,?3,?4,'integrity_verification','completed','completed',1,1,1,1,1,json_object('import_id',?5),0)", &[&job, &owner_id, &c, &i, &import]);
            run(
                "INSERT INTO private.acquisition_links(owner_job,input_key,acquisition_job) VALUES(?1,?2,?1)",
                &[&job, &fresh()],
            );
            run(
                "INSERT INTO private.acquisition_waits(owner_job,acquisition_job) VALUES(?1,?1)",
                &[&job],
            );
            run(
                "INSERT INTO private.active_catalog_snapshots(collection_id,provider,snapshot_id,activated_at) VALUES(?1,'org.example','snap',1)",
                &[&c],
            );
            run(
                "INSERT INTO private.active_game_catalogs(collection_id,system,catalog,byte_domain,snapshot_id,activated_at) VALUES(?1,'nes','dat','raw','snap',1)",
                &[&c],
            );
            run(
                "INSERT INTO private.activity(user_id,item_id,record) VALUES(?1,?2,'{}')",
                &[&owner_id, &i],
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
                &[&job, &owner_id, &fresh()],
            );
            run(
                "INSERT INTO private.grant_revisions(collection_id,user_id,revision) VALUES(?1,?2,1)",
                &[&c, &fresh()],
            );
            run(
                "INSERT INTO private.guided_ingest_intents(import_id,user_id,plan_token,target_item_id,default_title,enrichment,created_at,updated_at) VALUES(?1,?2,'plan',?3,'Title','none',1,1)",
                &[&import, &owner_id, &i],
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
                "INSERT INTO private.intake_sessions(id,user_id,collection_id,state,record) VALUES(?1,?2,?3,'completed','{}')",
                &[&intake, &owner_id, &c],
            );
            run(
                "INSERT INTO private.intake_members(intake_id,position,file_count,import_id,record) VALUES(?1,0,1,?2,'{}')",
                &[&intake, &import],
            );
            run(
                "INSERT INTO private.intake_discoveries(id,user_id,collection_id,record) VALUES(?1,?2,?3,'{}')",
                &[&discovery, &owner_id, &c],
            );
            run(
                "INSERT INTO private.intake_discovery_pages(id,kind,position,record) VALUES(?1,'folders',0,'{}')",
                &[&discovery],
            );
            run(
                "INSERT INTO private.item_import_generations(import_id,generation) VALUES(?1,0)",
                &[&import],
            );
            run(
                "INSERT INTO private.item_job_generations(job_id,generation) VALUES(?1,0)",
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
                "INSERT INTO private.mail_connections(id,owner,record) VALUES(?1,?2,json_object('collection_id',?3))",
                &[&fresh(), &owner_id, &c],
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
                "INSERT INTO private.purchase_suggestions(id,owner,collection_id,record) VALUES(?1,?2,?3,'{}')",
                &[&fresh(), &owner_id, &c],
            );
            run(
                "INSERT INTO private.scan_admissions(job_id,scan_key) VALUES(?1,?2)",
                &[&job, &fresh()],
            );
            run(
                "INSERT INTO private.scan_requests(job_id,kind,owner) VALUES(?1,'direct',?2)",
                &[&job, &owner_id],
            );
            run(
                "INSERT INTO private.settings(key,value) VALUES('cd_settings:'||?1,'{}')",
                &[&c],
            );
            run(
                "INSERT INTO private.snapshot_bindings(job_id,snapshot_id,item_id,generation) VALUES(?1,'snap',?2,0)",
                &[&job, &i],
            );
            run(
                "INSERT INTO private.work_history(user_id,target,action) VALUES(?1,'job:'||?2,'dismiss')",
                &[&owner_id, &job],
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
                for table in strings(
                    &db,
                    &format!("SELECT name FROM {schema}.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'search_%' AND ?1=?1"),
                    "",
                )
                .unwrap()
                {
                    let columns = strings(
                        &db,
                        &format!("SELECT name FROM pragma_table_info('{table}','{schema}') WHERE ?1=?1"),
                        "",
                    )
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
        let before = tied[&kept]
            .iter()
            .map(|id| mentions(id))
            .collect::<Vec<_>>();
        let authenticated = collector_app::AuthenticatedPrincipal {
            authenticated_at: Utc::now(),
            ..session
        };
        service
            .delete_collection(
                &authenticated,
                doomed,
                collector_app::DeleteCollectionCommand {
                    confirm_name: "Doomed".into(),
                    confirm_entry_count: 1,
                },
                true,
            )
            .unwrap();
        assert!(
            !service
                .finish_collection_deletions(&|| false, true)
                .unwrap()
        );
        // Only the records of the deletion itself may still name it.
        let kept_on_purpose = ["purged_collections", "purged_items", "security_audit"];
        for needle in &tied[&doomed] {
            let left = mentions(needle)
                .into_iter()
                .filter(|table| !kept_on_purpose.contains(&table.as_str()))
                .collect::<Vec<_>>();
            assert!(left.is_empty(), "{needle} is still named in {left:?}");
        }
        let after = tied[&kept]
            .iter()
            .map(|id| mentions(id))
            .collect::<Vec<_>>();
        assert_eq!(after, before);
    }

    #[test]
    fn a_pending_deletion_at_startup_keeps_a_needed_rebuild() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, _) = fixture(root.path());
        let state = root.path().join("state");
        {
            let store = Store::open(root.path().join("archive"), &state).unwrap();
            let plan = plan_for(&store, doomed);
            lock(&store.db)
                .unwrap()
                .execute(
                    "INSERT INTO private.collection_purges(collection_id,record) VALUES(?,?)",
                    params![doomed.to_string(), serde_json::to_string(&plan).unwrap()],
                )
                .unwrap();
        }
        // The saved catalog is stale, as after a catalog format change.
        index_checkpoint::open_catalog(&state)
            .unwrap()
            .execute("UPDATE catalog_checkpoint SET format=format-1", [])
            .unwrap();
        let store = Store::open(root.path().join("archive"), &state).unwrap();
        assert!(!store.catalog_reused_at_startup());
        assert!(Catalog::collection(&store, kept).is_ok());
        assert!(matches!(
            Catalog::collection(&store, doomed),
            Err(Error::NotFound)
        ));
    }

    struct Work {
        _root: tempfile::TempDir,
        store: Arc<Store>,
        service: CollectionService,
        owner: Principal,
        other: UserId,
        collection: CollectionId,
        item: ItemId,
    }

    /// A collection with one entry, an owner, and another account whose work
    /// the owner cancels.
    fn work_fixture() -> Work {
        let root = tempfile::tempdir().unwrap();
        let (collection, _, _) = fixture(root.path());
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let owner = store
            .login("owner", "a long test password", "work")
            .unwrap()
            .1
            .principal;
        let other = store
            .create_user("curator", "a long test password", false)
            .unwrap();
        Catalog::grant(store.as_ref(), collection, other, Role::Curator).unwrap();
        let item = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT id FROM items WHERE collection_id=?",
                [collection.to_string()],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
            .parse()
            .unwrap();
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        Work {
            _root: root,
            store,
            service,
            owner,
            other,
            collection,
            item,
        }
    }

    impl Work {
        fn job(&self, kind: &str, state: &str, claimed: bool) -> String {
            let id = JobId::new().to_string();
            lock(&self.store.db)
                .unwrap()
                .execute(
                    "INSERT INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,claim_token,lease_expires,worker_instance,cancellation_requested)
                     VALUES(?1,?2,?3,?4,?5,?6,'working',0,1,1,1,1,'{}',?7,?8,?9,0)",
                    params![
                        id,
                        self.other.to_string(),
                        self.collection.to_string(),
                        self.item.to_string(),
                        kind,
                        state,
                        claimed.then_some("claim"),
                        claimed.then_some(i64::MAX),
                        claimed.then_some("worker"),
                    ],
                )
                .unwrap();
            id
        }
        fn sql(&self, sql: &str, values: &[&str]) {
            lock(&self.store.db)
                .unwrap()
                .execute(sql, rusqlite::params_from_iter(values))
                .unwrap();
        }
        fn blockers(&self) -> Vec<collector_app::CollectionBlocker> {
            self.service
                .collection_deletion_preview(&self.owner, self.collection, true)
                .unwrap()
                .blockers
        }
        fn cancel(
            &self,
            kind: collector_app::CollectionWorkKind,
            id: &str,
            key: &CommandContext,
        ) -> Result<collector_app::CollectionDeletionPreview> {
            self.service.cancel_collection_work(
                &self.owner,
                self.collection,
                collector_app::CancelCollectionWorkCommand {
                    kind,
                    id: id.into(),
                },
                true,
                key,
            )
        }
        fn state(&self, id: &str) -> (String, String) {
            lock(&self.store.db)
                .unwrap()
                .query_row(
                    "SELECT state,phase FROM private.jobs WHERE id=?",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        }
    }

    #[test]
    fn each_kind_of_work_is_listed_once_and_cancelled_the_way_its_own_cancel_does() {
        use collector_app::CollectionWorkKind::{Import, Task};
        let w = work_fixture();

        // A plain queued task: cancelled at once. Asking again with the same
        // key gets the stored answer instead of "not found".
        let plain = w.job("integrity_verification", "queued", false);
        let key = context();
        let after = w.cancel(Task, &plain, &key).unwrap();
        assert!(after.blockers.is_empty());
        assert_eq!(w.state(&plain).0, "cancelled");
        assert!(w.cancel(Task, &plain, &key).is_ok());

        // A running task: asked to stop, then shown as stopping.
        let running = w.job("metadata_resolution", "running", true);
        w.cancel(Task, &running, &context()).unwrap();
        assert_eq!(w.state(&running).0, "cancel_requested");
        let stopping = w.blockers();
        assert_eq!(stopping.len(), 1);
        assert!(!stopping[0].can_cancel);
        w.sql(
            "UPDATE private.jobs SET state='cancelled' WHERE id=?1",
            &[&running],
        );

        // Making extra formats for an album: one row for the batch with its
        // running steps, cancelled through the batch's own cancel.
        let batch = w.job("music_derivative_batch", "queued", false);
        let step = w.job("music_derivative", "queued", false);
        w.sql(
            "INSERT INTO private.preparation_members(batch_id,job_id) VALUES(?1,?2)",
            &[&batch, &step],
        );
        let (capture, source) = (CaptureId::new(), RepresentationId::new());
        let frozen = collector_app::FrozenJobInput::DerivativeBatch(
            collector_app::FrozenDerivativeBatchJob {
                batch_id: batch.parse().unwrap(),
                user_id: w.other,
                collection_id: w.collection,
                collection_binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
                item_id: w.item,
                profile: ConversionProfile::Flac,
                members: vec![collector_app::FrozenPreparationMember::Ineligible {
                    member_id: collector_app::preparation_member_id(
                        batch.parse().unwrap(),
                        capture,
                        source,
                        1,
                    ),
                    capture_id: capture,
                    source_representation_id: source,
                    track_position: 1,
                    title: "Track".into(),
                    reason: "fixture".into(),
                }],
                created_at: Utc::now(),
            },
        );
        w.sql(
            "INSERT INTO private.processing_jobs(job_id,frozen_input) VALUES(?1,?2)",
            &[&batch, &serde_json::to_string(&frozen).unwrap()],
        );
        let listed = w.blockers();
        assert_eq!(listed.len(), 1, "{listed:#?}");
        assert_eq!(listed[0].id, batch);
        assert!(
            listed[0].description.contains("1 step"),
            "{}",
            listed[0].description
        );
        w.cancel(Task, &batch, &context()).unwrap();
        // The batch cancel leaves the phase; a plain job cancel would have
        // set it to "cancelled".
        assert_eq!(w.state(&batch), ("cancelled".into(), "working".into()));
        w.sql(
            "UPDATE private.jobs SET state='cancelled' WHERE id=?1",
            &[&step],
        );

        // A step of a parent with its own children list: listed under it.
        let parent = w.job("digital_batch", "queued", false);
        let child = w.job("digital_album_matching", "queued", false);
        w.sql(
            "INSERT INTO private.digital_children(parent,child) VALUES(?1,?2)",
            &[&parent, &child],
        );
        let listed = w.blockers();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, parent);
        w.cancel(Task, &parent, &context()).unwrap();
        w.sql(
            "UPDATE private.jobs SET state='cancelled' WHERE id=?1",
            &[&child],
        );

        // A check another import also waits for can't be stopped here.
        let shared = w.job("processing_operation", "running", true);
        let other = w.other.to_string();
        w.sql(
            "INSERT INTO private.scan_admissions(job_id,scan_key) VALUES(?1,'key')",
            &[&shared],
        );
        w.sql(
            "INSERT INTO private.scan_requests(job_id,kind,owner) VALUES(?1,'direct',?2),(?1,'import',?3)",
            &[&shared, &other, &ImportId::new().to_string()],
        );
        let listed = w.blockers();
        assert!(!listed[0].can_cancel);
        assert!(
            listed[0]
                .cancel_unavailable
                .as_deref()
                .unwrap()
                .contains("same check")
        );
        assert!(matches!(
            w.cancel(Task, &shared, &context()),
            Err(Error::Invalid(_))
        ));
        assert_eq!(w.state(&shared).0, "running");
        w.sql(
            "UPDATE private.jobs SET state='completed' WHERE id=?1",
            &[&shared],
        );

        // Someone else's browser import: the only copy of its files is on
        // the server, which the confirmation says.
        let timestamp = Utc::now();
        let record = collector_app::ImportRecord {
            user_id: w.other,
            view: collector_app::ImportView {
                id: ImportId::new(),
                revision: 1,
                collection_id: w.collection,
                source: collector_app::ImportSourceSummary {
                    kind: collector_app::ImportSourceKind::Browser,
                    label: None,
                    package_name: "disc-one".into(),
                },
                files: vec![collector_app::ImportDeclaredFile {
                    album_selected: None,
                    album_disc_position: None,
                    album_display_position: None,
                    visibility: Default::default(),
                    name: "track01.bin".into(),
                    bytes: ByteLength(4),
                    received_bytes: ByteLength(0),
                    digest: None,
                }],
                capture_id: CaptureId::new(),
                representation_id: RepresentationId::new(),
                association: CaptureAssociation::default(),
                expected_item_revision: None,
                candidates: vec![],
                limitations: vec![],
                review: None,
                analysis_job_id: None,
                phase: collector_app::ImportPhase::AwaitingReview,
                created_at: timestamp,
                updated_at: timestamp,
            },
        };
        let import = collector_app::ProvisionalImportPort::create_import(w.store.as_ref(), record)
            .unwrap()
            .view
            .id;
        let listed = w.blockers();
        assert_eq!((listed.len(), listed[0].kind), (1, Import));
        assert!(
            listed[0].description.contains("only copy"),
            "{}",
            listed[0].description
        );
        assert_eq!(listed[0].started_by.as_deref(), Some("curator"));
        let listed_collection = w
            .service
            .managed_collections(&w.owner, true)
            .unwrap()
            .collections
            .into_iter()
            .find(|c| c.id == w.collection)
            .unwrap();
        assert!(listed_collection.can_manage && !listed_collection.can_delete);
        assert_eq!(listed_collection.blocking_work, Some(1));
        w.cancel(Import, &import.to_string(), &context()).unwrap();
        assert!(w.blockers().is_empty());
        assert!(
            w.service
                .managed_collections(&w.owner, true)
                .unwrap()
                .collections
                .iter()
                .any(|c| c.id == w.collection && c.can_delete && c.blocking_work == Some(0))
        );
    }

    #[test]
    fn a_failing_removal_is_shown_to_those_who_may_see_it() {
        let w = work_fixture();
        let stranger = Principal {
            user_id: w
                .store
                .create_user("stranger", "a long test password", false)
                .unwrap(),
            administrator: false,
            device_id: None,
        };
        let authenticated = collector_app::AuthenticatedPrincipal {
            principal: w.owner.clone(),
            credential_kind: collector_app::CredentialKind::TestLocal,
            authenticated_at: Utc::now(),
        };
        w.service
            .delete_collection(
                &authenticated,
                w.collection,
                collector_app::DeleteCollectionCommand {
                    confirm_name: "Doomed".into(),
                    confirm_entry_count: 1,
                },
                true,
            )
            .unwrap();
        fs::create_dir_all(w.store.archive.join(TRASH)).unwrap();
        let blocker = w
            .store
            .archive
            .join(TRASH)
            .join(format!("collection-{}", w.collection));
        fs::write(&blocker, b"in the way").unwrap();
        for _ in 0..2 {
            assert!(
                w.service
                    .finish_collection_deletions(&|| false, true)
                    .unwrap()
            );
        }
        let shown = w.service.managed_collections(&w.owner, false).unwrap();
        assert_eq!(shown.being_removed.len(), 1);
        assert_eq!(shown.being_removed[0].name, "Doomed");
        assert!(shown.being_removed[0].problem.is_some());
        assert!(
            w.service
                .managed_collections(&stranger, false)
                .unwrap()
                .being_removed
                .is_empty()
        );
        let refused = w
            .store
            .export_archive(&w._root.path().join("export"))
            .unwrap_err();
        assert!(refused.to_string().contains("Doomed--"), "{refused}");
        fs::remove_file(&blocker).unwrap();
        assert!(
            !w.service
                .finish_collection_deletions(&|| false, true)
                .unwrap()
        );
        assert!(
            w.service
                .managed_collections(&w.owner, false)
                .unwrap()
                .being_removed
                .is_empty()
        );
    }

    #[test]
    fn the_confirmation_shows_the_name_to_type_without_invisible_characters() {
        let w = work_fixture();
        let odd = Catalog::create_collection(
            w.store.as_ref(),
            w.owner.user_id,
            Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: "Cafe\u{301}\u{200B} shelf".into(),
                created_at: Utc::now(),
                binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
            },
        )
        .unwrap();
        let preview = w
            .service
            .collection_deletion_preview(&w.owner, odd.id, true)
            .unwrap();
        assert_eq!(preview.name, "Café shelf");
        // A grant on an id that never existed is "not found", not "deleted".
        assert!(matches!(
            Catalog::grant(w.store.as_ref(), CollectionId::new(), w.other, Role::Viewer),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn a_batch_over_many_entries_is_one_row_and_cancelling_it_stops_its_work() {
        use collector_app::CollectionWorkKind::Batch;
        let w = work_fixture();
        let batch = JobId::new();
        let member_job = w.job("metadata_resolution", "queued", false);
        let now = Utc::now();
        let record = collector_app::PrivateBulkLibrary {
            user_id: w.other,
            summary: collector_app::BulkLibrarySummary {
                profile: ConversionProfile::Flac,
                id: batch,
                kind: collector_app::BulkLibraryKind::Metadata,
                metadata_mode: collector_app::MetadataBatchMode::Lookup,
                state: collector_app::BulkLibraryState::Accepted,
                selected: 1,
                tracks: 0,
                already_ready: 0,
                excluded: 0,
                succeeded: 0,
                failed: 0,
                pending: 1,
                source_bytes: ByteLength(0),
                collection_ids: vec![],
                plans_during_admission: false,
                can_start: false,
                can_cancel: true,
                can_retry: false,
                admission_error: None,
                created_at: now,
                updated_at: now,
            },
        };
        let member = collector_app::FrozenBulkLibraryMember {
            view: collector_app::BulkLibraryMemberView {
                position: 0,
                item_id: w.item,
                collection_id: w.collection,
                title: "Entry".into(),
                artwork_asset_id: None,
                state: collector_app::BulkMemberState::Queued,
                reason: None,
                job_id: Some(member_job.parse().unwrap()),
                tracks: 0,
                already_ready: 0,
            },
            item: None,
            input: None,
            preparation: None,
        };
        let batch_id = batch.to_string();
        w.sql(
            "INSERT INTO private.jobs(id,user_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
             VALUES(?1,?2,'bulk_library','running','admitting',0,1,1,1,1,'{}',0)",
            &[&batch_id, &w.other.to_string()],
        );
        w.sql(
            "INSERT INTO private.bulk_library(id,user_id,state,record) VALUES(?1,?2,'accepted',?3)",
            &[
                &batch_id,
                &w.other.to_string(),
                &serde_json::to_string(&record).unwrap(),
            ],
        );
        w.sql(
            "INSERT INTO private.bulk_library_members(batch_id,position,collection_id,item_id,state,job_id,record) VALUES(?1,0,?2,?3,'queued',?4,?5)",
            &[&batch_id, &w.collection.to_string(), &w.item.to_string(), &member_job, &serde_json::to_string(&member).unwrap()],
        );
        let listed = w.blockers();
        assert_eq!(listed.len(), 1, "{listed:#?}");
        assert_eq!(
            (listed[0].kind, listed[0].id.as_str()),
            (Batch, batch_id.as_str())
        );
        assert!(
            listed[0].description.contains("1 entry still to do"),
            "{}",
            listed[0].description
        );
        let shown = w
            .service
            .managed_collections(&w.owner, true)
            .unwrap()
            .collections
            .into_iter()
            .find(|c| c.id == w.collection)
            .unwrap();
        assert_eq!(shown.blocking_work, Some(1));
        w.cancel(Batch, &batch_id, &context()).unwrap();
        assert_eq!(w.state(&member_job).0, "cancelled");
    }

    #[test]
    fn a_leftover_step_of_a_stopped_extra_formats_batch_is_cancelled_through_it() {
        use collector_app::CollectionWorkKind::Task;
        let w = work_fixture();
        let batch = w.job("music_derivative_batch", "failed", false);
        let step = w.job("music_derivative", "queued", false);
        w.sql(
            "INSERT INTO private.preparation_members(batch_id,job_id) VALUES(?1,?2)",
            &[&batch, &step],
        );
        let (capture, source) = (CaptureId::new(), RepresentationId::new());
        let frozen = collector_app::FrozenJobInput::DerivativeBatch(
            collector_app::FrozenDerivativeBatchJob {
                batch_id: batch.parse().unwrap(),
                user_id: w.other,
                collection_id: w.collection,
                collection_binding: CollectionBinding::Assigned {
                    module: ModuleId("org.junk.music".into()),
                },
                item_id: w.item,
                profile: ConversionProfile::Flac,
                members: vec![collector_app::FrozenPreparationMember::Ineligible {
                    member_id: collector_app::preparation_member_id(
                        batch.parse().unwrap(),
                        capture,
                        source,
                        1,
                    ),
                    capture_id: capture,
                    source_representation_id: source,
                    track_position: 1,
                    title: "Track".into(),
                    reason: "fixture".into(),
                }],
                created_at: Utc::now(),
            },
        );
        w.sql(
            "INSERT INTO private.processing_jobs(job_id,frozen_input) VALUES(?1,?2)",
            &[&batch, &serde_json::to_string(&frozen).unwrap()],
        );
        let listed = w.blockers();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, step);
        assert!(listed[0].can_cancel);
        w.cancel(Task, &step, &context()).unwrap();
        assert_eq!(w.state(&step).0, "cancelled");
        assert!(w.blockers().is_empty());
    }

    #[test]
    fn a_failing_removal_waits_on_its_own_and_keeps_when_its_problem_began() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, _) = fixture(root.path());
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        // Both deleted; only the first can't be removed.
        for collection in [doomed, kept] {
            let plan = plan_for(&store, collection);
            step_one(&store, &plan);
        }
        fs::create_dir_all(store.archive.join(TRASH)).unwrap();
        let blocker = store
            .archive
            .join(TRASH)
            .join(format!("collection-{doomed}"));
        fs::write(&blocker, b"in the way").unwrap();
        assert!(store.finish_collection_purges(&|| false, false).unwrap());
        // The other one was removed regardless.
        assert_eq!(saved_plans(&lock(&store.db).unwrap()).unwrap().len(), 1);
        let status = |store: &Store| {
            let removal = store.collections_being_removed().unwrap().pop().unwrap();
            (
                removal.failed_at.unwrap(),
                removal.last_tried_at.unwrap(),
                removal.location,
            )
        };
        let (began, tried, location) = status(&store);
        assert!(location.starts_with("collections/"), "{location}");
        // Not due yet: skipped, nothing changes.
        assert!(store.finish_collection_purges(&|| false, false).unwrap());
        assert_eq!(status(&store).1, tried);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        // Tried again (ignoring the wait): same problem, same start.
        assert!(store.finish_collection_purges(&|| false, true).unwrap());
        let (began_again, tried_again, _) = status(&store);
        assert_eq!(began_again, began);
        assert!(tried_again > tried);
        fs::remove_file(&blocker).unwrap();
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
    }

    #[test]
    fn stored_answers_are_cleared_in_the_background_step_not_in_the_transaction() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, kept_item) = fixture(root.path());
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let doomed_item: String = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT id FROM items WHERE collection_id=?",
                [doomed.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let answer = |key: &str, result: String| {
            lock(&store.db)
                .unwrap()
                .execute(
                    "INSERT INTO private.command_receipts(user_id,api_major,operation,idempotency_key,request_sha256,state,result,created_at,updated_at)
                     VALUES(?1,1,'test',?2,'digest','completed',?3,1,1)",
                    params![UserId::new().to_string(), key, result],
                )
                .unwrap();
        };
        answer("entry", format!("{{\"item_id\":\"{doomed_item}\"}}"));
        answer(
            "upper",
            format!("{{\"id\":\"{}\"}}", doomed.to_string().to_uppercase()),
        );
        answer(
            "kept",
            format!("{{\"item_id\":\"{kept_item}\",\"collection\":\"{kept}\"}}"),
        );
        let plan = plan_for(&store, doomed);
        step_one(&store, &plan);
        let count = |store: &Store| -> i64 {
            lock(&store.db)
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM private.command_receipts WHERE operation='test'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(count(&store), 3, "step one leaves stored answers alone");
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        assert_eq!(count(&store), 1);
    }

    /// Run with `cargo test -p collector-store --lib -- --ignored stored_answer_cleanup_scales`.
    #[test]
    #[ignore]
    fn stored_answer_cleanup_scales() {
        let root = tempfile::tempdir().unwrap();
        let (doomed, _, _) = fixture(root.path());
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        {
            let db = lock(&store.db).unwrap();
            for _ in 0..2_000 {
                db.execute(
                    "INSERT INTO private.purged_items(item_id,collection_id,purged_at) VALUES(?1,?2,0)",
                    params![ItemId::new().to_string(), doomed.to_string()],
                )
                .unwrap();
            }
            for index in 0..5_000 {
                db.execute(
                    "INSERT INTO private.command_receipts(user_id,api_major,operation,idempotency_key,request_sha256,state,result,created_at,updated_at)
                     VALUES(?1,1,'test',?2,'digest','completed',?3,1,1)",
                    params![
                        UserId::new().to_string(),
                        index.to_string(),
                        format!("{{\"item_id\":\"{}\",\"padding\":\"{}\"}}", ItemId::new(), "x".repeat(400))
                    ],
                )
                .unwrap();
            }
        }
        let started = std::time::Instant::now();
        assert!(store.forget_stored_answers(doomed, &|| false).unwrap());
        let elapsed = started.elapsed();
        eprintln!("5,000 stored answers against 2,000 deleted entries: {elapsed:?}");
        assert!(elapsed < std::time::Duration::from_secs(5));
    }

    #[test]
    fn imports_a_running_folder_import_admitted_are_counted_under_it() {
        use collector_app::CollectionWorkKind::FolderImport;
        let w = work_fixture();
        let intake = JobId::new().to_string();
        w.sql(
            "INSERT INTO private.intake_sessions(id,user_id,collection_id,state,record) VALUES(?1,?2,?3,'accepted','{}')",
            &[&intake, &w.other.to_string(), &w.collection.to_string()],
        );
        let timestamp = Utc::now();
        let import = collector_app::ProvisionalImportPort::create_import(
            w.store.as_ref(),
            collector_app::ImportRecord {
                user_id: w.other,
                view: collector_app::ImportView {
                    id: ImportId::new(),
                    revision: 1,
                    collection_id: w.collection,
                    source: collector_app::ImportSourceSummary {
                        kind: collector_app::ImportSourceKind::Browser,
                        label: None,
                        package_name: "disc".into(),
                    },
                    files: vec![collector_app::ImportDeclaredFile {
                        album_selected: None,
                        album_disc_position: None,
                        album_display_position: None,
                        visibility: Default::default(),
                        name: "track.bin".into(),
                        bytes: ByteLength(4),
                        received_bytes: ByteLength(0),
                        digest: None,
                    }],
                    capture_id: CaptureId::new(),
                    representation_id: RepresentationId::new(),
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                    candidates: vec![],
                    limitations: vec![],
                    review: None,
                    analysis_job_id: None,
                    phase: collector_app::ImportPhase::Staging,
                    created_at: timestamp,
                    updated_at: timestamp,
                },
            },
        )
        .unwrap()
        .view
        .id
        .to_string();
        w.sql(
            "INSERT INTO private.intake_members(intake_id,position,file_count,import_id,record) VALUES(?1,0,1,?2,'{}')",
            &[&intake, &import],
        );
        let listed = w.blockers();
        assert_eq!(listed.len(), 1, "{listed:#?}");
        assert_eq!(
            (listed[0].kind, listed[0].id.as_str()),
            (FolderImport, intake.as_str())
        );
        assert!(
            listed[0].description.contains("1 folder still to do"),
            "{}",
            listed[0].description
        );
        let shown = w
            .service
            .managed_collections(&w.owner, true)
            .unwrap()
            .collections
            .into_iter()
            .find(|c| c.id == w.collection)
            .unwrap();
        assert_eq!(shown.blocking_work, Some(1));
    }

    /// Lets any deletion through; the policy itself is tested elsewhere.
    struct AllowAll;
    impl CollectionDeletionPolicy for AllowAll {
        fn check(
            &self,
            _: &CollectionFacts,
            _: &CollectionActivity,
            _: CollectionAccess,
        ) -> Result<()> {
            Ok(())
        }
    }

    /// A collection to delete with something in every kind of place a
    /// deletion has to clear: an uploaded file (and its upload folder), a
    /// finished import with a scratch folder, job history, a stored answer,
    /// and an entry deletion that never finished.
    struct Doomed {
        root: tempfile::TempDir,
        doomed: CollectionId,
        kept: CollectionId,
        kept_item: ItemId,
        owner: UserId,
    }

    fn doomed_fixture() -> Doomed {
        let root = tempfile::tempdir().unwrap();
        let (doomed, kept, kept_item) = fixture(root.path());
        let store =
            Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
        let session = store
            .login("owner", "a long test password", "fixture")
            .unwrap()
            .1;
        let owner = session.principal.clone();
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let item: ItemId = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT id FROM items WHERE collection_id=?",
                [doomed.to_string()],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
            .parse()
            .unwrap();
        let current = Catalog::item(store.as_ref(), item).unwrap();
        let upload = service
            .create_upload(
                &owner,
                item,
                current.revision,
                vec![collector_app::UploadFile {
                    visibility: Default::default(),
                    name: "track.bin".into(),
                    bytes: ByteLength(5),
                    sha256: Some(Digest::sha256(b"bytes").hex),
                }],
                &context(),
            )
            .unwrap()
            .id;
        collector_app::ImportPort::upload_chunk(store.as_ref(), upload, 0, 0, b"bytes").unwrap();
        service.commit_upload(&owner, upload, &context()).unwrap();
        let import = ImportId::new().to_string();
        let state = root.path().join("state");
        {
            let db = lock(&store.db).unwrap();
            db.execute(
                "INSERT INTO private.imports(id,user_id,revision,collection_id,source_kind,package_name,files,capture_id,representation_id,candidates,limitations,phase,created_at,updated_at)
                 VALUES(?1,?2,1,?3,'browser','folder','[]',?4,?5,'[]','[]','cancelled',1,1)",
                params![import, owner.user_id.to_string(), doomed.to_string(), CaptureId::new().to_string(), RepresentationId::new().to_string()],
            )
            .unwrap();
            for index in 0..5 {
                db.execute(
                    "INSERT INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
                     VALUES(?1,?2,?3,?4,'integrity_verification','completed','completed',1,1,1,?5,1,json_object('import_id',?6),0)",
                    params![JobId::new().to_string(), owner.user_id.to_string(), doomed.to_string(), item.to_string(), index, import],
                )
                .unwrap();
            }
            db.execute(
                "INSERT INTO private.command_receipts(user_id,api_major,operation,idempotency_key,request_sha256,state,result,created_at,updated_at)
                 VALUES(?1,1,'test','answer','digest','completed',?2,1,1)",
                params![UserId::new().to_string(), format!("{{\"item_id\":\"{item}\"}}")],
            )
            .unwrap();
        }
        fs::create_dir_all(state.join("imports").join(&import)).unwrap();
        fs::write(state.join("imports").join(&import).join("staged.bin"), b"x").unwrap();
        Doomed {
            owner: owner.user_id,
            root,
            doomed,
            kept,
            kept_item,
        }
    }

    impl Doomed {
        /// An entry deletion in this collection that stopped part way, with
        /// a folder it had moved aside.
        fn stick_entry_deletion(&self) {
            let state = self.root.path().join("state");
            let item: String = rusqlite::Connection::open(state.join("catalog.sqlite"))
                .unwrap()
                .query_row(
                    "SELECT id FROM items WHERE collection_id=?",
                    [self.doomed.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            let doomed = self.doomed;
            let root = &self.root;
            // An entry deletion in this collection that stopped part way.
            let plan = serde_json::json!({
                "item_id": item, "collection_id": doomed, "items": [], "folders": [], "groups": [],
                "captures": [], "assets": [], "evidence": [], "recipes": [], "processing": [],
                "processing_groups": [], "imports": [], "jobs": [], "edit": null,
            });
            rusqlite::Connection::open(state.join("private.sqlite"))
                .unwrap()
                .execute(
                    "INSERT INTO item_purge_runs(item_id,collection_id,phase,plan,updated_at) VALUES(?,?,'rows_deleted',?,0)",
                    params![item, doomed.to_string(), plan.to_string()],
                )
                .unwrap();
            let trash = root.path().join("archive").join(TRASH).join(&item);
            fs::create_dir_all(&trash).unwrap();
            fs::write(trash.join("left-behind"), b"x").unwrap();
        }
    }

    impl Doomed {
        fn open(&self) -> Store {
            Store::open(
                self.root.path().join("archive"),
                self.root.path().join("state"),
            )
            .unwrap()
        }

        fn whole(&self, store: &Store) -> bool {
            if Catalog::collection(store, self.doomed).is_err() {
                return false;
            }
            assert_eq!(
                Catalog::role(store, self.owner, self.doomed).unwrap(),
                Role::Owner
            );
            let entries: i64 = lock(&store.db)
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM items WHERE collection_id=?",
                    [self.doomed.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(entries, 1);
            assert!(saved_plans(&lock(&store.db).unwrap()).unwrap().is_empty());
            true
        }

        fn gone(&self, store: &Store) {
            assert!(matches!(
                Catalog::collection(store, self.doomed),
                Err(Error::NotFound)
            ));
            assert!(Catalog::role(store, self.owner, self.doomed).is_err());
        }

        fn kept_fine(&self, store: &Store) {
            assert!(Catalog::collection(store, self.kept).is_ok());
            assert!(Catalog::item(store, self.kept_item).is_ok());
        }

        /// Nothing is left that nothing will finish.
        fn clean(&self, store: &Store) {
            let archive = self.root.path().join("archive");
            let state = self.root.path().join("state");
            assert!(
                !archive.join(TRASH).exists(),
                "something was left in .purge"
            );
            assert_eq!(
                fs::read_dir(state.join("item-purges"))
                    .map(|d| d.count())
                    .unwrap_or(0),
                0
            );
            let db = lock(&store.db).unwrap();
            let left: i64 = db
                .query_row(
                    "SELECT (SELECT count(*) FROM private.collection_purges)
                          + (SELECT count(*) FROM private.collection_purge_imports)
                          + (SELECT count(*) FROM private.jobs WHERE collection_id=?1)
                          + (SELECT count(*) FROM private.command_receipts WHERE operation='test')",
                    [self.doomed.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "rows were left behind");
            assert_eq!(fs::read_dir(state.join("imports")).unwrap().count(), 0);
        }

        fn delete(&self, store: &Store) -> Result<()> {
            store.purge_collection(self.doomed, self.owner, &AllowAll)?;
            if store.finish_collection_purges(&|| false, true)? {
                return Err(Error::Storage("removal not finished".into()));
            }
            Ok(())
        }
    }

    fn collection_fault_case(faults: &[(&'static str, u32, faults::Mode)]) {
        eprintln!("collection fault case {faults:?}");
        let d = doomed_fixture();
        let store = d.open();
        d.stick_entry_deletion();
        faults::arm(faults);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.delete(&store)));
        faults::disarm();
        let label = format!("{faults:?}");
        match &outcome {
            Ok(Ok(())) => {
                d.gone(&store);
                d.clean(&store);
            }
            // Refused or failed in step one: nothing happened. Failed in the
            // background: gone, with the rest pending.
            Ok(Err(_)) => {
                if !d.whole(&store) {
                    d.gone(&store);
                }
            }
            Err(_) => {}
        }
        d.kept_fine(&store);
        drop(store);
        // The server starts, the background step finishes, and the catalog
        // matches the files.
        let store = d.open();
        assert!(
            !store.finish_collection_purges(&|| false, true).unwrap(),
            "{label}"
        );
        let whole = d.whole(&store);
        if !whole {
            d.gone(&store);
            d.clean(&store);
        }
        d.kept_fine(&store);
        store.reindex().unwrap();
        assert_eq!(d.whole(&store), whole, "{label}: rebuild disagrees");
        // A later delete works.
        if whole {
            d.delete(&store).unwrap();
            d.gone(&store);
            d.clean(&store);
        }
        drop(store);
        d.open();
    }

    #[test]
    fn every_failure_point_of_a_collection_deletion_leaves_it_whole_or_gone() {
        let d = doomed_fixture();
        let store = d.open();
        d.stick_entry_deletion();
        faults::arm(&[]);
        d.delete(&store).unwrap();
        let steps = faults::steps(&faults::disarm());
        d.clean(&store);
        let names = steps.iter().map(|(name, _)| *name).collect::<BTreeSet<_>>();
        for expected in [
            "collection.unlist",
            "collection.plan_write",
            "collection.commit",
            "collection.move",
            "collection.tree",
            "collection.jobs",
            "collection.scratch",
            "collection.answers",
            "collection.entry_plans",
            "collection.plan_remove",
        ] {
            assert!(
                names.contains(expected),
                "{expected} was not reached: {steps:?}"
            );
        }
        for name in [
            "collection.unlist",
            "collection.commit",
            "collection.move",
            "collection.plan_remove",
        ] {
            for mode in [faults::Mode::Fail, faults::Mode::Crash] {
                collection_fault_case(&[(name, 1, mode)]);
            }
        }
    }

    /// Run with `cargo test -p collector-store --lib -- --ignored step_one_does_not_grow_with_job_history --nocapture`.
    #[test]
    #[ignore]
    fn step_one_does_not_grow_with_job_history() {
        let d = doomed_fixture();
        let store = d.open();
        lock(&store.db)
            .unwrap()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300000)
                 INSERT INTO private.jobs(id,user_id,collection_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
                 SELECT lower(hex(randomblob(4)))||'-'||lower(hex(randomblob(2)))||'-7'||substr(lower(hex(randomblob(2))),2)||'-8'||substr(lower(hex(randomblob(2))),2)||'-'||lower(hex(randomblob(6))),
                        ?1,?2,'music_derivative','completed','completed',1,1,1,i,i,'{}',0 FROM n",
                params![d.owner.to_string(), d.doomed.to_string()],
            )
            .unwrap();
        let started = std::time::Instant::now();
        store
            .purge_collection(d.doomed, d.owner, &AllowAll)
            .unwrap();
        let step_one = started.elapsed();
        let plan: i64 = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT length(record) FROM private.collection_purges",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let started = std::time::Instant::now();
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        let background = started.elapsed();
        eprintln!(
            "300,000 jobs: step one {step_one:?}, plan {plan} bytes, background {background:?}"
        );
        assert!(step_one < std::time::Duration::from_secs(1));
        assert!(plan < 4096);
        d.clean(&store);
    }

    #[test]
    fn whole_ids_only_match_in_stored_answers() {
        let id = "01a21b1f-247c-76c3-b7f6-9d5d2145cb97";
        assert_eq!(
            uuid_words(&format!("{{\"id\":\"{id}\"}}")).collect::<Vec<_>>(),
            vec![id]
        );
        for text in [format!("x{id}"), format!("{id}x"), format!("prefix-{id}")] {
            assert!(uuid_words(&text).next().is_none(), "{text}");
        }
    }

    #[test]
    fn an_unreadable_plan_is_shown_hidden_and_blocks_export() {
        let d = doomed_fixture();
        let store = d.open();
        store
            .purge_collection(d.doomed, d.owner, &AllowAll)
            .unwrap();
        lock(&store.db)
            .unwrap()
            .execute(
                "UPDATE private.collection_purges SET record='not a plan'",
                [],
            )
            .unwrap();
        let service = CollectionService::new(
            Arc::new(d.open_again(store)),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let owner = Principal {
            user_id: d.owner,
            administrator: false,
            device_id: None,
        };
        let listed = service.managed_collections(&owner, false).unwrap();
        assert_eq!(listed.being_removed.len(), 1);
        assert!(listed.being_removed[0].problem.is_some());
        // The raw error is for administrators only.
        assert!(listed.being_removed[0].problem_details.is_none());
        assert!(listed.collections.iter().all(|c| c.id != d.doomed));
    }

    impl Doomed {
        fn open_again(&self, store: Store) -> Store {
            drop(store);
            let store = self.open();
            let export = self.root.path().join("export");
            assert!(matches!(
                store.export_archive(&export),
                Err(Error::Unavailable(_))
            ));
            assert!(!export.exists());
            store
        }
    }

    #[test]
    fn a_deleted_collections_job_history_stays_hidden_until_it_is_removed() {
        let d = doomed_fixture();
        let store = Arc::new(d.open());
        let service = CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        );
        let owner = Principal {
            user_id: d.owner,
            administrator: true,
            device_id: None,
        };
        let listed = |service: &CollectionService| {
            service
                .work_history(&owner, Default::default())
                .unwrap()
                .items
                .into_iter()
                .filter(|entry| entry.collection_id == Some(d.doomed))
                .count()
        };
        assert!(listed(&service) > 0);
        store
            .purge_collection(d.doomed, d.owner, &AllowAll)
            .unwrap();
        // Step one leaves the job rows for the background step...
        let left: i64 = lock(&store.db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM private.jobs WHERE collection_id=?",
                [d.doomed.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(left > 0);
        // ...but nobody sees them.
        assert_eq!(listed(&service), 0);
        assert!(
            service
                .job_page(&owner, None, Some(100))
                .unwrap()
                .items
                .iter()
                .all(|job| job.collection_id != Some(d.doomed))
        );
        assert!(!store.finish_collection_purges(&|| false, true).unwrap());
        d.clean(&store);
    }
}
