use crate::*;

impl ContentPort for Store {
    fn save_mail_connection(
        &self,
        connection: &collector_app::MailConnection,
        rescan: bool,
    ) -> Result<collector_app::MailConnection> {
        self.save_mail_connection_record(connection, rescan)
    }
    fn reopen_purchase_suggestion(
        &self,
        suggestion: &collector_app::PurchaseSuggestion,
        item: Item,
        expected: Revision,
    ) -> Result<Item> {
        self.reopen_purchase_record(suggestion, item, expected)
    }
    fn restore_purchase_suggestion(
        &self,
        suggestion: &collector_app::PurchaseSuggestion,
    ) -> Result<()> {
        self.set_purchase_dismissed(suggestion, false)
    }
    fn dismiss_purchase_suggestion(
        &self,
        suggestion: &collector_app::PurchaseSuggestion,
    ) -> Result<()> {
        self.set_purchase_dismissed(suggestion, true)
    }
    fn accept_purchase_suggestion(
        &self,
        suggestion: &collector_app::PurchaseSuggestion,
        item: Item,
        expected: Revision,
    ) -> Result<Item> {
        self.accept_purchase_record(suggestion, item, expected)
    }

    fn remote_media_file(
        &self,
        target: &collector_app::PlaybackTarget,
    ) -> Result<collector_app::MediaFile> {
        let (path, file, _) =
            self.representation_path(target.item_id, target.representation_id, target.file_index)?;
        let root = fs::canonicalize(&self.archive).map_err(storage)?;
        let relative = path.strip_prefix(&root).map_err(|_| Error::Forbidden)?;
        let relative_path = relative.to_str().ok_or(Error::Forbidden)?.to_owned();
        Ok(collector_app::MediaFile {
            relative_path: Some(relative_path),
            inline: None,
            length: file.bytes.0,
            digest: file.digest,
            media_type: match path
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("flac") => "audio/flac",
                Some("mp3") => "audio/mpeg",
                Some("wav") => "audio/wav",
                Some("ogg" | "opus") => "audio/ogg",
                _ => return Err(Error::Forbidden),
            }
            .into(),
        })
    }
    fn activity(&self, user: UserId, item: ItemId) -> Result<serde_json::Value> {
        self.activity_record(user, item)
    }

    fn save_activity(&self, user: UserId, item: ItemId, value: serde_json::Value) -> Result<()> {
        self.save_activity_record(user, item, value)
    }

    fn representation(
        &self,
        item: ItemId,
        representation: RepresentationId,
        index: usize,
    ) -> Result<MediaResource> {
        let (path, file, prepared) = self.representation_path(item, representation, index)?;
        let reader = File::open(&path).map_err(|error| {
            if prepared {
                tracing::error!(%error, "prepared media could not be opened");
                Error::PreparedMediaInvalid
            } else {
                storage(error)
            }
        })?;
        let length = reader
            .metadata()
            .map_err(|error| {
                if prepared {
                    tracing::error!(%error, "prepared media metadata unavailable");
                    Error::PreparedMediaInvalid
                } else {
                    storage(error)
                }
            })?
            .len();
        if length != file.bytes.0 {
            return Err(if prepared {
                Error::PreparedMediaInvalid
            } else {
                Error::Storage(
                    "stored representation length disagrees with its immutable record".into(),
                )
            });
        }
        let media_type = match path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("flac") => "audio/flac",
            Some("mp3") => "audio/mpeg",
            Some("wav") => "audio/wav",
            Some("opus") | Some("ogg") => "audio/ogg",
            _ => "application/octet-stream",
        };
        Ok(MediaResource {
            visibility: file.visibility,
            reader: Box::new(reader),
            length,
            media_type: media_type.into(),
            digest: file.digest,
            download_name: file.name,
        })
    }

    fn asset_resource(
        &self,
        asset: AssetId,
        thumbnail: bool,
        revision: Revision,
    ) -> Result<MediaResource> {
        let (path, media_type, digest, download_name) =
            self.asset_resource_path(asset, thumbnail, revision)?;
        let reader = File::open(path).map_err(storage)?;
        let length = reader.metadata().map_err(storage)?.len();
        Ok(MediaResource {
            visibility: Default::default(),
            reader: Box::new(reader),
            length,
            media_type,
            digest,
            download_name,
        })
    }

    fn asset_state(&self, asset: AssetId) -> Result<AssetState> {
        self.asset_state_record(asset)
    }

    fn asset_states_for_item(&self, item: ItemId) -> Result<Vec<AssetState>> {
        self.asset_states_for_item_record(item)
    }

    fn archived_item_cover_revisions(
        &self,
        item: ItemId,
        limit: u16,
    ) -> Result<Vec<(AssetId, Revision)>> {
        if limit == 0 {
            return Err(Error::Invalid(
                "archived cover limit must be positive".into(),
            ));
        }
        let db = self.read_db()?;
        let mut statement = db.prepare("SELECT id,revision FROM assets WHERE json_extract(record,'$.asset.subject.item_id')=? AND deleted=1 AND json_extract(record,'$.asset.kind')='cover' ORDER BY id LIMIT ?").map_err(storage)?;
        statement
            .query_map(params![item.to_string(), limit], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
            })
            .map_err(storage)?
            .map(|row| {
                let (id, revision) = row.map_err(storage)?;
                Ok((id.parse().map_err(storage)?, Revision(revision)))
            })
            .collect()
    }

    fn asset_subject_collection(&self, subject: AssetSubject) -> Result<CollectionId> {
        self.asset_subject_collection_record(subject)
    }

    fn asset_subject_item(&self, subject: AssetSubject) -> Result<Option<ItemId>> {
        self.asset_subject_item_record(subject)
    }

    fn create_asset(
        &self,
        asset: AssetId,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: collector_app::AssetWriteContext,
    ) -> Result<AssetState> {
        self.create_asset_record(asset, command, bytes, context)
    }

    fn materialize_provider_artwork(
        &self,
        asset: AssetId,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: collector_app::ItemEffectContext,
        restore_archived: Option<Revision>,
    ) -> Result<AssetState> {
        self.materialize_provider_artwork_record(asset, command, bytes, context, restore_archived)
    }

    fn update_asset(
        &self,
        asset: AssetId,
        expected: Revision,
        visibility: Visibility,
        alt_text: String,
    ) -> Result<AssetState> {
        self.update_asset_record(asset, expected, visibility, alt_text)
    }

    fn tombstone_asset(&self, asset: AssetId, expected: Revision) -> Result<AssetState> {
        self.tombstone_asset_record(asset, expected)
    }

    fn purge_asset(
        &self,
        collection: CollectionId,
        asset: AssetId,
        expected: Revision,
    ) -> Result<collector_app::AssetPurgeResult> {
        self.purge_asset_record(collection, asset, expected)
    }

    fn asset_purge_bytes(&self, asset: AssetId) -> Result<u64> {
        Store::asset_purge_bytes(self, asset)
    }
}

impl ImportPort for Store {
    fn create_upload(
        &self,
        user: UserId,
        item: ItemId,
        expected: Revision,
        files: Vec<UploadFile>,
    ) -> Result<Upload> {
        self.create_upload_record(user, item, expected, files)
    }

    fn upload(&self, id: JobId) -> Result<Upload> {
        self.upload_record(id)
    }

    fn upload_chunk(&self, id: JobId, index: usize, offset: u64, bytes: &[u8]) -> Result<Upload> {
        self.upload_chunk_record(id, index, offset, bytes)
    }

    fn cancel_upload(&self, id: JobId) -> Result<()> {
        self.cancel_upload_record(id)
    }

    fn commit_upload(&self, id: JobId) -> Result<Item> {
        self.commit_upload_record(id)
    }

