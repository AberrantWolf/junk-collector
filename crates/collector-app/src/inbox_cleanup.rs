//! Explicit source-removal policy; filesystem identity/copy mechanisms belong to Store.
use crate::*;

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupInboxCommand {
    pub source_is_idle: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InboxCleanupView {
    pub job_id: JobId,
    pub state: JobState,
    pub removed_bytes: ByteLength,
    pub total_bytes: ByteLength,
    pub completed: bool,
    pub retained_files: bool,
    pub recovery_directory: Option<String>,
    pub error: Option<String>,
}

/// What removing a finished import's server folder files says when they are
/// already gone: nothing is left to remove.
pub const INBOX_FILES_GONE: &str =
    "These files are no longer in the server folder, so there is nothing to remove.";

impl CollectionService {
    /// Finished server folder imports of the caller whose files are still
    /// there, newest first. `present` says whether an import's folder or file
    /// still exists in its server folder (an existence check, never a read);
    /// imports whose files are gone, or whose server folder is no longer
    /// configured, are left out. `intake` keeps only the imports of one batch
    /// import. At most twenty pages of imports are read per
    /// call, so a long history of folders removed by hand cannot make one
    /// request slow; the cursor continues where it stopped.
    pub fn inbox_files_page(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
        intake: Option<JobId>,
        mut cursor: Option<ImportId>,
        limit: u16,
        present: impl Fn(ImportId, &ImportSourceSummary) -> bool,
    ) -> Result<Page<IngestSummary>> {
        let filter = crate::IngestListFilter {
            collection,
            status: Some(crate::IngestListStatus::InboxFiles),
            intake,
            ..Default::default()
        };
        let mut items = Vec::new();
        for _ in 0..20 {
            let page = self.ingest_page(actor, filter.clone(), cursor, limit)?;
            for summary in page.items {
                let record = self.provisional_imports.import_record(summary.import_id)?;
                if !present(summary.import_id, &record.view.source) {
                    continue;
                }
                let id = summary.import_id;
                items.push(summary);
                if items.len() == usize::from(limit) {
                    return Ok(Page {
                        items,
                        next_cursor: Some(id.to_string()),
                    });
                }
            }
            cursor = match page.next_cursor {
                Some(next) => Some(next.parse().map_err(|_| {
                    Error::Storage("the import list returned an invalid cursor".into())
                })?),
                None => {
                    return Ok(Page {
                        items,
                        next_cursor: None,
                    });
                }
            };
        }
        Ok(Page {
            items,
            next_cursor: cursor.map(|id| id.to_string()),
        })
    }

    pub fn request_inbox_cleanup(
        &self,
        actor: &Principal,
        id: ImportId,
        command: CleanupInboxCommand,
        context: &CommandContext,
        resolve: impl FnOnce(&ImportSourceSummary) -> Result<String>,
    ) -> Result<JobId> {
        let record = self.authorized_provisional_import(actor, id)?;
        self.content_write_eligibility(actor, record.view.collection_id)?;
        self.execute_command(
            actor,
            context,
            "ingest.inbox_cleanup",
            &(id, &command),
            |effects| {
                if !command.source_is_idle {
                    return Err(Error::Invalid(
                        "Confirm that nothing is still copying into or editing the server folder.".into(),
                    ));
                }
                let summary = self.ingest_summary(actor, record.view.clone())?;
                if record.view.source.kind != ImportSourceKind::Inbox
                    || !summary.permissions.can_clean_inbox
                {
                    return Err(Error::Invalid(
                        "Wait until the originals are saved and the requested work has finished before removing server folder files."
                            .into(),
                    ));
                }
                let previous = self.provisional_imports.inbox_cleanup_status(id)?;
                if let Some(cleanup) = &previous
                    && (cleanup.completed || matches!(cleanup.state,JobState::Queued|JobState::Running|JobState::CancelRequested))
                { return Ok(cleanup.job_id); }
                let path = if previous.is_some_and(|value| value.recovery_directory.is_some()) {
                    String::new() // Resume the frozen quarantine, never resolve a new package.
                } else {
                    resolve(&record.view.source)?
                };
                effects.queue_inbox_cleanup(
                    id,
                    path,
                    JobSpec {
                        id: deterministic_job_id(
                            actor.user_id,
                            "ingest.inbox_cleanup",
                            context.key(),
                        ),
                        user_id: actor.user_id,
                        collection_id: Some(record.view.collection_id),
                        item_id: None,
                        kind: "inbox_cleanup".into(),
                        phase: "queued".into(),
                        total_units: summary.total_bytes.0,
                        request: serde_json::json!({"import_id": id}),
                        frozen_input: None,
                    },
                )
            },
        )
    }

    pub(crate) fn run_inbox_cleanup(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        let id = claim
            .request
            .get("import_id")
            .and_then(serde_json::Value::as_str)
            .ok_or(Error::Storage(
                "Inbox cleanup Job has an invalid Import identity".into(),
            ))?
            .parse()
            .map_err(|_| {
                Error::Storage("Inbox cleanup Job has an invalid Import identity".into())
            })?;
        let record = self.provisional_imports.import_record(id)?;
        let guard = &mut || {
            self.content_write_eligibility_for_user(claim.user_id, record.view.collection_id)?;
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                return Err(Error::JobCancelled);
            }
            Ok(())
        };
        guard()?;
        let result = self
            .provisional_imports
            .clean_inbox_source(id, claim, guard)?;
        serde_json::to_value(result).map_err(|error| Error::Storage(error.to_string()))
    }
}
