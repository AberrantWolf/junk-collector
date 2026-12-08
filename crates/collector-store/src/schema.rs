use crate::*;

pub(crate) fn migrate_databases(db: &mut Connection) -> Result<()> {
    let private_version: u32 = db
        .query_row("PRAGMA private.user_version", [], |row| row.get(0))
        .map_err(storage)?;
    if private_version > PRIVATE_SCHEMA {
        return Err(Error::Unavailable(format!(
            "private database schema {private_version} is newer than this server"
        )));
    }
    db.execute_batch("CREATE TABLE IF NOT EXISTS private.game_direct_members(request_id TEXT PRIMARY KEY,user_id TEXT NOT NULL,job_id TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS private.game_scan_members(parent TEXT NOT NULL,item_id TEXT NOT NULL,representation_id TEXT NOT NULL,job_id TEXT NOT NULL,PRIMARY KEY(parent,item_id,representation_id));
            CREATE TABLE IF NOT EXISTS private.active_game_catalogs(collection_id TEXT NOT NULL,system TEXT NOT NULL,catalog TEXT NOT NULL,byte_domain TEXT NOT NULL,snapshot_id TEXT NOT NULL,activated_at INTEGER NOT NULL,PRIMARY KEY(collection_id,system,catalog,byte_domain));").map_err(storage)?;
    email_purchases::install(db)?;
    if private_version < 2 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch("
          CREATE TABLE IF NOT EXISTS private.settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS private.users (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL, password_hash TEXT NOT NULL, administrator INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS private.grants (collection_id TEXT NOT NULL, user_id TEXT NOT NULL, role INTEGER NOT NULL, PRIMARY KEY(collection_id,user_id));
          CREATE TABLE IF NOT EXISTS private.sessions (hash TEXT PRIMARY KEY, user_id TEXT NOT NULL, device_id TEXT NOT NULL, label TEXT NOT NULL, expires INTEGER NOT NULL);
          CREATE TABLE IF NOT EXISTS private.jobs (id TEXT PRIMARY KEY, record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS private.passkeys (credential_id TEXT PRIMARY KEY, user_id TEXT NOT NULL, record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS private.activity (user_id TEXT NOT NULL, item_id TEXT NOT NULL, record TEXT NOT NULL, PRIMARY KEY(user_id,item_id));
        ").map_err(storage)?;
        let selected: Option<String> = tx
            .query_row(
                "SELECT id FROM private.users ORDER BY rowid LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(user_id) = selected {
            tx.execute(
                "INSERT OR IGNORE INTO private.settings(key,value) VALUES('default_user_id',?)",
                [user_id],
            )
            .map_err(storage)?;
        }
        tx.execute_batch("PRAGMA private.user_version = 2;")
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 3 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS private.command_receipts (
              user_id TEXT NOT NULL,
              api_major INTEGER NOT NULL,
              operation TEXT NOT NULL,
              idempotency_key TEXT NOT NULL,
              request_sha256 TEXT NOT NULL,
              state TEXT NOT NULL CHECK(state IN ('in_progress','completed')),
              result TEXT,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL,
              PRIMARY KEY(user_id,api_major,operation,idempotency_key)
            );
            PRAGMA private.user_version = 3;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 4 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS private.publication_recovery (
              transaction_id TEXT PRIMARY KEY,
              kind TEXT NOT NULL,
              state TEXT NOT NULL,
              record TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );
            PRAGMA private.user_version = 4;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 5 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "ALTER TABLE private.users ADD COLUMN display_name TEXT NOT NULL DEFAULT '';
            ALTER TABLE private.users ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
            ALTER TABLE private.users ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;
            UPDATE private.users SET display_name=username WHERE display_name='';

            ALTER TABLE private.grants RENAME TO grants_v4;
            CREATE TABLE private.grants (
              collection_id TEXT NOT NULL,
              user_id TEXT NOT NULL,
              role INTEGER NOT NULL,
              revision INTEGER NOT NULL,
              PRIMARY KEY(collection_id,user_id)
            );
            INSERT INTO private.grants(collection_id,user_id,role,revision)
              SELECT collection_id,user_id,role,1 FROM private.grants_v4;
            DROP TABLE private.grants_v4;

            ALTER TABLE private.sessions RENAME TO sessions_v4;
            CREATE TABLE private.sessions (
              hash TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              session_id TEXT UNIQUE NOT NULL,
              label TEXT NOT NULL,
              expires INTEGER NOT NULL,
              authenticated_at INTEGER NOT NULL,
              created_at INTEGER NOT NULL
            );
            INSERT INTO private.sessions(hash,user_id,session_id,label,expires,authenticated_at,created_at)
              SELECT hash,user_id,device_id,label,expires,0,0 FROM private.sessions_v4;
            DROP TABLE private.sessions_v4;

            ALTER TABLE private.passkeys RENAME TO passkeys_v4;
            CREATE TABLE private.passkeys (
              passkey_id TEXT PRIMARY KEY,
              credential_id TEXT UNIQUE NOT NULL,
              user_id TEXT NOT NULL,
              label TEXT NOT NULL,
              revision INTEGER NOT NULL,
              record TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              revoked_at INTEGER
            );

            CREATE TABLE private.recovery_batches (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              invalidated_at INTEGER
            );
            CREATE TABLE private.recovery_codes (
              batch_id TEXT NOT NULL,
              code_hash TEXT NOT NULL,
              consumed_at INTEGER,
              PRIMARY KEY(batch_id,code_hash)
            );
            CREATE TABLE private.security_audit (
              id TEXT PRIMARY KEY,
              user_id TEXT,
              event TEXT NOT NULL,
              metadata TEXT NOT NULL,
              created_at INTEGER NOT NULL
            );",
        )
        .map_err(storage)?;
        let legacy_passkeys = {
            let mut statement = tx
                .prepare("SELECT credential_id,user_id,record FROM private.passkeys_v4")
                .map_err(storage)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(storage)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        for (credential_id, user_id, record) in legacy_passkeys {
            let passkey_id = stable_private_uuid(&format!("passkey:{credential_id}"));
            tx.execute(
                "INSERT INTO private.passkeys(passkey_id,credential_id,user_id,label,revision,record,created_at,revoked_at) VALUES(?,?,?,'Migrated passkey',1,?,0,NULL)",
                params![passkey_id.to_string(), credential_id, user_id, record],
            )
            .map_err(storage)?;
        }
        tx.execute_batch(
            "DROP TABLE private.passkeys_v4;
            PRAGMA private.user_version = 5;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 6 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE private.enrollments (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              completion_secret_hash TEXT NOT NULL,
              user_code TEXT NOT NULL,
              requested_label TEXT NOT NULL,
              verification_url TEXT NOT NULL,
              phase TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              expires_at INTEGER NOT NULL,
              approved_at INTEGER,
              issued_at INTEGER,
              cancelled_at INTEGER
            );
            CREATE UNIQUE INDEX private.enrollments_active_user_code
              ON enrollments(user_code) WHERE phase IN ('pending_approval','approved');
            CREATE TABLE private.native_credentials (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              label TEXT NOT NULL,
              revision INTEGER NOT NULL,
              credential_hash TEXT UNIQUE NOT NULL,
              created_at INTEGER NOT NULL,
              expires_at INTEGER NOT NULL,
              revoked_at INTEGER
            );
            PRAGMA private.user_version = 6;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 7 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch("CREATE TABLE private.grant_revisions (
            collection_id TEXT NOT NULL, user_id TEXT NOT NULL, revision INTEGER NOT NULL,
            PRIMARY KEY(collection_id,user_id));
            INSERT INTO private.grant_revisions SELECT collection_id,user_id,revision FROM private.grants;
            CREATE TABLE private.command_outcomes (
              user_id TEXT NOT NULL, api_major INTEGER NOT NULL, operation TEXT NOT NULL, idempotency_key TEXT NOT NULL,
              root TEXT NOT NULL, path TEXT NOT NULL, sha256 TEXT NOT NULL, result TEXT NOT NULL,
              PRIMARY KEY(user_id,api_major,operation,idempotency_key));
            PRAGMA private.user_version = 7;").map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 8 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "ALTER TABLE private.jobs RENAME TO jobs_v7;
            CREATE TABLE private.jobs (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              collection_id TEXT,
              item_id TEXT,
              kind TEXT NOT NULL,
              state TEXT NOT NULL CHECK(state IN ('queued','running','completed','failed','cancelled','cancel_requested')),
              phase TEXT NOT NULL,
              completed_units INTEGER NOT NULL,
              total_units INTEGER NOT NULL,
              attempt INTEGER NOT NULL,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL,
              error TEXT,
              limitation TEXT,
              request TEXT NOT NULL CHECK(length(request) <= 16777216),
              result TEXT CHECK(result IS NULL OR length(result) <= 1048576),
              worker_instance TEXT,
              lease_expires INTEGER,
              claim_token TEXT,
              cancellation_requested INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX private.jobs_owner_order ON jobs(user_id,created_at,id);
            CREATE INDEX private.jobs_claim_order ON jobs(state,created_at,id);",
        )
        .map_err(storage)?;
        let legacy = {
            let mut statement = tx
                .prepare("SELECT id,record FROM private.jobs_v7 ORDER BY id")
                .map_err(storage)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        for (id, record) in legacy {
            let job: serde_json::Value = serde_json::from_str(&record).map_err(storage)?;
            let field = |name: &str| {
                job.get(name)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            let user_id = field("user_id")
                .ok_or_else(|| Error::Storage("legacy job has no user identity".into()))?;
            let item_id = field("item_id");
            let kind =
                field("kind").ok_or_else(|| Error::Storage("legacy job has no kind".into()))?;
            let state =
                field("state").ok_or_else(|| Error::Storage("legacy job has no state".into()))?;
            let phase = job_phase_storage(&parse_job_state(&state)?);
            let completed = job
                .get("completed_bytes")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let total = job
                .get("total_bytes")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let error = field("error");
            tx.execute(
                "INSERT INTO private.jobs(
                  id,user_id,collection_id,item_id,kind,state,phase,
                  completed_units,total_units,attempt,created_at,updated_at,
                  error,limitation,request,result,worker_instance,lease_expires,
                  claim_token,cancellation_requested
                ) VALUES(?,?,NULL,?,?,?,?,?,?,1,0,0,?,NULL,?,NULL,NULL,NULL,NULL,0)",
                params![
                    id, user_id, item_id, kind, state, phase, completed, total, error, record,
                ],
            )
            .map_err(storage)?;
        }
        tx.execute_batch(
            "DROP TABLE private.jobs_v7;
            PRAGMA private.user_version = 8;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 9 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE private.imports (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              revision INTEGER NOT NULL CHECK(revision >= 1),
              collection_id TEXT NOT NULL,
              source_kind TEXT NOT NULL CHECK(source_kind IN ('browser','inbox')),
              source_label TEXT,
              package_name TEXT NOT NULL,
              files TEXT NOT NULL CHECK(length(files) <= 16777216),
              capture_id TEXT NOT NULL UNIQUE,
              representation_id TEXT NOT NULL UNIQUE,
              item_id TEXT,
              specimen_id TEXT,
              component_id TEXT,
              carrier_id TEXT,
              expected_item_revision INTEGER,
              candidates TEXT NOT NULL CHECK(length(candidates) <= 1048576),
              limitations TEXT NOT NULL CHECK(length(limitations) <= 262144),
              review TEXT CHECK(review IS NULL OR length(review) <= 1048576),
              analysis_job_id TEXT,
              phase TEXT NOT NULL CHECK(phase IN ('staging','analyzing','awaiting_review','publishing','published','cancelled')),
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );
            CREATE INDEX private.imports_owner_order ON imports(user_id,created_at,id);
            CREATE INDEX private.imports_collection_phase ON imports(collection_id,phase,updated_at);
            PRAGMA private.user_version = 9;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 10 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE private.processing_jobs (
              job_id TEXT PRIMARY KEY,
              frozen_input TEXT NOT NULL CHECK(length(frozen_input) <= 16777216),
              output_references TEXT NOT NULL DEFAULT '[]' CHECK(length(output_references) <= 1048576),
              checkpoint TEXT NOT NULL DEFAULT 'frozen'
            );
            CREATE TABLE private.provisional_processing_observations (
              observation_id TEXT PRIMARY KEY,
              import_id TEXT NOT NULL,
              job_id TEXT NOT NULL,
              record TEXT NOT NULL CHECK(length(record) <= 16777216)
            );
            CREATE INDEX private.provisional_processing_import
              ON provisional_processing_observations(import_id,observation_id);
            PRAGMA private.user_version = 10;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 11 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE private.active_catalog_snapshots (
              collection_id TEXT NOT NULL,
              provider TEXT NOT NULL,
              snapshot_id TEXT NOT NULL,
              activated_at INTEGER NOT NULL,
              PRIMARY KEY(collection_id,provider)
            );
            PRAGMA private.user_version = 11;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    // Guided intent and cleanup state.
    if private_version < 13 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE private.guided_ingest_intents (
              import_id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              plan_token TEXT NOT NULL,
              target_item_id TEXT NOT NULL,
              default_title TEXT NOT NULL,
              enrichment TEXT NOT NULL CHECK(enrichment IN ('automatic','none')),
              enrichment_error TEXT,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );
            CREATE INDEX private.guided_ingest_owner_order
              ON guided_ingest_intents(user_id,updated_at,import_id);
            CREATE TABLE private.import_cleanup (
              import_id TEXT PRIMARY KEY,
              requested_at INTEGER NOT NULL,
              reclaimed_bytes INTEGER NOT NULL DEFAULT 0,
              pending_bytes INTEGER NOT NULL DEFAULT 0,
              error TEXT
            );
            PRAGMA private.user_version = 13;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if private_version < 14 {
        db.execute_batch("CREATE TABLE private.scan_admissions(job_id TEXT PRIMARY KEY, scan_key TEXT NOT NULL);
          CREATE INDEX private.scan_admissions_key ON scan_admissions(scan_key,job_id);
          CREATE TABLE private.scan_requests(job_id TEXT NOT NULL, kind TEXT NOT NULL, owner TEXT NOT NULL, PRIMARY KEY(job_id,kind,owner));
          PRAGMA private.user_version=14;").map_err(storage)?;
    }
    if private_version < 15 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch("CREATE TABLE private.work_history(user_id TEXT NOT NULL,target TEXT NOT NULL,archived INTEGER NOT NULL DEFAULT 0,pending INTEGER NOT NULL DEFAULT 0,action TEXT NOT NULL,error TEXT,PRIMARY KEY(user_id,target)); CREATE INDEX private.work_history_pending ON work_history(pending,target); CREATE INDEX private.jobs_import_owner ON jobs(user_id,json_extract(request,'$.import_id'),id); PRAGMA private.user_version=15;").map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    // Some existing databases already have these columns without a version bump.
    for column in ["settled", "cancelled"] {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('guided_ingest_intents','private') WHERE name=?)", [column], |row| row.get(0)).map_err(storage)?;
        if !exists {
            db.execute_batch(&format!("ALTER TABLE private.guided_ingest_intents ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0")).map_err(storage)?;
        }
    }
    for (column, declaration) in [
        ("purchase", "TEXT"),
        ("cd_check_settings", "TEXT"),
        ("cd_check_error", "TEXT"),
        ("prepare_music", "INTEGER NOT NULL DEFAULT 0"),
        ("opus_bitrate_kbps", "INTEGER"),
        ("preparation_batch_id", "TEXT"),
        ("preparation_error", "TEXT"),
        ("preparation_skipped", "INTEGER NOT NULL DEFAULT 0"),
        ("preparation_skipped_copies", "TEXT"),
        ("preparation_removal_attempts", "INTEGER NOT NULL DEFAULT 0"),
        ("preparation_removal_due_at", "INTEGER"),
        ("anchor_file_index", "INTEGER"),
        ("created_item", "INTEGER NOT NULL DEFAULT 1"),
        ("analysis", "TEXT NOT NULL DEFAULT 'automatic'"),
        ("clean_reimport", "TEXT"),
    ] {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('guided_ingest_intents','private') WHERE name=?)", [column], |row| row.get(0)).map_err(storage)?;
        if !exists {
            db.execute_batch(&format!(
                "ALTER TABLE private.guided_ingest_intents ADD COLUMN {column} {declaration}"
            ))
            .map_err(storage)?;
        }
    }
    db.execute_batch("CREATE INDEX IF NOT EXISTS private.guided_ingest_item_activity ON guided_ingest_intents(target_item_id,settled,cancelled);").map_err(storage)?;
    pending_deletes::install(db)?;
    {
        let tx = db.transaction().map_err(storage)?;
        let add_col = |tx: &Connection, table: &str, col: &str, decl: &str| -> Result<()> {
            let exists: bool = tx
                .query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}','private') WHERE name=?1)"
                    ),
                    [col],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if !exists {
                tx.execute_batch(&format!(
                    "ALTER TABLE private.{table} ADD COLUMN {col} {decl};"
                ))
                .map_err(storage)?;
            }
            Ok(())
        };
        add_col(&tx, "jobs", "item_generation", "INTEGER")?;
        add_col(&tx, "jobs", "direct_request", "INTEGER NOT NULL DEFAULT 0")?;
        add_col(&tx, "jobs", "checkpoint", "TEXT")?;
        add_col(&tx, "imports", "item_generation", "INTEGER")?;
        add_col(&tx, "users", "recovery_prompt_answered_at", "INTEGER")?;
        let table_exists = |tx: &Connection, name: &str| -> Result<bool> {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM private.sqlite_master WHERE type='table' AND name=?1)",
                [name],
                |row| row.get(0),
            )
            .map_err(storage)
        };
        if table_exists(&tx, "item_job_generations")? {
            tx.execute_batch(
                "UPDATE private.jobs SET item_generation=(SELECT generation FROM private.item_job_generations g WHERE g.job_id=private.jobs.id)
                 WHERE EXISTS(SELECT 1 FROM private.item_job_generations g WHERE g.job_id=private.jobs.id);
                 DROP TABLE private.item_job_generations;",
            )
            .map_err(storage)?;
        }
        if table_exists(&tx, "item_import_generations")? {
            tx.execute_batch(
                "UPDATE private.imports SET item_generation=(SELECT generation FROM private.item_import_generations g WHERE g.import_id=private.imports.id)
                 WHERE EXISTS(SELECT 1 FROM private.item_import_generations g WHERE g.import_id=private.imports.id);
                 DROP TABLE private.item_import_generations;",
            )
            .map_err(storage)?;
        }
        if table_exists(&tx, "derivative_direct_requests")? {
            tx.execute_batch(
                "UPDATE private.jobs SET direct_request=1
                 WHERE id IN (SELECT job_id FROM private.derivative_direct_requests);
                 DROP TABLE private.derivative_direct_requests;",
            )
            .map_err(storage)?;
        }
        if table_exists(&tx, "digital_checkpoints")? {
            tx.execute_batch(
                "UPDATE private.jobs SET checkpoint=(SELECT record FROM private.digital_checkpoints c WHERE c.job_id=private.jobs.id)
                 WHERE EXISTS(SELECT 1 FROM private.digital_checkpoints c WHERE c.job_id=private.jobs.id);
                 DROP TABLE private.digital_checkpoints;",
            )
            .map_err(storage)?;
        }
        if table_exists(&tx, "recovery_prompts")? {
            tx.execute_batch(
                "UPDATE private.users SET recovery_prompt_answered_at=(SELECT answered_at FROM private.recovery_prompts p WHERE p.user_id=private.users.id)
                 WHERE EXISTS(SELECT 1 FROM private.recovery_prompts p WHERE p.user_id=private.users.id);
                 DROP TABLE private.recovery_prompts;",
            )
            .map_err(storage)?;
        }
        tx.pragma_update(Some("private"), "user_version", PRIVATE_SCHEMA)
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    let cleanup_complete_column: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('import_cleanup','private') WHERE name='completed')", [], |row| row.get(0)).map_err(storage)?;
    if !cleanup_complete_column {
        db.execute_batch(
            "ALTER TABLE private.import_cleanup ADD COLUMN completed INTEGER NOT NULL DEFAULT 0",
        )
        .map_err(storage)?;
    }
    // Durable ownership, indexed independently of immutable batch descriptions.
    // Recover preview-state ownership once; normal startup never scans batch history.
    let tx = db.transaction().map_err(storage)?;
    let has_preparation_members: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM private.sqlite_master WHERE type='table' AND name='preparation_members')", [], |row| row.get(0)).map_err(storage)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS private.preparation_members (
        batch_id TEXT NOT NULL, job_id TEXT NOT NULL, PRIMARY KEY(batch_id,job_id));
        CREATE INDEX IF NOT EXISTS private.preparation_member_job ON preparation_members(job_id,batch_id);").map_err(storage)?;
    if !has_preparation_members {
        tx.execute_batch("INSERT OR IGNORE INTO private.preparation_members
        SELECT j.id,json_extract(m.value,'$.job_id') FROM private.jobs j
        JOIN private.processing_jobs p ON p.job_id=j.id,
        json_each(p.frozen_input,'$.input.members') m
        WHERE j.kind='music_derivative_batch' AND json_extract(m.value,'$.disposition')='prepare';
        UPDATE private.jobs SET direct_request=1 WHERE id IN (
          SELECT json_extract(m.value,'$.job_id') FROM private.jobs j
          JOIN private.processing_jobs p ON p.job_id=j.id, json_each(p.frozen_input,'$.input.members') m
          WHERE j.kind='music_derivative_batch' AND json_extract(m.value,'$.owned_job')=0
        );
        UPDATE private.jobs SET direct_request=1 WHERE kind='music_derivative'
        AND NOT EXISTS(SELECT 1 FROM private.preparation_members m WHERE m.job_id=private.jobs.id);
    ").map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    library_care::install(db)?;
    bulk_intake::install(db)?;
    bulk_library::install(db)?;
    if private_version < 19 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch("ALTER TABLE private.enrollments RENAME TO enrollments_bound;
            DROP INDEX private.enrollments_active_user_code;
            CREATE TABLE private.enrollments (
              id TEXT PRIMARY KEY, user_id TEXT, completion_secret_hash TEXT NOT NULL,
              user_code TEXT NOT NULL, requested_label TEXT NOT NULL, verification_url TEXT NOT NULL,
              phase TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
              approved_at INTEGER, issued_at INTEGER, cancelled_at INTEGER,
              CHECK (user_id IS NOT NULL OR phase IN ('pending_approval','expired','cancelled')));
            INSERT INTO private.enrollments SELECT * FROM private.enrollments_bound;
            DROP TABLE private.enrollments_bound;
            CREATE UNIQUE INDEX private.enrollments_active_user_code ON enrollments(user_code)
              WHERE phase IN ('pending_approval','approved');
            PRAGMA private.user_version=19;").map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    let tx = db.transaction().map_err(storage)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS private.acquisition_links(owner_job TEXT NOT NULL,input_key TEXT NOT NULL,acquisition_job TEXT NOT NULL,snapshot_id TEXT,PRIMARY KEY(owner_job,input_key));
      CREATE INDEX IF NOT EXISTS private.acquisition_links_work ON acquisition_links(acquisition_job);
      CREATE TABLE IF NOT EXISTS private.acquisition_waits(owner_job TEXT PRIMARY KEY,acquisition_job TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS private.snapshot_bindings(job_id TEXT NOT NULL,snapshot_id TEXT NOT NULL,item_id TEXT,generation INTEGER NOT NULL,PRIMARY KEY(job_id,snapshot_id));
      ")
        .map_err(storage)?;
    if private_version < 20 {
        tx.execute_batch("INSERT OR IGNORE INTO private.snapshot_bindings(job_id,snapshot_id,item_id,generation) SELECT j.id,COALESCE(json_extract(j.result,'$.completion.snapshot_id'),json_extract(j.result,'$.snapshot_id')),j.item_id,COALESCE(j.item_generation,0) FROM private.jobs j WHERE j.state='completed' AND j.item_id IS NOT NULL AND COALESCE(json_extract(j.result,'$.completion.snapshot_id'),json_extract(j.result,'$.snapshot_id')) IS NOT NULL;").map_err(storage)?;
        Store::adopt_existing_acquisitions(&tx)?;
    }
    tx.commit().map_err(storage)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS private.inbox_cleanup(import_id TEXT PRIMARY KEY, source_path TEXT NOT NULL, job_id TEXT NOT NULL UNIQUE, record TEXT NOT NULL CHECK(length(record)<=16777216));
        CREATE INDEX IF NOT EXISTS private.inbox_cleanup_source ON inbox_cleanup(source_path);
        ").map_err(storage)?;
    if private_version < 24 {
        let tx = db.transaction().map_err(storage)?;
        let has_column = |name: &str| -> Result<bool> {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM private.pragma_table_info('native_credentials') WHERE name=?1)",
                [name],
                |row| row.get(0),
            )
            .map_err(storage)
        };
        if !has_column("previous_credential_hash")? {
            tx.execute_batch(
                "ALTER TABLE private.native_credentials ADD COLUMN previous_credential_hash TEXT;",
            )
            .map_err(storage)?;
        }
        if !has_column("previous_expires_at")? {
            tx.execute_batch(
                "ALTER TABLE private.native_credentials ADD COLUMN previous_expires_at INTEGER;",
            )
            .map_err(storage)?;
        }
        tx.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS private.native_credentials_previous_hash
              ON native_credentials(previous_credential_hash)
              WHERE previous_credential_hash IS NOT NULL;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    db.execute_batch(&format!("PRAGMA private.user_version={PRIVATE_SCHEMA};"))
        .map_err(storage)?;
    let catalog_version: u32 = db
        .query_row("PRAGMA main.user_version", [], |row| row.get(0))
        .map_err(storage)?;
    if catalog_version > index_checkpoint::CATALOG_SCHEMA {
        return Err(Error::Unavailable(format!(
            "catalog projection schema {catalog_version} is newer than this server"
        )));
    }
    if catalog_version < 2 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch("
          CREATE TABLE IF NOT EXISTS collections (id TEXT PRIMARY KEY, record TEXT NOT NULL, path TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, revision INTEGER NOT NULL, title TEXT NOT NULL, subtitle TEXT NOT NULL, record TEXT NOT NULL, path TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0, title_key TEXT NOT NULL DEFAULT '', artist_key TEXT NOT NULL DEFAULT '', platform_key TEXT NOT NULL DEFAULT '', recent_key TEXT NOT NULL DEFAULT '');
          CREATE INDEX IF NOT EXISTS items_collection ON items(collection_id, id);
          CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(id UNINDEXED, title, subtitle, tokenize='unicode61 remove_diacritics 2');
          CREATE TABLE IF NOT EXISTS evidence (id TEXT PRIMARY KEY, item_id TEXT NOT NULL, record TEXT NOT NULL);
          CREATE INDEX IF NOT EXISTS evidence_item ON evidence(item_id);
          CREATE TABLE IF NOT EXISTS captures (id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, revision INTEGER NOT NULL, item_id TEXT, record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS components (id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, item_id TEXT NOT NULL, specimen_id TEXT NOT NULL, position INTEGER NOT NULL, carrier_id TEXT, record TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS legacy_payload_locators (capture_id TEXT PRIMARY KEY, item_id TEXT NOT NULL, relative_path TEXT NOT NULL);
        ").map_err(storage)?;
        tx.execute_batch("PRAGMA main.user_version = 2;")
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if catalog_version < 3 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "DROP TABLE IF EXISTS evidence;
            CREATE TABLE evidence (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              item_id TEXT,
              record TEXT NOT NULL
            );
            CREATE INDEX evidence_item ON evidence(item_id);
            CREATE TABLE IF NOT EXISTS assets (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              revision INTEGER NOT NULL,
              record TEXT NOT NULL,
              deleted INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS assets_collection ON assets(collection_id,id);
            PRAGMA main.user_version = 3;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if catalog_version < 4 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS processing_observations (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              source_scope TEXT NOT NULL,
              source_id TEXT NOT NULL,
              operation TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              created_at_nanos INTEGER NOT NULL DEFAULT 0,
              record TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS processing_observations_source
              ON processing_observations(collection_id,source_scope,source_id,created_at,created_at_nanos,id);
            CREATE INDEX IF NOT EXISTS processing_observations_latest
              ON processing_observations(source_scope,source_id,operation,created_at,created_at_nanos,id);
            CREATE TABLE IF NOT EXISTS snapshots (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              record TEXT NOT NULL,
              payload_path TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS conversion_recipes (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              record TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS metadata_authorities (
              id TEXT PRIMARY KEY,
              collection_id TEXT NOT NULL,
              revision INTEGER NOT NULL,
              record TEXT NOT NULL
            );
            PRAGMA main.user_version = 4;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if catalog_version < 5 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "ALTER TABLE snapshots ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
            UPDATE snapshots
              SET created_at = unixepoch(json_extract(record, '$.created_at'));
            CREATE INDEX IF NOT EXISTS snapshots_collection
              ON snapshots(collection_id,created_at,id);
            PRAGMA main.user_version = 5;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    if catalog_version <= 6 {
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS metadata_refreshes (
                id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, item_id TEXT NOT NULL, record TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS metadata_refreshes_collection_item
              ON metadata_refreshes(collection_id,item_id);
            CREATE TABLE IF NOT EXISTS metadata_refresh_ids (
                id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, item_id TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS metadata_refresh_ids_item
              ON metadata_refresh_ids(collection_id,item_id);
            CREATE TABLE IF NOT EXISTS metadata_candidates (
              item_id TEXT NOT NULL,
              collection_id TEXT NOT NULL,
              candidate_key TEXT NOT NULL,
              record TEXT NOT NULL,
              PRIMARY KEY(item_id,candidate_key)
            );
            CREATE INDEX IF NOT EXISTS metadata_candidates_collection_item
              ON metadata_candidates(collection_id,item_id,candidate_key);
            PRAGMA main.user_version = 6;",
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS metadata_refreshes_collection_item
           ON metadata_refreshes(collection_id,item_id);
         CREATE TABLE IF NOT EXISTS metadata_refresh_ids (
           id TEXT PRIMARY KEY, collection_id TEXT NOT NULL, item_id TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS metadata_refresh_ids_item
           ON metadata_refresh_ids(collection_id,item_id);
         INSERT OR IGNORE INTO metadata_refresh_ids(id,collection_id,item_id)
           SELECT id,collection_id,item_id FROM metadata_refreshes;",
    )
    .map_err(storage)?;
    db.execute_batch("CREATE INDEX IF NOT EXISTS assets_item_cover_state ON assets(json_extract(record,'$.asset.subject.item_id'),deleted,id) WHERE json_extract(record,'$.asset.kind')='cover';
        DROP TABLE IF EXISTS browse_items;
        CREATE INDEX IF NOT EXISTS browse_title ON items(title_key,id);
        CREATE INDEX IF NOT EXISTS browse_recent ON items(recent_key,id);
        CREATE INDEX IF NOT EXISTS browse_artist ON items(artist_key,title_key,id);
        CREATE INDEX IF NOT EXISTS browse_platform ON items(platform_key,title_key,id);
        CREATE INDEX IF NOT EXISTS captures_item ON captures(item_id,id);
        CREATE INDEX IF NOT EXISTS captures_collection ON captures(collection_id,id);
        CREATE INDEX IF NOT EXISTS captures_specimen ON captures(collection_id,json_extract(record,'$.association.specimen_id')) WHERE json_extract(record,'$.association.specimen_id') IS NOT NULL;
        CREATE INDEX IF NOT EXISTS captures_component ON captures(collection_id,json_extract(record,'$.association.component_id')) WHERE json_extract(record,'$.association.component_id') IS NOT NULL;
        CREATE INDEX IF NOT EXISTS captures_carrier ON captures(collection_id,json_extract(record,'$.association.carrier_id')) WHERE json_extract(record,'$.association.carrier_id') IS NOT NULL;
        CREATE TABLE IF NOT EXISTS capture_representations (
          representation_id TEXT PRIMARY KEY,
          collection_id TEXT NOT NULL,
          capture_id TEXT NOT NULL,
          item_id TEXT
        );
        CREATE INDEX IF NOT EXISTS capture_representations_capture ON capture_representations(capture_id);
        CREATE INDEX IF NOT EXISTS components_specimen ON components(specimen_id);
        CREATE INDEX IF NOT EXISTS components_carrier ON components(carrier_id) WHERE carrier_id IS NOT NULL;
        CREATE INDEX IF NOT EXISTS assets_subject ON assets(
          collection_id,
          json_extract(record,'$.asset.subject.kind'),
          COALESCE(
            json_extract(record,'$.asset.subject.item_id'),
            json_extract(record,'$.asset.subject.specimen_id'),
            json_extract(record,'$.asset.subject.component_id'),
            json_extract(record,'$.asset.subject.capture_id')
          )
        ) WHERE deleted=0;
        CREATE INDEX IF NOT EXISTS private.jobs_item_owner_state ON jobs(item_id,user_id,state);
        CREATE INDEX IF NOT EXISTS private.imports_item_owner_phase ON imports(item_id,user_id,phase);
        DROP INDEX IF EXISTS private.imports_capture;
        CREATE TABLE IF NOT EXISTS processing_groups(id TEXT PRIMARY KEY, result_key TEXT NOT NULL, scan_key TEXT,
          first_checked_at INTEGER NOT NULL, last_checked_at INTEGER NOT NULL, occurrences INTEGER NOT NULL);
        CREATE UNIQUE INDEX IF NOT EXISTS processing_groups_result ON processing_groups(result_key);
        CREATE INDEX IF NOT EXISTS processing_groups_scan ON processing_groups(scan_key);
        CREATE TABLE IF NOT EXISTS processing_members(id TEXT PRIMARY KEY, result_id TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS processing_members_result ON processing_members(result_id,id);").map_err(storage)?;
    collection_lists::install(db)?;
    music_credits::install(db)?;
    music_search::install(db)?;
    db.execute_batch(
        "DROP TABLE IF EXISTS works;
         DROP TABLE IF EXISTS editions;
         DROP TABLE IF EXISTS entity_owners;
         DROP TABLE IF EXISTS entity_references;
         DROP TRIGGER IF EXISTS references_items_INSERT;
         DROP TRIGGER IF EXISTS references_items_UPDATE;
         DROP TRIGGER IF EXISTS references_items_DELETE;
         DROP TRIGGER IF EXISTS references_works_INSERT;
         DROP TRIGGER IF EXISTS references_works_UPDATE;
         DROP TRIGGER IF EXISTS references_works_DELETE;
         DROP TRIGGER IF EXISTS references_editions_INSERT;
         DROP TRIGGER IF EXISTS references_editions_UPDATE;
         DROP TRIGGER IF EXISTS references_editions_DELETE;
         DROP TRIGGER IF EXISTS references_captures_INSERT;
         DROP TRIGGER IF EXISTS references_captures_UPDATE;
         DROP TRIGGER IF EXISTS references_captures_DELETE;
         DROP TRIGGER IF EXISTS references_assets_INSERT;
         DROP TRIGGER IF EXISTS references_assets_UPDATE;
         DROP TRIGGER IF EXISTS references_assets_DELETE;",
    )
    .map_err(storage)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS private.import_publication_stages(
        job_id TEXT PRIMARY KEY REFERENCES jobs(id), import_revision INTEGER NOT NULL,
        directory TEXT, stamps TEXT NOT NULL
    );",
    )
    .map_err(storage)?;
    library::install(db)?;
    library_care::install_read_clock(db)?;
    index_checkpoint::install(db)?;
    if catalog_version < 9 {
        db.execute("DELETE FROM catalog_checkpoint", [])
            .map_err(storage)?;
        db.execute_batch("PRAGMA main.user_version=9;")
            .map_err(storage)?;
    }
    db.pragma_update(None, "user_version", index_checkpoint::CATALOG_SCHEMA)
        .map_err(storage)?;
    Ok(())
}

pub(crate) fn job_phase_storage(state: &JobState) -> &'static str {
    match state {
        JobState::Queued => "awaiting_source",
        JobState::Running => "staging",
        JobState::CancelRequested => "cancelling",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
    }
}

pub(crate) fn parse_job_state(value: &str) -> Result<JobState> {
    match value {
        "queued" => Ok(JobState::Queued),
        "running" => Ok(JobState::Running),
        "cancel_requested" => Ok(JobState::CancelRequested),
        "completed" => Ok(JobState::Completed),
        "failed" => Ok(JobState::Failed),
        "cancelled" => Ok(JobState::Cancelled),
        _ => Err(Error::Storage(format!("invalid durable job state {value}"))),
    }
}

pub(crate) fn stable_private_uuid(label: &str) -> uuid::Uuid {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(label.as_bytes())[..16].try_into().unwrap();
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

pub(crate) fn reconcile_collection_creations(db: &mut Connection, archive: &Path) -> Result<()> {
    let recoveries = {
        let mut statement = db
            .prepare(
                "SELECT transaction_id,state,record FROM private.publication_recovery WHERE kind='collection_create' ORDER BY transaction_id",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
    };
    for (transaction_id, state, record) in recoveries {
        if state != "prepared" {
            return Err(Error::Storage(format!(
                "collection recovery {transaction_id} has unknown state"
            )));
        }
        let recovery: CollectionCreateRecovery = serde_json::from_str(&record).map_err(storage)?;
        if transaction_id != recovery.collection.id.to_string()
            || recovery.collection.revision != Revision(1)
            || !safe_collection_recovery_path(&recovery.relative_path)
        {
            return Err(Error::Storage(
                "collection recovery record has invalid identity or path".into(),
            ));
        }
        let directory = archive.join(&recovery.relative_path);
        let record_path = directory.join("collection.toml");
        if !record_path.try_exists().map_err(storage)? {
            let temporary = directory.join("collection.toml.tmp");
            if temporary.try_exists().map_err(storage)? {
                fs::remove_file(temporary).map_err(storage)?;
            }
            if directory.try_exists().map_err(storage)? {
                if fs::read_dir(&directory).map_err(storage)?.next().is_some() {
                    return Err(Error::Storage(
                        "incomplete collection recovery contains unknown archive data".into(),
                    ));
                }
                fs::remove_dir(&directory).map_err(storage)?;
                sync_directory(directory.parent().unwrap())?;
            }
            db.execute(
                "DELETE FROM private.publication_recovery WHERE transaction_id=?",
                [&transaction_id],
            )
            .map_err(storage)?;
            continue;
        }
        let archived: Collection =
            toml::from_str(&fs::read_to_string(&record_path).map_err(storage)?).map_err(storage)?;
        if serde_json::to_value(&archived).map_err(storage)?
            != serde_json::to_value(&recovery.collection).map_err(storage)?
        {
            return Err(Error::Storage(
                "collection recovery record differs from committed archive collection".into(),
            ));
        }
        let owner_exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.users WHERE id=?)",
                [recovery.owner_user_id.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !owner_exists {
            return Err(Error::Storage(
                "collection recovery intended owner no longer exists".into(),
            ));
        }
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO private.grants(collection_id,user_id,role,revision) VALUES(?,?,2,1) ON CONFLICT(collection_id,user_id) DO UPDATE SET role=2,revision=private.grants.revision+1",
            params![recovery.collection.id.to_string(), recovery.owner_user_id.to_string()],
        )
        .map_err(storage)?;
        tx.execute(
            "DELETE FROM private.publication_recovery WHERE transaction_id=?",
            [&transaction_id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    Ok(())
}

pub(crate) fn safe_collection_recovery_path(path: &str) -> bool {
    let path = Path::new(path);
    !path.is_absolute()
        && path.components().count() == 2
        && matches!(path.components().next(), Some(std::path::Component::Normal(value)) if value == "collections")
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}
