use super::*;
use crate::files::safe_name;
use collector_app::{
    GuidedIngestIntent, ImportIdentityDecision, ImportPhase, ImportRecord, ImportSourceKind,
    IngestAnalysisPolicy, IngestDiscardResult, IngestEnrichmentPolicy, PortableProcessingRecord,
    ProcessingPort, ProvisionalImportPort,
};
use rusqlite::TransactionBehavior;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const IMPORT_CHUNK_LIMIT: usize = 8 * 1024 * 1024;

fn source_kind(value: ImportSourceKind) -> &'static str {
    match value {
        ImportSourceKind::Browser => "browser",
        ImportSourceKind::Inbox => "inbox",
    }
}

fn phase(value: ImportPhase) -> &'static str {
    match value {
        ImportPhase::Staging => "staging",
        ImportPhase::Analyzing => "analyzing",
        ImportPhase::AwaitingReview => "awaiting_review",
        ImportPhase::Publishing => "publishing",
        ImportPhase::Published => "published",
        ImportPhase::Cancelled => "cancelled",
    }
}

fn parse_source(value: &str) -> Result<ImportSourceKind> {
    match value {
        "browser" => Ok(ImportSourceKind::Browser),
        "inbox" => Ok(ImportSourceKind::Inbox),
        _ => Err(Error::Storage(
            "stored Import source kind is invalid".into(),
        )),
    }
}

fn parse_phase(value: &str) -> Result<ImportPhase> {
    match value {
        "staging" => Ok(ImportPhase::Staging),
        "analyzing" => Ok(ImportPhase::Analyzing),
        "awaiting_review" => Ok(ImportPhase::AwaitingReview),
        "publishing" => Ok(ImportPhase::Publishing),
        "published" => Ok(ImportPhase::Published),
        "cancelled" => Ok(ImportPhase::Cancelled),
        _ => Err(Error::Storage("stored Import phase is invalid".into())),
    }
}

fn enrichment(value: IngestEnrichmentPolicy) -> &'static str {
    match value {
        IngestEnrichmentPolicy::Automatic => "automatic",
        IngestEnrichmentPolicy::None => "none",
    }
}

fn parse_enrichment(value: &str) -> Result<IngestEnrichmentPolicy> {
    match value {
        "automatic" => Ok(IngestEnrichmentPolicy::Automatic),
        "none" => Ok(IngestEnrichmentPolicy::None),
        _ => Err(Error::Storage(
            "stored guided enrichment policy is invalid".into(),
        )),
    }
}

fn analysis(value: IngestAnalysisPolicy) -> &'static str {
    match value {
        IngestAnalysisPolicy::Automatic => "automatic",
        IngestAnalysisPolicy::PreserveOnly => "preserve_only",
    }
}

fn parse_analysis(value: &str) -> Result<IngestAnalysisPolicy> {
    match value {
        "automatic" => Ok(IngestAnalysisPolicy::Automatic),
        "preserve_only" => Ok(IngestAnalysisPolicy::PreserveOnly),
        _ => Err(Error::Storage(
            "stored guided analysis policy is invalid".into(),
        )),
    }
}

fn safe_summary(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_control)
}

fn validate(record: &ImportRecord) -> Result<()> {
    let view = &record.view;
    if view.revision == 0 || !safe_summary(&view.source.package_name) {
        return Err(Error::Invalid(
            "Import revision and direct package name are required".into(),
        ));
    }
    match (&view.source.kind, &view.source.label) {
        (ImportSourceKind::Browser, None) => {}
        (ImportSourceKind::Inbox, Some(label)) if safe_summary(label) => {}
        _ => {
            return Err(Error::Invalid(
                "browser imports have no source label; inbox imports require a configured label"
                    .into(),
            ));
        }
    }
    if view.files.is_empty() || view.files.len() > 10_000 {
        return Err(Error::Invalid(
            "Import file inventory is empty or too large".into(),
        ));
    }
    let mut names = HashSet::new();
    for file in &view.files {
        crate::files::safe_name(&file.name)?;
        if !names.insert(collector_core::archive_relative_path(&file.name).to_lowercase()) {
            return Err(Error::Invalid(
                "Import file inventory has a case-colliding name".into(),
            ));
        }
        if file.received_bytes.0 > file.bytes.0 {
            return Err(Error::Invalid("Import offset exceeds declared size".into()));
        }
        if let Some(digest) = &file.digest {
            digest.validate()?;
        }
    }
    if view.candidates.len() > 128 || view.limitations.len() > 64 {
        return Err(Error::Invalid(
            "Import candidates or limitations exceed their bound".into(),
        ));
    }
    let mut candidate_keys = HashSet::new();
    for candidate in &view.candidates {
        candidate.module.validate()?;
        if candidate.key.is_empty()
            || candidate.key.len() > 200
            || candidate.label.len() > 4096
            || candidate.observation.get().len()
                > collector_core::MAX_METADATA_CANDIDATE_OBSERVATION_BYTES
            || !candidate_keys.insert(candidate.key.as_str())
        {
            return Err(Error::Invalid(
                "Import candidate is invalid or duplicated".into(),
            ));
        }
    }
    if view
        .limitations
        .iter()
        .any(|value| value.is_empty() || value.len() > 4096)
    {
        return Err(Error::Invalid("Import limitation text is invalid".into()));
    }
    if view.association.item_id.is_none() && view.expected_item_revision.is_some() {
        return Err(Error::Invalid(
            "an unattached Import cannot expect an Item revision".into(),
        ));
    }
    if let Some(review) = &view.review {
        if review.association != view.association {
            return Err(Error::Invalid(
                "Import review and association must describe the same target".into(),
            ));
        }
        if let ImportIdentityDecision::Candidate { key } = &review.identity
            && !candidate_keys.contains(key.as_str())
        {
            return Err(Error::Invalid(
                "Import review selected an absent candidate".into(),
            ));
        }
    }
    if matches!(view.phase, ImportPhase::Staging | ImportPhase::Analyzing) && view.review.is_some()
    {
        return Err(Error::Invalid(
            "Import review cannot precede the review phase".into(),
        ));
    }
    if matches!(view.phase, ImportPhase::Publishing | ImportPhase::Published)
        && (view.review.is_none()
            || view
                .files
                .iter()
                .any(|file| file.received_bytes != file.bytes || file.digest.is_none()))
    {
        return Err(Error::Invalid(
            "publishing requires a review decision and completely staged, digested files".into(),
        ));
    }
    Ok(())
}

fn stored_json(value: &impl Serialize, limit: usize, label: &str) -> Result<String> {
    let value = serde_json::to_string(value).map_err(storage)?;
    if value.len() > limit {
        return Err(Error::Invalid(format!(
            "Import {label} exceeds its storage bound"
        )));
    }
    Ok(value)
}

type StoredImport = (
    String,
    String,
    u64,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u64>,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    i64,
);

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredImport> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
        row.get(14)?,
        row.get(15)?,
        row.get(16)?,
        row.get(17)?,
        row.get(18)?,
        row.get(19)?,
        row.get(20)?,
        row.get(21)?,
    ))
}

fn parse(row: StoredImport) -> Result<ImportRecord> {
    let association = CaptureAssociation {
        item_id: row
            .10
            .map(|value| value.parse().map_err(storage))
            .transpose()?,
        specimen_id: row
            .11
            .map(|value| value.parse().map_err(storage))
            .transpose()?,
        component_id: row
            .12
            .map(|value| value.parse().map_err(storage))
            .transpose()?,
        carrier_id: row
            .13
            .map(|value| value.parse().map_err(storage))
            .transpose()?,
    };
    let record = ImportRecord {
        user_id: row.1.parse().map_err(storage)?,
        view: collector_app::ImportView {
            id: row.0.parse().map_err(storage)?,
            revision: row.2,
            collection_id: row.3.parse().map_err(storage)?,
            source: collector_app::ImportSourceSummary {
                kind: parse_source(&row.4)?,
                label: row.5,
                package_name: row.6,
            },
            files: serde_json::from_str(&row.7).map_err(storage)?,
            capture_id: row.8.parse().map_err(storage)?,
            representation_id: row.9.parse().map_err(storage)?,
            association,
            expected_item_revision: row.14.map(Revision),
            candidates: serde_json::from_str(&row.15).map_err(storage)?,
            limitations: serde_json::from_str(&row.16).map_err(storage)?,
            review: row
                .17
                .map(|value| serde_json::from_str(&value).map_err(storage))
                .transpose()?,
            analysis_job_id: row
                .18
                .map(|value| value.parse().map_err(storage))
                .transpose()?,
            phase: parse_phase(&row.19)?,
            created_at: chrono::DateTime::from_timestamp(row.20, 0)
                .ok_or_else(|| Error::Storage("Import creation timestamp is invalid".into()))?,
            updated_at: chrono::DateTime::from_timestamp(row.21, 0)
                .ok_or_else(|| Error::Storage("Import update timestamp is invalid".into()))?,
        },
    };
    validate(&record).map_err(|error| Error::Storage(error.to_string()))?;
    Ok(record)
}

/// An import that stopped and needs the curator: a failed step or Job.
/// Guided imports pass through `awaiting_review` on their own (publication is
/// queued automatically), so that phase alone is not a stop. Expects `imports`
/// and its intent as `g`; reads only private import and Job rows, never
/// payloads.
///
/// A copy job that failed after every file arrived and the import moved on
/// (it lost its claim and a later attempt found the inbox changed) is not a
/// stop: the import detail shows that copy as finished, so the list must too.
/// Activity (`work_history.rs`) uses this for guided imports and repeats the
/// exception for imports made by hand.
/// Superseded failures (a later run of the same step exists) and inbox
/// cleanup (about the server folder, not the import) do not count. A disc
/// check or cover fetch that stopped counts. The job condition names the
/// user so the `jobs_import_owner` index is used.
pub(crate) const IMPORT_NEEDS_YOU: &str = "(g.enrichment_error IS NOT NULL OR g.preparation_error IS NOT NULL OR g.cd_check_error IS NOT NULL OR EXISTS(SELECT 1 FROM private.jobs j WHERE j.user_id=imports.user_id AND json_extract(j.request,'$.import_id')=imports.id AND j.kind<>'inbox_cleanup' AND j.state='failed' AND NOT (j.kind='music_derivative_batch' AND g.preparation_skipped=1) AND NOT EXISTS(SELECT 1 FROM private.jobs later WHERE later.user_id=j.user_id AND json_extract(later.request,'$.import_id')=imports.id AND later.kind=j.kind AND (later.created_at,later.id)>(j.created_at,j.id)) AND NOT (j.kind='import_staging' AND imports.phase NOT IN ('staging','cancelled') AND NOT EXISTS(SELECT 1 FROM json_each(imports.files) f WHERE json_extract(f.value,'$.received_bytes') IS NOT json_extract(f.value,'$.bytes') OR json_extract(f.value,'$.digest') IS NULL))))";
/// The SQL condition, over a `private.imports` row named `imports`, for one
/// import status: `active` (still working), `attention` (needs the user),
/// `attention_without_entry` (needs the user and never became a live entry)
/// or `added` (finished cleanly). Reads private rows only.
/// An import waiting for a choice (over a row named `imports`). A guided
/// import that is still working (not settled, not cancelled) passes through
/// `awaiting_review` on its own: the guided advance fills in the choice and
/// queues the save, and a failed advance is a stopped step
/// (`IMPORT_NEEDS_YOU`). So only a guided import that stopped working, or a
/// manual one, waits for a person here.
pub(crate) const IMPORT_WAITING_ROW: &str = "(imports.phase='awaiting_review' AND imports.review IS NULL AND NOT EXISTS(SELECT 1 FROM private.guided_ingest_intents working WHERE working.import_id=imports.id AND working.settled=0 AND working.cancelled=0))";
/// A browser upload that stopped: still staging, and nothing arrived for ten
/// minutes, for it or for any other folder of its batch import. The browser
/// uploads a batch's folders one after another, so a folder waiting its turn
/// is not interrupted while another one is arriving.
pub(crate) const UPLOAD_INTERRUPTED_ROW: &str = "(imports.phase='staging' AND imports.source_kind='browser' AND imports.updated_at<=CAST(strftime('%s','now') AS INTEGER)-600 AND NOT EXISTS(SELECT 1 FROM private.intake_members own JOIN private.intake_members peer ON peer.intake_id=own.intake_id JOIN private.imports busy ON busy.id=peer.import_id WHERE own.import_id=imports.id AND busy.updated_at>CAST(strftime('%s','now') AS INTEGER)-600))";
pub(crate) fn import_status_condition(status: &str) -> String {
    // Stopped, waiting for a choice, or an upload nobody has added to for
    // ten minutes: each needs a person.
    let failed =
        format!("({IMPORT_NEEDS_YOU} OR {IMPORT_WAITING_ROW} OR {UPLOAD_INTERRUPTED_ROW})");
    match status {
        "active" => format!(
            "EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.settled=0 AND g.cancelled=0 AND NOT {failed})"
        ),
        "attention" => format!(
            "EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.cancelled=0 AND {failed})"
        ),
        "attention_without_entry" => attention_without_entry(None),
        _ => format!(
            "imports.phase='published' AND EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.settled=1 AND g.cancelled=0 AND NOT {failed})"
        ),
    }
}
/// The one Review reason an import that needs the user carries, as a
/// condition over `imports` and its intent `g`, in this order: a stopped
/// step (failure comes first on every screen), then an interrupted upload,
/// then a wait for a choice. `None`
/// for a reason no import carries. Entry rows (through their imports) and
/// rows of imports without an entry both use it, so they agree.
pub(crate) fn import_reason_condition(
    reason: collector_app::MetadataReviewReason,
) -> Option<String> {
    use collector_app::review_reasons as R;
    match reason {
        R::IMPORT_FAILED => Some(IMPORT_NEEDS_YOU.into()),
        R::UPLOAD_INTERRUPTED => Some(format!(
            "{UPLOAD_INTERRUPTED_ROW} AND NOT {IMPORT_NEEDS_YOU}"
        )),
        R::IMPORT_WAITING => Some(format!(
            "{IMPORT_WAITING_ROW} AND NOT {UPLOAD_INTERRUPTED_ROW} AND NOT {IMPORT_NEEDS_YOU}"
        )),
        _ => None,
    }
}

