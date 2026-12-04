use super::*;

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
        let saved = runs(&*lock(&self.db)?, Some(id))?;
        for run in saved {
            // Deleting chosen files of an entry that stays doesn't conflict
            // with restoring it, and a whole entry past the point of no
            // return has no rows left to restore.
            if run.plan.edit.is_some() || !run.phase.undoable() {
                continue;
            }
            self.undo_run(&run.plan).map_err(|error| {
                if let Ok(db) = lock(&self.db) {
                    record_failure(&db, id, &error);
                }
                Error::Invalid(format!(
                    "An unfinished permanent deletion of this entry couldn't be undone, so it can't be restored yet: {error}"
                ))
            })?;
        }
        Ok(())
    }

    /// Undo a saved deletion without holding the SQLite writer across disk I/O.
    fn undo_run(&self, plan: &ItemPurgePlan) -> Result<()> {
        roll_back(&self.archive, plan)?;
        faults::point("entry.forget")?;
        lock(&self.db)?
            .execute(
                "DELETE FROM private.item_purge_runs WHERE item_id=? AND phase IN ('planned','moved')",
                [plan.item_id.to_string()],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Remove moved-aside folders and scratch without holding the SQLite writer
    /// across disk I/O, then record completion.
    fn remove_files_unlocked(
        &self,
        plan: &ItemPurgePlan,
        phase: Phase,
        freed: &mut u64,
    ) -> Result<()> {
        remove_files_from_disk(&self.archive, &self.state, plan, phase, freed)?;
        finish_removed_files_db(&*lock(&self.db)?, plan, phase)
    }

    /// Run a new deletion from its first phase without holding the SQLite
    /// writer across archive/state disk I/O. The caller holds the archive
    /// writer and job publication gate.
    fn delete_files_unlocked(&self, plan: &ItemPurgePlan) -> Result<ItemPurgeResult> {
        let reversible = (|| -> Result<()> {
            move_aside(&self.archive, plan)?;
            faults::point("entry.moved")?;
            set_phase(&*lock(&self.db)?, plan.item_id, Phase::Moved)?;
            for record in &plan.groups {
                retire_combine_record(&self.archive, record, &plan.folders)?;
            }
            faults::point("entry.unlist")?;
            // Deletes the rows and writes "rows deleted" in one transaction.
            unlist(&mut *lock(&self.db)?, &self.archive, plan)
        })();
        if let Err(error) = reversible {
            // The row decides. Before the point of no return everything goes
            // back; if even that fails, the next start or request undoes it.
            let phase = runs(&*lock(&self.db)?, Some(plan.item_id))?
                .pop()
                .map(|run| run.phase);
            if phase.is_none_or(Phase::undoable) {
                tracing::warn!(item = %plan.item_id, %error, "a permanent deletion failed before deleting anything; undoing it");
                if let Err(undo_error) = self.undo_run(plan) {
                    tracing::warn!(item = %plan.item_id, %undo_error, "could not undo a failed permanent deletion yet; the next start or request will");
                    if let Ok(db) = lock(&self.db) {
                        record_failure(&db, plan.item_id, &undo_error);
                    }
                }
                return Err(error);
            }
        }
        let mut freed = 0;
        let removed = self.remove_files_unlocked(plan, Phase::RowsDeleted, &mut freed);
        if let Err(error) = &removed {
            tracing::warn!(item = %plan.item_id, %error, "a permanent deletion is done but its files couldn't all be removed yet; it will be finished later");
            if let Ok(db) = lock(&self.db) {
                record_failure(&db, plan.item_id, error);
            }
        }
        Ok(ItemPurgeResult {
            freed_bytes: freed,
            cleanup_pending: removed.is_err(),
        })
    }

    /// Settle an earlier deletion of this entry: undo it before the point of
    /// no return, or finish it after. Returns what finishing one did; a step
    /// that fails again leaves it saved and the result says clean-up is still
    /// to do. Takes the archive writer itself, and rebuilds the catalog when
    /// an undone deletion had been left out of a rebuild.
    pub(super) fn settle_saved_purge(&self, id: ItemId) -> Result<Option<ItemPurgeResult>> {
        let (finished, rebuild) = {
            let _writer = lock(&self.writer)?;
            let _publication_gate = lock(&self.job_publication_gate)?;
            self.archive_guard.check()?;
            let Some(run) = runs(&*lock(&self.db)?, Some(id))?.pop() else {
                return Ok(None);
            };
            if run.phase.undoable() {
                self.undo_run(&run.plan).map_err(|error| {
                    if let Ok(db) = lock(&self.db) {
                        record_failure(&db, id, &error);
                    }
                    Error::Invalid(format!(
                        "An earlier permanent deletion of this entry stopped before deleting anything and couldn't be undone yet, so nothing was deleted: {error}"
                    ))
                })?;
                (None, run.hidden)
            } else {
                let mut freed = 0;
                let removed = self.remove_files_unlocked(&run.plan, run.phase, &mut freed);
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
    pub(super) fn finish_old_plan_naming(&self, id: ItemId) -> Result<()> {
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
    pub(super) fn run_plan(&self, plan: ItemPurgePlan) -> Result<ItemPurgeResult> {
        {
            let db = lock(&self.db)?;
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
        }
        let mut result = self.delete_files_unlocked(&plan)?;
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
    pub(super) fn finish_kept_entry(&self, plan: &ItemPurgePlan) -> Result<()> {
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

    pub(super) fn purge_plan(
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

pub(super) fn under(path: &str, folders: &[String]) -> bool {
    folders
        .iter()
        .any(|folder| path.starts_with(&format!("{folder}/")))
}

/// Combine (and combine-undo) records that name a file in these folders.
pub(super) fn combine_records_naming(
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
pub(super) fn retire_combine_record(
    archive: &Path,
    record: &str,
    folders: &[String],
) -> Result<()> {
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

pub(super) fn json<T: Serialize>(values: &T) -> Result<String> {
    serde_json::to_string(values).map_err(storage)
}

pub(super) fn strings(db: &Connection, sql: &str, value: &str) -> Result<Vec<String>> {
    let mut statement = db.prepare(sql).map_err(storage)?;
    statement
        .query_map([value], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)
}

/// A new deletion must not start while an earlier one of the same entry is
/// still being cleaned up: its plan would replace one that has work left.
pub(super) fn refuse_while_cleaning_up(finished: Option<&ItemPurgeResult>) -> Result<()> {
    if finished.is_some_and(|result| result.cleanup_pending) {
        return Err(Error::Busy(
            "An earlier permanent deletion of this entry is still being cleaned up, so nothing more was deleted. Try again later.".into(),
        ));
    }
    Ok(())
}

/// Move every folder into `.purge/<entry>`, then copy each combine record
/// there before it is retired. Safe to repeat.
pub(super) fn move_aside(archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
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
pub(super) fn remove_files(
    db: &Connection,
    archive: &Path,
    state: &Path,
    plan: &ItemPurgePlan,
    phase: Phase,
    freed: &mut u64,
) -> Result<()> {
    remove_files_from_disk(archive, state, plan, phase, freed)?;
    finish_removed_files_db(db, plan, phase)
}

pub(super) fn remove_files_from_disk(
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
    }
    Ok(())
}

pub(super) fn finish_removed_files_db(
    db: &Connection,
    plan: &ItemPurgePlan,
    phase: Phase,
) -> Result<()> {
    if phase == Phase::RowsDeleted {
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
pub(super) fn unlist(db: &mut Connection, archive: &Path, plan: &ItemPurgePlan) -> Result<()> {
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
pub(super) fn delete_entry_rows(
    tx: &Connection,
    plan: &ItemPurgePlan,
    kept_imports: &[String],
) -> Result<()> {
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