    fn commit_upload_for_job(
        &self,
        id: JobId,
        claim_token: &str,
        before_publish: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Item> {
        self.commit_upload_job_record(id, claim_token, before_publish)
    }

    fn queue_upload(&self, id: JobId) -> Result<JobId> {
        self.queue_upload_record(id, false)
    }

    fn queue_inbox_upload(&self, id: JobId, source_locator: &str) -> Result<JobId> {
        self.queue_inbox_upload_record(id, source_locator)
    }

    fn retry_upload(&self, id: JobId) -> Result<JobId> {
        self.queue_upload_record(id, true)
    }

    fn fail_upload(&self, id: JobId, message: &str) -> Result<()> {
        self.fail_upload_record(id, message)
    }

    fn verify_integrity(&self, item: ItemId) -> Result<Item> {
        self.verify_integrity_record(item)
    }

    fn verify_integrity_for_job(
        &self,
        item: ItemId,
        job: JobId,
        claim_token: &str,
        created_at: chrono::DateTime<Utc>,
        progress: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Item> {
        self.verify_integrity_job_record(item, job, claim_token, created_at, progress)
    }

    fn jobs(&self, user: UserId) -> Result<Vec<Job>> {
        self.jobs_for_user(user)
    }
}

impl JobPort for Store {
    fn job_settings(&self) -> Result<collector_app::JobSettings> {
        Ok(self.worker_settings_record()?.jobs)
    }
    fn work_job_records(
        &self,
        user: UserId,
        query: &collector_app::WorkJobsQuery,
    ) -> Result<Page<JobRecord>> {
        self.grouped_work_jobs(user, query)
    }
    fn work_page(
        &self,
        user: UserId,
        query: &collector_app::WorkQuery,
    ) -> Result<Page<collector_app::WorkEntry>> {
        self.work_page_records(user, query)
    }
    fn work_entry(
        &self,
        user: UserId,
        target: &collector_app::WorkTarget,
    ) -> Result<collector_app::WorkEntry> {
        self.work_entry_record(user, target)
    }
    fn change_work_history(
        &self,
        user: UserId,
        command: &collector_app::WorkHistoryCommand,
    ) -> Result<()> {
        self.change_work_history_record(user, command)
    }
    fn reconcile_work_history(
        &self,
        settle: &mut dyn FnMut(UserId, &collector_app::WorkTarget) -> Result<bool>,
    ) -> Result<()> {
        self.reconcile_work_history_records(settle)
    }

    fn scan_jobs(&self, user: UserId, key: &str) -> Result<Vec<JobRecord>> {
        let ids = {
            let db = self.read_db()?;
            let mut stmt=db.prepare("SELECT j.id FROM private.scan_admissions a JOIN private.jobs j ON j.id=a.job_id WHERE a.scan_key=? AND j.user_id=? ORDER BY (j.state IN ('queued','running','cancel_requested')) DESC,j.created_at DESC,j.id DESC LIMIT 1").map_err(storage)?;
            stmt.query_map(params![key, user.to_string()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
        };
        ids.into_iter()
            .map(|id| self.job_record(id.parse().map_err(storage)?, user))
            .collect()
    }

    fn game_scan_member(
        &self,
        user: UserId,
        parent: JobId,
        item: ItemId,
        representation: RepresentationId,
    ) -> Result<Option<JobRecord>> {
        let id:Option<String>=self.read_db()?.query_row("SELECT m.job_id FROM private.game_scan_members m JOIN private.jobs j ON j.id=m.parent WHERE m.parent=? AND m.item_id=? AND m.representation_id=? AND j.user_id=?",params![parent.to_string(),item.to_string(),representation.to_string(),user.to_string()],|r|r.get(0)).optional().map_err(storage)?;
        id.map(|id| self.job_record(id.parse().map_err(storage)?, user))
            .transpose()
    }
    fn game_import_job(&self, user: UserId, import: ImportId) -> Result<Option<JobRecord>> {
        let id: Option<String> = self.read_db()?.query_row("SELECT j.id FROM private.scan_requests r JOIN private.jobs j ON j.id=r.job_id WHERE r.kind='import' AND r.owner=? AND j.user_id=? AND j.kind='game_identification' ORDER BY j.created_at DESC,j.id DESC LIMIT 1", params![import.to_string(), user.to_string()], |r| r.get(0)).optional().map_err(storage)?;
        id.map(|id| self.job_record(id.parse().map_err(storage)?, user))
            .transpose()
    }
    fn game_scan_page(&self, claim: &JobClaim, after: Option<ItemId>) -> Result<Vec<ItemId>> {
        let db = self.read_db()?;
        let mut stmt = db.prepare("SELECT i.id FROM items i JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=? WHERE i.collection_id=? AND i.deleted=0 AND (? IS NULL OR i.id>?) ORDER BY i.id LIMIT 100").map_err(storage)?;
        stmt.query_map(
            params![
                claim.user_id.to_string(),
                claim.collection_id.map(|id| id.to_string()),
                after.map(|id| id.to_string()),
                after.map(|id| id.to_string())
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?
        .map(|v| v.map_err(storage)?.parse().map_err(storage))
        .collect()
    }
    fn game_scan_status(
        &self,
        user: UserId,
        parent: JobId,
    ) -> Result<collector_app::GameScanStatus> {
        self.read_db()?.query_row("SELECT COALESCE(SUM(j.state IN ('queued','running','cancel_requested')),0),COALESCE(SUM(j.state='completed'),0),COALESCE(SUM(j.state='failed'),0),COALESCE(SUM(j.state='cancelled'),0) FROM private.scan_requests r JOIN private.jobs j ON j.id=r.job_id WHERE r.kind='game_batch' AND r.owner=? AND j.user_id=?", params![parent.to_string(), user.to_string()], |r| Ok(collector_app::GameScanStatus { pending:r.get(0)?,completed:r.get(1)?,failed:r.get(2)?,cancelled:r.get(3)? })).map_err(storage)
    }
    fn reconcile_game_scans(&self) -> Result<()> {
        lock(&self.db)?.execute("UPDATE private.jobs SET phase='queued' WHERE kind='game_catalog_scan' AND state='queued' AND phase='waiting_games' AND NOT EXISTS(SELECT 1 FROM private.scan_requests r JOIN private.jobs child ON child.id=r.job_id WHERE r.kind='game_batch' AND r.owner=jobs.id AND child.state IN ('queued','running','cancel_requested'))", []).map_err(storage)?;
        Ok(())
    }
    fn checkpoint_game_scan(
        &self,
        claim: &JobClaim,
        after: Option<ItemId>,
        admissions_done: bool,
    ) -> Result<()> {
        let progress = serde_json::json!({"cursor":after,"admissions_done":admissions_done});
        let changed = lock(&self.db)?.execute("UPDATE private.jobs SET state='queued',phase=?,result=?,claim_token=NULL,lease_expires=NULL,worker_instance=NULL WHERE id=? AND user_id=? AND claim_token=? AND state='running' AND cancellation_requested=0", params![if admissions_done {"waiting_games"} else {"queued"},progress.to_string(),claim.id.to_string(),claim.user_id.to_string(),claim.claim_token]).map_err(storage)?;
        if changed != 1 {
            return Err(Error::JobCancelled);
        }
        Ok(())
    }
    fn enqueue_game_identifications(&self, specs: Vec<JobSpec>) -> Result<Vec<JobId>> {
        let mut ids = vec![];
        let mut admissions = self.clone();
        admissions.receipt = None;
        admissions.command_result = None;
        for spec in specs {
            if spec.kind != "game_identification" {
                return Err(Error::Conflict);
            }
            let recorded:Option<String>=lock(&self.db)?.query_row("SELECT job_id FROM private.game_direct_members WHERE request_id=? AND user_id=?",params![spec.id.to_string(),spec.user_id.to_string()],|r|r.get(0)).optional().map_err(storage)?;
            ids.push(match recorded {
                Some(id) => id.parse().map_err(storage)?,
                None => admissions.enqueue_job_record(spec)?,
            });
        }
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        self.record_command(&tx, &ids)?;
        tx.commit().map_err(storage)?;
        Ok(ids)
    }
    fn enqueue_job(&self, spec: JobSpec) -> Result<JobId> {
        self.enqueue_job_record(spec)
    }
    fn enqueue_preparation_member(
        &self,
        batch: JobId,
        claim_token: &str,
        spec: JobSpec,
    ) -> Result<JobId> {
        self.enqueue_job_record_with_batch(spec, Some((batch, claim_token)))
    }

    fn digital_checkpoint(&self, id: JobId, user: UserId) -> Result<Option<serde_json::Value>> {
        self.digital_checkpoint_record(id, user)
    }
    fn wait_digital(
        &self,
        claim: &JobClaim,
        checkpoint: serde_json::Value,
        waiting: &[JobId],
    ) -> Result<()> {
        self.wait_digital_record(claim, checkpoint, waiting)
    }
    fn acquisition_for_job(
        &self,
        claim: &JobClaim,
        frozen: &collector_app::FrozenAcquisitionJob,
    ) -> Result<Option<SnapshotId>> {
        self.acquire_for_owner(claim, frozen)
    }
    fn metadata_artwork_selection(
        &self,
        claim: &JobClaim,
        proposed: Option<&RawJson>,
    ) -> Result<Option<RawJson>> {
        self.metadata_artwork_selection_record(claim, proposed)
    }
    fn acquisition_owners(&self, claim: &JobClaim) -> Result<Vec<JobRecord>> {
        self.provider_owners(claim)
    }
    fn acquisition_response_status(
        &self,
        claim: &JobClaim,
    ) -> Result<Option<collector_app::ProviderResponseStatus>> {
        let raw:Option<String>=self.read_db()?.query_row("SELECT json_extract(a.result,'$.response_status') FROM private.acquisition_links l JOIN private.jobs a ON a.id=l.acquisition_job WHERE l.owner_job=? AND l.snapshot_id IS NOT NULL ORDER BY a.created_at LIMIT 1",[claim.id.to_string()],|r|r.get(0)).optional().map_err(storage)?.flatten();
        raw.map(|v| serde_json::from_value(serde_json::Value::String(v)).map_err(storage))
            .transpose()
    }
    fn acquisition_committed_snapshot(&self, claim: &JobClaim) -> Result<Option<SnapshotId>> {
        let value:Option<String>=self.read_db()?.query_row("SELECT json_extract(p.output_references,'$[0]') FROM private.processing_jobs p JOIN private.jobs j ON j.id=p.job_id WHERE p.job_id=? AND j.claim_token=? AND p.checkpoint='snapshot_committed'",params![claim.id.to_string(),claim.claim_token],|r|r.get(0)).optional().map_err(storage)?.flatten();
        value.map(|v| v.parse().map_err(storage)).transpose()
    }
    fn reconcile_acquisitions(&self) -> Result<()> {
        self.reconcile_provider_work()?;
        Ok(())
    }

    fn claim_job_in_lane(
        &self,
        worker_instance: &str,
        lease_seconds: i64,
        lane: collector_app::JobLane,
    ) -> Result<Option<JobClaim>> {
        self.claim_job_record(worker_instance, lease_seconds, lane)
    }

    fn renew_job_lease(&self, id: JobId, claim_token: &str, lease_seconds: i64) -> Result<()> {
        self.renew_job_lease_record(id, claim_token, lease_seconds)
    }

    fn heartbeat_job(
        &self,
        id: JobId,
        claim_token: &str,
        phase: &str,
        completed_units: u64,
        lease_seconds: i64,
    ) -> Result<()> {
        self.heartbeat_job_record(id, claim_token, phase, completed_units, lease_seconds)
    }

    fn complete_job(&self, id: JobId, claim_token: &str, result: serde_json::Value) -> Result<()> {
        self.complete_job_record(id, claim_token, result)
    }

    fn fail_job(&self, id: JobId, claim_token: &str, message: &str) -> Result<()> {
        self.fail_job_record(id, claim_token, message)
    }

    fn defer_busy_job(&self, id: JobId, claim_token: &str) -> Result<()> {
        self.defer_busy_job_record(id, claim_token)
    }

    fn cancel_claimed_job(&self, id: JobId, claim_token: &str) -> Result<()> {
        self.cancel_claimed_job_record(id, claim_token)
    }

    fn cancellation_requested(&self, id: JobId, claim_token: &str) -> Result<bool> {
        self.cancellation_requested_record(id, claim_token)
    }

    fn request_job_cancellation(&self, id: JobId, user: UserId) -> Result<()> {
        self.request_job_cancellation_record(id, user)
    }

    fn job_record(&self, id: JobId, user: UserId) -> Result<JobRecord> {
        Store::job_record(self, id, user)
    }

    fn job_records(
        &self,
        user: UserId,
        cursor: Option<JobId>,
        limit: u16,
    ) -> Result<Page<JobRecord>> {
        Store::job_records(self, user, cursor, limit)
    }

    fn retry_failed_job(&self, id: JobId, user: UserId) -> Result<JobId> {
        self.retry_failed_job_record(id, user)
    }

    fn dismiss_metadata_lookup(&self, id: JobId, user: UserId) -> Result<()> {
        self.dismiss_metadata_lookup_record(id, user)
    }

    fn active_derivative_jobs(&self, capture: CaptureId) -> Result<Vec<ActiveDerivativeJob>> {
        self.active_derivative_job_records(capture)
    }

    fn frozen_job_input(&self, id: JobId, user: UserId) -> Result<Option<FrozenJobInput>> {
        self.frozen_job_input_record(id, user)
    }

    fn preparation_batch_records(
        &self,
        user: UserId,
        item: ItemId,
        limit: u16,
    ) -> Result<Vec<JobRecord>> {
        self.preparation_batch_record_page(user, item, limit)
    }

    fn cancel_preparation_batch(&self, id: JobId, user: UserId) -> Result<()> {
        self.cancel_preparation_batch_record(id, user)
    }

    fn retry_preparation_batch(&self, id: JobId, user: UserId) -> Result<()> {
        self.retry_preparation_batch_record(id, user)
    }

    fn preparation_copy_removable(
        &self,
        batch: JobId,
        job: JobId,
        copy: RepresentationId,
    ) -> Result<bool> {
        // Other live requests are found by the copy's id in their frozen
        // input: album requests that would make it or found it ready, and
        // track jobs of any person. Read once per skip, never while browsing.
        self.read_db()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.jobs WHERE id=?1 AND state='completed')
                   AND NOT EXISTS(SELECT 1 FROM private.derivative_direct_requests WHERE job_id=?1)
                   AND NOT EXISTS(SELECT 1 FROM private.preparation_members m JOIN private.jobs j ON j.id=m.batch_id
                             WHERE m.job_id=?1 AND m.batch_id<>?2 AND j.cancellation_requested=0 AND j.state<>'cancelled')
                   AND NOT EXISTS(SELECT 1 FROM private.jobs j JOIN private.processing_jobs p ON p.job_id=j.id
                             WHERE j.id NOT IN (?1,?2) AND j.kind IN ('music_derivative_batch','music_derivative')
                               AND j.cancellation_requested=0 AND j.state<>'cancelled'
                               AND instr(p.frozen_input,?3)>0)",
                params![job.to_string(), batch.to_string(), copy.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)
    }
}

impl AdministrationPort for Store {
    fn audio_connection_settings(
        &self,
        default_allowed: bool,
    ) -> Result<collector_app::AudioConnectionSettings> {
        library_settings::read_audio_connection(&*self.read_db()?, default_allowed)
    }
    fn save_audio_connection_settings(
        &self,
        default_allowed: bool,
        command: &collector_app::UpdateAudioConnectionSettings,
    ) -> Result<collector_app::AudioConnectionSettings> {
        self.save_audio_connection_record(default_allowed, command)
    }
    fn worker_settings(&self) -> Result<collector_app::WorkerSettings> {
        self.worker_settings_record()
    }
    fn save_worker_settings(
        &self,
        command: &collector_app::UpdateWorkerSettings,
    ) -> Result<collector_app::WorkerSettings> {
        self.save_worker_settings_record(command)
    }
    fn default_username(&self) -> Result<String> {
        Store::default_username(self)
    }
    fn default_user_id(&self) -> Result<UserId> {
        Store::default_user_id(self)
    }
    fn create_user(&self, username: &str, password: &str, administrator: bool) -> Result<UserId> {
        Store::create_user(self, username, password, administrator)
    }

    fn reindex(&self) -> Result<()> {
        Store::reindex(self)
    }

    fn accounts_page(
        &self,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<AccountView>> {
        Store::accounts_page(self, search, cursor, limit)
    }

    fn account(&self, user: UserId) -> Result<AccountView> {
        Store::account(self, user)
    }

    fn update_account(
        &self,
        user: UserId,
        expected: Revision,
        display_name: &str,
        enabled: bool,
        administrator: bool,
    ) -> Result<AccountView> {
        Store::update_account(self, user, expected, display_name, enabled, administrator)
    }

    fn enabled_administrators(&self) -> Result<u64> {
        Store::enabled_administrators(self)
    }

    fn reset_password(
        &self,
        by: UserId,
        user: UserId,
        expected: Revision,
        password: &str,
    ) -> Result<AccountView> {
        Store::reset_password(self, by, user, expected, password)
    }

    fn reassign_default(&self, user: UserId) -> Result<()> {
        Store::reassign_default(self, user)
    }

    fn activate_catalog_snapshot(
        &self,
        collection: CollectionId,
        provider: &ModuleId,
        snapshot: SnapshotId,
        identification: JobSpec,
    ) -> Result<collector_app::CatalogSnapshotStatus> {
        provider.validate()?;
        let _writer = lock(&self.writer)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let record: String = tx
            .query_row(
                "SELECT record FROM snapshots WHERE id=? AND collection_id=?",
                params![snapshot.to_string(), collection.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        let record: collector_app::SnapshotRecord =
            serde_json::from_str(&record).map_err(storage)?;
        if &record.provider != provider {
            return Err(Error::Invalid(
                "snapshot provider does not match activation target".into(),
            ));
        }
        let slot = collector_app::game_catalog_slot(&record)?.ok_or_else(|| {
            Error::Invalid("This catalog system or convention is unsupported".into())
        })?;
        let result = collector_app::CatalogSnapshotStatus {
            snapshot: record,
            active: true,
            identification_job_id: Some(identification.id),
            inactive_reason: None,
        };
        tx.execute(
            "INSERT INTO private.active_game_catalogs(collection_id,system,catalog,byte_domain,snapshot_id,activated_at) VALUES(?,?,?,?,?,?) ON CONFLICT(collection_id,system,catalog,byte_domain) DO UPDATE SET snapshot_id=excluded.snapshot_id,activated_at=excluded.activated_at",
            params![collection.to_string(), slot.system, slot.catalog, slot.byte_domain, snapshot.to_string(), self.clock.now().timestamp()],
        )
        .map_err(storage)?;
        identification
            .frozen_input
            .as_ref()
            .ok_or(Error::Conflict)?
            .validate()?;
        let now = self.clock.now().timestamp();
        tx.execute("INSERT OR IGNORE INTO private.jobs(id,user_id,collection_id,item_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,error,limitation,request,result,worker_instance,lease_expires,claim_token,cancellation_requested) VALUES(?,?,?,NULL,'game_catalog_scan','queued','queued',0,0,1,?,?,NULL,NULL,?,NULL,NULL,NULL,NULL,0)", params![identification.id.to_string(),identification.user_id.to_string(),collection.to_string(),now,now,serde_json::to_string(&identification.request).map_err(storage)?]).map_err(storage)?;
        tx.execute(
            "INSERT OR IGNORE INTO private.processing_jobs(job_id,frozen_input) VALUES(?,?)",
            params![
                identification.id.to_string(),
                serde_json::to_string(&identification.frozen_input.unwrap()).map_err(storage)?
            ],
        )
        .map_err(storage)?;
        self.record_command(&tx, &result)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}

impl AuthenticationPort for Store {
    fn authenticate_reference(
        &self,
        kind: collector_app::CredentialKind,
        user: UserId,
        device: DeviceId,
    ) -> Result<(AuthenticatedPrincipal, chrono::DateTime<Utc>)> {
        let sql = match kind {
            collector_app::CredentialKind::BrowserSession => {
                "SELECT u.administrator,s.authenticated_at,s.expires FROM private.sessions s JOIN private.users u ON u.id=s.user_id WHERE s.session_id=? AND u.id=? AND s.expires>? AND u.enabled=1"
            }
            collector_app::CredentialKind::NativeCredential => {
                "SELECT u.administrator,0,n.expires_at FROM private.native_credentials n JOIN private.users u ON u.id=n.user_id WHERE n.id=? AND u.id=? AND n.expires_at>? AND n.revoked_at IS NULL AND u.enabled=1"
            }
            collector_app::CredentialKind::TestLocal => return Err(Error::Unauthenticated),
        };
        let row: Option<(bool, i64, i64)> = self
            .read_db()?
            .query_row(
                sql,
                params![
                    device.to_string(),
                    user.to_string(),
                    self.clock.now().timestamp()
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        let (administrator, stamp, expiry) = row.ok_or(Error::Unauthenticated)?;
        Ok((
            AuthenticatedPrincipal {
                principal: Principal {
                    user_id: user,
                    device_id: Some(device),
                    administrator,
                },
                credential_kind: kind,
                authenticated_at: chrono::DateTime::from_timestamp(stamp, 0)
                    .ok_or(Error::Unauthenticated)?,
            },
            chrono::DateTime::from_timestamp(expiry, 0).ok_or(Error::Unauthenticated)?,
        ))
    }
    fn password_change_binding(&self, user: UserId, key: &str, password: &str) -> Result<String> {
        Store::password_change_binding(self, user, key, password)
    }
    fn change_password(
        &self,
        user: UserId,
        session: DeviceId,
        expected: Revision,
        password: &str,
    ) -> Result<Revision> {
        Store::change_password(self, user, session, expected, password)
    }
    fn revoke_other_access(&self, user: UserId, session: DeviceId) -> Result<()> {
        Store::revoke_other_access(self, user, session)
    }
    fn now(&self) -> chrono::DateTime<Utc> {
        self.clock.now()
    }

    fn login(
        &self,
        username: &str,
        password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        Store::login(self, username, password, label)
    }

    fn authenticate(&self, token: &str) -> Result<AuthenticatedPrincipal> {
        Store::authenticate(self, token)
    }

    fn authenticate_native(&self, credential: &str) -> Result<AuthenticatedPrincipal> {
        Store::authenticate_native(self, credential)
    }

    fn revoke_session(&self, user: UserId, device: DeviceId) -> Result<()> {
        self.revoke_session_record(user, device)
    }

    fn sessions(&self, user: UserId, current: Option<DeviceId>) -> Result<Vec<SessionView>> {
        Store::sessions(self, user, current)
    }

    fn sessions_page(
        &self,
        user: UserId,
        current: Option<DeviceId>,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<SessionView>> {
        Store::sessions_page(self, user, current, cursor, limit)
    }

    fn replace_recovery_codes(&self, user: UserId) -> Result<Vec<String>> {
        Store::replace_recovery_codes(self, user)
    }

    fn recovery_codes_record(&self, user: UserId) -> Result<collector_app::RecoveryCodesRecord> {
        Store::recovery_codes_record(self, user)
    }

    fn dismiss_recovery_prompt(&self, user: UserId) -> Result<()> {
        Store::dismiss_recovery_prompt(self, user)
    }

    fn consume_recovery_code(
        &self,
        username: &str,
        code: &str,
        new_password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        Store::consume_recovery_code(self, username, code, new_password, label)
    }

    fn username(&self, user: UserId) -> Result<String> {
        Store::username(self, user)
    }

    fn user_by_name(&self, username: &str) -> Result<UserId> {
        Store::user_by_name(self, username)
    }

    fn passkeys(&self, user: UserId) -> Result<Vec<StoredPasskey>> {
        Store::passkeys(self, user)
    }

    fn passkeys_page(
        &self,
        user: UserId,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<collector_app::PasskeyView>> {
        Store::passkeys_page(self, user, cursor, limit)
    }

    fn insert_passkey(
        &self,
        user: UserId,
        credential_id: &str,
        credential: serde_json::Value,
    ) -> Result<()> {
        Store::insert_passkey(self, user, credential_id, credential)
    }

    fn complete_passkey_authentication(
        &self,
        user: UserId,
        passkey: PasskeyId,
        expected_revision: Revision,
        expected_record: serde_json::Value,
        credential: serde_json::Value,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        Store::complete_passkey_authentication(
            self,
            user,
            passkey,
            expected_revision,
            expected_record,
            credential,
            label,
        )
    }

    fn revoke_passkey(&self, user: UserId, passkey: PasskeyId, expected: Revision) -> Result<()> {
        Store::revoke_passkey(self, user, passkey, expected)
    }

    fn issue_session(&self, user: UserId, label: &str) -> Result<(String, AuthenticatedPrincipal)> {
        Store::issue_session(self, user, label)
    }
}

impl EnrollmentPort for Store {
    fn start_enrollment(
        &self,
        user: Option<UserId>,
        label: &str,
        verification_url: &str,
    ) -> Result<EnrollmentStart> {
        Store::start_enrollment(self, user, label, verification_url)
    }

    fn preview_enrollment(&self, user: UserId, code: &str) -> Result<EnrollmentView> {
        Store::preview_enrollment(self, user, code)
    }
    fn enrollment_status(
        &self,
        id: EnrollmentId,
        secret: &str,
        cancel: bool,
    ) -> Result<EnrollmentView> {
        Store::enrollment_status(self, id, secret, cancel)
    }
    fn approve_enrollment(&self, user: UserId, user_code: &str) -> Result<EnrollmentView> {
        Store::approve_enrollment(self, user, user_code)
    }

    fn cancel_enrollment(&self, user: UserId, enrollment: EnrollmentId) -> Result<()> {
        Store::cancel_enrollment(self, user, enrollment)
    }

    fn complete_enrollment(
        &self,
        enrollment: EnrollmentId,
        completion_secret: &str,
    ) -> Result<NativeCredentialIssue> {
        Store::complete_enrollment(self, enrollment, completion_secret)
    }

    fn renew_native_credential(
        &self,
        user: UserId,
        credential: NativeCredentialId,
    ) -> Result<NativeCredentialIssue> {
        Store::renew_native_credential(self, user, credential)
    }

    fn native_devices(&self, user: UserId) -> Result<Vec<NativeDeviceView>> {
        Store::native_devices(self, user)
    }

    fn native_devices_page(
        &self,
        user: UserId,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<NativeDeviceView>> {
        Store::native_devices_page(self, user, cursor, limit)
    }

    fn revoke_native_device(
        &self,
        user: UserId,
        credential: NativeCredentialId,
        expected: Revision,
    ) -> Result<()> {
        Store::revoke_native_device(self, user, credential, expected)
    }
}

impl IdempotencyPort for Store {
    fn command_effects(
        &self,
        receipt: collector_app::CommandReceipt,
    ) -> Box<dyn collector_app::CommandEffects> {
        Box::new(Self {
            receipt: Some(receipt),
            ..self.clone()
        })
    }

    fn begin_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
    ) -> Result<ReceiptDecision> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let existing: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT request_sha256,state,result FROM private.command_receipts WHERE user_id=? AND api_major=? AND operation=? AND idempotency_key=?",
                params![user.to_string(), api_major, operation, key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        let decision = match existing {
            Some((digest, _, _)) if digest != request_sha256 => {
                return Err(Error::IdempotencyConflict);
            }
            Some((_, state, Some(result))) if state == "completed" => {
                ReceiptDecision::Replay(serde_json::from_str(&result).map_err(storage)?)
            }
            Some((_, state, _)) if state == "in_progress" => {
                return Err(Error::CommandInProgress);
            }
            Some(_) => {
                return Err(Error::Storage("invalid command receipt state".into()));
            }
            None => {
                let now = Utc::now().timestamp();
                tx.execute(
                    "INSERT INTO private.command_receipts(user_id,api_major,operation,idempotency_key,request_sha256,state,result,created_at,updated_at) VALUES(?,?,?,?,?,'in_progress',NULL,?,?)",
                    params![user.to_string(), api_major, operation, key, request_sha256, now, now],
                )
                .map_err(storage)?;
                ReceiptDecision::Execute
            }
        };
        tx.commit().map_err(storage)?;
        Ok(decision)
    }

    fn complete_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
        result: serde_json::Value,
    ) -> Result<()> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        commands::complete(
            &tx,
            &collector_app::CommandReceipt {
                user,
                api_major,
                operation: operation.into(),
                key: key.into(),
                request_sha256: request_sha256.into(),
            },
            &result,
        )?;
        tx.commit().map_err(storage)
    }

    fn abandon_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
    ) -> Result<()> {
        let _writer = if operation == "metadata.authority.update" {
            Some(lock(&self.writer)?)
        } else {
            None
        };
        // Only provably absent archive effects can be released. Observe them
        // under the archive writer before taking the SQL writer.
        let absent = if operation == "metadata.authority.update" {
            self.absent_metadata_outcomes(None, None)?
        } else {
            Vec::new()
        };
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        commands::release_absent_metadata_outcomes(&tx, absent)?;
        tx.execute(
                "DELETE FROM private.command_receipts WHERE user_id=? AND api_major=? AND operation=? AND idempotency_key=? AND request_sha256=? AND state='in_progress' AND NOT EXISTS(SELECT 1 FROM private.command_outcomes o WHERE o.user_id=command_receipts.user_id AND o.api_major=command_receipts.api_major AND o.operation=command_receipts.operation AND o.idempotency_key=command_receipts.idempotency_key)",
                params![user.to_string(), api_major, operation, key, request_sha256],
            )
            .map_err(storage)?;
        tx.commit().map_err(storage)
    }
}

impl CollectionTypePort for Store {
    fn collection_type_snapshot(&self, collection: CollectionId) -> Result<CollectionTypeSnapshot> {
        let db = lock(&self.db)?;
        let collection_record: Collection =
            projected_record(&db, "collections", &collection.to_string())?;
        let items: Vec<Item> = projected_records(
            &db,
            "SELECT record FROM items WHERE collection_id=? ORDER BY id",
            collection,
        )?;
        let mut pending = Vec::new();
        {
            let mut statement = db
                .prepare("SELECT j.id,j.request,p.frozen_input,j.kind FROM private.jobs j LEFT JOIN private.processing_jobs p ON p.job_id=j.id WHERE j.collection_id=? AND j.state IN ('queued','running','cancel_requested') AND j.phase<>'revision_committed' ORDER BY j.id")
                .map_err(storage)?;
            let rows = statement
                .query_map([collection.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(storage)?;
            for row in rows {
                let (id, request, frozen, kind) = row.map_err(storage)?;
                let value: serde_json::Value = serde_json::from_str(&request).map_err(storage)?;
                let module = value
                    .get("module")
                    .and_then(serde_json::Value::as_str)
                    .map(|value| ModuleId(value.to_owned()));
                let operation = frozen
                    .as_deref()
                    .map(serde_json::from_str::<collector_app::FrozenJobInput>)
                    .transpose()
                    .map_err(storage)?
                    .map(|input| match input {
                        collector_app::FrozenJobInput::GameIdentification(job) => {
                            job.processing.operation
                        }
                        collector_app::FrozenJobInput::GameCatalogScan(_) => {
                            collector_core::OperationId::new("org.junk.games.identify")
                                .expect("static operation")
                        }
                        collector_app::FrozenJobInput::DigitalMatching(_) => {
                            OperationId::new("org.junk.music.digital-fingerprint")
                                .expect("static operation")
                        }
                        collector_app::FrozenJobInput::AccurateRip(_) => {
                            OperationId::new("org.junk.music.accuraterip-verification")
                                .expect("static operation")
                        }
                        collector_app::FrozenJobInput::Processing(job) => job.operation,
                        collector_app::FrozenJobInput::Acquisition(job) => job.request.operation,
                        collector_app::FrozenJobInput::MetadataResolution(job) => {
                            job.acquisition.request.operation
                        }
                        collector_app::FrozenJobInput::ExistingMetadata(_) => {
                            collector_core::OperationId::new("org.junk.games.metadata")
                                .expect("static operation")
                        }
                        collector_app::FrozenJobInput::Derivative(_)
                        | collector_app::FrozenJobInput::DerivativeBatch(_) => {
                            collector_core::OperationId::new("org.junk.music.derivative")
                                .expect("static operation")
                        }
                    });
                if module.is_some()
                    || operation.is_some()
                    || !matches!(
                        kind.as_str(),
                        "integrity_verification" | "import_staging" | "import_publication"
                    )
                {
                    pending.push(CollectionTypePendingReference {
                        id,
                        module,
                        operation,
                        description: "active pre-commit job".into(),
                    });
                }
            }
        }
        {
            let mut statement = db
                .prepare("SELECT id,candidates,review FROM private.imports WHERE collection_id=? AND phase NOT IN ('published','cancelled') ORDER BY id")
                .map_err(storage)?;
            let rows = statement
                .query_map([collection.to_string()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(storage)?;
            for row in rows {
                let (id, candidates, review) = row.map_err(storage)?;
                let candidates: Vec<collector_app::ImportCandidate> =
                    serde_json::from_str(&candidates).map_err(storage)?;
                let selected = review
                    .as_deref()
                    .map(serde_json::from_str::<collector_app::ImportReviewDecision>)
                    .transpose()
                    .map_err(storage)?
                    .and_then(|review| match review.identity {
                        collector_app::ImportIdentityDecision::Candidate { key } => Some(key),
                        collector_app::ImportIdentityDecision::Unidentified => None,
                    });
                for candidate in candidates
                    .into_iter()
                    .filter(|candidate| selected.as_ref().is_some_and(|key| &candidate.key == key))
                {
                    pending.push(CollectionTypePendingReference {
                        id: id.clone(),
                        module: Some(candidate.module),
                        operation: None,
                        description: "pending import".into(),
                    });
                }
            }
        }
        let authorities: Vec<MetadataAuthorityRecord> = projected_records(
            &db,
            "SELECT record FROM metadata_authorities WHERE collection_id=? ORDER BY id",
            collection,
        )?;
        Ok(CollectionTypeSnapshot {
            collection: collection_record,
            item_domains: items
                .into_iter()
                .map(|item| (item.id, item.domain.module))
                .collect(),
            pending,
            authorities: authorities
                .into_iter()
                .map(|record| CollectionTypeAuthorityFact {
                    item_id: record.item_id,
                    authority: record.authority,
                })
                .collect(),
        })
    }

    fn publish_collection_binding(
        &self,
        expected: Revision,
        revision: CollectionBindingRevision,
    ) -> Result<Collection> {
        revision.validate()?;
        let _writer = lock(&self.writer)?;
        let (current, path): (String, String) = lock(&self.db)?
            .query_row(
                "SELECT record,path FROM collections WHERE id=?",
                [revision.collection_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        let mut collection: Collection = serde_json::from_str(&current).map_err(storage)?;
        if let CollectionBinding::Assigned { module } = &collection.binding {
            return if revision.binding
                == (CollectionBinding::Assigned {
                    module: module.clone(),
                })
                && expected.0.checked_add(1) == Some(collection.revision.0)
            {
                Ok(collection)
            } else {
                Err(Error::Conflict)
            };
        }
        if collection.revision != expected || Some(revision.revision.0) != expected.0.checked_add(1)
        {
            return Err(Error::Conflict);
        }
        let mut assigned = collection.clone();
        assigned.revision = revision.revision;
        assigned.binding = revision.binding.clone();
        {
            let db = lock(&self.db)?;
            graph_from_projection(&db, collection.id)?.validate_for_collection(&assigned)?;
        }
        let directory = self.archive.join(&path);
        let transaction = publish_v3_revision(
            self,
            V3RevisionTarget {
                collection: &directory,
                directory_kind: "collection_metadata",
                entity_id: collection.id.to_string(),
                collection_id: collection.id,
                expected,
                revision: revision.revision,
            },
            revision,
            vec![],
        )?;
        collection = assigned;
        let updated = lock(&self.db)?
            .execute(
                "UPDATE collections SET record=? WHERE id=? AND record=?",
                params![
                    serde_json::to_string(&collection).map_err(storage)?,
                    collection.id.to_string(),
                    current
                ],
            )
            .map_err(storage)?;
        if updated != 1 {
            return Err(Error::Conflict);
        }
        finish_v3_publication(self, transaction)?;
        Ok(collection)
    }
}

impl Catalog for Store {
    fn music_search(
        &self,
        collection: CollectionId,
        user: UserId,
        query: collector_app::MusicSearchQuery,
    ) -> Result<Page<collector_app::MusicSearchRecord>> {
        music_search::search(&*self.read_db()?, collection, user, query)
    }
    fn music_credit_people(
        &self,
        collection: CollectionId,
        user: UserId,
        query: collector_app::MusicCreditPeopleQuery,
    ) -> Result<Page<collector_app::MusicCreditPerson>> {
        music_credits::people(&*self.read_db()?, collection, user, query)
    }
    fn music_credit_entries(
        &self,
        collection: CollectionId,
        user: UserId,
        query: &collector_app::MusicCreditEntriesQuery,
    ) -> Result<Page<collector_app::MusicCreditMatchRow>> {
        music_credits::entries(&*self.read_db()?, collection, user, query)
    }

    fn collections(&self, user: UserId) -> Result<Vec<Collection>> {
        let db = self.read_db()?;
        let mut stmt = db.prepare("SELECT c.record FROM collections c JOIN private.grants g ON c.id=g.collection_id WHERE g.user_id=? ORDER BY c.id").map_err(storage)?;
        let values = stmt
            .query_map([user.to_string()], |r| r.get::<_, String>(0))
            .map_err(storage)?;
        values
            .map(|v| serde_json::from_str(&v.map_err(storage)?).map_err(storage))
            .collect()
    }
    fn collections_page(
        &self,
        user: UserId,
        search: &str,
        cursor: Option<CollectionId>,
        limit: u16,
        min_role: Option<u8>,
        module: Option<&str>,
    ) -> Result<Page<Collection>> {
        let db = self.read_db()?;
        let mut stmt = db.prepare("SELECT c.record FROM collections c JOIN private.grants g ON c.id=g.collection_id WHERE g.user_id=?1 AND c.id>?2 AND instr(lower(json_extract(c.record,'$.name')),lower(?3))>0 AND (?4 IS NULL OR g.role>=?4) AND (?5 IS NULL OR json_extract(c.record,'$.binding.module')=?5) ORDER BY c.id LIMIT ?6").map_err(storage)?;
        let rows = stmt
            .query_map(
                params![
                    user.to_string(),
                    cursor.map(|id| id.to_string()).unwrap_or_default(),
                    search,
                    min_role,
                    module,
                    u32::from(limit) + 1
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?;
        let mut items: Vec<Collection> = rows
            .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
            .collect::<Result<_>>()?;
        let next_cursor = if items.len() > usize::from(limit) {
            items.truncate(usize::from(limit));
            items.last().map(|collection| collection.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }
    fn collection(&self, id: CollectionId) -> Result<Collection> {
        let record: Option<String> = self
            .read_db()?
            .query_row(
                "SELECT record FROM collections WHERE id=?",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        record
            .map(|record| serde_json::from_str(&record).map_err(storage))
            .transpose()?
            .ok_or(Error::NotFound)
    }
    fn create_collection(&self, user: UserId, requested: Collection) -> Result<Collection> {
        let _writer = lock(&self.writer)?;
        if requested.revision != Revision(1)
            || requested.name.trim().is_empty()
            || !matches!(requested.binding, CollectionBinding::Assigned { .. })
        {
            return Err(Error::Invalid("invalid collection creation effect".into()));
        }
        requested.binding.validate()?;
        // A deleted collection's id is never published again, even by a
        // retried request that first created it.
        if collection_management::purged_ids(&*lock(&self.db)?)?.contains(&requested.id.to_string())
        {
            return Err(Error::Conflict);
        }
        let existing: Option<String> = lock(&self.db)?
            .query_row(
                "SELECT record FROM collections WHERE id=?",
                [requested.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(existing) = existing {
            let existing: Collection = serde_json::from_str(&existing).map_err(storage)?;
            if existing.name != requested.name || existing.binding != requested.binding {
                return Err(Error::Conflict);
            }
            if self.role(user, existing.id)? != Role::Owner {
                return Err(Error::Storage(
                    "recovered collection is missing its intended owner".into(),
                ));
            }
            return Ok(existing);
        }
        let recovery: Option<String> = lock(&self.db)?
            .query_row(
                "SELECT record FROM private.publication_recovery WHERE transaction_id=? AND kind='collection_create'",
                [requested.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        let recovery = match recovery {
            Some(record) => {
                let recovery: CollectionCreateRecovery =
                    serde_json::from_str(&record).map_err(storage)?;
                if recovery.owner_user_id != user || recovery.collection != requested {
                    return Err(Error::Conflict);
                }
                recovery
            }
            None => CollectionCreateRecovery {
                collection: requested,
                owner_user_id: user,
                relative_path: String::new(),
            },
        };
        let mut recovery = recovery;
        if recovery.relative_path.is_empty() {
            recovery.relative_path = format!(
                "collections/{}--{}",
                slug(&recovery.collection.name),
                recovery.collection.id
            );
            let now = Utc::now().timestamp();
            lock(&self.db)?
                .execute(
                    "INSERT INTO private.publication_recovery(transaction_id,kind,state,record,created_at,updated_at) VALUES(?, 'collection_create', 'prepared', ?, ?, ?)",
                    params![recovery.collection.id.to_string(), serde_json::to_string(&recovery).map_err(storage)?, now, now],
                )
                .map_err(storage)?;
        }
        self.publication_fault
            .check(PublicationFaultPoint::Prepared)?;
        let collection = recovery.collection;
        let dir = self.archive.join(&recovery.relative_path);
        if !dir.try_exists().map_err(storage)? {
            fs::create_dir(&dir).map_err(storage)?;
        }
        let collection_bytes = toml::to_string_pretty(&collection).map_err(storage)?;
        self.prepare_command(
            "archive",
            &format!("{}/collection.toml", recovery.relative_path),
            &Digest::sha256(collection_bytes.as_bytes()).hex,
            &collection,
        )?;
        if dir.join("collection.toml").try_exists().map_err(storage)? {
            if fs::read(dir.join("collection.toml")).map_err(storage)?
                != collection_bytes.as_bytes()
            {
                return Err(Error::Storage(
                    "collection creation conflicts with durable archive data".into(),
                ));
            }
        } else {
            let temp = dir.join("collection.toml.tmp");
            if temp.try_exists().map_err(storage)? {
                fs::remove_file(&temp).map_err(storage)?;
            }
            write_new(&temp, collection_bytes.as_bytes())?;
            fs::rename(temp, dir.join("collection.toml")).map_err(storage)?;
        }
        sync_directory(&dir)?;
        sync_directory(dir.parent().unwrap())?;
        self.publication_fault
            .check(PublicationFaultPoint::RevisionCommitted)?;
        let checkpoint = index_checkpoint::PublishedCheckpoint::observe(
            &self.archive,
            &[format!("{}/collection.toml", recovery.relative_path)],
        )?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO collections VALUES (?,?,?) ON CONFLICT(id) DO UPDATE SET record=excluded.record,path=excluded.path",
            params![
                collection.id.to_string(),
                serde_json::to_string(&collection).map_err(storage)?,
                recovery.relative_path
            ],
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT INTO private.grants(collection_id,user_id,role,revision) VALUES (?,?,2,1) ON CONFLICT(collection_id,user_id) DO UPDATE SET role=2,revision=private.grants.revision+1",
            params![collection.id.to_string(), user.to_string()],
        )
        .map_err(storage)?;
        tx.execute(
            "DELETE FROM private.publication_recovery WHERE transaction_id=?",
            [collection.id.to_string()],
        )
        .map_err(storage)?;
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
        drop(db);
        self.publication_fault
            .check(PublicationFaultPoint::ProjectionApplied)?;
        self.publication_fault
            .check(PublicationFaultPoint::Completed)?;
        Ok(collection)
    }
    fn role(&self, user: UserId, collection: CollectionId) -> Result<Role> {
        let value: Option<i64> = self
            .read_db()?
            .query_row(
                "SELECT role FROM private.grants WHERE user_id=? AND collection_id=?",
                params![user.to_string(), collection.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        match value {
            Some(0) => Ok(Role::Viewer),
            Some(1) => Ok(Role::Curator),
            Some(2) => Ok(Role::Owner),
            _ => Err(Error::Forbidden),
        }
    }
    fn grant(&self, collection: CollectionId, user: UserId, role: Role) -> Result<()> {
        let expected = self
            .grant_record(collection, user)?
            .map_or(Revision(0), |grant| grant.revision);
        self.set_grant_record(collection, user, expected, Some(role))?;
        Ok(())
    }
    fn browse(&self, user: UserId, query: BrowseQuery) -> Result<Page<Item>> {
        browse::browse(&*self.read_db()?, user, query)
    }
    fn item(&self, id: ItemId) -> Result<Item> {
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let record: String = tx
            .query_row(
                "SELECT record FROM items WHERE id=?",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        let mut item: Item = serde_json::from_str(&record).map_err(storage)?;
        hydrate_captures(&tx, &mut item)?;
        Ok(item)
    }
    fn save(&self, item: Item, expected: Revision) -> Result<Item> {
        self.publish(item, expected, vec![])
    }
    fn set_item_removed(&self, id: ItemId, expected: Revision, removed: bool) -> Result<Item> {
        self.change_item_removed(id, expected, removed)
    }
    fn purge_removed_item(
        &self,
        id: ItemId,
        expected: Revision,
        requester: UserId,
    ) -> Result<collector_app::ItemPurgeResult> {
        Store::purge_removed_item(self, id, expected, requester)
    }
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
        retry_only: bool,
    ) -> Result<collector_app::ItemPurgeResult> {
        Store::purge_item_files(
            self,
            id,
            expected,
            captures,
            remove_copies,
            requester,
            retry_only,
        )
    }
    fn entry_deletion_access(
        &self,
        id: ItemId,
    ) -> Result<Option<collector_app::EntryDeletionAccess>> {
        Store::entry_deletion_access(self, id)
    }
    fn file_deletion_access(
        &self,
        item: ItemId,
        captures: &[CaptureId],
    ) -> Result<Option<collector_app::EntryDeletionAccess>> {
        Store::file_deletion_access(self, item, captures)
    }
    fn unfinished_entry_deletions(&self) -> Result<Vec<ItemId>> {
        self.saved_purges()
    }
    fn finish_entry_deletion(&self, id: ItemId) -> Result<bool> {
        self.finish_saved_purge(id)
    }
    fn retire_item_if_unchanged(
        &self,
        mut item: Item,
        authority_revision: Option<Revision>,
    ) -> Result<()> {
        let _writer = lock(&self.writer)?;
        let current = Catalog::item(self, item.id)?;
        let authority =
            collector_app::ProcessingPort::metadata_authority(self, item.collection_id, item.id)?;
        // Captures, assets and authority have independent revisions. Item revision
        // alone cannot fence a concurrent attachment or manual metadata override.
        if serde_json::to_value(&current).map_err(storage)?
            != serde_json::to_value(&item).map_err(storage)?
            || authority.map(|value| value.revision) != authority_revision
        {
            return Err(Error::Conflict);
        }
        if !item.captures.is_empty() {
            return Err(Error::Conflict);
        }
        let expected = item.revision;
        item.deleted = true;
        self.publish_under_writer(item, expected, vec![])?;
        Ok(())
    }

    fn work(&self, id: WorkId) -> Result<Work> {
        projected_record(&*self.read_db()?, "works", &id.to_string())
    }
    fn save_work(&self, mut work: Work, expected: Revision) -> Result<Work> {
        work.validate()?;
        let _writer = lock(&self.writer)?;
        let db = self.read_db()?;
        let current = projected_revision(&db, "works", &work.id.to_string(), work.collection_id)?;
        if current != expected.0 {
            return Err(Error::Conflict);
        }
        work.revision = Revision(
            current
                .checked_add(1)
                .ok_or_else(|| Error::Invalid("work revision overflow".into()))?,
        );
        reference_index::validate_change(
            &db,
            CollectionGraph {
                works: vec![work.clone()],
                ..Default::default()
            },
            work.collection_id,
        )?;
        let collection = collection_path(&db, &self.archive, work.collection_id)?;
        drop(db);
        let publication = publish_v3_revision(
            &self.with_command_result(&work)?,
            V3RevisionTarget {
                collection: &collection,
                directory_kind: "works",
                entity_id: work.id.to_string(),
                collection_id: work.collection_id,
                expected: Revision(current),
                revision: work.revision,
            },
            work.clone(),
            vec![],
        )?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO works VALUES (?,?,?,?) ON CONFLICT(id) DO UPDATE SET collection_id=excluded.collection_id,revision=excluded.revision,record=excluded.record",
            params![work.id.to_string(), work.collection_id.to_string(), work.revision.0, serde_json::to_string(&work).map_err(storage)?],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, publication)?;
        Ok(work)
    }
    fn edition(&self, id: EditionId) -> Result<Edition> {
        projected_record(&*self.read_db()?, "editions", &id.to_string())
    }
    fn save_edition(&self, mut edition: Edition, expected: Revision) -> Result<Edition> {
        edition.validate()?;
        let _writer = lock(&self.writer)?;
        let db = self.read_db()?;
        let current = projected_revision(
            &db,
            "editions",
            &edition.id.to_string(),
            edition.collection_id,
        )?;
        if current != expected.0 {
            return Err(Error::Conflict);
        }
        edition.revision = Revision(
            current
                .checked_add(1)
                .ok_or_else(|| Error::Invalid("edition revision overflow".into()))?,
        );
        reference_index::validate_change(
            &db,
            CollectionGraph {
                editions: vec![edition.clone()],
                ..Default::default()
            },
            edition.collection_id,
        )?;
        let collection = collection_path(&db, &self.archive, edition.collection_id)?;
        drop(db);
        let publication = publish_v3_revision(
            &self.with_command_result(&edition)?,
            V3RevisionTarget {
                collection: &collection,
                directory_kind: "editions",
                entity_id: edition.id.to_string(),
                collection_id: edition.collection_id,
                expected: Revision(current),
                revision: edition.revision,
            },
            edition.clone(),
            vec![],
        )?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO editions VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET collection_id=excluded.collection_id,revision=excluded.revision,work_id=excluded.work_id,record=excluded.record",
            params![edition.id.to_string(), edition.collection_id.to_string(), edition.revision.0, edition.work_id.map(|id| id.to_string()), serde_json::to_string(&edition).map_err(storage)?],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, publication)?;
        Ok(edition)
    }
    fn capture(&self, id: CaptureId) -> Result<Capture> {
        let record: String = self
            .read_db()?
            .query_row(
                "SELECT record FROM captures WHERE id=?",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        serde_json::from_str(&record).map_err(storage)
    }
    fn save_capture(&self, mut capture: Capture, expected: Revision) -> Result<Capture> {
        capture.validate()?;
        let _writer = lock(&self.writer)?;
        let db = self.read_db()?;
        let current = projected_revision(
            &db,
            "captures",
            &capture.id.to_string(),
            capture.collection_id,
        )?;
        if current != expected.0 {
            return Err(Error::Conflict);
        }
        let collection_path = collection_path(&db, &self.archive, capture.collection_id)?;
        capture.revision = Revision(
            current
                .checked_add(1)
                .ok_or_else(|| Error::Invalid("capture revision overflow".into()))?,
        );
        reference_index::validate_change(
            &db,
            CollectionGraph {
                captures: vec![capture.clone()],
                ..Default::default()
            },
            capture.collection_id,
        )?;
        let legacy_root: Option<(String, String)> = db
            .query_row(
                "SELECT item_id,relative_path FROM legacy_payload_locators WHERE capture_id=?",
                [capture.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let legacy_root = match legacy_root {
            Some((item_id, relative_path)) => Some(archive_v3::LegacyCaptureRootV3 {
                item_id: item_id.parse().map_err(storage)?,
                relative_path,
            }),
            None => None,
        };
        let record = archive_v3::CaptureRecordV3 {
            capture: capture.clone(),
            legacy_root,
        };
        drop(db);
        let publication = publish_v3_revision(
            &self.with_command_result(&capture)?,
            V3RevisionTarget {
                collection: &collection_path,
                directory_kind: "captures",
                entity_id: capture.id.to_string(),
                collection_id: capture.collection_id,
                expected: Revision(current),
                revision: capture.revision,
            },
            record,
            vec![],
        )?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project_capture(&tx, &capture)?;
        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, publication)?;
        Ok(capture)
    }
    fn evidence(&self, id: ItemId) -> Result<Vec<Evidence>> {
        let db = self.read_db()?;
        let mut stmt = db
            .prepare("SELECT record FROM evidence WHERE item_id=? ORDER BY id")
            .map_err(storage)?;
        let values = stmt
            .query_map([id.to_string()], |r| r.get::<_, String>(0))
            .map_err(storage)?;
        let mut evidence = Vec::new();
        for value in values {
            let record: archive_v3::EvidenceRecordV3 =
                serde_json::from_str(&value.map_err(storage)?).map_err(storage)?;
            let item_id = record.item_id.ok_or_else(|| {
                Error::Storage("item Evidence projection contains unattached Evidence".into())
            })?;
            for representation_id in record.representation_ids {
                evidence.push(Evidence {
                    id: record.id,
                    item_id,
                    representation_id,
                    kind: record.kind.clone(),
                    outcome: record.outcome.clone(),
                    inputs: record.inputs.clone(),
                    implementation: record.implementation.clone(),
                    implementation_version: record.implementation_version.clone(),
                    catalog: record.catalog.clone(),
                    details: record.details.clone(),
                    created_at: record.created_at,
                });
            }
        }
        Ok(evidence)
    }
}

impl AccessPort for Store {
    fn grant_for_user(&self, collection: CollectionId, user: UserId) -> Result<Option<GrantView>> {
        self.grant_record(collection, user)
    }

    fn grants(
        &self,
        collection: CollectionId,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<GrantView>> {
        self.grants_record(collection, search, cursor, limit)
    }

    fn set_grant(
        &self,
        by: UserId,
        collection: CollectionId,
        user: UserId,
        expected: Revision,
        role: Option<Role>,
    ) -> Result<Option<GrantView>> {
        let _authority = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        let result = self.audited_grant_effect(
            &tx,
            GrantAudit {
                by,
                event: "collection_access_changed",
            },
            collection,
            user,
            expected,
            role,
        )?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }

    fn account_grants(&self, user: UserId) -> Result<Vec<collector_app::AccountGrant>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare(
                "SELECT g.collection_id,g.role,g.revision,(SELECT COUNT(*) FROM private.grants o JOIN private.users u ON u.id=o.user_id WHERE o.collection_id=g.collection_id AND o.user_id<>g.user_id AND o.role=?2 AND u.enabled=1) FROM private.grants g WHERE g.user_id=?1 ORDER BY g.collection_id",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![user.to_string(), Role::Owner as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, u64>(3)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (collection, role, revision, other_owners) = row.map_err(storage)?;
            Ok(collector_app::AccountGrant {
                collection_id: collection.parse().map_err(storage)?,
                role: role_from_database(role)?,
                revision: Revision(revision),
                other_enabled_owners: other_owners,
            })
        })
        .collect()
    }

    fn set_account_grants(
        &self,
        by: UserId,
        user: UserId,
        changes: &[collector_app::AccountAccessChange],
    ) -> Result<()> {
        let _authority = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        // Each change goes through the one grant write, without the command
        // receipt: that is completed once, below, in the same transaction.
        let each = Self {
            receipt: None,
            ..self.clone()
        };
        for change in changes {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM collections WHERE id=?)",
                    [change.collection_id.to_string()],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if !exists {
                return Err(Error::NotFound);
            }
            each.audited_grant_effect(
                &tx,
                GrantAudit {
                    by,
                    event: "collection_access_changed_by_administrator",
                },
                change.collection_id,
                user,
                change.expected_revision,
                change.role,
            )?;
        }
        self.record_command(&tx, &())?;
        tx.commit().map_err(storage)
    }
}
