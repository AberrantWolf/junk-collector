//! Startup upgrade migration of server-made saved extra formats into the
//! size-limited conversion cache while preserving originals and historical
//! archive records (`conversion_recipes/` and `evidence/`).
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const SWEEP_MARKER_KEY: &str = "derivative_migration_sweep_done";

/// One validated server-made saved extra format found in an archive capture.
#[derive(Clone, Debug)]
pub struct LegacyDerivativeEntry {
    pub collection_id: CollectionId,
    pub capture_id: CaptureId,
    pub source_representation_id: RepresentationId,
    pub representation_id: RepresentationId,
    pub profile: ConversionProfile,
    pub recipe: ConversionRecipe,
    pub payload_path: PathBuf,
    pub file_bytes: u64,
    /// Preserved last-used timestamp in Unix nanoseconds (`max(atime, btime/ctime)`,
    /// falling back to `mtime`).
    pub last_used_ns: i64,
}

/// Outcome of handling one validated saved extra format file during migration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DerivativeImportOutcome {
    /// Imported into the conversion cache; safe to remove from the archive capture.
    Imported,
    /// Already present in the conversion cache; safe to remove from the archive capture.
    AlreadyCached,
    /// Stale layout/fingerprint derivative; discard from archive without importing into cache.
    DiscardedStale,
    /// Could not map or import; leave the archive representation intact and report warning.
    SkippedWithWarning(String),
}

/// Summary of work performed by [`Store::migrate_saved_derivatives`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DerivativeMigrationReport {
    pub captures_updated: usize,
    pub files_migrated: usize,
    pub files_already_cached: usize,
    pub files_discarded_cache_off: usize,
    pub files_discarded_over_limit: usize,
    pub files_discarded_stale: usize,
    pub bytes_reclaimed: u64,
    pub jobs_settled: usize,
    pub batches_settled: usize,
    pub intents_settled: usize,
    pub warnings: Vec<String>,
}

impl DerivativeMigrationReport {
    pub fn did_work(&self) -> bool {
        self.captures_updated > 0
            || self.files_migrated > 0
            || self.files_already_cached > 0
            || self.files_discarded_cache_off > 0
            || self.files_discarded_over_limit > 0
            || self.files_discarded_stale > 0
            || self.bytes_reclaimed > 0
            || self.jobs_settled > 0
            || self.batches_settled > 0
            || self.intents_settled > 0
            || !self.warnings.is_empty()
    }
}

fn system_time_to_unix_nanos(t: std::time::SystemTime) -> Option<i64> {
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
}

