//! Private selections, member outcomes and atomic parent-owned Job admission.
use super::*;
use collector_app::{
    BulkLibraryCounts, BulkLibraryKind, BulkLibraryPort, BulkLibraryState, BulkLibrarySummary,
    BulkMemberFilter, BulkMemberState, FrozenBulkLibraryMember, PrivateBulkLibrary,
};
pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS private.bulk_library(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,state TEXT NOT NULL,record TEXT NOT NULL);CREATE INDEX IF NOT EXISTS private.bulk_library_owner ON bulk_library(user_id,id);CREATE INDEX IF NOT EXISTS private.bulk_library_recovery ON bulk_library(state,id);CREATE TABLE IF NOT EXISTS private.bulk_library_members(batch_id TEXT NOT NULL,position INTEGER NOT NULL,collection_id TEXT NOT NULL,item_id TEXT NOT NULL,state TEXT NOT NULL,job_id TEXT,record TEXT NOT NULL,PRIMARY KEY(batch_id,position));CREATE INDEX IF NOT EXISTS private.bulk_library_admission ON bulk_library_members(batch_id,state,position);CREATE INDEX IF NOT EXISTS private.bulk_library_jobs ON bulk_library_members(job_id,batch_id);CREATE INDEX IF NOT EXISTS private.bulk_library_collection ON bulk_library_members(collection_id,batch_id);").map_err(storage)?;
    record_batch_collections(db)
}

/// Batches saved before their summary listed their collections get the list
/// from their entries, in one statement, so a crash leaves each batch either
/// converted or as it was, and the next start converts the rest. A batch
/// whose entries were all deleted since gets an empty list: it touches no
/// collection any more, so no list shows it. Its record is kept.
fn record_batch_collections(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE private.bulk_library SET record=json_set(record,'$.summary.collection_ids',json(
           (SELECT json_group_array(collection_id) FROM
              (SELECT DISTINCT m.collection_id FROM private.bulk_library_members m
               WHERE m.batch_id=bulk_library.id ORDER BY m.collection_id))))
         WHERE json_type(record,'$.summary.collection_ids') IS NULL",
        [],
    )
    .map_err(storage)?;
    Ok(())
}

/// The batch lists only show batches with an entry in one of the given
/// collections.
const IN_COLLECTIONS: &str = "EXISTS(SELECT 1 FROM json_each(b.record,'$.summary.collection_ids') c WHERE c.value IN (SELECT value FROM json_each(?)))";

