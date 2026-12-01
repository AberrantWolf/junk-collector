use super::*;

/// What a finished deletion deleted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sweep {
    /// A whole entry (with any placeholders merged into it).
    WholeEntry,
    /// Chosen originals of an entry that stays: the entry, and anything
    /// named by its id, stay.
    ChosenFiles,
}

/// What a finished deletion left behind that provably belongs to the
/// entries it deleted.
pub(super) struct Leftovers {
    /// The rows to delete, as plan lists. Its `folders` are the archive
    /// folders whose catalog file records are forgotten.
    pub(super) rows: ItemPurgePlan,
    /// Archive folders that still exist, to move aside and remove.
    pub(super) folders: Vec<String>,
    /// Scratch folders under the state folder.
    pub(super) scratch: Vec<PathBuf>,
    /// What was found but can't be shown to be the deleted entries' own, so
    /// it stays. Logged.
    pub(super) kept: Vec<String>,
    /// Imports kept because they are open or another entry's; their intent
    /// rows stay too.
    pub(super) kept_imports: Vec<String>,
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
    pub(super) fn sweep_finished_deletion(&self, id: ItemId) -> Result<ItemPurgeResult> {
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
    pub(super) fn sweep_finished_file_deletions(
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
    pub(super) fn sweep(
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

    pub(super) fn find_leftovers(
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
    pub(super) fn find_leftover_uploads(&self, leftovers: &mut Leftovers) -> Result<()> {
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
    pub(super) fn remove_leftovers(
        &self,
        id: ItemId,
        leftovers: &Leftovers,
    ) -> Result<ItemPurgeResult> {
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