fn derivative_last_used_ns(meta: &fs::Metadata, fallback_ns: i64) -> i64 {
    let atime = meta.accessed().ok().and_then(system_time_to_unix_nanos);
    let btime = meta.created().ok().and_then(system_time_to_unix_nanos);
    #[cfg(unix)]
    let ctime = {
        use std::os::unix::fs::MetadataExt;
        meta.ctime()
            .checked_mul(1_000_000_000)
            .and_then(|secs| secs.checked_add(meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let ctime: Option<i64> = None;
    let mtime = meta.modified().ok().and_then(system_time_to_unix_nanos);

    let created_or_changed = btime.or(ctime);
    match (atime, created_or_changed) {
        (Some(a), Some(c)) => a.max(c),
        (Some(a), None) => a,
        (None, Some(c)) => c,
        (None, None) => mtime.unwrap_or(fallback_ns),
    }
}

struct VerifiedCandidate {
    entry: LegacyDerivativeEntry,
    expected_bytes: ByteLength,
    expected_digest: Digest,
}

impl Store {
    /// Migrate server-made saved extra formats out of archive captures into the
    /// conversion cache (via `on_derivative`), settle leftover preparation jobs/
    /// batches/guided-ingest intents/intake sessions in `private.sqlite`, and
    /// clean up unlisted derivative payload folders.
    ///
    /// Strict 4-part identification ensures `PreservationMaster` representations
    /// and imported multi-format originals are never modified or deleted.
    /// Candidates are processed newest-first (`last_used_ns DESC`) against
    /// `max_cache_bytes` for deterministic library-wide LRU retention without
    /// wasting disk writes on older files that would immediately be evicted.
    /// Historical `conversion_recipes/` and `evidence/` archive records remain
    /// intact. Crash-safe, idempotent across restarts, and performs zero
    /// steady-state filesystem scans once clean.
    pub fn migrate_saved_derivatives<F>(
        &self,
        max_cache_bytes: u64,
        mut on_derivative: F,
    ) -> Result<DerivativeMigrationReport>
    where
        F: FnMut(&LegacyDerivativeEntry) -> DerivativeImportOutcome,
    {
        self.archive_guard.check()?;
        let mut report = DerivativeMigrationReport::default();

        // Check whether a clean unlisted-payload sweep has already completed.
        let sweep_done: bool = {
            let db = self.read_db()?;
            db.query_row(
                "SELECT value FROM private.settings WHERE key = ?1",
                [SWEEP_MARKER_KEY],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?
            .as_deref()
                == Some("1")
        };

        // Always inspect captures that still list non-master representations
        // (pure SQLite check — zero filesystem/NFS I/O in steady state).
        // Before the one-time sweep marker is recorded, also collect captures
        // referenced by conversion_recipes to clean up any unlisted derivative
        // folders left behind by a prior interrupted run.
        let (candidate_captures, sweep_capture_ids): (Vec<(Capture, PathBuf)>, Vec<CaptureId>) = {
            let db = self.read_db()?;
            let mut stmt = db
                .prepare(
                    "SELECT c.record, c.collection_id FROM captures c \
                     WHERE EXISTS( \
                         SELECT 1 FROM json_each(c.record, '$.representations') r \
                         WHERE json_extract(r.value, '$.role') != 'preservation_master' \
                     ) \
                     ORDER BY c.id",
                )
                .map_err(storage)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            let mut captures = Vec::with_capacity(rows.len());
            for (raw, col_str) in rows {
                let capture: Capture = serde_json::from_str(&raw).map_err(storage)?;
                let col_id: CollectionId = col_str.parse().map_err(storage)?;
                let col_path = collection_path(&db, &self.archive, col_id)?;
                captures.push((capture, col_path));
            }

            let sweep_ids = if sweep_done {
                Vec::new()
            } else {
                let mut sweep_stmt = db
                    .prepare(
                        "SELECT DISTINCT c.id FROM captures c \
                         WHERE EXISTS( \
                             SELECT 1 FROM conversion_recipes cr, \
                                           json_each(c.record, '$.representations') r \
                             WHERE cr.collection_id = c.collection_id \
                               AND json_extract(cr.record, '$.source_fingerprint.source.scope') = 'representation' \
                               AND json_extract(cr.record, '$.source_fingerprint.source.id') = json_extract(r.value, '$.id') \
                         ) \
                         ORDER BY c.id",
                    )
                    .map_err(storage)?;
                sweep_stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(storage)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(storage)?
                    .into_iter()
                    .map(|id| id.parse::<CaptureId>().map_err(storage))
                    .collect::<Result<Vec<_>>>()?
            };
            (captures, sweep_ids)
        };

        let fallback_ns = self
            .clock
            .now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| self.clock.now().timestamp().saturating_mul(1_000_000_000));

        // Pass 1: Strict 4-part identification + metadata stat (no payload reads
        // yet so we capture unmodified `atime` and sort globally newest-first).
        let mut captures_by_id: BTreeMap<CaptureId, (Capture, PathBuf)> = BTreeMap::new();
        let mut candidates: Vec<VerifiedCandidate> = Vec::new();

        for (capture, col_path) in candidate_captures {
            let masters: BTreeSet<RepresentationId> = capture
                .representations
                .iter()
                .filter(|r| r.role == RepresentationRole::PreservationMaster)
                .map(|r| r.id)
                .collect();

            let mut capture_has_candidate = false;

            for rep in &capture.representations {
                // 1. Non-master representation role
                if rep.role == RepresentationRole::PreservationMaster {
                    continue;
                }
                // 2. Derived from a PreservationMaster in this capture
                let Some(source_id) = rep.source.filter(|s| masters.contains(s)) else {
                    continue;
                };
                // 3. Explicit conversion profile
                let Some(profile) = rep.profile.clone() else {
                    continue;
                };
                // 4. Matching conversion recipe in this collection
                let recipe: Option<ConversionRecipe> = {
                    let db = self.read_db()?;
                    db.query_row(
                        "SELECT record FROM conversion_recipes WHERE id = ?1 AND collection_id = ?2",
                        params![rep.id.to_string(), capture.collection_id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(storage)?
                    .map(|raw| serde_json::from_str(&raw).map_err(storage))
                    .transpose()?
                };
                let Some(recipe) = recipe else {
                    continue;
                };
                if recipe.id.0 != rep.id.0
                    || recipe.source_fingerprint.source != PackageScope::Representation(source_id)
                {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} has mismatched conversion recipe; leaving intact",
                        rep.id, capture.id
                    ));
                    continue;
                }

                let [file] = rep.files.as_slice() else {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} has unexpected file count ({}); leaving intact",
                        rep.id,
                        capture.id,
                        rep.files.len()
                    ));
                    continue;
                };
                if let Err(err) = files::safe_name(&file.name) {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} has unsafe filename ({err}); leaving intact",
                        rep.id, capture.id
                    ));
                    continue;
                }
                let payload_path = col_path
                    .join("captures")
                    .join(capture.id.to_string())
                    .join("payload")
                    .join(rep.id.to_string())
                    .join(collector_core::archive_relative_path(&file.name));

                if let Err(err) =
                    crate::derivatives::ensure_no_symlink_components(&self.archive, &payload_path)
                {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} has unsafe path ({err}); leaving intact",
                        rep.id, capture.id
                    ));
                    continue;
                }

                let meta = match fs::symlink_metadata(&payload_path) {
                    Ok(meta) if meta.file_type().is_file() => meta,
                    Ok(_) => {
                        report.warnings.push(format!(
                            "Saved extra format {} in capture {} is not a regular file; leaving intact",
                            rep.id, capture.id
                        ));
                        continue;
                    }
                    Err(err) => {
                        report.warnings.push(format!(
                            "Saved extra format {} in capture {} is unreadable ({err}); leaving intact",
                            rep.id, capture.id
                        ));
                        continue;
                    }
                };
                if meta.len() != file.bytes.0 {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} has size mismatch (expected {}, found {}); leaving intact",
                        rep.id,
                        capture.id,
                        file.bytes.0,
                        meta.len()
                    ));
                    continue;
                }

                capture_has_candidate = true;
                candidates.push(VerifiedCandidate {
                    entry: LegacyDerivativeEntry {
                        collection_id: capture.collection_id,
                        capture_id: capture.id,
                        source_representation_id: source_id,
                        representation_id: rep.id,
                        profile,
                        recipe,
                        payload_path,
                        file_bytes: file.bytes.0,
                        last_used_ns: derivative_last_used_ns(&meta, fallback_ns),
                    },
                    expected_bytes: file.bytes,
                    expected_digest: file.digest.clone(),
                });
            }

            if capture_has_candidate {
                captures_by_id.insert(capture.id, (capture, col_path));
            }
        }

        // Pass 2: Global newest-first LRU ordering. Files beyond `max_cache_bytes`
        // are never copied into the cache (zero wasted writes/fsyncs), while
        // retaining the exact library-wide newest prefix that fits.
        candidates.sort_by(|a, b| {
            b.entry
                .last_used_ns
                .cmp(&a.entry.last_used_ns)
                .then_with(|| a.entry.representation_id.cmp(&b.entry.representation_id))
        });

        let mut remove_by_capture: BTreeMap<CaptureId, BTreeSet<RepresentationId>> =
            BTreeMap::new();
        // Verify each source PreservationMaster once before removing any
        // derivative derived from it so damaged/missing originals never cause
        // migration to discard the only intact audio copy.
        let mut master_verified: BTreeMap<
            (CaptureId, RepresentationId),
            std::result::Result<(), String>,
        > = BTreeMap::new();
        let mut remaining_budget = max_cache_bytes;
        let mut budget_exhausted = max_cache_bytes == 0;

        for candidate in candidates {
            let entry = &candidate.entry;
            let master_ok = master_verified
                .entry((entry.capture_id, entry.source_representation_id))
                .or_insert_with(|| {
                    let Some((capture, col_path)) = captures_by_id.get(&entry.capture_id) else {
                        return Err("capture missing".into());
                    };
                    let Some(master_rep) = capture.representations.iter().find(|r| {
                        r.id == entry.source_representation_id
                            && r.role == RepresentationRole::PreservationMaster
                    }) else {
                        return Err("source PreservationMaster missing from capture".into());
                    };
                    if master_rep.files.is_empty() {
                        return Err("source PreservationMaster lists no files".into());
                    }
                    // Match `Store::representation` locator rules: older migrated
                    // archives may retain PreservationMaster payloads under their
                    // legacy item-level `files/<rep>/` locator.
                    let legacy_locator: Option<(String, String)> = self
                        .read_db()
                        .and_then(|db| {
                            db.query_row(
                                "SELECT item_id, relative_path FROM legacy_payload_locators WHERE capture_id = ?1",
                                [capture.id.to_string()],
                                |row| Ok((row.get(0)?, row.get(1)?)),
                            )
                            .optional()
                            .map_err(storage)
                        })
                        .map_err(|e| format!("failed to query legacy locator: {e}"))?;
                    let master_dir = if let Some((legacy_item_id, relative_path)) = legacy_locator {
                        if relative_path != "files" {
                            return Err(format!("unsupported legacy payload locator '{relative_path}'"));
                        }
                        let legacy_item_id: ItemId = legacy_item_id
                            .parse()
                            .map_err(|e| format!("invalid legacy item id: {e}"))?;
                        let original_item = self
                            .item(legacy_item_id)
                            .map_err(|e| format!("legacy item lookup failed: {e}"))?;
                        if original_item.collection_id != capture.collection_id {
                            return Err("legacy payload locator crosses collection boundary".into());
                        }
                        self.item_path(legacy_item_id)
                            .map_err(|e| format!("legacy item path failed: {e}"))?
                            .join("files")
                            .join(master_rep.id.to_string())
                    } else {
                        col_path
                            .join("captures")
                            .join(capture.id.to_string())
                            .join("payload")
                            .join(master_rep.id.to_string())
                    };
                    for file in &master_rep.files {
                        if let Err(err) = files::safe_name(&file.name) {
                            return Err(format!("unsafe filename '{}': {err}", file.name));
                        }
                        let master_path =
                            master_dir.join(collector_core::archive_relative_path(&file.name));
                        if let Err(err) = crate::derivatives::ensure_no_symlink_components(
                            &self.archive,
                            &master_path,
                        ) {
                            return Err(format!("unsafe path for '{}': {err}", file.name));
                        }
                        let meta = match fs::symlink_metadata(&master_path) {
                            Ok(meta) if meta.file_type().is_file() => meta,
                            Ok(_) => {
                                return Err(format!("'{}' is not a regular file", file.name));
                            }
                            Err(err) => {
                                return Err(format!("'{}' is unreadable ({err})", file.name));
                            }
                        };
                        if meta.len() != file.bytes.0 {
                            return Err(format!(
                                "'{}' size mismatch (expected {}, found {})",
                                file.name,
                                file.bytes.0,
                                meta.len()
                            ));
                        }
                        match files::hash_file(&master_path) {
                            Ok((len, digest)) if len == file.bytes && digest == file.digest => {}
                            Ok(_) => {
                                return Err(format!("'{}' failed SHA-256 verification", file.name));
                            }
                            Err(err) => {
                                return Err(format!("'{}' could not be hashed ({err})", file.name));
                            }
                        }
                    }
                    Ok(())
                });
            if let Err(reason) = master_ok {
                report.warnings.push(format!(
                    "Original master {} in capture {} failed verification ({reason}); leaving saved extra format {} intact",
                    entry.source_representation_id, entry.capture_id, entry.representation_id
                ));
                continue;
            }

            match files::hash_file(&entry.payload_path) {
                Ok((len, digest))
                    if len == candidate.expected_bytes && digest == candidate.expected_digest => {}
                Ok(_) => {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} failed SHA-256 verification; leaving intact",
                        entry.representation_id, entry.capture_id
                    ));
                    continue;
                }
                Err(err) => {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} could not be hashed ({err}); leaving intact",
                        entry.representation_id, entry.capture_id
                    ));
                    continue;
                }
            }

            if max_cache_bytes == 0 {
                remove_by_capture
                    .entry(entry.capture_id)
                    .or_default()
                    .insert(entry.representation_id);
                report.files_discarded_cache_off += 1;
                continue;
            }

            if entry.file_bytes > max_cache_bytes {
                // Single entry exceeds the entire cache limit; discard without copying.
                remove_by_capture
                    .entry(entry.capture_id)
                    .or_default()
                    .insert(entry.representation_id);
                report.files_discarded_over_limit += 1;
                continue;
            }

            if budget_exhausted || entry.file_bytes > remaining_budget {
                budget_exhausted = true;
                remove_by_capture
                    .entry(entry.capture_id)
                    .or_default()
                    .insert(entry.representation_id);
                report.files_discarded_over_limit += 1;
                continue;
            }

            match on_derivative(entry) {
                DerivativeImportOutcome::Imported => {
                    remaining_budget = remaining_budget.saturating_sub(entry.file_bytes);
                    remove_by_capture
                        .entry(entry.capture_id)
                        .or_default()
                        .insert(entry.representation_id);
                    report.files_migrated += 1;
                }
                DerivativeImportOutcome::AlreadyCached => {
                    // Already present in the cache (either from an earlier
                    // pass or a duplicate legacy derivative targeting the same
                    // cache key); do not double-count against remaining_budget.
                    remove_by_capture
                        .entry(entry.capture_id)
                        .or_default()
                        .insert(entry.representation_id);
                    report.files_already_cached += 1;
                }
                DerivativeImportOutcome::DiscardedStale => {
                    remove_by_capture
                        .entry(entry.capture_id)
                        .or_default()
                        .insert(entry.representation_id);
                    report.files_discarded_stale += 1;
                }
                DerivativeImportOutcome::SkippedWithWarning(reason) => {
                    report.warnings.push(format!(
                        "Saved extra format {} in capture {} could not be migrated ({reason}); leaving intact",
                        entry.representation_id, entry.capture_id
                    ));
                }
            }
        }

        // Pass 3: Commit updated Capture revisions and delete unlisted derivative
        // payload folders. Clear the sweep marker BEFORE publishing capture
        // revisions so a crash between `save_capture` and payload deletion
        // always runs the unlisted-payload sweep on the next startup.
        let mut need_marker_write = !sweep_done;
        if sweep_done && !remove_by_capture.is_empty() {
            let db = lock(&self.db)?;
            db.execute(
                "DELETE FROM private.settings WHERE key = ?1",
                [SWEEP_MARKER_KEY],
            )
            .map_err(storage)?;
            need_marker_write = true;
        }
        let mut captures_to_sweep: BTreeSet<CaptureId> = sweep_capture_ids.into_iter().collect();
        for (capture_id, remove_ids) in remove_by_capture {
            if remove_ids.is_empty() {
                continue;
            }
            let Some((capture, _col_path)) = captures_by_id.remove(&capture_id) else {
                continue;
            };
            let expected = capture.revision;
            let mut updated = capture;
            updated
                .representations
                .retain(|r| !remove_ids.contains(&r.id));
            <Store as Catalog>::save_capture(self, updated, expected)?;
            report.captures_updated += 1;
            captures_to_sweep.insert(capture_id);
        }

        for capture_id in captures_to_sweep {
            match self.discard_unlisted_derivative_payloads(capture_id) {
                Ok(freed) => report.bytes_reclaimed += freed,
                Err(err) => report.warnings.push(format!(
                    "Could not remove unlisted saved-format files for capture {capture_id}: {err}"
                )),
            }
        }

        // Clean up any leftover derivative scratch directories inside state/.
        if let Err(err) = self.cleanup_derivative_scratch() {
            report.warnings.push(format!(
                "Could not clean legacy derivative scratch folder: {err}"
            ));
        }

        // Pass 4: Settle leftover preparation jobs, bulk library preparation
        // batches, guided-ingest preparation fields, and unfinished bulk intake
        // sessions in private.sqlite atomically.
        let now_secs = self.clock.now().timestamp();
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;

        let jobs_settled = tx
            .execute(
                "UPDATE private.jobs \
                 SET state = 'cancelled', phase = 'cancelled', \
                     cancellation_requested = 0, \
                     worker_instance = NULL, claim_token = NULL, lease_expires = NULL, \
                     error = COALESCE(error, 'Replaced by automatic conversion cache'), \
                     updated_at = ?1 \
                 WHERE kind IN ('music_derivative', 'music_derivative_batch') \
                   AND state IN ('queued', 'running', 'cancel_requested', 'failed')",
                params![now_secs],
            )
            .map_err(storage)?;

        let bulk_jobs_settled = tx
            .execute(
                "UPDATE private.jobs \
                 SET state = 'cancelled', phase = 'cancelled', \
                     cancellation_requested = 0, \
                     worker_instance = NULL, claim_token = NULL, lease_expires = NULL, \
                     error = COALESCE(error, 'Replaced by automatic conversion cache'), \
                     updated_at = ?1 \
                 WHERE kind = 'bulk_library' \
                   AND state IN ('queued', 'running', 'cancel_requested', 'failed') \
                   AND id IN ( \
                       SELECT id FROM private.bulk_library \
                       WHERE json_extract(record, '$.summary.kind') = 'music_preparation' \
                   )",
                params![now_secs],
            )
            .map_err(storage)?;

        tx.execute(
            "UPDATE private.bulk_library_members \
             SET state = 'cancelled', \
                 record = json_set(record, '$.view.state', 'cancelled') \
             WHERE state IN ('ready', 'queued', 'running') \
               AND batch_id IN ( \
                   SELECT id FROM private.bulk_library \
                   WHERE json_extract(record, '$.summary.kind') = 'music_preparation' \
               )",
            [],
        )
        .map_err(storage)?;

        let active_batches_settled = tx
            .execute(
                "UPDATE private.bulk_library \
                 SET state = 'cancelled', \
                     record = json_set( \
                         record, \
                         '$.summary.state', 'cancelled', \
                         '$.summary.pending', 0, \
                         '$.summary.can_start', json('false'), \
                         '$.summary.can_cancel', json('false'), \
                         '$.summary.can_retry', json('false') \
                     ) \
                 WHERE json_extract(record, '$.summary.kind') = 'music_preparation' \
                   AND state IN ('preview', 'accepted', 'cancelling')",
                [],
            )
            .map_err(storage)?;

        let completed_batches_settled = tx
            .execute(
                "UPDATE private.bulk_library \
                 SET record = json_set(record, '$.summary.can_retry', json('false')) \
                 WHERE json_extract(record, '$.summary.kind') = 'music_preparation' \
                   AND state = 'completed' \
                   AND json_extract(record, '$.summary.can_retry') = 1",
                [],
            )
            .map_err(storage)?;

        let intents_settled = tx
            .execute(
                "UPDATE private.guided_ingest_intents \
                 SET prepare_music = 0, \
                     opus_bitrate_kbps = NULL, \
                     preparation_batch_id = NULL, \
                     preparation_error = NULL, \
                     preparation_skipped = 0, \
                     preparation_skipped_copies = NULL, \
                     preparation_removal_attempts = 0, \
                     preparation_removal_due_at = NULL, \
                     updated_at = CASE WHEN settled = 0 THEN ?1 ELSE updated_at END \
                 WHERE prepare_music != 0 \
                    OR opus_bitrate_kbps IS NOT NULL \
                    OR preparation_batch_id IS NOT NULL \
                    OR preparation_error IS NOT NULL \
                    OR preparation_skipped != 0 \
                    OR preparation_skipped_copies IS NOT NULL \
                    OR preparation_removal_due_at IS NOT NULL",
                params![now_secs],
            )
            .map_err(storage)?;

        let intake_sessions_settled = tx
            .execute(
                "UPDATE private.intake_sessions \
                 SET record = json_remove( \
                         json_set( \
                             record, \
                             '$.session.prepare_music', json('false'), \
                             '$.session.audio_preparation', json('{\"codec\":\"none\"}') \
                         ), \
                         '$.session.opus_import' \
                     ) \
                 WHERE state IN ('draft', 'accepted') \
                   AND (json_extract(record, '$.session.prepare_music') = 1 \
                        OR COALESCE(json_extract(record, '$.session.audio_preparation.codec'), 'none') != 'none' \
                        OR COALESCE(json_extract(record, '$.session.opus_import.scope'), 'off') != 'off')",
                [],
            )
            .map_err(storage)?;

        if need_marker_write && report.warnings.is_empty() {
            tx.execute(
                "INSERT INTO private.settings(key, value) VALUES (?1, '1') \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [SWEEP_MARKER_KEY],
            )
            .map_err(storage)?;
        }

        tx.commit().map_err(storage)?;
        report.jobs_settled = jobs_settled + bulk_jobs_settled;
        report.batches_settled = active_batches_settled + completed_batches_settled;
        report.intents_settled = intents_settled + intake_sessions_settled;
        Ok(report)
    }
}