/// An import that needs the user and never became a live entry (over a row
/// named `imports`), optionally only with one Review reason.
pub(crate) fn attention_without_entry(
    reason: Option<collector_app::MetadataReviewReason>,
) -> String {
    let failed =
        format!("({IMPORT_NEEDS_YOU} OR {IMPORT_WAITING_ROW} OR {UPLOAD_INTERRUPTED_ROW})");
    let reason = match reason {
        None => "1".to_string(),
        Some(reason) => import_reason_condition(reason).unwrap_or_else(|| "0".into()),
    };
    format!(
        "EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.cancelled=0 AND {failed} AND ({reason}) AND NOT EXISTS(SELECT 1 FROM main.items it WHERE it.id=g.target_item_id AND it.deleted=0))"
    )
}

/// The import went into a collection of the type in parameter `{module}`
/// (over a row named `imports`).
pub(crate) const IMPORT_COLLECTION_TYPE: &str = "EXISTS(SELECT 1 FROM main.collections ct WHERE ct.id=imports.collection_id AND json_extract(ct.record,'$.binding.module')=?{module})";

/// Search words over an import's folder name (parameter `{search}`; an empty
/// value matches every import), as Review's Needs you search reads them.
pub(crate) const IMPORT_NAME_SEARCH: &str =
    "(?{search}='' OR instr(lower(imports.package_name),lower(?{search}))>0)";

/// An import from a server folder whose files are still there (over a row
/// named `imports`): saved and settled, and no removal of its folder has
/// finished or is queued or running. Matches what may be asked of
/// `request_inbox_cleanup`, which checks again before removing anything.
pub(crate) const INBOX_FILES_LEFT: &str = "(imports.source_kind='inbox' AND imports.phase='published' AND EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.settled=1 AND g.cancelled=0) AND NOT EXISTS(SELECT 1 FROM private.inbox_cleanup c LEFT JOIN private.jobs j ON j.id=c.job_id WHERE c.import_id=imports.id AND (json_extract(c.record,'$.completed')=1 OR j.state IN ('queued','running','cancel_requested'))))";
const SELECT: &str = "SELECT id,user_id,revision,collection_id,source_kind,source_label,package_name,files,capture_id,representation_id,item_id,specimen_id,component_id,carrier_id,expected_item_revision,candidates,limitations,review,analysis_job_id,phase,created_at,updated_at FROM private.imports";

