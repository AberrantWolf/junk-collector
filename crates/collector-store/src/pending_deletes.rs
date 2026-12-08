//! Unified transient & finished deletion state in `private.pending_deletes`.
//!
//! Replaces the 8 separate purge tables (`purged_items`, `purged_captures`,
//! `item_purge_runs`, `purged_collections`, `collection_purges`,
//! `collection_purge_imports`, `asset_purges`, `retired_capture_stages`) while
//! preserving crash-safe recovery, retry access checks, and tombstone history.
use super::*;

pub(crate) const KIND_ITEM_RUN: &str = "item_run";
pub(crate) const KIND_PURGED_ITEM: &str = "purged_item";
pub(crate) const KIND_PURGED_CAPTURE: &str = "purged_capture";
pub(crate) const KIND_ASSET: &str = "asset";

fn private_table_exists(tx: &Connection, name: &str) -> Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM private.sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(storage)
}

fn private_table_has_column(tx: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = tx
        .prepare(&format!("PRAGMA private.table_info({table})"))
        .map_err(storage)?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?
        .into_iter()
        .any(|name| name == column);
    Ok(exists)
}

pub(crate) fn install(db: &mut Connection) -> Result<()> {
    let tx = db.transaction().map_err(storage)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.pending_deletes (
           kind TEXT NOT NULL CHECK(kind IN (
             'item_run',
             'purged_item',
             'purged_capture',
             'collection_run',
             'purged_collection',
             'collection_import',
             'asset',
             'retired_stage'
           )),
           id TEXT NOT NULL,
           collection_id TEXT,
           item_id TEXT,
           phase TEXT CHECK(phase IS NULL OR phase IN ('planned','moved','rows_deleted','files_removed')),
           done INTEGER NOT NULL DEFAULT 0,
           payload TEXT NOT NULL DEFAULT '{}',
           updated_at INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(kind, id)
         );
         CREATE INDEX IF NOT EXISTS private.pending_deletes_collection
           ON pending_deletes(kind, collection_id);
         CREATE INDEX IF NOT EXISTS private.pending_deletes_item
           ON pending_deletes(kind, item_id);",
    )
    .map_err(storage)?;

    if private_table_exists(&tx, "purged_items")? {
        let has_req = private_table_has_column(&tx, "purged_items", "requested_by")?;
        let has_plan = private_table_has_column(&tx, "purged_items", "plan")?;
        let payload_expr = match (has_req, has_plan) {
            (true, true) => "json_object('requested_by',requested_by,'plan',plan)",
            (true, false) => "json_object('requested_by',requested_by,'plan',NULL)",
            (false, true) => "json_object('requested_by',NULL,'plan',plan)",
            (false, false) => "json_object('requested_by',NULL,'plan',NULL)",
        };
        tx.execute_batch(&format!(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'purged_item',item_id,collection_id,item_id,NULL,1,{payload_expr},purged_at
               FROM private.purged_items;
             DROP TABLE private.purged_items;"
        ))
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "purged_captures")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'purged_capture',capture_id,collection_id,item_id,NULL,1,
                    json_object('requested_by',requested_by,'plan',plan),purged_at
               FROM private.purged_captures;
             DROP TABLE private.purged_captures;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "item_purge_runs")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'item_run',item_id,collection_id,item_id,phase,0,
                    json_object('plan',plan,'hidden',hidden,'failure',failure),updated_at
               FROM private.item_purge_runs;
             DROP TABLE private.item_purge_runs;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "purged_collections")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'purged_collection',collection_id,collection_id,NULL,NULL,1,
                    json_object('name',name,'record',record),purged_at
               FROM private.purged_collections;
             DROP TABLE private.purged_collections;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "collection_purges")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'collection_run',collection_id,collection_id,NULL,NULL,0,
                    json_object(
                      'record',record,
                      'failure',failure,
                      'failed_at',failed_at,
                      'last_tried_at',last_tried_at,
                      'attempts',attempts,
                      'next_attempt_at',next_attempt_at
                    ),
                    COALESCE(last_tried_at,failed_at,0)
               FROM private.collection_purges;
             DROP TABLE private.collection_purges;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "collection_purge_imports")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'collection_import',collection_id || ':' || import_id,collection_id,NULL,NULL,0,import_id,0
               FROM private.collection_purge_imports;
             DROP TABLE private.collection_purge_imports;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "asset_purges")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'asset',asset_id,collection_id,NULL,NULL,done,
                    json_object('plan',plan,'freed',freed),updated_at
               FROM private.asset_purges;
             DROP TABLE private.asset_purges;",
        )
        .map_err(storage)?;
    }

    if private_table_exists(&tx, "retired_capture_stages")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO private.pending_deletes(kind,id,collection_id,item_id,phase,done,payload,updated_at)
             SELECT 'retired_stage',directory,NULL,NULL,NULL,0,'{}',0
               FROM private.retired_capture_stages;
             DROP TABLE private.retired_capture_stages;",
        )
        .map_err(storage)?;
    }

    tx.commit().map_err(storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_all_eight_legacy_purge_tables_losslessly() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("ATTACH DATABASE ':memory:' AS private;")
            .unwrap();
        db.execute_batch(
            "CREATE TABLE private.purged_items(item_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, purged_at INTEGER NOT NULL, requested_by TEXT, plan TEXT);
             CREATE TABLE private.purged_captures(capture_id TEXT PRIMARY KEY, item_id TEXT NOT NULL, collection_id TEXT NOT NULL, purged_at INTEGER NOT NULL, requested_by TEXT, plan TEXT NOT NULL);
             CREATE TABLE private.item_purge_runs(item_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, phase TEXT NOT NULL, plan TEXT NOT NULL, hidden INTEGER NOT NULL DEFAULT 0, failure TEXT, updated_at INTEGER NOT NULL);
             CREATE TABLE private.purged_collections(collection_id TEXT PRIMARY KEY, name TEXT NOT NULL, purged_at INTEGER NOT NULL, record TEXT NOT NULL);
             CREATE TABLE private.collection_purges(collection_id TEXT PRIMARY KEY, record TEXT NOT NULL, failure TEXT, failed_at INTEGER, last_tried_at INTEGER, attempts INTEGER NOT NULL DEFAULT 0, next_attempt_at INTEGER);
             CREATE TABLE private.collection_purge_imports(collection_id TEXT NOT NULL, import_id TEXT NOT NULL, PRIMARY KEY(collection_id,import_id));
             CREATE TABLE private.asset_purges(asset_id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, plan TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0, freed INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE private.retired_capture_stages(directory TEXT PRIMARY KEY);
             INSERT INTO private.purged_items VALUES('i1','c1',10,'u1','{}');
             INSERT INTO private.purged_captures VALUES('cap1','i2','c1',11,'u1','{}');
             INSERT INTO private.item_purge_runs VALUES('i3','c1','moved','{}',1,'err',12);
             INSERT INTO private.purged_collections VALUES('c2','Old',13,'{}');
             INSERT INTO private.collection_purges VALUES('c2','{}','fail',14,15,2,16);
             INSERT INTO private.collection_purge_imports VALUES('c2','imp1');
             INSERT INTO private.asset_purges VALUES('a1','c1','{}',0,1234,17);
             INSERT INTO private.retired_capture_stages VALUES('stage/dir');",
        )
        .unwrap();

        install(&mut db).unwrap();

        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM private.pending_deletes", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 8);
        let (req, plan): (Option<String>, Option<String>) = db
            .query_row(
                "SELECT json_extract(payload,'$.requested_by'),json_extract(payload,'$.plan')
                 FROM private.pending_deletes WHERE kind='purged_item' AND id='i1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(req.as_deref(), Some("u1"));
        assert_eq!(plan.as_deref(), Some("{}"));
        let (phase, hidden, failure): (String, i64, String) = db
            .query_row(
                "SELECT phase,json_extract(payload,'$.hidden'),json_extract(payload,'$.failure')
                 FROM private.pending_deletes WHERE kind='item_run' AND id='i3'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (phase.as_str(), hidden, failure.as_str()),
            ("moved", 1, "err")
        );
        let (attempts, next_attempt): (i64, i64) = db
            .query_row(
                "SELECT json_extract(payload,'$.attempts'),json_extract(payload,'$.next_attempt_at')
                 FROM private.pending_deletes WHERE kind='collection_run' AND id='c2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((attempts, next_attempt), (2, 16));
        let freed: i64 = db
            .query_row(
                "SELECT json_extract(payload,'$.freed') FROM private.pending_deletes WHERE kind='asset' AND id='a1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(freed, 1234);
        let stage_exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.pending_deletes WHERE kind='retired_stage' AND id='stage/dir')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(stage_exists);
        for legacy in [
            "purged_items",
            "purged_captures",
            "item_purge_runs",
            "purged_collections",
            "collection_purges",
            "collection_purge_imports",
            "asset_purges",
            "retired_capture_stages",
        ] {
            assert!(!private_table_exists(&db, legacy).unwrap(), "{legacy}");
        }
    }

    #[test]
    fn migrates_wave4c_coordination_tables_losslessly() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        drop(store);
        // Simulate a pre-Wave-4C private.sqlite at version 24 with the 5 legacy tables populated.
        {
            let db = Connection::open(root.path().join("state/private.sqlite")).unwrap();
            db.execute_batch(
                "INSERT INTO users(id,username,password_hash,administrator,display_name,enabled,revision)
                 VALUES('u-mig','mig','hash',0,'Mig',1,1);
                 INSERT INTO jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested)
                 VALUES('j-mig','u-mig',NULL,NULL,'music_derivative','queued','queued',0,1,1,1,1,'{}',0);
                 INSERT INTO imports(id,user_id,revision,collection_id,source_kind,package_name,files,capture_id,representation_id,candidates,limitations,phase,created_at,updated_at)
                 VALUES('imp-mig','u-mig',1,'col-1','browser','pkg','[]','cap-1','rep-1','[]','[]','staging',1,1);
                 CREATE TABLE item_job_generations(job_id TEXT PRIMARY KEY, generation INTEGER NOT NULL);
                 CREATE TABLE item_import_generations(import_id TEXT PRIMARY KEY, generation INTEGER NOT NULL);
                 CREATE TABLE derivative_direct_requests(job_id TEXT PRIMARY KEY);
                 CREATE TABLE digital_checkpoints(job_id TEXT PRIMARY KEY, record TEXT NOT NULL);
                 CREATE TABLE recovery_prompts(user_id TEXT PRIMARY KEY, answered_at INTEGER NOT NULL);
                 INSERT INTO item_job_generations VALUES('j-mig', 7);
                 INSERT INTO item_import_generations VALUES('imp-mig', 5);
                 INSERT INTO derivative_direct_requests VALUES('j-mig');
                 INSERT INTO digital_checkpoints VALUES('j-mig', '{\"step\":2}');
                 INSERT INTO recovery_prompts VALUES('u-mig', 999);
                 PRAGMA user_version = 24;",
            )
            .unwrap();
        }
        let reopened = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let db = lock(&reopened.db).unwrap();
        let (job_gen, direct, checkpoint): (Option<i64>, i64, Option<String>) = db
            .query_row(
                "SELECT item_generation,direct_request,checkpoint FROM private.jobs WHERE id='j-mig'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (job_gen, direct, checkpoint.as_deref()),
            (Some(7), 1, Some("{\"step\":2}"))
        );
        let imp_gen: Option<i64> = db
            .query_row(
                "SELECT item_generation FROM private.imports WHERE id='imp-mig'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(imp_gen, Some(5));
        let answered: Option<i64> = db
            .query_row(
                "SELECT recovery_prompt_answered_at FROM private.users WHERE id='u-mig'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(answered, Some(999));
        for legacy in [
            "item_job_generations",
            "item_import_generations",
            "derivative_direct_requests",
            "digital_checkpoints",
            "recovery_prompts",
        ] {
            assert!(!private_table_exists(&db, legacy).unwrap(), "{legacy}");
        }
        let version: u32 = db
            .query_row("PRAGMA private.user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, PRIVATE_SCHEMA);
    }
}