fn collection_list(collections: &[CollectionId]) -> Result<String> {
    serde_json::to_string(collections).map_err(storage)
}
fn label<T: serde::Serialize>(value: T) -> Result<String> {
    serde_json::to_value(value)
        .map_err(storage)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Storage("invalid bulk state".into()))
}
fn read(db: &Connection, user: UserId, id: JobId) -> Result<PrivateBulkLibrary> {
    let raw: Option<String> = db
        .query_row(
            "SELECT record FROM private.bulk_library WHERE id=? AND user_id=?",
            params![id.to_string(), user.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    serde_json::from_str(&raw.ok_or(Error::NotFound)?).map_err(storage)
}
fn write(db: &Connection, record: &PrivateBulkLibrary) -> Result<()> {
    db.execute(
        "UPDATE private.bulk_library SET state=?,record=? WHERE id=? AND user_id=?",
        params![
            label(record.summary.state)?,
            serde_json::to_string(record).map_err(storage)?,
            record.summary.id.to_string(),
            record.user_id.to_string()
        ],
    )
    .map_err(storage)?;
    Ok(())
}
pub(crate) fn ensure_curator(
    db: &Connection,
    user: UserId,
    collection: CollectionId,
) -> Result<()> {
    let yes:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM private.users u JOIN private.grants g ON g.user_id=u.id WHERE u.id=? AND u.enabled=1 AND g.collection_id=? AND g.role>=1)",params![user.to_string(),collection.to_string()],|r|r.get(0)).map_err(storage)?;
    if yes { Ok(()) } else { Err(Error::Forbidden) }
}
pub(crate) fn add_planned_tracks(
    db: &Connection,
    user: UserId,
    parent: JobId,
    member: &collector_app::BulkLibraryMemberView,
) -> Result<()> {
    let mut record = read(db, user, parent)?;
    record.summary.tracks += u32::from(member.tracks);
    record.summary.already_ready += u32::from(member.already_ready);
    write(db, &record)
}

fn queue_parent(db: &Connection, record: &PrivateBulkLibrary, now: i64) -> Result<()> {
    let id = record.summary.id;
    db.execute("INSERT INTO private.jobs(id,user_id,kind,state,phase,completed_units,total_units,attempt,created_at,updated_at,request,cancellation_requested) VALUES(?,?,'bulk_library','queued','queued',0,?,1,?,?,?,0)",params![id.to_string(),record.user_id.to_string(),record.summary.selected,now,now,serde_json::json!({"bulk_id":id}).to_string()]).map_err(storage)?;
    Ok(())
}

// A retry can arrive just after a running coordinator checks for more work.
fn wake_bulk_parent(db: &Connection, id: JobId, user: UserId, now: i64) -> Result<()> {
    db.execute(
        "UPDATE private.jobs SET state='queued',phase='queued',updated_at=?3
         WHERE id=?1 AND user_id=?2 AND cancellation_requested=0 AND
           ((state='queued' AND phase='waiting_capacity') OR
            (state='completed' AND EXISTS(
                SELECT 1 FROM private.bulk_library_members WHERE batch_id=?1 AND state='ready'
            )))",
        params![id.to_string(), user.to_string(), now],
    )
    .map_err(storage)?;
    Ok(())
}

fn limit(value: u16) -> Result<u16> {
    if (1..=200).contains(&value) {
        Ok(value)
    } else {
        Err(Error::Invalid("Use a 1–200 member page.".into()))
    }
}
impl BulkLibraryPort for Store {
    fn freeze_bulk_library(
        &self,
        record: PrivateBulkLibrary,
        members: Vec<FrozenBulkLibraryMember>,
    ) -> Result<BulkLibrarySummary> {
        let _writer = if record.summary.plans_during_admission {
            None
        } else {
            Some(lock(&self.writer)?)
        };
        for item in members.iter().filter_map(|member| member.item.as_ref()) {
            if serde_json::to_value(self.item(item.id)?).map_err(storage)?
                != serde_json::to_value(item).map_err(storage)?
            {
                return Err(Error::Conflict);
            }
        }
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO private.bulk_library VALUES(?,?,?,?)",
            params![
                record.summary.id.to_string(),
                record.user_id.to_string(),
                label(record.summary.state)?,
                serde_json::to_string(&record).map_err(storage)?
            ],
        )
        .map_err(storage)?;
        let mut checked = std::collections::BTreeSet::new();
        {
            let mut insert = tx
                .prepare("INSERT INTO private.bulk_library_members VALUES(?,?,?,?,?,NULL,?)")
                .map_err(storage)?;
            for member in members {
                let raw = serde_json::to_string(&member).map_err(storage)?;
                if raw.len() > 12 * 1024 * 1024 {
                    return Err(Error::Invalid(
                        "An album exceeds the 12 MiB frozen manifest limit. Select fewer disc sources.".into(),
                    ));
                }
                if checked.insert(member.view.collection_id) {
                    ensure_curator(&tx, record.user_id, member.view.collection_id)?;
                }
                insert
                    .execute(params![
                        record.summary.id.to_string(),
                        member.view.position,
                        member.view.collection_id.to_string(),
                        member.view.item_id.to_string(),
                        label(member.view.state)?,
                        raw
                    ])
                    .map_err(storage)?;
            }
        }
        if record.summary.state == BulkLibraryState::Accepted {
            queue_parent(&tx, &record, self.clock.now().timestamp())?;
        }
        self.record_command(&tx, &record.summary)?;
        tx.commit().map_err(storage)?;
        Ok(record.summary)
    }
    fn bulk_library(&self, user: UserId, id: JobId) -> Result<PrivateBulkLibrary> {
        {
            let db = lock(&self.db)?;
            read(&db, user, id)
        }
    }
    fn bulk_library_page(
        &self,
        user: UserId,
        collections: &[CollectionId],
        after: Option<JobId>,
        page_limit: u16,
    ) -> Result<Page<BulkLibrarySummary>> {
        let page_limit = limit(page_limit)?;
        let db = lock(&self.db)?;
        let mut stmt = db
            .prepare(&format!("SELECT record FROM private.bulk_library b WHERE user_id=? AND (? IS NULL OR id>?) AND {IN_COLLECTIONS} ORDER BY id LIMIT ?"))
            .map_err(storage)?;
        let mut items = stmt
            .query_map(
                params![
                    user.to_string(),
                    after.map(|id| id.to_string()),
                    after.map(|id| id.to_string()),
                    collection_list(collections)?,
                    u32::from(page_limit) + 1
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?
            .map(|r| {
                serde_json::from_str::<PrivateBulkLibrary>(&r.map_err(storage)?)
                    .map(|v| v.summary)
                    .map_err(storage)
            })
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if items.len() > usize::from(page_limit) {
            items.pop();
            items.last().map(|v| v.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }
    fn active_bulk_libraries(
        &self,
        user: UserId,
        collections: &[CollectionId],
        page_limit: u16,
    ) -> Result<Vec<BulkLibrarySummary>> {
        let page_limit = limit(page_limit)?;
        let db = lock(&self.db)?;
        let mut stmt = db
            .prepare(&format!("SELECT record FROM private.bulk_library b WHERE user_id=? AND state IN ('accepted','cancelling') AND {IN_COLLECTIONS} ORDER BY id DESC LIMIT ?"))
            .map_err(storage)?;
        let items = stmt
            .query_map(
                params![
                    user.to_string(),
                    collection_list(collections)?,
                    u32::from(page_limit)
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?
            .map(|r| {
                serde_json::from_str::<PrivateBulkLibrary>(&r.map_err(storage)?)
                    .map(|v| v.summary)
                    .map_err(storage)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(items)
    }
    fn bulk_library_members(
        &self,
        user: UserId,
        id: JobId,
        after: Option<u32>,
        page_limit: u16,
        filter: BulkMemberFilter,
        visible: Option<&[CollectionId]>,
    ) -> Result<Page<FrozenBulkLibraryMember>> {
        let page_limit = limit(page_limit)?;
        let db = lock(&self.db)?;
        read(&db, user, id)?;
        let visible = visible.map(collection_list).transpose()?;
        let predicate = match filter {
            BulkMemberFilter::All => "",
            BulkMemberFilter::Selected => "AND state!='excluded'",
            BulkMemberFilter::Admission => "AND state='ready'",
            BulkMemberFilter::Unsettled => "AND state IN ('queued','running')",
        };
        let mut stmt = db
            .prepare(&format!(
                "SELECT record FROM private.bulk_library_members
             WHERE batch_id=?1 AND position>COALESCE(?2,-1) {predicate}
               AND (?4 IS NULL OR collection_id IN (SELECT value FROM json_each(?4)))
             ORDER BY position LIMIT ?3"
            ))
            .map_err(storage)?;
        let mut rows = stmt
            .query(params![
                id.to_string(),
                after,
                u32::from(page_limit) + 1,
                visible
            ])
            .map_err(storage)?;
        let mut items = Vec::new();
        let mut bytes = 0usize;
        let mut more = false;
        while let Some(row) = rows.next().map_err(storage)? {
            let raw: String = row.get(0).map_err(storage)?;
            if items.len() >= usize::from(page_limit)
                || (!items.is_empty() && bytes + raw.len() > 12 * 1024 * 1024)
            {
                more = true;
                break;
            }
            if raw.len() > 12 * 1024 * 1024 {
                return Err(Error::Storage(
                    "Frozen album exceeds its 12 MiB manifest limit.".into(),
                ));
            }
            bytes += raw.len();
            items.push(serde_json::from_str::<FrozenBulkLibraryMember>(&raw).map_err(storage)?);
        }
        let next_cursor = if more {
            items.last().map(|m| m.view.position.to_string())
        } else {
            None
        };
        for member in &mut items {
            let denied = match ensure_curator(&db, user, member.view.collection_id) {
                Ok(()) => false,
                Err(Error::Forbidden | Error::NotFound) => true,
                Err(error) => return Err(error),
            };
            if denied {
                member.view.title = "Access to this entry was revoked".into();
                member.view.artwork_asset_id = None;
                member.view.reason = Some(
                    "Collection permission is required to inspect or process this entry.".into(),
                );
                member.view.state = BulkMemberState::Review;
                member.input = None;
            }
        }
        Ok(Page { items, next_cursor })
    }
    fn bulk_library_counts(
        &self,
        user: UserId,
        id: JobId,
        collections: &[CollectionId],
    ) -> Result<BulkLibraryCounts> {
        let db = lock(&self.db)?;
        read(&db, user, id)?;
        let list = collection_list(collections)?;
        let mut counts = db
            .query_row(
                "SELECT count(*),COALESCE(SUM(state='excluded'),0),
                   COALESCE(SUM(state IN ('ready','queued','running')),0),
                   COALESCE(SUM(state='succeeded'),0),COALESCE(SUM(state IN ('failed','review')),0),
                   COALESCE(SUM(json_extract(record,'$.view.tracks')),0),
                   COALESCE(SUM(json_extract(record,'$.view.already_ready')),0)
                 FROM private.bulk_library_members
                 WHERE batch_id=?1 AND collection_id IN (SELECT value FROM json_each(?2))",
                params![id.to_string(), list],
                |r| {
                    Ok(BulkLibraryCounts {
                        selected: r.get(0)?,
                        excluded: r.get(1)?,
                        pending: r.get(2)?,
                        succeeded: r.get(3)?,
                        failed: r.get(4)?,
                        tracks: r.get(5)?,
                        already_ready: r.get(6)?,
                        source_bytes: ByteLength(0),
                    })
                },
            )
            .map_err(storage)?;
        // The original files of the entries a preview froze and will work on.
        let bytes: i64 = db
            .query_row(
                "SELECT COALESCE(SUM(json_extract(f.value,'$.bytes')),0)
                 FROM private.bulk_library_members m,
                   json_each(m.record,'$.item.captures') c,
                   json_each(c.value,'$.representations') r,
                   json_each(r.value,'$.files') f
                 WHERE m.batch_id=?1 AND m.state!='excluded'
                   AND m.collection_id IN (SELECT value FROM json_each(?2))
                   AND json_extract(r.value,'$.role')='preservation_master'",
                params![id.to_string(), collection_list(collections)?],
                |r| r.get(0),
            )
            .map_err(storage)?;
        counts.source_bytes = ByteLength(u64::try_from(bytes).map_err(storage)?);
        Ok(counts)
    }
    fn accept_bulk_library(&self, user: UserId, id: JobId) -> Result<BulkLibrarySummary> {
        let _publication_gate = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let mut record = read(&tx, user, id)?;
        if record.summary.state != BulkLibraryState::Preview || !record.summary.can_start {
            return Err(Error::Conflict);
        }
        let mut stmt=tx.prepare("SELECT DISTINCT collection_id FROM private.bulk_library_members WHERE batch_id=? AND state='ready'").map_err(storage)?;
        let collections = stmt
            .query_map([id.to_string()], |r| r.get::<_, String>(0))
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        drop(stmt);
        for collection in collections {
            ensure_curator(&tx, user, collection.parse().map_err(storage)?)?;
        }
        queue_parent(&tx, &record, self.clock.now().timestamp())?;
        record.summary.state = BulkLibraryState::Accepted;
        record.summary.can_start = false;
        record.summary.can_cancel = true;
        record.summary.updated_at = self.clock.now();
        write(&tx, &record)?;
        self.record_command(&tx, &record.summary)?;
        tx.commit().map_err(storage)?;
        Ok(record.summary)
    }
    fn admit_bulk_library_member(
        &self,
        claim: &JobClaim,
        position: u32,
        item: &Item,
        spec: JobSpec,
    ) -> Result<JobId> {
        let _writer = lock(&self.writer)?;
        let member = {
            let db = lock(&self.db)?;
            let raw:String=db.query_row("SELECT record FROM private.bulk_library_members WHERE batch_id=? AND position=?",params![claim.id.to_string(),position],|r|r.get(0)).map_err(storage)?;
            serde_json::from_str::<FrozenBulkLibraryMember>(&raw).map_err(storage)?
        };
        if serde_json::to_value(self.item(item.id)?).map_err(storage)?
            != serde_json::to_value(item).map_err(storage)?
        {
            return Err(Error::Conflict);
        }
        match &member.preparation {
            Some(selection)
                if selection.revision == item.revision
                    && matches!(&spec.frozen_input, Some(FrozenJobInput::DerivativeBatch(_))) => {}
            None if serde_json::to_value(&spec.frozen_input).map_err(storage)?
                == serde_json::to_value(&member.input).map_err(storage)? => {}
            _ => return Err(Error::Conflict),
        }
        self.enqueue_job_record_with_owners(
            spec,
            None,
            Some((claim.id, &claim.claim_token, position)),
        )
    }
    fn retry_bulk_preparation_member(&self, claim: &JobClaim, position: u32) -> Result<()> {
        let _publication_gate = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let now = self.clock.now().timestamp();
        let row: Option<(String, String)> = tx.query_row(
            "SELECT m.job_id,m.collection_id
             FROM private.bulk_library_members m
             JOIN private.bulk_library b ON b.id=m.batch_id
             JOIN private.jobs j ON j.id=b.id
             WHERE b.id=? AND b.user_id=? AND b.state='accepted'
               AND j.claim_token=? AND j.lease_expires>? AND j.state='running'
               AND j.cancellation_requested=0 AND m.position=? AND m.state='ready' AND m.job_id IS NOT NULL",
            params![claim.id.to_string(),claim.user_id.to_string(),claim.claim_token,now,position],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional().map_err(storage)?;
        let (job, collection) = row.ok_or(Error::JobCancelled)?;
        ensure_curator(&tx, claim.user_id, collection.parse().map_err(storage)?)?;
        Self::retry_preparation_batch_in_tx(
            &tx,
            job.parse().map_err(storage)?,
            claim.user_id,
            now,
        )?;
        tx.execute(
            "UPDATE private.bulk_library_members SET state='queued',record=json_set(record,'$.view.state','queued','$.view.reason',NULL)
             WHERE batch_id=? AND position=?",
            params![claim.id.to_string(),position],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(())
    }

    fn bulk_library_capacity(&self, user: UserId, kind: BulkLibraryKind) -> Result<u32> {
        let db = lock(&self.db)?;
        let count: u32 = if kind == BulkLibraryKind::AccurateRip {
            db.query_row("SELECT count(*) FROM private.jobs WHERE user_id=? AND kind='accuraterip_check' AND state IN ('queued','running','cancel_requested')",[user.to_string()],|r|r.get(0)).map_err(storage)?
        } else if kind == BulkLibraryKind::MusicPreparation {
            db.query_row("SELECT count(*) FROM private.jobs j WHERE user_id=? AND kind='music_derivative_batch' AND cancellation_requested=0 AND (state IN ('queued','running','cancel_requested') OR EXISTS(SELECT 1 FROM private.preparation_members m JOIN private.jobs c ON c.id=m.job_id WHERE m.batch_id=j.id AND c.state IN ('queued','running','cancel_requested')))",[user.to_string()],|r|r.get(0)).map_err(storage)?
        } else {
            db.query_row("SELECT count(*) FROM private.jobs WHERE user_id=? AND kind IN ('metadata_resolution','metadata_existing') AND state IN ('queued','running','cancel_requested')",[user.to_string()],|r|r.get(0)).map_err(storage)?
        };
        Ok(32u32.saturating_sub(count))
    }
    fn yield_bulk_library(&self, claim: &JobClaim) -> Result<()> {
        let db = lock(&self.db)?;
        if db.execute("UPDATE private.jobs SET state='queued',phase='waiting_capacity',claim_token=NULL,worker_instance=NULL,lease_expires=NULL,updated_at=? WHERE id=? AND claim_token=? AND state='running' AND cancellation_requested=0",params![self.clock.now().timestamp(),claim.id.to_string(),claim.claim_token]).map_err(storage)?!=1{return Err(Error::JobCancelled);}
        Ok(())
    }
    fn change_bulk_library(
        &self,
        user: UserId,
        id: JobId,
        cancel: bool,
    ) -> Result<BulkLibrarySummary> {
        self.change_bulk_library_record(user, id, cancel, true)
    }
    fn settle_bulk_library_member(
        &self,
        user: UserId,
        id: JobId,
        position: u32,
        state: BulkMemberState,
        reason: Option<String>,
        claim_token: Option<&str>,
    ) -> Result<()> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        read(&tx, user, id)?;
        if let Some(token) = claim_token {
            let current: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM private.jobs j JOIN private.bulk_library_members m ON m.batch_id=j.id WHERE j.id=? AND j.claim_token=? AND j.lease_expires>? AND j.state='running' AND j.cancellation_requested=0 AND m.position=? AND m.state='ready')",params![id.to_string(),token,self.clock.now().timestamp(),position],|r|r.get(0)).map_err(storage)?;
            if !current {
                return Err(Error::JobCancelled);
            }
        }
        tx.execute(
            "UPDATE private.bulk_library_members AS m SET state=?1,record=json_set(record,'$.view.state',?1,'$.view.reason',?2)
             WHERE batch_id=?3 AND position=?4 AND
               (?5 OR (m.state IN ('queued','running') AND NOT EXISTS(
                 SELECT 1 FROM private.jobs j WHERE j.state IN ('queued','running','cancel_requested')
                 AND (j.id=m.job_id OR j.id IN (
                   SELECT job_id FROM private.preparation_members WHERE batch_id=m.job_id
                 ))
               )))",
            params![label(state)?,reason,id.to_string(),position,claim_token.is_some()],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(())
    }
    fn unfinished_bulk_library(
        &self,
        after: Option<JobId>,
        page_limit: u16,
    ) -> Result<Vec<PrivateBulkLibrary>> {
        let page_limit = limit(page_limit)?;
        let db = lock(&self.db)?;
        let mut stmt=db.prepare("SELECT record FROM private.bulk_library WHERE state IN ('accepted','cancelling') AND (? IS NULL OR id>?) ORDER BY id LIMIT ?").map_err(storage)?;
        stmt.query_map(
            params![
                after.map(|id| id.to_string()),
                after.map(|id| id.to_string()),
                page_limit
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?
        .map(|r| serde_json::from_str(&r.map_err(storage)?).map_err(storage))
        .collect()
    }
    fn reconcile_bulk_library(&self, user: UserId, id: JobId) -> Result<BulkLibrarySummary> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let mut record = read(&tx, user, id)?;
        if !matches!(
            record.summary.state,
            BulkLibraryState::Accepted | BulkLibraryState::Cancelling
        ) {
            return Ok(record.summary);
        }
        let (pending,success,failed):(u32,u32,u32)=tx.query_row("SELECT COALESCE(SUM(state IN ('ready','queued','running')),0),COALESCE(SUM(state='succeeded'),0),COALESCE(SUM(state IN ('failed','review')),0) FROM private.bulk_library_members WHERE batch_id=?",[id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(storage)?;
        record.summary.pending = pending;
        record.summary.succeeded = success;
        record.summary.failed = failed;
        let retryable:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM private.bulk_library_members WHERE batch_id=? AND state='failed')",[id.to_string()],|r|r.get(0)).map_err(storage)?;
        record.summary.admission_error = tx
            .query_row(
                "SELECT error FROM private.jobs WHERE id=? AND state='failed'",
                [id.to_string()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(storage)?
            .flatten();
        record.summary.can_retry = (retryable || record.summary.admission_error.is_some())
            && record.summary.state != BulkLibraryState::Cancelling
            && record.summary.state != BulkLibraryState::Cancelled;
        if pending == 0 {
            record.summary.state = if record.summary.state == BulkLibraryState::Cancelling {
                BulkLibraryState::Cancelled
            } else {
                BulkLibraryState::Completed
            };
            record.summary.can_cancel = false;
        }
        if record.summary.state == BulkLibraryState::Accepted {
            wake_bulk_parent(&tx, id, user, self.clock.now().timestamp())?;
        }
        record.summary.updated_at = self.clock.now();
        write(&tx, &record)?;
        tx.commit().map_err(storage)?;
        Ok(record.summary)
    }
    fn pause_bulk_library(
        &self,
        user: UserId,
        id: JobId,
        reason: &str,
    ) -> Result<BulkLibrarySummary> {
        let _publication_gate = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let mut record = read(&tx, user, id)?;
        if !matches!(
            record.summary.state,
            BulkLibraryState::Accepted | BulkLibraryState::Cancelling
        ) {
            return Ok(record.summary);
        }
        let now = self.clock.now().timestamp();
        // Pause all unadmitted `ready` members and queued child jobs as `failed`
        // with the auth-rejection reason so Retry can resume them once the key is fixed.
        let mut stmt = tx
            .prepare(
                "SELECT position, record FROM private.bulk_library_members
                 WHERE batch_id=? AND state IN ('ready','queued','running')
                 ORDER BY position",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([id.to_string()], |r| {
                Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        drop(stmt);
        for (position, raw) in rows {
            let mut member: FrozenBulkLibraryMember =
                serde_json::from_str(&raw).map_err(storage)?;
            match member.view.state {
                BulkMemberState::Ready => {
                    member.view.state = BulkMemberState::Failed;
                    member.view.reason = Some(reason.to_owned());
                    tx.execute(
                        "UPDATE private.bulk_library_members SET state='failed', record=?
                         WHERE batch_id=? AND position=?",
                        params![
                            serde_json::to_string(&member).map_err(storage)?,
                            id.to_string(),
                            position
                        ],
                    )
                    .map_err(storage)?;
                }
                BulkMemberState::Queued => {
                    if let Some(job) = member.view.job_id {
                        tx.execute(
                            "UPDATE private.jobs
                             SET state=CASE WHEN state='queued' THEN 'failed' WHEN state='running' THEN 'cancel_requested' ELSE state END,
                                 cancellation_requested=CASE WHEN state='running' THEN 1 ELSE cancellation_requested END,
                                 error=CASE WHEN state='queued' THEN ? ELSE error END,
                                 updated_at=?
                             WHERE id=? AND user_id=?",
                            params![reason, now, job.to_string(), user.to_string()],
                        )
                        .map_err(storage)?;
                    }
                    member.view.state = BulkMemberState::Failed;
                    member.view.reason = Some(reason.to_owned());
                    tx.execute(
                        "UPDATE private.bulk_library_members SET state='failed', record=?
                         WHERE batch_id=? AND position=?",
                        params![
                            serde_json::to_string(&member).map_err(storage)?,
                            id.to_string(),
                            position
                        ],
                    )
                    .map_err(storage)?;
                }
                BulkMemberState::Running => {
                    if let Some(job) = member.view.job_id {
                        tx.execute(
                            "UPDATE private.jobs
                             SET cancellation_requested=1,
                                 state=CASE WHEN state='running' THEN 'cancel_requested' WHEN state='queued' THEN 'failed' ELSE state END,
                                 error=CASE WHEN state='queued' THEN ? ELSE error END,
                                 updated_at=?
                             WHERE id=? AND user_id=?",
                            params![reason, now, job.to_string(), user.to_string()],
                        )
                        .map_err(storage)?;
                    }
                }
                _ => {}
            }
        }
        // Stop the parent admission job so no more members are admitted.
        tx.execute(
            "UPDATE private.jobs
             SET state=CASE WHEN state='queued' THEN 'failed' WHEN state='running' THEN 'cancel_requested' ELSE state END,
                 cancellation_requested=CASE WHEN state='running' THEN 1 ELSE cancellation_requested END,
                 error=?,
                 updated_at=?
             WHERE id=? AND user_id=?",
            params![reason, now, id.to_string(), user.to_string()],
        )
        .map_err(storage)?;
        let (pending, success, failed): (u32, u32, u32) = tx
            .query_row(
                "SELECT COALESCE(SUM(state IN ('ready','queued','running')),0),
                        COALESCE(SUM(state='succeeded'),0),
                        COALESCE(SUM(state IN ('failed','review')),0)
                 FROM private.bulk_library_members WHERE batch_id=?",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(storage)?;
        record.summary.pending = pending;
        record.summary.succeeded = success;
        record.summary.failed = failed;
        record.summary.admission_error = Some(reason.to_owned());
        record.summary.can_retry = true;
        if pending == 0 {
            record.summary.state = BulkLibraryState::Completed;
            record.summary.can_cancel = false;
        }
        record.summary.updated_at = self.clock.now();
        write(&tx, &record)?;
        tx.commit().map_err(storage)?;
        Ok(record.summary)
    }
}

impl Store {
    pub(crate) fn change_bulk_library_record(
        &self,
        user: UserId,
        id: JobId,
        cancel: bool,
        summary_receipt: bool,
    ) -> Result<BulkLibrarySummary> {
        let _publication_gate = if cancel {
            Some(lock(&self.job_publication_gate)?)
        } else {
            None
        };
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let mut record = read(&tx, user, id)?;
        if (cancel && !record.summary.can_cancel) || (!cancel && !record.summary.can_retry) {
            return Err(Error::Conflict);
        }
        if cancel {
            tx.execute("UPDATE private.bulk_library_members SET state='cancelled',record=json_set(record,'$.view.state','cancelled') WHERE batch_id=? AND state='ready'",[id.to_string()]).map_err(storage)?;
        }
        let retry_in_worker = !cancel && record.summary.kind == BulkLibraryKind::MusicPreparation;
        if retry_in_worker {
            tx.execute(
                "UPDATE private.bulk_library_members SET state='ready',record=json_set(record,'$.view.state','ready','$.view.reason',NULL)
                 WHERE batch_id=? AND state='failed' AND job_id IS NOT NULL",
                [id.to_string()],
            ).map_err(storage)?;
        }
        let mut stmt=tx.prepare("SELECT position,record FROM private.bulk_library_members WHERE batch_id=? AND ((? AND state IN ('queued','running')) OR (? AND state='failed')) ORDER BY position").map_err(storage)?;
        let rows = stmt
            .query_map(
                params![id.to_string(), cancel, !cancel && !retry_in_worker],
                |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        drop(stmt);
        for (position, raw) in rows {
            let mut member: FrozenBulkLibraryMember =
                serde_json::from_str(&raw).map_err(storage)?;
            if cancel {
                if let Some(job) = member.view.job_id {
                    if record.summary.kind == BulkLibraryKind::MusicPreparation {
                        Self::cancel_preparation_batch_in_tx(
                            &tx,
                            job,
                            user,
                            self.clock.now().timestamp(),
                        )?;
                    } else {
                        tx.execute("UPDATE private.jobs SET cancellation_requested=1,state=CASE WHEN state='running' THEN 'cancel_requested' WHEN state='queued' THEN 'cancelled' ELSE state END WHERE id=? AND user_id=?",params![job.to_string(),user.to_string()]).map_err(storage)?;
                    }
                }
            } else if matches!(member.view.state, BulkMemberState::Failed) {
                ensure_curator(&tx, user, member.view.collection_id)?;
                if member.input.is_none() && member.view.job_id.is_none() {
                    continue;
                }
                if let Some(job) = member.view.job_id {
                    self.retry_failed_job_in_tx(&tx, job, user)?;
                    member.view.state = BulkMemberState::Queued;
                } else {
                    member.view.state = BulkMemberState::Ready;
                }
                member.view.reason = None;
            }
            tx.execute("UPDATE private.bulk_library_members SET state=?,record=? WHERE batch_id=? AND position=?",params![label(member.view.state)?,serde_json::to_string(&member).map_err(storage)?,id.to_string(),position]).map_err(storage)?;
        }
        let (pending, failed): (u32, u32) = tx.query_row(
            "SELECT COALESCE(SUM(state IN ('ready','queued','running')),0),COALESCE(SUM(state IN ('failed','review')),0)
             FROM private.bulk_library_members WHERE batch_id=?",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(storage)?;
        record.summary.pending = pending;
        record.summary.failed = failed;
        record.summary.state = if cancel {
            BulkLibraryState::Cancelling
        } else {
            BulkLibraryState::Accepted
        };
        record.summary.can_cancel = !cancel;
        record.summary.can_retry = false;
        if !cancel && record.summary.admission_error.is_some() {
            super::jobs::requeue_failed_preparation(&tx, id, user, self.clock.now().timestamp())?;
            record.summary.admission_error = None;
        }
        write(&tx, &record)?;
        if cancel {
            tx.execute("UPDATE private.jobs SET cancellation_requested=1,state=CASE state WHEN 'running' THEN 'cancel_requested' WHEN 'queued' THEN 'cancelled' ELSE state END WHERE id=? AND user_id=?",params![id.to_string(),user.to_string()]).map_err(storage)?;
        } else {
            wake_bulk_parent(&tx, id, user, self.clock.now().timestamp())?;
        }
        if summary_receipt {
            self.record_command(&tx, &record.summary)?;
        } else {
            self.record_command(&tx, &())?;
        }
        tx.commit().map_err(storage)?;
        Ok(record.summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector_app::{CollectionService, CommandContext, CreateCollectionCommand};

    struct World {
        _root: tempfile::TempDir,
        archive: PathBuf,
        state: PathBuf,
        helper: Principal,
        first: CollectionId,
        second: CollectionId,
    }

    fn context() -> CommandContext {
        CommandContext::new(TransactionId::new().to_string()).unwrap()
    }

    fn service(store: &Arc<Store>) -> CollectionService {
        CollectionService::new(
            store.clone(),
            Arc::new(collector_modules::Registry::builtins()),
        )
    }

    /// An owner with two collections, and a helper who curates both.
    fn world() -> World {
        let root = tempfile::tempdir().unwrap();
        let (archive, state) = (root.path().join("archive"), root.path().join("state"));
        let store = Arc::new(Store::open(&archive, &state).unwrap());
        store
            .create_user("owner", "a long test password", true)
            .unwrap();
        let owner = store
            .login("owner", "a long test password", "test")
            .unwrap()
            .1;
        let service = service(&store);
        let collection = |name: &str| {
            service
                .create_collection(
                    &owner,
                    CreateCollectionCommand {
                        name: name.into(),
                        module: ModuleId("org.junk.music".into()),
                    },
                    &context(),
                )
                .unwrap()
                .id
        };
        let (first, second) = (collection("First"), collection("Second"));
        store
            .create_user("helper", "a long test password", false)
            .unwrap();
        let helper = store
            .login("helper", "a long test password", "test")
            .unwrap()
            .1
            .principal;
        for id in [first, second] {
            Catalog::grant(store.as_ref(), id, helper.user_id, Role::Curator).unwrap();
        }
        World {
            _root: root,
            archive,
            state,
            helper,
            first,
            second,
        }
    }

    /// Save a running batch with one entry in each of `collections`; when
    /// `old`, as an older release saved it, without the list of its
    /// collections in the summary.
    fn save_batch(store: &Store, user: UserId, collections: &[CollectionId], old: bool) -> JobId {
        let id = JobId::new();
        let now = Utc::now();
        let summary = BulkLibrarySummary {
            profile: ConversionProfile::Flac,
            id,
            kind: BulkLibraryKind::Metadata,
            metadata_mode: collector_app::MetadataBatchMode::Lookup,
            state: BulkLibraryState::Accepted,
            selected: collections.len() as u32,
            tracks: 0,
            already_ready: 0,
            excluded: 0,
            succeeded: 0,
            failed: 0,
            pending: collections.len() as u32,
            source_bytes: ByteLength(0),
            collection_ids: collections.to_vec(),
            plans_during_admission: false,
            can_start: false,
            can_cancel: true,
            can_retry: false,
            admission_error: None,
            created_at: now,
            updated_at: now,
        };
        let mut record = serde_json::to_value(PrivateBulkLibrary {
            user_id: user,
            summary,
        })
        .unwrap();
        if old {
            record["summary"]
                .as_object_mut()
                .unwrap()
                .remove("collection_ids");
        }
        let db = lock(&store.db).unwrap();
        db.execute(
            "INSERT INTO private.bulk_library VALUES(?,?,'accepted',?)",
            params![id.to_string(), user.to_string(), record.to_string()],
        )
        .unwrap();
        for (position, collection) in collections.iter().enumerate() {
            let item = ItemId::new();
            let member = FrozenBulkLibraryMember {
                view: collector_app::BulkLibraryMemberView {
                    position: position as u32,
                    item_id: item,
                    collection_id: *collection,
                    title: format!("Entry {position}"),
                    artwork_asset_id: None,
                    state: BulkMemberState::Queued,
                    reason: None,
                    job_id: None,
                    tracks: 10 + position as u16,
                    already_ready: 0,
                },
                item: None,
                input: None,
                preparation: None,
            };
            db.execute(
                "INSERT INTO private.bulk_library_members VALUES(?,?,?,?,'queued',NULL,?)",
                params![
                    id.to_string(),
                    position as i64,
                    collection.to_string(),
                    item.to_string(),
                    serde_json::to_string(&member).unwrap()
                ],
            )
            .unwrap();
        }
        id
    }

    /// The running batches and all batches the person's lists show.
    fn listed(service: &CollectionService, actor: &Principal) -> (Vec<JobId>, Vec<JobId>) {
        let mut active = service
            .active_bulk_libraries(actor, None, 50)
            .unwrap()
            .into_iter()
            .map(|batch| batch.id)
            .collect::<Vec<_>>();
        active.sort();
        let all = service
            .bulk_library_page(actor, None, None, 50)
            .unwrap()
            .items
            .into_iter()
            .map(|batch| batch.id)
            .collect();
        (active, all)
    }

    #[test]
    fn batch_lists_leave_out_batches_of_collections_the_person_lost() {
        let w = world();
        let store = Arc::new(Store::open(&w.archive, &w.state).unwrap());
        let user = w.helper.user_id;
        let first = save_batch(&store, user, &[w.first], false);
        let second = save_batch(&store, user, &[w.second], false);
        let both = save_batch(&store, user, &[w.first, w.second], false);
        let service = service(&store);
        let mut every = vec![first, second, both];
        every.sort();
        assert_eq!(listed(&service, &w.helper), (every.clone(), every));
        // Curator access to the second collection is taken away.
        Catalog::grant(store.as_ref(), w.second, user, Role::Viewer).unwrap();
        let mut left = vec![first, both];
        left.sort();
        assert_eq!(listed(&service, &w.helper), (left.clone(), left));
        assert!(matches!(
            service.active_bulk_libraries(&w.helper, Some(w.second), 50),
            Err(Error::Forbidden)
        ));
        assert_eq!(
            service
                .active_bulk_libraries(&w.helper, Some(w.first), 50)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_batch_shows_only_what_the_person_still_curates() {
        let w = world();
        let store = Arc::new(Store::open(&w.archive, &w.state).unwrap());
        let user = w.helper.user_id;
        let only_second = save_batch(&store, user, &[w.second], false);
        let both = save_batch(&store, user, &[w.first, w.second], false);
        let service = service(&store);
        let whole = service.bulk_library(&w.helper, both).unwrap();
        assert_eq!(whole.selected, 2);
        assert_eq!(
            service
                .bulk_library_members(&w.helper, both, None, 50)
                .unwrap()
                .items
                .len(),
            2
        );
        Catalog::grant(store.as_ref(), w.second, user, Role::Viewer).unwrap();
        // A batch only of the lost collection reads like one that doesn't
        // exist, and can't be started, cancelled or retried.
        for id in [only_second, JobId::new()] {
            assert!(matches!(
                service.bulk_library(&w.helper, id),
                Err(Error::NotFound)
            ));
            assert!(matches!(
                service.bulk_library_members(&w.helper, id, None, 50),
                Err(Error::NotFound)
            ));
            assert!(matches!(
                service.start_bulk_library(&w.helper, id, &context()),
                Err(Error::NotFound)
            ));
            assert!(matches!(
                service.change_bulk_library(&w.helper, id, true, &context()),
                Err(Error::NotFound)
            ));
        }
        // A mixed batch shows only the first collection's entry, and its
        // counts and collections leave the other out.
        let members = service
            .bulk_library_members(&w.helper, both, None, 50)
            .unwrap()
            .items;
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].collection_id, w.first);
        let partial = service.bulk_library(&w.helper, both).unwrap();
        assert_eq!(partial.collection_ids, vec![w.first]);
        assert_eq!(
            (partial.selected, partial.pending, partial.tracks),
            (1, 1, 10)
        );
        let listed = service.active_bulk_libraries(&w.helper, None, 50).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id, listed[0].selected), (both, 1));
    }

    #[test]
    fn older_batches_get_their_collections_from_their_entries() {
        let w = world();
        let (old, empty) = {
            let store = Store::open(&w.archive, &w.state).unwrap();
            let old = save_batch(&store, w.helper.user_id, &[w.second, w.first], true);
            // A batch whose entries were all deleted since.
            let empty = save_batch(&store, w.helper.user_id, &[], true);
            (old, empty)
        };
        let store = Arc::new(Store::open(&w.archive, &w.state).unwrap());
        let summary = |id: JobId| {
            BulkLibraryPort::bulk_library(store.as_ref(), w.helper.user_id, id)
                .unwrap()
                .summary
        };
        let mut expected = vec![w.first, w.second];
        expected.sort_by_key(ToString::to_string);
        assert_eq!(summary(old).collection_ids, expected);
        // Kept, with no collection, so no list shows it.
        assert!(summary(empty).collection_ids.is_empty());
        let service = service(&store);
        assert_eq!(listed(&service, &w.helper), (vec![old], vec![old]));
        Catalog::grant(store.as_ref(), w.first, w.helper.user_id, Role::Viewer).unwrap();
        assert_eq!(listed(&service, &w.helper), (vec![old], vec![old]));
        Catalog::grant(store.as_ref(), w.second, w.helper.user_id, Role::Viewer).unwrap();
        assert_eq!(listed(&service, &w.helper), (vec![], vec![]));
    }
}