fn insert_import(tx: &rusqlite::Transaction<'_>, record: &ImportRecord) -> Result<()> {
    Store::ensure_inbox_acceptance(tx, record)?;
    validate(record)?;
    if let Some(item_id) = record.view.association.item_id {
        let current: Option<(String, u64, bool)> = tx
            .query_row(
                "SELECT collection_id,revision,deleted FROM items WHERE id=?",
                [item_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        let Some((collection_id, revision, deleted)) = current else {
            return Err(Error::NotFound);
        };
        if deleted
            || collection_id != record.view.collection_id.to_string()
            || record
                .view
                .expected_item_revision
                .is_some_and(|expected| expected.0 != revision)
        {
            return Err(Error::Conflict);
        }
    }
    if record.view.revision != 1 {
        return Err(Error::Invalid("a new Import starts at revision 1".into()));
    }
    if let Some(item) = record.view.association.item_id {
        tx.execute("INSERT OR IGNORE INTO private.item_import_generations(import_id,generation) SELECT ?1,COALESCE(json_extract(record,'$.lifecycle.generation'),0) FROM items WHERE id=?2",params![record.view.id.to_string(),item.to_string()]).map_err(storage)?;
    }
    let files = stored_json(&record.view.files, 16 * 1024 * 1024, "files")?;
    let candidates = stored_json(&record.view.candidates, 1024 * 1024, "candidates")?;
    let limitations = stored_json(&record.view.limitations, 256 * 1024, "limitations")?;
    let review = record
        .view
        .review
        .as_ref()
        .map(|value| stored_json(value, 1024 * 1024, "review"))
        .transpose()?;
    tx.execute(
        "INSERT INTO private.imports(id,user_id,revision,collection_id,source_kind,source_label,package_name,files,capture_id,representation_id,item_id,specimen_id,component_id,carrier_id,expected_item_revision,candidates,limitations,review,analysis_job_id,phase,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![record.view.id.to_string(),record.user_id.to_string(),record.view.revision,record.view.collection_id.to_string(),source_kind(record.view.source.kind),record.view.source.label,record.view.source.package_name,files,record.view.capture_id.to_string(),record.view.representation_id.to_string(),record.view.association.item_id.map(|id|id.to_string()),record.view.association.specimen_id.map(|id|id.to_string()),record.view.association.component_id.map(|id|id.to_string()),record.view.association.carrier_id.map(|id|id.to_string()),record.view.expected_item_revision.map(|revision|revision.0),candidates,limitations,review,record.view.analysis_job_id.map(|id|id.to_string()),phase(record.view.phase),record.view.created_at.timestamp(),record.view.updated_at.timestamp()],
    )
    .map_err(|error| {
        if error.to_string().contains("UNIQUE constraint failed") {
            Error::IdempotencyConflict
        } else {
            storage(error)
        }
    })?;
    Ok(())
}

impl Store {
    pub(crate) fn accept_guided_records_in_transaction(
        &self,
        tx: &rusqlite::Transaction<'_>,
        records: &[ImportRecord],
        intents: &[GuidedIngestIntent],
    ) -> Result<Vec<collector_app::ImportView>> {
        if records.is_empty() || records.len() != intents.len() {
            return Err(Error::Invalid(
                "guided acceptance requires paired packages".into(),
            ));
        }
        let mut views = Vec::with_capacity(records.len());
        for (record, intent) in records.iter().zip(intents) {
            if intent.import_id != record.view.id
                || intent.user_id != record.user_id
                || intent.default_title.trim().is_empty()
                || intent.default_title.len() > 4096
                || intent.plan_token.len() != 64
            {
                return Err(Error::Invalid(
                    "guided intent disagrees with its Import".into(),
                ));
            }
            if intent.clean_reimport.is_some() {
                Self::stop_item_work_in_tx(
                    tx,
                    intent.target_item_id,
                    self.clock.now().timestamp(),
                )?;
                Self::archive_old_item_work(tx, intent.target_item_id, record.view.id)?;
            }
            if !intent.created_item {
                let Some(expected) = record.view.expected_item_revision else {
                    return Err(Error::Invalid(
                        "existing destination has no revision".into(),
                    ));
                };
                if record.view.association.item_id != Some(intent.target_item_id) {
                    return Err(Error::Invalid(
                        "guided destination disagrees with its Import".into(),
                    ));
                }
                let current = tx
                    .query_row(
                        "SELECT collection_id,revision,deleted FROM items WHERE id=?",
                        [intent.target_item_id.to_string()],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, bool>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(storage)?;
                if current
                    != Some((
                        record.view.collection_id.to_string(),
                        i64::try_from(expected.0).map_err(|_| Error::Conflict)?,
                        false,
                    ))
                {
                    return Err(Error::Conflict);
                }
            }
            insert_import(tx, record)?;
            tx.execute(
                "INSERT INTO private.guided_ingest_intents(purchase,import_id,user_id,plan_token,target_item_id,created_item,default_title,anchor_file_index,analysis,clean_reimport,enrichment,enrichment_error,prepare_music,preparation_batch_id,preparation_error,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,NULL,?,NULL,NULL,?,?)",
                params![intent.purchase.as_ref().map(serde_json::to_string).transpose().map_err(storage)?,intent.import_id.to_string(),intent.user_id.to_string(),intent.plan_token,intent.target_item_id.to_string(),intent.created_item,intent.default_title,intent.anchor_file_index.map(|value| value as i64),analysis(intent.analysis),intent.clean_reimport.as_ref().map(serde_json::to_string).transpose().map_err(storage)?,enrichment(intent.enrichment),intent.prepare_music,intent.created_at.timestamp(),intent.updated_at.timestamp()],
            )
            .map_err(storage)?;
            tx.execute(
                "UPDATE private.guided_ingest_intents SET cd_check_settings=?,bulk_context=?,opus_bitrate_kbps=? WHERE import_id=?",
                params![
                    intent.cd_check_settings.as_ref().map(serde_json::to_string).transpose().map_err(storage)?,
                    intent
                        .bulk_context
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(storage)?,
                    intent.opus_bitrate_kbps,
                    intent.import_id.to_string()
                ],
            )
            .map_err(storage)?;
            views.push(record.view.clone());
        }
        Ok(views)
    }
}

fn import_publication_files(initial: &ImportRecord) -> Result<Vec<StoredFile>> {
    initial
        .view
        .files
        .iter()
        .map(|file| {
            Ok(StoredFile {
                visibility: file.visibility,
                name: file.name.clone(),
                bytes: file.bytes,
                digest: file.digest.clone().ok_or_else(|| {
                    Error::Invalid("staged bytes do not match the durable Import inventory".into())
                })?,
            })
        })
        .collect()
}

/// The import, folder name and album listing order each capture came from.
/// Reads private import rows only.
pub(crate) fn import_names_for_captures(
    db: &Connection,
    captures: &[CaptureId],
) -> Result<collector_app::ImportOrigins> {
    let mut statement = db
        .prepare("SELECT imports.capture_id,imports.id,imports.package_name,json_extract(g.bulk_context,'$.album_order') FROM private.imports imports LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE imports.capture_id IN (SELECT value FROM json_each(?1)) ORDER BY imports.created_at,imports.id")
        .map_err(storage)?;
    let rows = statement
        .query_map([serde_json::to_string(captures).map_err(storage)?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(storage)?;
    let mut names = std::collections::BTreeMap::new();
    for row in rows {
        let (capture, id, name, order) = row.map_err(storage)?;
        names.insert(
            capture.parse().map_err(storage)?,
            (
                id.parse().map_err(storage)?,
                name,
                order.and_then(|value| u32::try_from(value).ok()),
            ),
        );
    }
    Ok(names)
}

/// How one capture's import row says its files arrived: the source kind
/// and label, and for "Run this import again" the capture it replaced.
type ImportArrival = (String, Option<String>, Option<String>);

fn import_arrivals(
    db: &Connection,
    captures: &[String],
) -> Result<std::collections::BTreeMap<String, ImportArrival>> {
    // A capture has at most one import row (capture_id is unique). A re-run
    // from the saved originals is marked on its guided intent.
    let mut statement = db
        .prepare("SELECT imports.capture_id,imports.source_kind,imports.source_label,CASE WHEN json_extract(g.clean_reimport,'$.retained_representation') IS NOT NULL THEN COALESCE(json_extract(g.clean_reimport,'$.replace_captures[0]'),'') END FROM private.imports imports LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE imports.capture_id IN (SELECT value FROM json_each(?1))")
        .map_err(storage)?;
    let rows = statement
        .query_map([serde_json::to_string(captures).map_err(storage)?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ),
            ))
        })
        .map_err(storage)?;
    rows.collect::<rusqlite::Result<_>>().map_err(storage)
}

fn first_source(kind: &str, label: Option<String>) -> Result<collector_app::FirstImportSource> {
    Ok(match parse_source(kind)? {
        ImportSourceKind::Inbox => collector_app::FirstImportSource::ServerFolder {
            folder: label.filter(|value| !value.trim().is_empty()),
        },
        ImportSourceKind::Browser => collector_app::FirstImportSource::Upload,
    })
}

/// Where each capture's files came from. A re-run from the saved originals
/// is named as such (it planned a browser-kind import but uploaded
/// nothing), with where the files first came from, found by following the
/// captures each re-run replaced. Reads private import rows only.
pub(crate) fn import_sources_for_captures(
    db: &Connection,
    captures: &[CaptureId],
) -> Result<std::collections::BTreeMap<CaptureId, collector_app::CaptureSource>> {
    let ids = captures.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    let mut sources = std::collections::BTreeMap::new();
    for (capture, (kind, label, replaced)) in import_arrivals(db, &ids)? {
        let source = match replaced {
            None => match first_source(&kind, label)? {
                collector_app::FirstImportSource::ServerFolder { folder } => {
                    collector_app::CaptureSource::ServerFolder { folder }
                }
                collector_app::FirstImportSource::Upload => collector_app::CaptureSource::Upload,
            },
            Some(mut previous) => {
                // Follow re-runs of re-runs back to the first import; a
                // bounded walk, since each step is one earlier capture.
                let mut first = None;
                for _ in 0..16 {
                    if previous.is_empty() {
                        break;
                    }
                    let Some((kind, label, replaced)) =
                        import_arrivals(db, std::slice::from_ref(&previous))?.remove(&previous)
                    else {
                        break;
                    };
                    match replaced {
                        Some(earlier) => previous = earlier,
                        None => {
                            first = Some(first_source(&kind, label)?);
                            break;
                        }
                    }
                }
                collector_app::CaptureSource::SavedOriginals { first }
            }
        };
        sources.insert(capture.parse().map_err(storage)?, source);
    }
    Ok(sources)
}

impl ProvisionalImportPort for Store {
    fn import_sources_for_captures(
        &self,
        captures: &[CaptureId],
    ) -> Result<std::collections::BTreeMap<CaptureId, collector_app::CaptureSource>> {
        let db = self.read_db()?;
        import_sources_for_captures(&db, captures)
    }
    fn captures_still_publishing(
        &self,
        captures: &[CaptureId],
        item_revision: Revision,
    ) -> Result<std::collections::BTreeSet<CaptureId>> {
        if captures.is_empty() {
            return Ok(Default::default());
        }
        let ids = captures.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let db = self.read_db()?;
        // Still being published: its publication job is queued or running
        // (a failed or stopped one leaves the saved files shown), and the
        // entry is still at the revision the publication started from (once
        // the entry has taken the files in, its revision has moved on).
        let mut statement = db
            .prepare_cached(
                "SELECT i.capture_id FROM private.imports i
                 WHERE i.phase='publishing' AND i.capture_id IN (SELECT value FROM json_each(?1))
                   AND (i.expected_item_revision IS NULL OR i.expected_item_revision=?2)
                   AND EXISTS(SELECT 1 FROM private.jobs j
                              WHERE j.state IN ('queued','running','cancel_requested')
                                AND j.kind='import_publication'
                                AND json_extract(j.request,'$.import_id')=i.id)",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(
                params![
                    serde_json::to_string(&ids).map_err(storage)?,
                    i64::try_from(item_revision.0).map_err(storage)?
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?;
        rows.map(|row| row.map_err(storage)?.parse().map_err(storage))
            .collect()
    }
    fn album_group_titles(&self) -> Result<Vec<(UserId, JobId, ItemId, String)>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare("SELECT DISTINCT g.user_id,json_extract(g.bulk_context,'$.intake_id'),g.target_item_id,json_extract(g.bulk_context,'$.manual_title') FROM private.guided_ingest_intents g JOIN main.items i ON i.id=g.target_item_id AND i.deleted=0 WHERE g.created_item=1 AND json_extract(g.bulk_context,'$.manual_title') IS NOT NULL AND NOT COALESCE(json_extract(g.bulk_context,'$.title_release_checked'),0)")
            .map_err(storage)?;
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        rows.into_iter()
            .map(|(user, intake, item, title)| {
                Ok((
                    user.parse().map_err(storage)?,
                    intake.parse().map_err(storage)?,
                    item.parse().map_err(storage)?,
                    title,
                ))
            })
            .collect()
    }
    fn mark_album_group_title_checked(&self, intake: JobId, item: ItemId) -> Result<()> {
        lock(&self.db)?
            .execute(
                "UPDATE private.guided_ingest_intents SET bulk_context=json_set(bulk_context,'$.title_release_checked',json('true')) WHERE target_item_id=? AND json_extract(bulk_context,'$.intake_id')=?",
                params![item.to_string(), intake.to_string()],
            )
            .map_err(storage)?;
        Ok(())
    }
    fn import_names_for_captures(
        &self,
        captures: &[CaptureId],
    ) -> Result<collector_app::ImportOrigins> {
        let db = self.read_db()?;
        import_names_for_captures(&db, captures)
    }
    fn upload_interrupted(&self, id: ImportId) -> Result<bool> {
        self.read_db()?
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM private.imports imports WHERE imports.id=? AND {UPLOAD_INTERRUPTED_ROW})"
                ),
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)
    }
    fn items_with_active_ingest(&self, items: &[ItemId]) -> Result<Vec<ItemId>> {
        let db = self.read_db()?;
        let mut statement=db.prepare("SELECT DISTINCT g.target_item_id FROM private.guided_ingest_intents g
                JOIN private.imports i ON i.id=g.import_id
                WHERE g.target_item_id IN (SELECT value FROM json_each(?1)) AND g.settled=0 AND g.cancelled=0
                  AND i.phase!='cancelled'
                  AND (
                    EXISTS(SELECT 1 FROM private.jobs j
                      WHERE j.user_id=g.user_id AND json_extract(j.request,'$.import_id')=g.import_id
                        AND j.kind!='inbox_cleanup' AND j.state IN ('queued','running','cancel_requested'))
                    OR (g.enrichment_error IS NULL AND g.preparation_error IS NULL
                      AND NOT EXISTS(SELECT 1 FROM private.jobs j
                        WHERE j.user_id=g.user_id AND json_extract(j.request,'$.import_id')=g.import_id
                          AND j.kind!='inbox_cleanup' AND j.state IN ('failed','cancelled')
                          AND NOT (j.kind='import_analysis' AND i.phase IN ('awaiting_review','published'))))
                  )").map_err(storage)?;
        statement
            .query_map([serde_json::to_string(items).map_err(storage)?], |r| {
                r.get::<_, String>(0)
            })
            .map_err(storage)?
            .map(|row| row.map_err(storage)?.parse().map_err(storage))
            .collect()
    }
    fn item_has_active_ingest(&self, item: ItemId) -> Result<bool> {
        Ok(!self.items_with_active_ingest(&[item])?.is_empty())
    }

    fn queue_inbox_cleanup(&self, id: ImportId, source: String, spec: JobSpec) -> Result<JobId> {
        self.queue_inbox_source_cleanup(id, source, spec)
    }
    fn inbox_cleanup_status(
        &self,
        id: ImportId,
    ) -> Result<Option<collector_app::InboxCleanupView>> {
        self.inbox_source_cleanup_status(id)
    }
    fn clean_inbox_source(
        &self,
        id: ImportId,
        claim: &JobClaim,
        guard: &mut dyn FnMut() -> Result<()>,
    ) -> Result<collector_app::InboxCleanupView> {
        self.remove_preserved_inbox_source(id, claim, guard)
    }

    fn create_import(&self, record: ImportRecord) -> Result<ImportRecord> {
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        insert_import(&tx, &record)?;
        self.record_command(&tx, &record.view)?;
        tx.commit().map_err(storage)?;
        Ok(record)
    }

    fn import_record(&self, id: ImportId) -> Result<ImportRecord> {
        let sql = format!("{SELECT} WHERE id=?");
        let row = self
            .read_db()?
            .query_row(&sql, [id.to_string()], read)
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        parse(row)
    }

    fn save_import(
        &self,
        mut record: ImportRecord,
        expected_revision: u64,
    ) -> Result<ImportRecord> {
        if record.view.revision != expected_revision {
            return Err(Error::Conflict);
        }
        let current = self.import_record(record.view.id)?;
        let immutable_current = serde_json::to_value((
            current.user_id,
            current.view.collection_id,
            &current.view.source,
            current.view.capture_id,
            current.view.representation_id,
            current.view.created_at,
        ))
        .map_err(storage)?;
        let immutable_next = serde_json::to_value((
            record.user_id,
            record.view.collection_id,
            &record.view.source,
            record.view.capture_id,
            record.view.representation_id,
            record.view.created_at,
        ))
        .map_err(storage)?;
        if immutable_current != immutable_next {
            return Err(Error::Invalid("Import immutable identity changed".into()));
        }
        record.view.revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| Error::Invalid("Import revision overflow".into()))?;
        record.view.updated_at = self.clock.now();
        validate(&record)?;
        let files = stored_json(&record.view.files, 16 * 1024 * 1024, "files")?;
        let candidates = stored_json(&record.view.candidates, 1024 * 1024, "candidates")?;
        let limitations = stored_json(&record.view.limitations, 256 * 1024, "limitations")?;
        let review = record
            .view
            .review
            .as_ref()
            .map(|value| stored_json(value, 1024 * 1024, "review"))
            .transpose()?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        if record.view.phase != ImportPhase::Cancelled
            && record.view.phase != ImportPhase::Published
        {
            let blocked:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM private.work_history WHERE target='import:'||? AND (pending=1 OR archived=1))",[record.view.id.to_string()],|r|r.get(0)).map_err(storage)?;
            if blocked {
                return Err(Error::Conflict);
            }
        }
        let changed = tx.execute(
            "UPDATE private.imports SET revision=?,files=?,item_id=?,specimen_id=?,component_id=?,carrier_id=?,expected_item_revision=?,candidates=?,limitations=?,review=?,analysis_job_id=?,phase=?,updated_at=? WHERE id=? AND revision=?",
            params![record.view.revision,files,record.view.association.item_id.map(|id|id.to_string()),record.view.association.specimen_id.map(|id|id.to_string()),record.view.association.component_id.map(|id|id.to_string()),record.view.association.carrier_id.map(|id|id.to_string()),record.view.expected_item_revision.map(|revision|revision.0),candidates,limitations,review,record.view.analysis_job_id.map(|id|id.to_string()),phase(record.view.phase),record.view.updated_at.timestamp(),record.view.id.to_string(),expected_revision],
        ).map_err(storage)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        self.record_command(&tx, &record.view)?;
        tx.commit().map_err(storage)?;
        Ok(record)
    }

    fn stage_import_chunk(
        &self,
        id: ImportId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<ImportRecord> {
        self.stage_import_chunk_checked(id, index, offset, bytes, &mut || Ok(()))
    }

    fn stage_retained_import(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        representation: RepresentationId,
    ) -> Result<ImportRecord> {
        self.copy_retained_import(id, job, claim_token, representation)
    }
    fn stage_inbox_import(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        source_locator: &str,
    ) -> Result<ImportRecord> {
        let mut record = self.import_record(id)?;
        // A copy that already finished is not repeated. This happens when the
        // job lost its claim after copying (for example, while the archive
        // check was overdue) and was picked up again after the import moved
        // on. The inbox copy may be gone by then, so decide before reading it.
        if !matches!(
            record.view.phase,
            ImportPhase::Staging | ImportPhase::Cancelled
        ) && record
            .view
            .files
            .iter()
            .all(|file| file.received_bytes == file.bytes && file.digest.is_some())
        {
            return Ok(record);
        }
        let source = Path::new(source_locator);
        let source_metadata = fs::symlink_metadata(source).map_err(storage)?;
        if source_metadata.file_type().is_symlink()
            || !(source_metadata.is_dir() || source_metadata.is_file())
        {
            return Err(Error::Invalid("inbox package changed while staging".into()));
        }
        let root = fs::canonicalize(source).map_err(storage)?;
        let retained = record
            .view
            .files
            .iter()
            .map(|file| file.name.clone())
            .collect::<Vec<_>>();
        let initial_inventory = Self::inventory_directory_retaining(&root, &retained)?;
        let initial_sizes = initial_inventory
            .iter()
            .map(|file| (file.name.as_str(), file.bytes))
            .collect::<std::collections::BTreeMap<_, _>>();
        // Directory scans sort by name. Staging indices follow the reviewed manifest.
        if record.view.phase != ImportPhase::Staging
            || initial_inventory.len() != record.view.files.len()
            || record
                .view
                .files
                .iter()
                .any(|file| initial_sizes.get(file.name.as_str()) != Some(&file.bytes))
        {
            return Err(Error::Invalid("inbox package changed while staging".into()));
        }
        for index in 0..record.view.files.len() {
            self.ensure_job_continues(job, Some(claim_token))?;
            let declared = record.view.files[index].clone();
            safe_name(&declared.name)?;
            let path = crate::files::inbox_member_path(&root, &declared.name);
            let metadata_before = fs::symlink_metadata(&path).map_err(storage)?;
            let canonical = fs::canonicalize(&path).map_err(storage)?;
            if metadata_before.file_type().is_symlink()
                || !metadata_before.is_file()
                || metadata_before.len() != declared.bytes.0
                || !canonical.starts_with(&root)
            {
                return Err(Error::Invalid("inbox package changed while staging".into()));
            }
            let mut file = File::open(&canonical).map_err(storage)?;
            let mut offset = declared.received_bytes.0;
            file.seek(SeekFrom::Start(offset)).map_err(storage)?;
            let mut buffer = vec![0u8; 1024 * 1024];
            while offset < declared.bytes.0 {
                let read = file.read(&mut buffer).map_err(storage)?;
                if read == 0 {
                    return Err(Error::Invalid("inbox package changed while staging".into()));
                }
                record = self.stage_import_chunk(id, index, offset, &buffer[..read])?;
                offset += read as u64;
                let completed = record
                    .view
                    .files
                    .iter()
                    .map(|entry| entry.received_bytes.0)
                    .sum();
                self.heartbeat_job_record(job, claim_token, "staging_inbox", completed, 30)?;
                self.ensure_job_continues(job, Some(claim_token))?;
            }
            let metadata_after = file.metadata().map_err(storage)?;
            let (_, source_digest) = crate::files::hash_file(&canonical)?;
            if metadata_after.len() != metadata_before.len()
                || metadata_after.modified().ok() != metadata_before.modified().ok()
                || record.view.files[index].digest.as_ref() != Some(&source_digest)
            {
                return Err(Error::Invalid("inbox package changed while staging".into()));
            }
        }
        let final_inventory = Self::inventory_directory_retaining(&root, &retained)?;
        if final_inventory.len() != initial_inventory.len()
            || final_inventory
                .iter()
                .zip(&initial_inventory)
                .any(|(left, right)| left.name != right.name || left.bytes != right.bytes)
        {
            return Err(Error::Invalid("inbox package changed while staging".into()));
        }
        Ok(record)
    }

    fn reconcile_import_publication_stages(&self) -> Result<()> {
        let jobs = {
            let db = self.read_db()?;
            let mut stmt = db.prepare(
                "SELECT j.id FROM private.import_publication_stages s JOIN private.jobs j ON j.id=s.job_id
                 WHERE j.state IN ('completed','cancelled','failed') ORDER BY j.id LIMIT 128",
            ).map_err(storage)?;
            stmt.query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        for job in jobs {
            self.retire_import_publication_stage(job.parse().map_err(storage)?, None)?;
        }
        let directories = {
            let db = self.read_db()?;
            let mut stmt = db.prepare(
                "SELECT directory FROM private.retired_capture_stages ORDER BY directory LIMIT 128",
            ).map_err(storage)?;
            stmt.query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        if !directories.is_empty() {
            self.archive_guard.check()?;
        }
        for directory in directories {
            let path = self.capture_stage_path(&directory)?;
            match fs::remove_dir_all(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
            sync_directory(&self.archive.join(".staging"))?;
            lock(&self.db)?
                .execute(
                    "DELETE FROM private.retired_capture_stages WHERE directory=?",
                    [directory],
                )
                .map_err(storage)?;
        }
        Ok(())
    }

    fn prepare_import_publication(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
    ) -> Result<()> {
        self.ensure_job_continues(job, Some(claim_token))?;
        let record = self.import_record(id)?;
        let stage = self.stage_import_publication(&record, job, claim_token)?;
        let directory = stage
            .as_ref()
            .map(|stage| {
                stage
                    .path()
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(Error::Conflict)
            })
            .transpose()?;
        if stage.is_some() {
            sync_directory(&self.archive.join(".staging"))?;
        }
        let stamps = stage
            .as_ref()
            .map(|stage| {
                import_publication_files(&record)?
                    .iter()
                    .map(|file| {
                        index_checkpoint::stamp(
                            &stage
                                .path()
                                .join("payload")
                                .join(collector_core::archive_relative_path(&file.name)),
                        )
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        let stamps = serde_json::to_string(&stamps).map_err(storage)?;
        let db = lock(&self.db)?;
        let now = self.clock.now().timestamp();
        let inserted = db
            .execute(
                "INSERT INTO private.import_publication_stages(job_id,import_revision,directory,stamps)
             SELECT j.id,p.revision,?1,?7 FROM private.jobs j JOIN private.imports p ON p.id=?2
             WHERE j.id=?3 AND j.kind='import_publication' AND j.claim_token=?4
               AND j.state='running' AND j.cancellation_requested=0 AND j.lease_expires>?5
               AND json_extract(j.request,'$.import_id')=p.id AND p.revision=?6",
                params![
                    directory,
                    id.to_string(),
                    job.to_string(),
                    claim_token,
                    now,
                    record.view.revision,
                    stamps
                ],
            )
            .map_err(storage)?;
        drop(db);
        if inserted != 1 {
            self.ensure_job_continues(job, Some(claim_token))?;
            return Err(Error::Conflict);
        }
        if let Some(stage) = stage {
            let _path = stage.keep();
        }
        Ok(())
    }

    fn publish_import_for_job(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        before_publish: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ImportRecord> {
        let journals = publication::PublicationJournalStore::new(&self.archive);
        let mut result = self.publish_import_inner(id, job, claim_token, before_publish);
        let transaction = TransactionId(job.0);
        if matches!(result, Err(Error::JobCancelled))
            && journals
                .phase(transaction)?
                .is_none_or(|phase| phase < publication::PublicationPhase::RevisionCommitted)
        {
            if journals.phase(transaction)?.is_some() {
                journals.abort(transaction)?;
            }
            let mut record = self.import_record(id)?;
            record.view.phase = ImportPhase::Cancelled;
            let revision = record.view.revision;
            self.save_import(record, revision)?;
        } else if result.is_err()
            && journals
                .phase(transaction)?
                .is_some_and(|phase| phase >= publication::PublicationPhase::RevisionCommitted)
        {
            self.reindex()?;
            finish_v3_publication(self, transaction)?;
            result = self.publish_import_inner(id, job, claim_token, before_publish);
        }
        if let Ok(record) = &result
            && let Err(error) = self.reclaim_published_import_staging(record)
        {
            tracing::warn!(import_id = %id, %error, "published import staging cleanup pending");
        }
        result
    }

    fn cancel_import(&self, id: ImportId) -> Result<ImportRecord> {
        let mut record = self.import_record(id)?;
        if matches!(
            record.view.phase,
            ImportPhase::Publishing | ImportPhase::Published
        ) {
            return Err(Error::CancellationTooLate);
        }
        if record.view.phase == ImportPhase::Cancelled {
            return Ok(record);
        }
        record.view.phase = ImportPhase::Cancelled;
        let revision = record.view.revision;
        self.save_import(record, revision)
    }

    fn accept_guided_imports(
        &self,
        mut records: Vec<ImportRecord>,
        intents: Vec<GuidedIngestIntent>,
    ) -> Result<Vec<collector_app::ImportView>> {
        if records.is_empty() || records.len() != intents.len() {
            return Err(Error::Invalid(
                "guided acceptance requires paired packages".into(),
            ));
        }
        let _writer = lock(&self.writer)?;
        for (record, intent) in records.iter_mut().zip(&intents) {
            if intent.clean_reimport.is_some() {
                self.begin_clean_reimport(record, intent)?;
            }
        }
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let views = self.accept_guided_records_in_transaction(&tx, &records, &intents)?;
        self.record_command(&tx, &views)?;
        tx.commit().map_err(storage)?;
        Ok(views)
    }

    fn guided_ingest_intent(&self, id: ImportId) -> Result<Option<GuidedIngestIntent>> {
        self.read_db()?
            .query_row(
                "SELECT user_id,plan_token,target_item_id,default_title,enrichment,enrichment_error,created_at,updated_at,settled,cancelled,prepare_music,preparation_batch_id,preparation_error,anchor_file_index,created_item,analysis,clean_reimport,bulk_context,purchase,cd_check_settings,cd_check_error,opus_bitrate_kbps,preparation_skipped,preparation_skipped_copies FROM private.guided_ingest_intents WHERE import_id=?",
                [id.to_string()],
                |row| Ok((row.get::<_, String>(0)?,row.get::<_, String>(1)?,row.get::<_, String>(2)?,row.get::<_, String>(3)?,row.get::<_, String>(4)?,row.get::<_, Option<String>>(5)?,row.get::<_, i64>(6)?,row.get::<_, i64>(7)?,row.get::<_, bool>(8)?,row.get::<_, bool>(9)?,row.get::<_, bool>(10)?,row.get::<_, Option<String>>(11)?,row.get::<_, Option<String>>(12)?,row.get::<_, Option<i64>>(13)?,row.get::<_, bool>(14)?,row.get::<_, String>(15)?,row.get::<_, Option<String>>(16)?,row.get::<_, Option<String>>(17)?,row.get::<_, Option<String>>(18)?,row.get::<_, Option<String>>(19)?,row.get::<_, Option<String>>(20)?,row.get::<_, Option<u16>>(21)?,row.get::<_, bool>(22)?,row.get::<_, Option<String>>(23)?)),
            )
            .optional()
            .map_err(storage)?
            .map(|row| {
                Ok(GuidedIngestIntent {
                    cd_check_settings:row.19.map(|v|serde_json::from_str(&v).map_err(storage)).transpose()?,
                    cd_check_error:row.20,
            purchase: row.18.map(|value|serde_json::from_str(&value).map_err(storage)).transpose()?,
                    import_id: id,
                    bulk_context: row.17.map(|value|serde_json::from_str(&value).map_err(storage)).transpose()?,
                    user_id: row.0.parse().map_err(storage)?,
                    plan_token: row.1,
                    target_item_id: row.2.parse().map_err(storage)?,
                    clean_reimport: row.16.map(|value|serde_json::from_str(&value).map_err(storage)).transpose()?,
                    created_item: row.14,
                    analysis: parse_analysis(&row.15)?,
                    default_title: row.3,
                    anchor_file_index: row
                        .13
                        .map(|value| usize::try_from(value).map_err(storage))
                        .transpose()?,
                    enrichment: parse_enrichment(&row.4)?,
                    enrichment_error: row.5,
                    prepare_music: row.10,
                    opus_bitrate_kbps: row.21,
                    preparation_batch_id: row.11.map(|value| value.parse().map_err(storage)).transpose()?,
                    preparation_error: row.12,
                    preparation_skipped: row.22,
                    preparation_skipped_copies: row.23.map(|value| serde_json::from_str(&value).map_err(storage)).transpose()?,
                    settled: row.8,
                    cancelled: row.9,
                    created_at: chrono::DateTime::from_timestamp(row.6, 0).ok_or_else(|| Error::Storage("guided intent creation timestamp is invalid".into()))?,
                    updated_at: chrono::DateTime::from_timestamp(row.7, 0).ok_or_else(|| Error::Storage("guided intent update timestamp is invalid".into()))?,
                })
            })
            .transpose()
    }

    fn resumable_guided_ingest_ids(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportId>> {
        if !(1..=256).contains(&limit) {
            return Err(Error::Invalid(
                "guided recovery limit must be 1..=256".into(),
            ));
        }
        let db = lock(&self.db)?;
        let mut statement = db
            .prepare(
                "SELECT g.import_id
                 FROM private.guided_ingest_intents g
                 JOIN private.imports i ON i.id=g.import_id
                 LEFT JOIN captures c ON c.id=i.capture_id
                 LEFT JOIN items original ON original.id=g.target_item_id
                 WHERE i.phase IN ('analyzing','awaiting_review','published')
                   AND ((g.settled=0 AND g.cancelled=0) OR
                        (g.created_item=1 AND i.phase='published' AND c.item_id IS NOT NULL AND c.item_id<>g.target_item_id AND original.deleted=0))
                   AND (? IS NULL OR g.import_id>?)
                 ORDER BY g.import_id
                 LIMIT ?",
            )
            .map_err(storage)?;
        statement
            .query_map(
                params![
                    after.map(|id| id.to_string()),
                    after.map(|id| id.to_string()),
                    i64::from(limit)
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?
            .map(|value| value.map_err(storage)?.parse::<ImportId>().map_err(storage))
            .collect()
    }

    fn resumable_guided_inbox_records(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportRecord>> {
        if !(1..=256).contains(&limit) {
            return Err(Error::Invalid(
                "guided inbox recovery limit must be 1..=256".into(),
            ));
        }
        let db = lock(&self.db)?;
        let sql = format!(
            "{SELECT} WHERE phase='staging' AND source_kind='inbox'
             AND EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id AND g.cancelled=0) AND (? IS NULL OR id>?)
             ORDER BY id LIMIT ?"
        );
        let mut statement = db.prepare(&sql).map_err(storage)?;
        statement
            .query_map(
                params![
                    after.map(|id| id.to_string()),
                    after.map(|id| id.to_string()),
                    i64::from(limit)
                ],
                read,
            )
            .map_err(storage)?
            .map(|row| parse(row.map_err(storage)?))
            .collect()
    }

    fn cleanup_import(&self, id: ImportId) -> Result<IngestDiscardResult> {
        self.finish_import_cleanup(id)
    }
    fn reconcile_guided_cleanup(&self) -> Result<()> {
        let discard = self.reconcile_import_cleanup();
        discard.and(self.reconcile_published_import_staging())
    }
    fn reconcile_removed_item_work(&self) -> Result<()> {
        Store::reconcile_removed_item_work(self)
    }

    fn guided_cleanup_status(&self, id: ImportId) -> Result<Option<IngestDiscardResult>> {
        self.read_db()?.query_row("SELECT reclaimed_bytes,pending_bytes,completed FROM private.import_cleanup WHERE import_id=?",[id.to_string()],|row| Ok((row.get::<_,u64>(0)?,row.get::<_,u64>(1)?,row.get::<_,bool>(2)?))).optional().map_err(storage).map(|value| value.map(|(reclaimed,pending,completed)| IngestDiscardResult { import_id:id,reclaimed_bytes:ByteLength(reclaimed),pending_bytes:ByteLength(pending),cleanup_pending:!completed }))
    }

    fn unsettled_guided_intent_targets(&self, item: ItemId, except: ImportId) -> Result<bool> {
        self.read_db()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.guided_ingest_intents WHERE target_item_id=?1 AND import_id<>?2 AND settled=0 AND cancelled=0)",
                params![item.to_string(), except.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    fn settle_skipped_preparation_removal(
        &self,
        id: ImportId,
        error: Option<String>,
    ) -> Result<()> {
        let removed = error.is_none();
        // A failed removal is tried again after a wait that doubles with each
        // failure, from 5 seconds up to an hour, so a lasting problem (a
        // folder the server may not change) isn't retried every few seconds.
        lock(&self.db)?
            .execute(
                "UPDATE private.guided_ingest_intents
                 SET preparation_error=?1,
                     preparation_skipped_copies=CASE WHEN ?2 THEN NULL ELSE preparation_skipped_copies END,
                     preparation_removal_due_at=CASE WHEN ?2 THEN NULL
                         ELSE ?3 + min(5 * (1 << min(preparation_removal_attempts, 10)), 3600) END,
                     preparation_removal_attempts=CASE WHEN ?2 THEN 0 ELSE preparation_removal_attempts + 1 END,
                     updated_at=?3
                 WHERE import_id=?4 AND preparation_skipped=1",
                params![error, removed, self.clock.now().timestamp(), id.to_string()],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn skipped_preparation_removal_due(&self, id: ImportId) -> Result<bool> {
        Ok(self
            .read_db()?
            .query_row(
                "SELECT coalesce(preparation_removal_due_at, 0) <= ? FROM private.guided_ingest_intents WHERE import_id=?",
                params![self.clock.now().timestamp(), id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or(false))
    }

    fn hasten_skipped_preparation_removal(&self, id: ImportId) -> Result<()> {
        lock(&self.db)?
            .execute(
                "UPDATE private.guided_ingest_intents SET preparation_removal_due_at=NULL
                 WHERE import_id=? AND preparation_skipped=1 AND preparation_skipped_copies IS NOT NULL",
                params![id.to_string()],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn replace_guided_preparation_error(
        &self,
        id: ImportId,
        old: &str,
        new: Option<String>,
    ) -> Result<()> {
        lock(&self.db)?
            .execute(
                "UPDATE private.guided_ingest_intents SET preparation_error=?,updated_at=?
                 WHERE import_id=? AND preparation_error=? AND preparation_skipped=0 AND cancelled=0",
                params![new, self.clock.now().timestamp(), id.to_string(), old],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn skip_guided_preparation(
        &self,
        id: ImportId,
        user: UserId,
        copies: &[RepresentationId],
    ) -> Result<()> {
        let _publication_gate = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let batch: Option<String> = tx
            .query_row(
                "SELECT preparation_batch_id FROM private.guided_ingest_intents
                 WHERE import_id=? AND user_id=? AND cancelled=0 AND prepare_music=1",
                params![id.to_string(), user.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::Conflict)?;
        let now = self.clock.now().timestamp();
        // Left unsettled so the next pass removes the files the step made.
        tx.execute(
            "UPDATE private.guided_ingest_intents
             SET preparation_skipped=1,preparation_error=NULL,preparation_skipped_copies=?,
                 preparation_removal_attempts=0,preparation_removal_due_at=NULL,settled=0,updated_at=?
             WHERE import_id=? AND user_id=?",
            params![serde_json::to_string(copies).map_err(storage)?, now, id.to_string(), user.to_string()],
        )
        .map_err(storage)?;
        if let Some(batch) = batch {
            Self::cancel_preparation_batch_in_tx(&tx, batch.parse().map_err(storage)?, user, now)?;
        }
        self.record_command(&tx, &())?;
        tx.commit().map_err(storage)
    }

    fn guided_preparation_failures(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportId>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare(
                "SELECT import_id FROM private.guided_ingest_intents
                 WHERE preparation_error IS NOT NULL AND preparation_batch_id IS NOT NULL
                   AND preparation_skipped=0 AND cancelled=0 AND (?1 IS NULL OR import_id>?1)
                 ORDER BY import_id LIMIT ?2",
            )
            .map_err(storage)?;
        statement
            .query_map(params![after.map(|id| id.to_string()), limit], |row| {
                row.get::<_, String>(0)
            })
            .map_err(storage)?
            .map(|row| row.map_err(storage)?.parse().map_err(storage))
            .collect()
    }

    fn save_guided_ingest_intent(&self, intent: GuidedIngestIntent) -> Result<()> {
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let changed = tx.execute("UPDATE private.guided_ingest_intents SET cd_check_error=?,enrichment_error=?,prepare_music=?,preparation_batch_id=?,preparation_error=CASE WHEN preparation_skipped=1 AND ?6=0 THEN preparation_error ELSE ?5 END,preparation_skipped=MAX(preparation_skipped,?6),updated_at=?,settled=CASE WHEN cancelled=1 THEN 1 ELSE ? END,cancelled=MAX(cancelled,?) WHERE import_id=? AND user_id=? AND plan_token=? AND target_item_id=?", params![intent.cd_check_error,intent.enrichment_error,intent.prepare_music,intent.preparation_batch_id.map(|id| id.to_string()),intent.preparation_error,intent.preparation_skipped,intent.updated_at.timestamp(),intent.settled,intent.cancelled,intent.import_id.to_string(),intent.user_id.to_string(),intent.plan_token,intent.target_item_id.to_string()]).map_err(storage)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        self.record_command(&tx, &())?;
        tx.commit().map_err(storage)
    }

    fn guided_import_records(
        &self,
        user: UserId,
        filter: &collector_app::IngestListFilter,
        cursor: Option<ImportId>,
        limit: u16,
    ) -> Result<Page<ImportRecord>> {
        use collector_app::IngestListStatus as Status;
        let collection = filter.collection;
        let status = filter.status;
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid("Import page limit must be 1..=100".into()));
        }
        let db = lock(&self.db)?;
        let mut sql = format!(
            "{SELECT} WHERE user_id=? AND EXISTS(SELECT 1 FROM private.guided_ingest_intents g WHERE g.import_id=imports.id) AND NOT EXISTS(SELECT 1 FROM private.work_history h WHERE h.user_id=imports.user_id AND h.target='import:'||imports.id AND h.archived=1)"
        );
        if collection.is_some() {
            sql.push_str(" AND collection_id=?");
        }
        if filter.intake.is_some() {
            sql.push_str(" AND EXISTS(SELECT 1 FROM private.intake_members m WHERE m.import_id=imports.id AND m.intake_id=?)");
        }
        // These read only private import and Job rows, never payloads.
        match status {
            Some(Status::Active) => {
                sql.push_str(&format!(" AND {}", import_status_condition("active")))
            }
            // An import that became an entry is a reason on that entry, so
            // only imports without one are listed here.
            // Review's search and reason filters narrow these rows the way
            // its counts do.
            Some(Status::Attention) => sql.push_str(&format!(
                " AND {} AND (?='' OR instr(lower(imports.package_name),lower(?))>0) AND (? IS NULL OR {})",
                attention_without_entry(filter.reason),
                IMPORT_COLLECTION_TYPE.replace("{module}", "")
            )),
            Some(Status::Added) => {
                sql.push_str(&format!(" AND {}", import_status_condition("added")))
            }
            Some(Status::InboxFiles) => sql.push_str(&format!(" AND {INBOX_FILES_LEFT}")),
            None => {}
        }
        let newest_first = matches!(status, Some(Status::Added | Status::InboxFiles));
        if cursor.is_some() {
            sql.push_str(if newest_first {
                " AND id<?"
            } else {
                " AND id>?"
            });
        }
        sql.push_str(if newest_first {
            " ORDER BY id DESC LIMIT ?"
        } else {
            " ORDER BY id LIMIT ?"
        });
        let mut statement = db.prepare(&sql).map_err(storage)?;
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(user.to_string())];
        if let Some(collection) = collection {
            values.push(Box::new(collection.to_string()));
        }
        if let Some(intake) = filter.intake {
            values.push(Box::new(intake.to_string()));
        }
        if status == Some(Status::Attention) {
            values.push(Box::new(filter.search.clone()));
            values.push(Box::new(filter.search.clone()));
            let module = filter.module.as_ref().map(|module| module.0.clone());
            values.push(Box::new(module.clone()));
            values.push(Box::new(module));
        }
        if let Some(cursor) = cursor {
            values.push(Box::new(cursor.to_string()));
        }
        values.push(Box::new(i64::from(limit) + 1));
        let refs = values
            .iter()
            .map(|value| value.as_ref())
            .collect::<Vec<_>>();
        let rows = statement
            .query_map(refs.as_slice(), read)
            .map_err(storage)?;
        let mut items = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
            .into_iter()
            .map(parse)
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if items.len() > usize::from(limit) {
            items.truncate(usize::from(limit));
            items.last().map(|record| record.view.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn import_work_records(
        &self,
        id: ImportId,
        user: UserId,
    ) -> Result<Vec<collector_app::IngestWorkRecord>> {
        // Only durable ownership links select descendants. An album/item match
        // alone could include unrelated imports or another requester's work.
        let db = lock(&self.db)?;
        let mut statement = db
            .prepare(
                "WITH owned AS (
                SELECT j.id FROM private.jobs j
                WHERE j.user_id=?1 AND json_extract(j.request,'$.import_id')=?2
                  AND j.kind!='inbox_cleanup'
                UNION
                SELECT m.job_id FROM private.preparation_members m
                JOIN private.guided_ingest_intents g ON g.preparation_batch_id=m.batch_id
                JOIN private.jobs parent ON parent.id=m.batch_id
                JOIN private.jobs child ON child.id=m.job_id
                WHERE g.user_id=?1 AND g.import_id=?2
                  AND (parent.cancellation_requested=0 OR child.state='cancel_requested')
            ), current_work AS (
                SELECT j.kind, COALESCE(a.state,j.state) AS state,
                       COALESCE(a.phase,j.phase) AS phase,
                       (a.id IS NOT NULL AND j.phase='waiting_shared_provider') AS shared
                FROM owned o JOIN private.jobs j ON j.id=o.id
                LEFT JOIN private.acquisition_waits w ON w.owner_job=j.id
                    AND j.phase IN ('waiting_provider','waiting_shared_provider')
                    AND j.state='queued'
                LEFT JOIN private.jobs a ON a.id=w.acquisition_job
                    AND a.state IN ('queued','running','cancel_requested')
                WHERE j.user_id=?1 AND j.state IN ('queued','running','cancel_requested')
            )
            SELECT kind,state,phase,COUNT(*),shared FROM current_work
            GROUP BY kind,state,phase,shared ORDER BY kind,state,phase,shared",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![user.to_string(), id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (kind, state, phase, jobs, shared) = row.map_err(storage)?;
            Ok(collector_app::IngestWorkRecord {
                shared,
                kind,
                state: parse_job_state(&state)?,
                phase,
                jobs,
            })
        })
        .collect()
    }

    fn import_job_records(
        &self,
        id: ImportId,
        user: UserId,
    ) -> Result<Vec<collector_app::JobRecord>> {
        self.job_records_for_import(id, user)
    }

    fn discard_guided_import(
        &self,
        id: ImportId,
        expected_revision: u64,
    ) -> Result<IngestDiscardResult> {
        let _writer = lock(&self.writer)?;
        let record = self.import_record(id)?;
        if self.guided_cleanup_status(id)?.is_some() {
            return Err(Error::Conflict);
        }

        if record.view.revision != expected_revision {
            return Err(Error::Conflict);
        }
        let shared: bool=lock(&self.db)?.query_row("SELECT EXISTS(SELECT 1 FROM private.jobs j JOIN private.scan_requests r ON r.job_id=j.id WHERE json_extract(j.request,'$.import_id')=? AND r.kind='direct' AND j.state IN ('queued','running','cancel_requested'))",[id.to_string()],|r|r.get(0)).map_err(storage)?;
        if shared {
            return Err(Error::Unavailable(
                "Independent requests still need this staging".into(),
            ));
        }
        if matches!(
            record.view.phase,
            ImportPhase::Publishing | ImportPhase::Published
        ) {
            return Err(Error::CancellationTooLate);
        }
        let pending = record
            .view
            .files
            .iter()
            .map(|file| file.received_bytes.0)
            .sum::<u64>();
        let now = self.clock.now().timestamp();
        {
            let mut db = lock(&self.db)?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            tx.execute(
                "DELETE FROM private.scan_requests WHERE kind='import' AND owner=?",
                [id.to_string()],
            )
            .map_err(storage)?;
            tx.execute("UPDATE private.jobs SET state='cancelled',phase='cancelled',updated_at=? WHERE user_id=? AND state='queued' AND json_extract(request,'$.import_id')=?",params![now,record.user_id.to_string(),id.to_string()]).map_err(storage)?;
            tx.execute("UPDATE private.jobs SET state='cancel_requested',cancellation_requested=1,updated_at=? WHERE user_id=? AND state='running' AND json_extract(request,'$.import_id')=?",params![now,record.user_id.to_string(),id.to_string()]).map_err(storage)?;
            let changed = tx.execute("UPDATE private.imports SET phase='cancelled',revision=revision+1,updated_at=? WHERE id=? AND revision=?",params![now,id.to_string(),expected_revision]).map_err(storage)?;
            if changed != 1 {
                return Err(Error::Conflict);
            }
            tx.execute("INSERT INTO private.import_cleanup(import_id,requested_at,reclaimed_bytes,pending_bytes,error) VALUES(?,?,0,?,NULL) ON CONFLICT(import_id) DO UPDATE SET requested_at=excluded.requested_at,pending_bytes=excluded.pending_bytes,error=NULL",params![id.to_string(),now,pending]).map_err(storage)?;
            let result = IngestDiscardResult {
                import_id: id,
                reclaimed_bytes: ByteLength(0),
                pending_bytes: ByteLength(pending),
                cleanup_pending: true,
            };
            self.record_command(&tx, &result)?;
            tx.commit().map_err(storage)?;
        }
        Ok(IngestDiscardResult {
            import_id: id,
            reclaimed_bytes: ByteLength(0),
            pending_bytes: ByteLength(pending),
            cleanup_pending: true,
        })
    }

    fn cancel_guided_import(&self, id: ImportId, expected_revision: u64) -> Result<ImportRecord> {
        let _writer = lock(&self.writer)?;
        let _publication_gate = lock(&self.job_publication_gate)?;
        let record = self.import_record(id)?;
        if record.view.revision != expected_revision {
            return Err(Error::Conflict);
        }
        let committed = matches!(record.view.phase, ImportPhase::Published)
            || self.capture(record.view.capture_id).is_ok();
        let now = self.clock.now().timestamp();
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        Store::cancel_guided_requests_in_tx(&tx, record.user_id, &[id.to_string()], now)?;
        let direct_analysis:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM private.scan_requests r JOIN private.jobs j ON j.id=r.job_id WHERE r.kind='direct' AND j.state IN ('queued','running') AND j.kind='import_analysis' AND json_extract(j.request,'$.import_id')=?)",[id.to_string()],|row|row.get(0)).map_err(storage)?;
        let next_phase = if committed {
            "published"
        } else if direct_analysis {
            "analyzing"
        } else {
            "cancelled"
        };
        let changed = tx.execute("UPDATE private.imports SET phase=?,revision=revision+?,updated_at=? WHERE id=? AND revision=?",params![next_phase,u64::from(!direct_analysis),now,id.to_string(),expected_revision]).map_err(storage)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let mut result = record;
        result.view.phase = if committed {
            ImportPhase::Published
        } else if direct_analysis {
            ImportPhase::Analyzing
        } else {
            ImportPhase::Cancelled
        };
        // Cancelling only the parent must not invalidate an in-flight direct analysis.
        result.view.revision += u64::from(!direct_analysis);
        result.view.updated_at = chrono::DateTime::from_timestamp(now, 0)
            .ok_or_else(|| Error::Storage("cancellation timestamp is invalid".into()))?;
        self.record_command(&tx, &result)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}

impl Store {
    // Intake and individual cancellation use one effect, in the caller's transaction.
    pub(crate) fn cancel_guided_requests_in_tx(
        tx: &rusqlite::Transaction<'_>,
        user: UserId,
        imports: &[String],
        now: i64,
    ) -> Result<()> {
        let ids = serde_json::to_string(imports).map_err(storage)?;
        let batches = {
            let mut statement=tx.prepare("SELECT id FROM private.jobs WHERE user_id=? AND kind='music_derivative_batch' AND json_extract(request,'$.import_id') IN (SELECT value FROM json_each(?))").map_err(storage)?;
            statement
                .query_map(params![user.to_string(), ids], |r| r.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        for batch in batches {
            Self::cancel_preparation_batch_in_tx(tx, batch.parse().map_err(storage)?, user, now)?;
        }
        tx.execute("DELETE FROM private.scan_requests WHERE kind='import' AND owner IN (SELECT value FROM json_each(?))",[&ids]).map_err(storage)?;
        tx.execute("UPDATE private.jobs SET state=CASE WHEN state='queued' THEN 'cancelled' ELSE 'cancel_requested' END,phase=CASE WHEN state='queued' THEN 'cancelled' ELSE phase END,cancellation_requested=1,updated_at=? WHERE user_id=? AND state IN ('queued','running') AND json_extract(request,'$.import_id') IN (SELECT value FROM json_each(?)) AND NOT EXISTS(SELECT 1 FROM private.scan_requests sr WHERE sr.job_id=jobs.id AND sr.kind='direct') AND (kind<>'music_derivative' OR (NOT EXISTS(SELECT 1 FROM private.derivative_direct_requests d WHERE d.job_id=jobs.id) AND NOT EXISTS(SELECT 1 FROM private.preparation_members m JOIN private.jobs parent ON parent.id=m.batch_id WHERE m.job_id=jobs.id AND parent.cancellation_requested=0 AND parent.state<>'cancelled')))",params![now,user.to_string(),ids]).map_err(storage)?;
        tx.execute("UPDATE private.guided_ingest_intents SET cancelled=1,settled=1 WHERE import_id IN (SELECT value FROM json_each(?))",[ids]).map_err(storage)?;
        Ok(())
    }
}

impl Store {
    fn ensure_import_not_clearing(&self, id: ImportId) -> Result<()> {
        let blocked:bool=self.read_db()?.query_row("SELECT EXISTS(SELECT 1 FROM private.work_history WHERE target='import:'||?1 AND (pending=1 OR archived=1)) OR EXISTS(SELECT 1 FROM private.imports p JOIN items i ON i.id=p.item_id WHERE p.id=?1 AND COALESCE(json_extract(i.record,'$.lifecycle.generation'),0)<>COALESCE((SELECT generation FROM private.item_import_generations g WHERE g.import_id=p.id),0))",[id.to_string()],|r|r.get(0)).map_err(storage)?;
        if blocked {
            Err(Error::Conflict)
        } else {
            Ok(())
        }
    }
    pub(crate) fn reconcile_import_cleanup(&self) -> Result<()> {
        let ids = {
            let db = lock(&self.db)?;
            let mut statement = db
                .prepare("SELECT import_id FROM private.import_cleanup WHERE completed=0 ORDER BY import_id")
                .map_err(storage)?;
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        let mut first_error = None;
        for id in ids {
            let id = id.parse().map_err(storage)?;
            if let Err(error) = self.finish_import_cleanup(id) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub(crate) fn reconcile_published_import_staging(&self) -> Result<()> {
        let mut first_error = None;
        for entry in fs::read_dir(self.state.join("imports")).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<ImportId>().ok())
            else {
                continue;
            };
            let published: bool = self
                .read_db()?
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM private.imports WHERE id=? AND phase='published')",
                    [id.to_string()],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if published
                && let Err(error) = self
                    .import_record(id)
                    .and_then(|record| self.reclaim_published_import_staging(&record))
            {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn reclaim_published_import_staging(&self, record: &ImportRecord) -> Result<()> {
        if record.view.phase != ImportPhase::Published {
            return Ok(());
        }
        let directory = self.state.join("imports").join(record.view.id.to_string());
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(storage(error)),
        };
        if !metadata.is_dir() {
            return Err(Error::Storage(
                "invalid published import staging directory".into(),
            ));
        }
        let mut staged = Vec::new();
        let mut other_files = false;
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(storage(error)),
        };
        for entry in entries {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let index = name
                .to_str()
                .and_then(|name| name.strip_suffix(".part"))
                .and_then(|number| number.parse::<usize>().ok())
                .filter(|index| {
                    *index < record.view.files.len() && name == format!("{index}.part").as_str()
                });
            if index.is_some() && entry.file_type().map_err(storage)?.is_file() {
                staged.push(entry.path());
            } else {
                other_files = true;
            }
        }
        if !staged.is_empty() {
            let root = self.published_import_payload_root(record)?;
            for file in &record.view.files {
                Self::published_import_file_path(&root, file)?;
            }
        }
        let _uploads = lock(&self.uploads)?;
        for path in staged {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
        if !other_files {
            match fs::remove_dir(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
        Ok(())
    }

    pub(crate) fn published_import_payload_root(&self, record: &ImportRecord) -> Result<PathBuf> {
        self.archive_guard.check()?;
        let capture = self.capture(record.view.capture_id)?;
        let master = capture
            .representations
            .iter()
            .find(|rep| {
                rep.id == record.view.representation_id
                    && rep.role == RepresentationRole::PreservationMaster
            })
            .ok_or(Error::NotFound)?;
        if capture.collection_id != record.view.collection_id
            || master.files.len() != record.view.files.len()
            || master
                .files
                .iter()
                .zip(&record.view.files)
                .any(|(master, staged)| {
                    master.name != staged.name
                        || master.bytes != staged.bytes
                        || Some(&master.digest) != staged.digest.as_ref()
                })
        {
            return Err(Error::Storage(
                "published master differs from the import inventory".into(),
            ));
        }
        let collection = collection_path(&*self.read_db()?, &self.archive, capture.collection_id)?;
        let root = fs::canonicalize(
            collection
                .join("captures")
                .join(capture.id.to_string())
                .join("payload")
                .join(master.id.to_string()),
        )
        .map_err(storage)?;
        if !root.starts_with(fs::canonicalize(&self.archive).map_err(storage)?) {
            return Err(Error::Forbidden);
        }
        Ok(root)
    }

    pub(crate) fn published_import_file_path(
        root: &Path,
        file: &collector_app::ImportDeclaredFile,
    ) -> Result<PathBuf> {
        safe_name(&file.name)?;
        let path = fs::canonicalize(root.join(collector_core::archive_relative_path(&file.name)))
            .map_err(storage)?;
        if !path.starts_with(root) {
            return Err(Error::Forbidden);
        }
        let metadata = fs::metadata(&path).map_err(storage)?;
        if !metadata.is_file() || metadata.len() != file.bytes.0 {
            return Err(Error::Storage(
                "published master does not match the import file size".into(),
            ));
        }
        Ok(path)
    }

    fn finish_import_cleanup(&self, id: ImportId) -> Result<IngestDiscardResult> {
        let _uploads = lock(&self.uploads)?;
        let record = self.import_record(id)?;
        if record.view.phase != ImportPhase::Cancelled
            || self.capture(record.view.capture_id).is_ok()
        {
            return Err(Error::CancellationTooLate);
        }
        let active: bool = lock(&self.db)?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.jobs WHERE state IN ('running','cancel_requested') AND json_extract(request,'$.import_id')=?)",
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)?;
        let (reclaimed, pending, completed): (u64, u64, bool) = lock(&self.db)?
            .query_row(
                "SELECT reclaimed_bytes,pending_bytes,completed FROM private.import_cleanup WHERE import_id=?",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(storage)?;
        if completed {
            return Ok(IngestDiscardResult {
                import_id: id,
                reclaimed_bytes: ByteLength(reclaimed),
                pending_bytes: ByteLength(pending),
                cleanup_pending: false,
            });
        }
        if active {
            let result = IngestDiscardResult {
                import_id: id,
                reclaimed_bytes: ByteLength(0),
                pending_bytes: ByteLength(pending),
                cleanup_pending: true,
            };
            return Ok(result);
        }
        let directory = self.state.join("imports").join(id.to_string());
        let result = if directory.exists() {
            fs::remove_dir_all(&directory).map_err(storage)
        } else {
            Ok(())
        };
        match result {
            Ok(()) => {
                let result = IngestDiscardResult {
                    import_id: id,
                    reclaimed_bytes: ByteLength(pending),
                    pending_bytes: ByteLength(0),
                    cleanup_pending: false,
                };
                let mut db = lock(&self.db)?;
                let tx = db.transaction().map_err(storage)?;
                tx.execute(
                        "UPDATE private.import_cleanup SET reclaimed_bytes=?,pending_bytes=0,error=NULL,completed=1 WHERE import_id=?",
                        params![pending, id.to_string()],
                    )
                    .map_err(storage)?;

                tx.commit().map_err(storage)?;
                Ok(result)
            }
            Err(error) => {
                lock(&self.db)?
                    .execute(
                        "UPDATE private.import_cleanup SET error=? WHERE import_id=?",
                        params![error.to_string(), id.to_string()],
                    )
                    .map_err(storage)?;
                Err(error)
            }
        }
    }

    /// Called under the archive writer before new publication. Frozen archive
    /// records also allow an older failed import to resume through ordinary retry.
    fn grouped_publication_revision_can_advance(
        &self,
        record: &ImportRecord,
        expected: Revision,
        current: &Item,
        job: JobId,
        claim_token: &str,
    ) -> Result<bool> {
        let Some(intent) = self.guided_ingest_intent(record.view.id)? else {
            return Ok(false);
        };
        let Some(context) = intent.bulk_context else {
            return Ok(false);
        };
        if intent.cancelled || intent.target_item_id != current.id {
            return Ok(false);
        }
        let path = self.item_path(current.id)?;
        let revisions = if path.join("revisions").exists() {
            path.join("revisions")
        } else {
            path.parent()
                .ok_or_else(|| Error::Storage("Item archive path has no parent".into()))?
                .join(current.id.to_string())
                .join("revisions")
        };
        let (previous, before) = migration_v3::read_item(
            &revisions.join(format!("{:020}", expected.0)),
            current.collection_id,
        )?;
        let (latest, after) = migration_v3::read_item(
            &revisions.join(format!("{:020}", current.revision.0)),
            current.collection_id,
        )?;
        let before: std::collections::BTreeMap<_, _> = before
            .into_iter()
            .map(|reference| (reference.id, reference.sha256))
            .collect();
        let after: std::collections::BTreeMap<_, _> = after
            .into_iter()
            .map(|reference| (reference.id, reference.sha256))
            .collect();
        let mut siblings = std::collections::BTreeSet::new();
        let added = after.keys().filter(|id| !before.contains_key(id));
        if added.clone().count() > collector_app::INTAKE_PACKAGE_LIMIT as usize {
            return Ok(false);
        }
        for id in added {
            self.ensure_job_continues(job, Some(claim_token))?;
            let owns: bool = lock(&self.db)?
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM private.imports p
                 JOIN private.guided_ingest_intents g ON g.import_id=p.id
                 JOIN captures c ON c.id=p.capture_id
                 WHERE p.id=?1 AND p.id<>?2 AND g.user_id=?3 AND g.target_item_id=?4
                   AND json_extract(g.bulk_context,'$.intake_id')=?5
                   AND c.item_id=?4)",
                    params![
                        id.to_string(),
                        record.view.id.to_string(),
                        intent.user_id.to_string(),
                        current.id.to_string(),
                        context.intake_id.to_string()
                    ],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if owns {
                siblings.insert(*id);
            }
        }
        collector_app::grouped_publication_revision_is_evidence_only(
            &previous.into_item(vec![], vec![]),
            &latest.into_item(vec![], vec![]),
            &before,
            &after,
            &siblings,
        )
    }

    fn capture_stage_path(&self, name: &str) -> Result<PathBuf> {
        if !name.starts_with("capture-preparation-")
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(Error::Storage("invalid Capture preparation path".into()));
        }
        Ok(self.archive.join(".staging").join(name))
    }

    fn retire_import_publication_stage(&self, job: JobId, claim: Option<&str>) -> Result<()> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let directory: Option<Option<String>> = tx
            .query_row(
                "DELETE FROM private.import_publication_stages WHERE job_id=?1 AND EXISTS(
               SELECT 1 FROM private.jobs j WHERE j.id=?1 AND (
                 (?2 IS NULL AND j.state IN ('completed','cancelled','failed')) OR
                 (j.claim_token=?2 AND j.lease_expires>?3)
               )
             ) RETURNING directory",
                params![job.to_string(), claim, self.clock.now().timestamp()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(Some(directory)) = directory {
            tx.execute(
                "INSERT OR IGNORE INTO private.retired_capture_stages(directory) VALUES(?)",
                [directory],
            )
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)
    }

    fn stage_import_publication(
        &self,
        initial: &ImportRecord,
        job: JobId,
        claim_token: &str,
    ) -> Result<Option<tempfile::TempDir>> {
        if initial.view.phase == ImportPhase::Published {
            return Ok(None);
        }
        if !matches!(
            initial.view.phase,
            ImportPhase::AwaitingReview | ImportPhase::Publishing
        ) || initial.view.review.is_none()
        {
            return Err(Error::Conflict);
        }
        let id = initial.view.id;
        let files = import_publication_files(initial)?;
        let total = files.iter().map(|file| file.bytes.0).sum::<u64>();
        match self.capture(initial.view.capture_id) {
            Ok(_) => Ok(None),
            Err(Error::NotFound) => {
                self.ensure_import_not_clearing(id)?;
                self.archive_guard.check()?;
                if fs2::available_space(&self.archive).map_err(storage)?
                    < total.saturating_add(64 * 1024 * 1024)
                {
                    return Err(Error::Unavailable("insufficient archive space".into()));
                }
                let scratch = self.state.join("imports").join(id.to_string());
                let mut sources = Vec::with_capacity(files.len());
                for (index, file) in files.iter().enumerate() {
                    self.ensure_job_continues(job, Some(claim_token))?;
                    let source = scratch.join(format!("{index}.part"));
                    if file.bytes.0 == 0 && !source.try_exists().map_err(storage)? {
                        fs::create_dir_all(&scratch).map_err(storage)?;
                        write_new(&source, b"")?;
                    }
                    sources.push(source);
                }
                self.stage_capture_payloads(job, Some(claim_token), &files, &sources)
                    .map(Some)
            }
            Err(error) => Err(error),
        }
    }

    fn publish_import_inner(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        before_publish: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ImportRecord> {
        self.ensure_job_continues(job, Some(claim_token))?;
        let initial = self.import_record(id)?;
        if initial.view.phase == ImportPhase::Published {
            return Ok(initial);
        }
        let files = import_publication_files(&initial)?;
        let total = files.iter().map(|file| file.bytes.0).sum::<u64>();
        let receipt: Option<(u64, Option<String>, String)> = self.read_db()?.query_row(
            "SELECT import_revision,directory,stamps FROM private.import_publication_stages WHERE job_id=?",
            [job.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional().map_err(storage)?;
        let mut transient_stage = None;
        let mut prepared = None;
        match self.capture(initial.view.capture_id) {
            Ok(_) => {}
            Err(Error::NotFound) => {
                if let Some((revision, directory, stamps)) = receipt {
                    prepared = directory
                        .as_deref()
                        .map(|name| self.capture_stage_path(name))
                        .transpose()?;
                    let current = prepared.as_ref().map(|path| {
                        files
                            .iter()
                            .map(|file| {
                                index_checkpoint::stamp(
                                    &path
                                        .join("payload")
                                        .join(collector_core::archive_relative_path(&file.name)),
                                )
                            })
                            .collect::<Result<Vec<_>>>()
                    });
                    let expected: Vec<String> = serde_json::from_str(&stamps).map_err(storage)?;
                    if revision != initial.view.revision
                        || !matches!(current, Some(Ok(stamps)) if stamps == expected)
                    {
                        self.retire_import_publication_stage(job, Some(claim_token))?;
                        return Err(Error::CatalogBusy);
                    }
                } else {
                    transient_stage = self.stage_import_publication(&initial, job, claim_token)?;
                }
            }
            Err(error) => return Err(error),
        }
        let prepared = prepared
            .as_deref()
            .or_else(|| transient_stage.as_ref().map(tempfile::TempDir::path));
        let _writer = lock(&self.writer)?;
        self.ensure_job_continues(job, Some(claim_token))?;
        let mut record = self.import_record(id)?;
        if record.view.phase == ImportPhase::Published {
            return Ok(record);
        }
        if record.view.revision != initial.view.revision {
            return Err(Error::Conflict);
        }
        // An earlier attempt may have stopped just after it wrote one of the
        // entry revisions below into the archive.
        if let Some(item_id) = record.view.association.item_id {
            self.catch_up_item_projection_under_writer(item_id)?;
        }
        // Revision checks guard a new publication, not completion of an
        // irreversible archive commit recovered after process interruption.
        let committed_capture = match self.capture(record.view.capture_id) {
            Ok(capture) => Some(capture),
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        if committed_capture.is_none() {
            self.ensure_import_not_clearing(id)?;
        }
        if committed_capture.is_none()
            && let Some(item_id) = record.view.association.item_id
            && self.item(item_id)?.deleted
        {
            return Err(Error::Conflict);
        }
        if let (Some(item_id), Some(expected)) = (
            record.view.association.item_id,
            record.view.expected_item_revision,
        ) && committed_capture.is_none()
            && self.item(item_id)?.revision != expected
            && !self
                .item(item_id)?
                .lifecycle
                .reimport
                .as_ref()
                .is_some_and(|pending| pending.import_id == id && !pending.completed)
            && !self.grouped_publication_revision_can_advance(
                &record,
                expected,
                &self.item(item_id)?,
                job,
                claim_token,
            )?
        {
            if record.view.phase != ImportPhase::AwaitingReview {
                record.view.phase = ImportPhase::AwaitingReview;
                let revision = record.view.revision;
                self.save_import(record, revision)?;
            }
            return Err(Error::Conflict);
        }
        if record.view.phase == ImportPhase::AwaitingReview {
            record.view.phase = ImportPhase::Publishing;
            let revision = record.view.revision;
            record = self.save_import(record, revision)?;
        }
        let provisional = self.provisional_observations(id)?;
        for observation in &provisional {
            let inventory =
                self.package_inventory(record.view.collection_id, PackageScope::Import(id))?;
            observation
                .source_fingerprint
                .validate_inventory(&inventory)?;
            if observation
                .source_fingerprint
                .files
                .iter()
                .zip(&files)
                .any(|(observed, staged)| observed.sha256 != staged.digest)
            {
                return Err(Error::Conflict);
            }
        }
        let capture = Capture {
            purchase: self
                .guided_ingest_intent(id)?
                .and_then(|intent| intent.purchase),
            id: record.view.capture_id,
            collection_id: record.view.collection_id,
            revision: Revision(1),
            association: record.view.association,
            created_at: record.view.created_at,
            representations: vec![Representation {
                id: record.view.representation_id,
                role: RepresentationRole::PreservationMaster,
                format: collector_app::import_preservation_format(
                    &self.collection(record.view.collection_id)?.binding,
                    &record.view.files,
                )
                .into(),
                files: files.clone(),
                source: None,
                profile: None,
                requested_by: None,
            }],
        };
        capture.validate()?;
        {
            let db = lock(&self.db)?;
            reference_index::validate_change(
                &db,
                CollectionGraph {
                    captures: vec![capture.clone()],
                    ..Default::default()
                },
                record.view.collection_id,
            )?;
        }
        let collection = {
            let db = lock(&self.db)?;
            collection_path(&db, &self.archive, record.view.collection_id)?
        };
        match self.capture(capture.id) {
            Ok(existing)
                if serde_json::to_value(&existing).map_err(storage)?
                    == serde_json::to_value(&capture).map_err(storage)? =>
            {
                self.heartbeat_job_record(job, claim_token, "revision_committed", total, 30)?;
            }
            Ok(_) => {
                return Err(Error::Storage(
                    "preallocated Capture identity has different published content".into(),
                ));
            }
            Err(Error::NotFound) => {
                self.publish_capture_payloads(
                    job,
                    &collection,
                    capture.clone(),
                    prepared.ok_or(Error::Conflict)?,
                    Some(claim_token),
                    before_publish,
                )?;
            }
            Err(error) => return Err(error),
        }

        // Provisional analysis is not portable evidence until its Import source
        // has been rebound to the committed Representation inventory. The two
        // fingerprints intentionally retain distinct scoped file identities.
        if !provisional.is_empty() {
            let import_inventory =
                self.package_inventory(record.view.collection_id, PackageScope::Import(id))?;
            let representation_inventory = self.package_inventory(
                record.view.collection_id,
                PackageScope::Representation(record.view.representation_id),
            )?;
            if import_inventory.files.len() != representation_inventory.files.len() {
                return Err(Error::Storage(
                    "published package inventory changed shape".into(),
                ));
            }
            for observation in provisional {
                observation
                    .source_fingerprint
                    .validate_inventory(&import_inventory)?;
                let files = observation
                    .source_fingerprint
                    .files
                    .iter()
                    .zip(&representation_inventory.files)
                    .zip(&files)
                    .map(|((source, target), published)| {
                        if source.sha256 != published.digest || source.bytes != target.bytes {
                            return Err(Error::Storage("published package length changed".into()));
                        }
                        Ok(PackageFileFingerprint {
                            id: target.id,
                            bytes: target.bytes,
                            sha256: source.sha256.clone(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let committed_fingerprint = SourceFingerprint::calculate(
                    PackageScope::Representation(record.view.representation_id),
                    files,
                    observation.source_fingerprint.layout_profile_digest.clone(),
                    observation.source_fingerprint.parameters.clone(),
                )?;
                let mappings = observation
                    .source_fingerprint
                    .files
                    .iter()
                    .zip(&committed_fingerprint.files)
                    .map(|(source, target)| SourceFileRebinding {
                        import_file_id: source.id,
                        representation_file_id: target.id,
                        bytes: source.bytes,
                        sha256: source.sha256.clone(),
                    })
                    .collect();
                let rebinding = ImportSourceRebinding {
                    provisional_fingerprint: observation.source_fingerprint.clone(),
                    committed_fingerprint: committed_fingerprint.clone(),
                    files: mappings,
                };
                rebinding.validate()?;
                let mut committed = observation;
                committed.source_fingerprint = committed_fingerprint;
                self.publish_processing_record_under_writer(
                    JobId(committed.id.0),
                    PortableProcessingRecord {
                        inputs: None,
                        observation: committed,
                        import_rebinding: Some(rebinding),
                    },
                    &mut || Ok(false),
                )?;
            }
        }

        let evidence = archive_v3::EvidenceRecordV3 {
            id: EvidenceId(id.0),
            collection_id: record.view.collection_id,
            item_id: record.view.association.item_id,
            representation_ids: vec![record.view.representation_id],
            kind: EvidenceKind::Integrity,
            outcome: EvidenceOutcome::Passed,
            inputs: files.iter().map(|file| file.digest.clone()).collect(),
            implementation: "collector-store staged copy and destination reread".into(),
            implementation_version: env!("CARGO_PKG_VERSION").into(),
            catalog: None,
            details: serde_json::json!({
                "claim":"destination bytes equal staged source bytes; no catalog verification asserted"
            }),
            created_at: record.view.created_at,
        };
        evidence.validate()?;
        // An earlier attempt may have published this record already, even
        // when it stopped before the catalog row was written. Reuse it. A
        // record written by an older release of this same check differs only
        // in the version it names, and says the same thing.
        if let Some(existing) =
            self.committed_evidence_under_writer(&collection, evidence.collection_id, evidence.id)?
        {
            let same_claim = archive_v3::EvidenceRecordV3 {
                implementation_version: existing.implementation_version.clone(),
                ..evidence.clone()
            };
            if serde_json::to_value(&existing).map_err(storage)?
                != serde_json::to_value(&same_claim).map_err(storage)?
            {
                return Err(Error::Storage(
                    "preallocated Evidence identity has different published content".into(),
                ));
            }
        } else {
            let publication = publish_v3_revision(
                self,
                V3RevisionTarget {
                    collection: &collection,
                    directory_kind: "evidence",
                    entity_id: evidence.id.to_string(),
                    collection_id: evidence.collection_id,
                    expected: Revision(0),
                    revision: Revision(1),
                },
                evidence.clone(),
                vec![],
            )?;
            let mut db = lock(&self.db)?;
            let tx = db.transaction().map_err(storage)?;
            project_evidence_record(&tx, &evidence)?;
            tx.commit().map_err(storage)?;
            drop(db);
            finish_v3_publication(self, publication)?;
        }
        if let Some(item_id) = record.view.association.item_id {
            let item_path = self.item_path(item_id).map_err(|error| {
                Error::Storage(format!("Import Evidence Item path lookup failed: {error}"))
            })?;
            let projected_revisions = item_path.join("revisions");
            let revisions_path = if projected_revisions.exists() {
                projected_revisions
            } else {
                item_path
                    .parent()
                    .ok_or_else(|| Error::Storage("Item archive path has no parent".into()))?
                    .join(item_id.to_string())
                    .join("revisions")
            };
            let mut revisions = directories(&revisions_path).map_err(|error| {
                Error::Storage(format!(
                    "Import Evidence Item history lookup failed at {}: {error}",
                    revisions_path.display()
                ))
            })?;
            revisions.sort();
            let already_referenced = revisions
                .last()
                .filter(|revision| revision.join("manifest.v3.toml").exists())
                .map(|revision| {
                    migration_v3::read_item(revision, record.view.collection_id).map(
                        |(_, references)| references.iter().any(|value| value.id == evidence.id),
                    )
                })
                .transpose()?
                .unwrap_or(false);
            if !already_referenced {
                let item = self.item(item_id)?;
                let revision = item.revision;
                let result = if item.deleted {
                    self.publish_committed_import_reference_under_writer(item, revision)
                } else {
                    self.publish_under_writer(item, revision, vec![])
                };
                result.map_err(|error| {
                    Error::Storage(format!(
                        "Import Evidence Item reference publication failed: {error}"
                    ))
                })?;
            }
        }
        self.finish_clean_reimport_under_writer(id)?;
        record = self.import_record(id)?;
        record.view.phase = ImportPhase::Published;
        let revision = record.view.revision;
        self.save_import(record, revision)
    }
}

impl Store {
    pub(crate) fn stage_import_chunk_checked(
        &self,
        id: ImportId,
        index: usize,
        offset: u64,
        bytes: &[u8],
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ImportRecord> {
        if bytes.len() > IMPORT_CHUNK_LIMIT {
            return Err(Error::Invalid("chunk exceeds 8 MiB".into()));
        }
        let uploads = lock(&self.uploads)?;
        self.ensure_import_not_clearing(id)?;
        let mut record = self.import_record(id)?;
        if record.view.phase == ImportPhase::Cancelled {
            return Err(Error::Conflict);
        }
        let declared = record.view.files.get(index).ok_or(Error::NotFound)?;
        let end = offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| Error::Invalid("offset overflow".into()))?;
        if offset > declared.received_bytes.0 || end > declared.bytes.0 {
            return Err(Error::Conflict);
        }
        let directory = self.state.join("imports").join(id.to_string());
        // A lost response may be retried after staging has completed. Verify
        // durable bytes read-only; later phases must never mutate the source.
        if record.view.phase != ImportPhase::Staging {
            if end > declared.received_bytes.0 {
                return Err(Error::Conflict);
            }
            let path = if record.view.phase == ImportPhase::Published {
                drop(uploads);
                let root = self.published_import_payload_root(&record)?;
                Self::published_import_file_path(&root, declared)?
            } else {
                directory.join(format!("{index}.part"))
            };
            let mut file = File::open(path).map_err(storage)?;
            let mut previous = vec![0; bytes.len()];
            file.seek(SeekFrom::Start(offset)).map_err(storage)?;
            file.read_exact(&mut previous).map_err(storage)?;
            return if previous == bytes {
                Ok(record)
            } else {
                Err(Error::Conflict)
            };
        }
        fs::create_dir_all(&directory).map_err(storage)?;
        let path = directory.join(format!("{index}.part"));
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(storage)?;
        let mut current = file.metadata().map_err(storage)?.len();
        if current < offset {
            return Err(Error::Storage(
                "Import scratch is shorter than its durable offset".into(),
            ));
        }
        if current > declared.received_bytes.0 {
            file.set_len(declared.received_bytes.0).map_err(storage)?;
            file.sync_all().map_err(storage)?;
            current = declared.received_bytes.0;
        }
        if current > offset {
            if end > current || end > declared.received_bytes.0 {
                return Err(Error::Conflict);
            }
            let mut previous = vec![0; bytes.len()];
            file.seek(SeekFrom::Start(offset)).map_err(storage)?;
            file.read_exact(&mut previous).map_err(storage)?;
            if previous != bytes {
                return Err(Error::Conflict);
            }
            return Ok(record);
        } else {
            file.seek(SeekFrom::End(0)).map_err(storage)?;
            file.write_all(bytes).map_err(storage)?;
            file.sync_all().map_err(storage)?;
        }
        let length = file.metadata().map_err(storage)?.len();
        let entry = &mut record.view.files[index];
        entry.received_bytes = ByteLength(length);
        if length == entry.bytes.0 {
            let (_, observed) = crate::files::hash_file_checked(&path, entry.bytes.0, checkpoint)?;
            if entry
                .digest
                .as_ref()
                .is_some_and(|expected| *expected != observed)
            {
                return Err(Error::Invalid(
                    "staged file does not match its declared digest".into(),
                ));
            }
            entry.digest = Some(observed);
        }
        if record
            .view
            .files
            .iter()
            .all(|file| file.received_bytes == file.bytes && file.digest.is_some())
        {
            record.view.phase = ImportPhase::Analyzing;
        }
        let revision = record.view.revision;
        checkpoint()?;
        self.save_import(record, revision)
    }
}

#[cfg(test)]
mod recovery_tests;
