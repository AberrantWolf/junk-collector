//! Durable archive-publication journal primitives.
//!
//! Journals deliberately contain no users, grants, credentials, or other private
//! policy state; this module owns only crash-recoverable filesystem mechanisms.

use crate::{storage, sync_directory};
use collector_core::{CollectionId, Digest, Error, Result, Revision, TransactionId};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
};

/// Format 2 added `reused`. Format 1 journals are converted when read; see
/// `convert_format_one`.
const JOURNAL_SCHEMA: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationPhase {
    Prepared,
    BytesStaged,
    PayloadPublished,
    RevisionCommitted,
    ProjectionApplied,
    Completed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicationFaultPoint {
    Prepared,
    BytesStaged,
    PayloadPublished,
    RevisionCommitted,
    ProjectionWriting,
    ProjectionApplied,
    Completed,
}

pub trait PublicationFaultInjector: Send + Sync {
    fn check(&self, point: PublicationFaultPoint) -> Result<()>;
}

pub struct NoPublicationFault;

impl PublicationFaultInjector for NoPublicationFault {
    fn check(&self, _point: PublicationFaultPoint) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Payload,
    Revision,
    GroupRevision,
    GroupCommit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JournalArtifact {
    pub kind: ArtifactKind,
    pub staged_path: String,
    pub published_path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PublicationJournal {
    pub schema_version: u32,
    pub transaction_id: TransactionId,
    pub entity_type: String,
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<CollectionId>,
    pub expected_revision: Revision,
    pub target_revision: Revision,
    pub phase: PublicationPhase,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<JournalArtifact>,
    /// Published paths of payloads that were already in place, with this
    /// journal's bytes, when it came to move them. It uses them without
    /// moving its own copy, so they are never this journal's to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reused: Vec<String>,
}

impl PublicationJournal {
    pub fn new(
        transaction_id: TransactionId,
        entity_type: impl Into<String>,
        entity_id: impl Into<String>,
        collection_id: Option<CollectionId>,
        expected_revision: Revision,
        target_revision: Revision,
        artifacts: Vec<JournalArtifact>,
    ) -> Result<Self> {
        let journal = Self {
            schema_version: JOURNAL_SCHEMA,
            transaction_id,
            entity_type: entity_type.into(),
            entity_id: entity_id.into(),
            collection_id,
            expected_revision,
            target_revision,
            phase: PublicationPhase::Prepared,
            artifacts,
            reused: Vec::new(),
        };
        journal.validate()?;
        Ok(journal)
    }

    fn validate(&self) -> Result<()> {
        if self.schema_version != JOURNAL_SCHEMA {
            return Err(Error::Storage(format!(
                "unsupported publication journal schema {}",
                self.schema_version
            )));
        }
        if self.entity_type.is_empty()
            || self.entity_id.is_empty()
            || self.entity_type.chars().any(char::is_control)
            || self.entity_id.chars().any(char::is_control)
        {
            return Err(Error::Storage(
                "publication journal has an invalid entity identity".into(),
            ));
        }
        if self.target_revision.0 != self.expected_revision.0.saturating_add(1) {
            return Err(Error::Storage(
                "publication journal revisions are not adjacent".into(),
            ));
        }
        if self.artifacts.is_empty() {
            return Err(Error::Storage(
                "publication journal must describe at least one artifact".into(),
            ));
        }
        let mut paths = BTreeSet::new();
        for artifact in &self.artifacts {
            validate_relative_path(&artifact.staged_path)?;
            validate_relative_path(&artifact.published_path)?;
            if artifact.sha256.len() != 64
                || !artifact
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(Error::Storage(
                    "publication journal has an invalid SHA-256 digest".into(),
                ));
            }
            if !paths.insert((&artifact.staged_path, &artifact.published_path)) {
                return Err(Error::Storage(
                    "publication journal repeats an artifact path".into(),
                ));
            }
        }
        for path in &self.reused {
            if !self.artifacts.iter().any(|artifact| {
                artifact.kind == ArtifactKind::Payload && artifact.published_path == *path
            }) {
                return Err(Error::Storage(
                    "publication journal reuses a path it does not list as a payload".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RecoveryReport {
    pub pending: Vec<TransactionId>,
    pub committed: Vec<TransactionId>,
    pub completed: Vec<TransactionId>,
    pub unknown_staging: Vec<String>,
}

pub(crate) struct PublicationJournalStore<'a> {
    archive: &'a Path,
}

impl<'a> PublicationJournalStore<'a> {
    pub(crate) fn new(archive: &'a Path) -> Self {
        Self { archive }
    }

    pub(crate) fn initialize(&self) -> Result<()> {
        fs::create_dir_all(self.archive.join(".transactions")).map_err(storage)?;
        fs::create_dir_all(self.archive.join(".staging")).map_err(storage)?;
        sync_directory(&self.archive.join(".transactions"))?;
        sync_directory(self.archive)?;
        Ok(())
    }

    pub(crate) fn read_transaction(&self, id: TransactionId) -> Result<PublicationJournal> {
        self.read(&self.journal_path(id))
    }

    pub(crate) fn phase(&self, transaction_id: TransactionId) -> Result<Option<PublicationPhase>> {
        let path = self.journal_path(transaction_id);
        if !path.try_exists().map_err(storage)? {
            return Ok(None);
        }
        Ok(Some(self.read(&path)?.phase))
    }

    pub(crate) fn write_new(&self, journal: &PublicationJournal) -> Result<()> {
        journal.validate()?;
        let path = self.journal_path(journal.transaction_id);
        if path.try_exists().map_err(storage)? {
            let existing = self.read(&path)?;
            return if existing == *journal {
                Ok(())
            } else {
                Err(Error::Storage(
                    "publication transaction identity conflicts with existing journal".into(),
                ))
            };
        }
        self.persist(journal)
    }

    pub(crate) fn advance(
        &self,
        transaction_id: TransactionId,
        phase: PublicationPhase,
    ) -> Result<PublicationJournal> {
        let path = self.journal_path(transaction_id);
        let mut journal = self.read(&path)?;
        if phase < journal.phase {
            return Err(Error::Storage(
                "publication journal phase cannot move backwards".into(),
            ));
        }
        if phase == journal.phase {
            return Ok(journal);
        }
        journal.phase = phase;
        self.persist(&journal)?;
        Ok(journal)
    }

    pub(crate) fn inspect_and_reconcile(&self) -> Result<RecoveryReport> {
        let mut report = RecoveryReport::default();
        let mut known = BTreeSet::new();
        for entry in sorted_entries(&self.archive.join(".transactions"))? {
            if !entry.file_type().map_err(storage)?.is_file() {
                return Err(Error::Storage(
                    "unknown entry in publication journal directory".into(),
                ));
            }
            let path = entry.path();
            // A journal replacement is committed only by rename. Its temporary
            // file may be truncated at any byte; the previous .json stays authoritative.
            if let Some(name) = path.file_name().and_then(|name| name.to_str())
                && let Some(id) = name.strip_suffix(".json.tmp")
                && id.parse::<TransactionId>().is_ok()
            {
                // Saving a converted journal just above already replaced it.
                match fs::remove_file(&path) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    result => result.map_err(storage)?,
                }
                sync_directory(&self.archive.join(".transactions"))?;
                continue;
            }
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                return Err(Error::Storage(
                    "incomplete or unknown publication journal file".into(),
                ));
            }
            let (journal, converted) = self.read_converting(&path)?;
            let expected_name = format!("{}.json", journal.transaction_id);
            if entry.file_name() != expected_name.as_str() {
                return Err(Error::Storage(
                    "publication journal filename does not match its transaction".into(),
                ));
            }
            // Save the conversion before anything is undone or finished.
            if converted {
                self.persist(&journal)?;
            }
            known.insert(journal.transaction_id.to_string());
            let mut revision_published = false;
            for artifact in &journal.artifacts {
                let staged = self.resolve(&artifact.staged_path)?;
                let published = self.resolve(&artifact.published_path)?;
                if staged.try_exists().map_err(storage)?
                    && journal.phase >= PublicationPhase::BytesStaged
                {
                    verify_file(&staged, &artifact.sha256)?;
                }
                if published.try_exists().map_err(storage)?
                    && self.moved_into_place(&journal, artifact)?
                {
                    verify_file(&published, &artifact.sha256)?;
                    if matches!(
                        artifact.kind,
                        ArtifactKind::Revision | ArtifactKind::GroupCommit
                    ) {
                        revision_published = true;
                    }
                }
                if journal.phase >= PublicationPhase::BytesStaged
                    && !staged.try_exists().map_err(storage)?
                    && !published.try_exists().map_err(storage)?
                {
                    return Err(Error::Storage(format!(
                        "known publication transaction {} is missing a recorded artifact",
                        journal.transaction_id
                    )));
                }
            }
            if journal.phase >= PublicationPhase::RevisionCommitted && !revision_published {
                return Err(Error::Storage(format!(
                    "known publication transaction {} records a commit without committed revision bytes",
                    journal.transaction_id
                )));
            }
            if journal.phase == PublicationPhase::Completed {
                report.completed.push(journal.transaction_id);
            } else if revision_published {
                report.committed.push(journal.transaction_id);
            } else {
                report.pending.push(journal.transaction_id);
            }
        }
        for entry in sorted_entries(&self.archive.join(".staging"))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !known.contains(&name) {
                report.unknown_staging.push(name);
            }
        }
        for transaction_id in &report.completed {
            self.remove_completed(*transaction_id)?;
        }
        Ok(report)
    }

    /// Records that a payload this journal lists was already in place with
    /// its bytes, before the publisher drops its own staged copy. From then
    /// on the file is not this journal's to remove. A crash before this is
    /// recorded leaves the staged copy, which says the same.
    ///
    /// Refuses while another unfinished publication moved that file into
    /// place and could still be undone: undoing it would remove the file
    /// this one is about to rely on. The next start settles that one first.
    /// A publication whose revision is already in place is never undone
    /// (startup finishes it), even if it failed before recording that.
    pub(crate) fn reuse_payload(
        &self,
        transaction_id: TransactionId,
        published_path: &str,
    ) -> Result<()> {
        for entry in sorted_entries(&self.archive.join(".transactions"))? {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let other = self.read(&path)?;
            if other.transaction_id == transaction_id
                || other.phase >= PublicationPhase::RevisionCommitted
                || self.revision_in_place(&other)?
            {
                continue;
            }
            for artifact in &other.artifacts {
                if artifact.published_path == published_path
                    && self.moved_into_place(&other, artifact)?
                {
                    return Err(Error::Unavailable(
                        "An earlier save of these files didn't finish. Restart the server so it can finish or undo that save, then try again."
                            .into(),
                    ));
                }
            }
        }
        let path = self.journal_path(transaction_id);
        let mut journal = self.read(&path)?;
        if !journal.reused.iter().any(|value| value == published_path) {
            journal.reused.push(published_path.into());
            self.persist(&journal)?;
        }
        Ok(())
    }

    pub(crate) fn finish(&self, transaction_id: TransactionId) -> Result<()> {
        self.advance(transaction_id, PublicationPhase::Completed)?;
        self.remove_completed(transaction_id)
    }

    pub(crate) fn abort(&self, transaction_id: TransactionId) -> Result<()> {
        let journal = self.read(&self.journal_path(transaction_id))?;
        // Check the commit marker before deleting *any* payload. A rename may
        // have committed even if advancing the journal failed afterward.
        if self.revision_in_place(&journal)? {
            return Err(Error::Storage(
                "cannot abort committed revision bytes".into(),
            ));
        }
        for artifact in &journal.artifacts {
            let published = self.resolve(&artifact.published_path)?;
            // A file another publication put at this path is not ours to
            // remove, and neither is a picture a saved artwork revision lists.
            if published.try_exists().map_err(storage)?
                && self.moved_into_place(&journal, artifact)?
                && !(artifact.kind == ArtifactKind::Payload
                    && self.listed_by_saved_artwork(&published)?)
            {
                if matches!(
                    artifact.kind,
                    ArtifactKind::Revision | ArtifactKind::GroupCommit
                ) {
                    return Err(Error::Storage(
                        "cannot abort a publication with committed revision bytes".into(),
                    ));
                }
                fs::remove_file(&published).map_err(storage)?;
                self.remove_empty_parents(
                    published.parent().ok_or_else(|| {
                        Error::Storage("publication artifact has no parent".into())
                    })?,
                )?;
            }
        }
        let stage = self
            .archive
            .join(".staging")
            .join(transaction_id.to_string());
        if stage.try_exists().map_err(storage)? {
            fs::remove_dir_all(stage).map_err(storage)?;
            sync_directory(&self.archive.join(".staging"))?;
        }
        fs::remove_file(self.journal_path(transaction_id)).map_err(storage)?;
        sync_directory(&self.archive.join(".transactions"))
    }

    /// Whether this journal moved any of its revision (or group commit)
    /// files into place. Once it has, the save counts as committed: startup
    /// finishes it rather than undoing it.
    fn revision_in_place(&self, journal: &PublicationJournal) -> Result<bool> {
        for artifact in &journal.artifacts {
            if matches!(
                artifact.kind,
                ArtifactKind::Revision | ArtifactKind::GroupCommit
            ) && self
                .resolve(&artifact.published_path)?
                .try_exists()
                .map_err(storage)?
                && self.moved_into_place(journal, artifact)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the file at an artifact's published path (the caller has seen
    /// that one exists) is this transaction's. Every publisher records
    /// BytesStaged before it moves any staged file into place, and the move
    /// takes the staged copy away. So while the journal is still Prepared, or
    /// the staged copy is still there, the file was put there by another
    /// publication, whatever bytes it holds. Two ways this happens:
    /// - A save failed after its revision was moved into place but before
    ///   the catalog was written; the next attempt stages the same revision
    ///   number with different bytes, and its move is refused because the
    ///   revision already exists.
    /// - Every revision of one artwork shares its picture's path, so a new
    ///   revision lists a payload an earlier revision already put there.
    ///
    /// Such a file must be neither checked against this journal's digest nor
    /// removed by this journal's undo; the publication that owns it, and the
    /// catalog rebuild, answer for it. Once bytes are staged and the staged
    /// copy is gone, the file is ours, and different bytes there are damage
    /// that startup refuses.
    ///
    /// A payload the journal records as reused was already in place, so it
    /// is never this journal's either.
    fn moved_into_place(
        &self,
        journal: &PublicationJournal,
        artifact: &JournalArtifact,
    ) -> Result<bool> {
        Ok(journal.phase >= PublicationPhase::BytesStaged
            && !journal.reused.contains(&artifact.published_path)
            && !self
                .resolve(&artifact.staged_path)?
                .try_exists()
                .map_err(storage)?)
    }

    fn remove_empty_parents(&self, start: &Path) -> Result<()> {
        let mut current = Some(start);
        while let Some(directory) = current {
            if directory == self.archive
                || directory
                    .join("collection.toml")
                    .try_exists()
                    .map_err(storage)?
            {
                break;
            }
            if fs::read_dir(directory).map_err(storage)?.next().is_some() {
                break;
            }
            let parent = directory
                .parent()
                .ok_or_else(|| Error::Storage("publication path has no archive parent".into()))?;
            fs::remove_dir(directory).map_err(storage)?;
            sync_directory(parent)?;
            current = Some(parent);
        }
        Ok(())
    }

    fn remove_completed(&self, transaction_id: TransactionId) -> Result<()> {
        let stage = self
            .archive
            .join(".staging")
            .join(transaction_id.to_string());
        if stage.try_exists().map_err(storage)? {
            fs::remove_dir_all(&stage).map_err(storage)?;
            sync_directory(&self.archive.join(".staging"))?;
        }
        let path = self.journal_path(transaction_id);
        fs::remove_file(path).map_err(storage)?;
        sync_directory(&self.archive.join(".transactions"))
    }

    fn resolve(&self, relative: &str) -> Result<PathBuf> {
        validate_relative_path(relative)?;
        Ok(self.archive.join(relative))
    }

    fn journal_path(&self, transaction_id: TransactionId) -> PathBuf {
        self.archive
            .join(".transactions")
            .join(format!("{transaction_id}.json"))
    }

    fn read(&self, path: &Path) -> Result<PublicationJournal> {
        Ok(self.read_converting(path)?.0)
    }

    /// Reads a journal, converting a format 1 journal to format 2 in memory.
    /// The flag says whether it was converted, so startup can save it.
    fn read_converting(&self, path: &Path) -> Result<(PublicationJournal, bool)> {
        let mut journal: PublicationJournal =
            serde_json::from_slice(&fs::read(path).map_err(storage)?).map_err(storage)?;
        let converted = journal.schema_version == 1;
        if converted {
            self.convert_format_one(&mut journal)?;
        }
        journal.validate()?;
        Ok((journal, converted))
    }

    /// Format 1 had no `reused` list, but its artwork saves already dropped
    /// their staged picture when that picture was already in place. So in an
    /// artwork journal, a picture whose staged copy is gone while a file sits
    /// at its path may belong to an earlier revision; it counts as reused and
    /// is never removed. At worst this keeps a picture no revision lists.
    /// Import publications (`capture_import`) did the same with an import's
    /// files already in the capture's folder, so they convert the same way:
    /// at worst an undone import leaves its files behind. Other kinds never
    /// reused a payload, so they convert unchanged.
    fn convert_format_one(&self, journal: &mut PublicationJournal) -> Result<()> {
        journal.schema_version = JOURNAL_SCHEMA;
        if !matches!(journal.entity_type.as_str(), "asset" | "capture_import") {
            return Ok(());
        }
        for artifact in &journal.artifacts {
            if artifact.kind == ArtifactKind::Payload
                && !self
                    .resolve(&artifact.staged_path)?
                    .try_exists()
                    .map_err(storage)?
                && self
                    .resolve(&artifact.published_path)?
                    .try_exists()
                    .map_err(storage)?
                && !journal.reused.contains(&artifact.published_path)
            {
                journal.reused.push(artifact.published_path.clone());
            }
        }
        Ok(())
    }

    /// Whether a saved revision of the artwork whose picture sits at
    /// `published` lists that picture. Undo checks this before removing a
    /// payload, so a shared picture stays even if the journal's own record
    /// of reuse were missing. Reads only that artwork's revision records,
    /// without hashing any picture. A record that can't be read counts as
    /// listing it, so the picture is kept.
    fn listed_by_saved_artwork(&self, published: &Path) -> Result<bool> {
        let Some(name) = published.file_name() else {
            return Ok(false);
        };
        let Some(payload) = published.parent() else {
            return Ok(false);
        };
        let Some(asset) = payload.parent() else {
            return Ok(false);
        };
        if payload.file_name().and_then(|value| value.to_str()) != Some("payload")
            || asset
                .parent()
                .and_then(Path::file_name)
                .and_then(|value| value.to_str())
                != Some("assets")
        {
            return Ok(false);
        }
        let revisions = asset.join("revisions");
        if !revisions.try_exists().map_err(storage)? {
            return Ok(false);
        }
        for entry in sorted_entries(&revisions)? {
            let record = entry.path().join("record.v3.json");
            if !entry.file_type().map_err(storage)?.is_dir()
                || !crate::group_publication::visible_revision(&entry.path())?
                || !record.try_exists().map_err(storage)?
            {
                continue;
            }
            let Ok(envelope) = serde_json::from_slice::<
                crate::archive_v3::RevisionEnvelopeV3<crate::archive_v3::AssetRecordV3>,
            >(&fs::read(&record).map_err(storage)?) else {
                return Ok(true);
            };
            let record = envelope.record;
            if std::iter::once(&record.asset.file)
                .chain(record.asset.thumbnail.iter())
                .any(|file| std::ffi::OsStr::new(&file.name) == name)
                || record
                    .legacy_payloads
                    .iter()
                    .any(|locator| self.archive.join(&locator.relative_path) == published)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn persist(&self, journal: &PublicationJournal) -> Result<()> {
        journal.validate()?;
        let directory = self.archive.join(".transactions");
        let destination = self.journal_path(journal.transaction_id);
        let temporary = directory.join(format!("{}.json.tmp", journal.transaction_id));
        let bytes = serde_json::to_vec_pretty(journal).map_err(storage)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(storage)?;
        file.write_all(&bytes).map_err(storage)?;
        file.sync_all().map_err(storage)?;
        drop(file);
        fs::rename(&temporary, &destination).map_err(storage)?;
        sync_directory(&directory)
    }
}

pub(crate) fn validate_relative_path(value: &str) -> Result<()> {
    if value.is_empty() || value.contains('\\') || value.chars().any(char::is_control) {
        return Err(Error::Storage(
            "publication journal path must be a safe archive-relative path".into(),
        ));
    }
    let path = Path::new(value);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Error::Storage(
            "publication journal path must be a safe archive-relative path".into(),
        ));
    }
    Ok(())
}

fn verify_file(path: &Path, expected: &str) -> Result<()> {
    if !path.is_file() {
        return Err(Error::Storage(format!(
            "publication artifact is not a regular file: {}",
            path.display()
        )));
    }
    let actual = Digest::sha256(&fs::read(path).map_err(storage)?).hex;
    if actual != expected {
        return Err(Error::Storage(format!(
            "publication artifact digest mismatch: {}",
            path.display()
        )));
    }
    Ok(())
}

fn sorted_entries(directory: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut entries = fs::read_dir(directory)
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(transaction: TransactionId, bytes: &[u8]) -> JournalArtifact {
        JournalArtifact {
            kind: ArtifactKind::Revision,
            staged_path: format!(".staging/{transaction}/record.json"),
            published_path: format!("collections/test/revisions/{transaction}/record.json"),
            sha256: Digest::sha256(bytes).hex,
        }
    }

    fn setup() -> (tempfile::TempDir, PublicationJournalStore<'static>) {
        let root = tempfile::tempdir().unwrap();
        let archive: &'static Path = Box::leak(root.path().to_path_buf().into_boxed_path());
        let store = PublicationJournalStore::new(archive);
        store.initialize().unwrap();
        (root, store)
    }

    #[test]
    fn paths_and_phases_are_validated_and_persisted() {
        let (_root, store) = setup();
        let transaction = TransactionId::new();
        let mut invalid = artifact(transaction, b"record");
        invalid.staged_path = "../outside".into();
        assert!(
            PublicationJournal::new(
                transaction,
                "item",
                "one",
                None,
                Revision(0),
                Revision(1),
                vec![invalid]
            )
            .is_err()
        );

        let journal = PublicationJournal::new(
            transaction,
            "item",
            "one",
            None,
            Revision(0),
            Revision(1),
            vec![artifact(transaction, b"record")],
        )
        .unwrap();
        store.write_new(&journal).unwrap();
        assert_eq!(
            store
                .advance(transaction, PublicationPhase::Prepared)
                .unwrap()
                .phase,
            PublicationPhase::Prepared
        );
        assert_eq!(
            store
                .advance(transaction, PublicationPhase::BytesStaged)
                .unwrap()
                .phase,
            PublicationPhase::BytesStaged
        );
        assert!(
            store
                .advance(transaction, PublicationPhase::Prepared)
                .is_err()
        );
    }

    #[test]
    fn actual_files_override_a_lagging_phase_and_unknown_staging_is_retained() {
        let (root, store) = setup();
        let transaction = TransactionId::new();
        let bytes = b"committed revision";
        let artifact = artifact(transaction, bytes);
        let journal = PublicationJournal::new(
            transaction,
            "item",
            "one",
            None,
            Revision(0),
            Revision(1),
            vec![artifact.clone()],
        )
        .unwrap();
        store.write_new(&journal).unwrap();
        store
            .advance(transaction, PublicationPhase::BytesStaged)
            .unwrap();
        // The move happened; recording RevisionCommitted did not.
        let published = root.path().join(&artifact.published_path);
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        fs::write(&published, bytes).unwrap();
        fs::create_dir(root.path().join(".staging/unknown-entry")).unwrap();

        let report = store.inspect_and_reconcile().unwrap();
        assert_eq!(report.committed, vec![transaction]);
        assert_eq!(report.unknown_staging, vec!["unknown-entry"]);
        assert!(root.path().join(".staging/unknown-entry").exists());
    }

    #[test]
    fn corrupt_known_artifact_fails_closed() {
        let (root, store) = setup();
        let transaction = TransactionId::new();
        let artifact = artifact(transaction, b"expected");
        let journal = PublicationJournal::new(
            transaction,
            "item",
            "one",
            None,
            Revision(0),
            Revision(1),
            vec![artifact.clone()],
        )
        .unwrap();
        store.write_new(&journal).unwrap();
        store
            .advance(transaction, PublicationPhase::BytesStaged)
            .unwrap();
        let staged = root.path().join(&artifact.staged_path);
        fs::create_dir_all(staged.parent().unwrap()).unwrap();
        fs::write(&staged, b"wrong").unwrap();
        assert!(store.inspect_and_reconcile().is_err());

        // Once the staged copy has moved, different bytes at the published
        // path are damage too.
        let published = root.path().join(&artifact.published_path);
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        fs::rename(&staged, &published).unwrap();
        assert!(store.inspect_and_reconcile().is_err());
        assert!(store.abort(transaction).is_err());
        assert_eq!(fs::read(&published).unwrap(), b"wrong");
    }

    /// A save whose move never happened is undone without touching the file
    /// another save already put at its path, at every phase before its own
    /// move. The other file may hold different bytes (a revision number
    /// written again after a failure) or the same bytes (an artwork picture
    /// every revision of that artwork shares).
    #[test]
    fn a_refused_move_is_undone_without_touching_the_revision_in_place() {
        for (phase, staged_bytes) in [
            (PublicationPhase::Prepared, b"second attempt".as_slice()),
            (PublicationPhase::BytesStaged, b"second attempt"),
            (PublicationPhase::PayloadPublished, b"second attempt"),
            (PublicationPhase::Prepared, b"first attempt"),
            (PublicationPhase::BytesStaged, b"first attempt"),
            (PublicationPhase::PayloadPublished, b"first attempt"),
        ] {
            let (root, store) = setup();
            let transaction = TransactionId::new();
            let artifact = artifact(transaction, staged_bytes);
            let journal = PublicationJournal::new(
                transaction,
                "metadata_authority",
                "one",
                None,
                Revision(0),
                Revision(1),
                vec![artifact.clone()],
            )
            .unwrap();
            store.write_new(&journal).unwrap();
            let published = root.path().join(&artifact.published_path);
            fs::create_dir_all(published.parent().unwrap()).unwrap();
            fs::write(&published, b"first attempt").unwrap();
            let staged = root.path().join(&artifact.staged_path);
            if phase > PublicationPhase::Prepared {
                fs::create_dir_all(staged.parent().unwrap()).unwrap();
                fs::write(&staged, staged_bytes).unwrap();
                store.advance(transaction, phase).unwrap();
            }

            let report = store.inspect_and_reconcile().unwrap();
            assert_eq!(report.pending, vec![transaction], "{phase:?}");
            store.abort(transaction).unwrap();
            assert_eq!(fs::read(&published).unwrap(), b"first attempt", "{phase:?}");
            assert!(!staged.exists(), "{phase:?}");
            assert_eq!(store.phase(transaction).unwrap(), None, "{phase:?}");
        }
    }

    /// A payload already in place that a save reuses instead of moving its
    /// own copy is never removed by undoing that save, before or after the
    /// staged copy is dropped. A save may not reuse a file another
    /// unfinished save moved into place and could still undo.
    #[test]
    fn a_reused_payload_is_never_removed_by_undo() {
        let payload = |transaction: TransactionId| JournalArtifact {
            kind: ArtifactKind::Payload,
            staged_path: format!(".staging/{transaction}/payloads/0"),
            published_path: "collections/test/assets/one/payload/original.png".into(),
            sha256: Digest::sha256(b"picture").hex,
        };
        let journal = |store: &PublicationJournalStore<'_>, transaction| {
            let journal = PublicationJournal::new(
                transaction,
                "asset",
                "one",
                None,
                Revision(1),
                Revision(2),
                vec![payload(transaction), artifact(transaction, b"revision 2")],
            )
            .unwrap();
            store.write_new(&journal).unwrap();
            for artifact in &journal.artifacts {
                let staged = store.archive.join(&artifact.staged_path);
                fs::create_dir_all(staged.parent().unwrap()).unwrap();
                fs::write(
                    staged,
                    if artifact.kind == ArtifactKind::Payload {
                        b"picture".as_slice()
                    } else {
                        b"revision 2"
                    },
                )
                .unwrap();
            }
            store
                .advance(transaction, PublicationPhase::BytesStaged)
                .unwrap();
        };
        for dropped_staged_copy in [false, true] {
            let (root, store) = setup();
            // An earlier revision's picture is already in place.
            let published = root
                .path()
                .join(payload(TransactionId::new()).published_path);
            fs::create_dir_all(published.parent().unwrap()).unwrap();
            fs::write(&published, b"picture").unwrap();
            let transaction = TransactionId::new();
            journal(&store, transaction);
            store
                .reuse_payload(transaction, &payload(transaction).published_path)
                .unwrap();
            if dropped_staged_copy {
                fs::remove_file(root.path().join(payload(transaction).staged_path)).unwrap();
            }
            store
                .advance(transaction, PublicationPhase::PayloadPublished)
                .unwrap();
            let report = store.inspect_and_reconcile().unwrap();
            assert_eq!(report.pending, vec![transaction]);
            store.abort(transaction).unwrap();
            assert_eq!(fs::read(&published).unwrap(), b"picture");
        }

        // Another unfinished save moved the picture into place itself.
        let (root, store) = setup();
        let first = TransactionId::new();
        journal(&store, first);
        let published = root.path().join(payload(first).published_path);
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        fs::rename(root.path().join(payload(first).staged_path), &published).unwrap();
        store
            .advance(first, PublicationPhase::PayloadPublished)
            .unwrap();
        let second = TransactionId::new();
        journal(&store, second);
        assert!(matches!(
            store.reuse_payload(second, &payload(second).published_path),
            Err(Error::Unavailable(_))
        ));
        assert!(store.read_transaction(second).unwrap().reused.is_empty());

        // Once the first save's revision is in place too, it is never undone,
        // even though it failed before recording that. Reuse is allowed.
        let revision = artifact(first, b"revision 2");
        let revision_path = root.path().join(&revision.published_path);
        fs::create_dir_all(revision_path.parent().unwrap()).unwrap();
        fs::rename(root.path().join(&revision.staged_path), &revision_path).unwrap();
        store
            .reuse_payload(second, &payload(second).published_path)
            .unwrap();
        assert_eq!(
            store.read_transaction(second).unwrap().reused,
            vec![payload(second).published_path]
        );
    }

    /// A format 1 import publication that found the import's files already
    /// in the capture's folder dropped its staged copies without recording
    /// it. Converting it must count those files as reused, so undoing it
    /// keeps them.
    #[test]
    fn a_format_one_import_publication_keeps_files_it_found_in_place() {
        let (root, store) = setup();
        let transaction = TransactionId::new();
        let published = "collections/test/captures/one/payload/rep/track.flac";
        fs::create_dir_all(root.path().join(published).parent().unwrap()).unwrap();
        fs::write(root.path().join(published), b"original").unwrap();
        let revision = artifact(transaction, b"revision 1");
        let staged_revision = root.path().join(&revision.staged_path);
        fs::create_dir_all(staged_revision.parent().unwrap()).unwrap();
        fs::write(&staged_revision, b"revision 1").unwrap();
        let journal = serde_json::json!({
            "schema_version": 1,
            "transaction_id": transaction.to_string(),
            "entity_type": "capture_import",
            "entity_id": "one",
            "expected_revision": 0,
            "target_revision": 1,
            "phase": "payload_published",
            "artifacts": [
                {
                    "kind": "payload",
                    "staged_path": format!(".staging/{transaction}/payload/track.flac"),
                    "published_path": published,
                    "sha256": Digest::sha256(b"original").hex,
                },
                revision,
            ],
        });
        fs::write(
            root.path()
                .join(".transactions")
                .join(format!("{transaction}.json")),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        let report = store.inspect_and_reconcile().unwrap();
        assert_eq!(report.pending, vec![transaction]);
        assert_eq!(
            store.read_transaction(transaction).unwrap().reused,
            vec![published.to_owned()]
        );
        store.abort(transaction).unwrap();
        assert_eq!(fs::read(root.path().join(published)).unwrap(), b"original");
    }

    #[test]
    fn completion_is_durable_and_removes_known_scratch() {
        let (root, store) = setup();
        let transaction = TransactionId::new();
        let journal = PublicationJournal::new(
            transaction,
            "item",
            "one",
            None,
            Revision(0),
            Revision(1),
            vec![artifact(transaction, b"record")],
        )
        .unwrap();
        store.write_new(&journal).unwrap();
        let staged = root
            .path()
            .join(".staging")
            .join(transaction.to_string())
            .join("record.json");
        fs::create_dir_all(staged.parent().unwrap()).unwrap();
        fs::write(&staged, b"record").unwrap();
        let published = root
            .path()
            .join("collections/test/revisions")
            .join(transaction.to_string())
            .join("record.json");
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        fs::rename(staged, published).unwrap();
        store
            .advance(transaction, PublicationPhase::RevisionCommitted)
            .unwrap();
        store.finish(transaction).unwrap();
        assert!(store.inspect_and_reconcile().unwrap().completed.is_empty());
        assert!(
            !root
                .path()
                .join(".staging")
                .join(transaction.to_string())
                .exists()
        );
    }

    struct FailAt(PublicationFaultPoint);

    impl PublicationFaultInjector for FailAt {
        fn check(&self, point: PublicationFaultPoint) -> Result<()> {
            if point == self.0 {
                Err(Error::Unavailable(format!("injected fault at {point:?}")))
            } else {
                Ok(())
            }
        }
    }

    fn faulted_workflow(root: &Path, fault: &dyn PublicationFaultInjector) -> TransactionId {
        let store = PublicationJournalStore::new(root);
        let transaction = TransactionId::new();
        let payload = b"payload";
        let revision = b"revision";
        let artifacts = vec![
            JournalArtifact {
                kind: ArtifactKind::Payload,
                staged_path: format!(".staging/{transaction}/payload"),
                published_path: format!("collections/test/payloads/{transaction}"),
                sha256: Digest::sha256(payload).hex,
            },
            artifact(transaction, revision),
        ];
        let journal = PublicationJournal::new(
            transaction,
            "capture",
            "fixture",
            None,
            Revision(0),
            Revision(1),
            artifacts.clone(),
        )
        .unwrap();
        store.write_new(&journal).unwrap();
        if fault.check(PublicationFaultPoint::Prepared).is_err() {
            return transaction;
        }
        for (artifact, bytes) in artifacts
            .iter()
            .zip([payload.as_slice(), revision.as_slice()])
        {
            let path = root.join(&artifact.staged_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        store
            .advance(transaction, PublicationPhase::BytesStaged)
            .unwrap();
        if fault.check(PublicationFaultPoint::BytesStaged).is_err() {
            return transaction;
        }
        let payload_destination = root.join(&artifacts[0].published_path);
        fs::create_dir_all(payload_destination.parent().unwrap()).unwrap();
        fs::rename(root.join(&artifacts[0].staged_path), payload_destination).unwrap();
        store
            .advance(transaction, PublicationPhase::PayloadPublished)
            .unwrap();
        if fault
            .check(PublicationFaultPoint::PayloadPublished)
            .is_err()
        {
            return transaction;
        }
        let revision_destination = root.join(&artifacts[1].published_path);
        fs::create_dir_all(revision_destination.parent().unwrap()).unwrap();
        fs::rename(root.join(&artifacts[1].staged_path), revision_destination).unwrap();
        store
            .advance(transaction, PublicationPhase::RevisionCommitted)
            .unwrap();
        if fault
            .check(PublicationFaultPoint::RevisionCommitted)
            .is_err()
        {
            return transaction;
        }
        store
            .advance(transaction, PublicationPhase::ProjectionApplied)
            .unwrap();
        if fault
            .check(PublicationFaultPoint::ProjectionApplied)
            .is_err()
        {
            return transaction;
        }
        store
            .advance(transaction, PublicationPhase::Completed)
            .unwrap();
        let _ = fault.check(PublicationFaultPoint::Completed);
        transaction
    }

    #[test]
    fn controlled_fault_at_every_phase_leaves_classifiable_real_files() {
        let points = [
            PublicationFaultPoint::Prepared,
            PublicationFaultPoint::BytesStaged,
            PublicationFaultPoint::PayloadPublished,
            PublicationFaultPoint::RevisionCommitted,
            PublicationFaultPoint::ProjectionApplied,
            PublicationFaultPoint::Completed,
        ];
        for point in points {
            let root = tempfile::tempdir().unwrap();
            let store = PublicationJournalStore::new(root.path());
            store.initialize().unwrap();
            let transaction = faulted_workflow(root.path(), &FailAt(point));
            let report = store.inspect_and_reconcile().unwrap();
            match point {
                PublicationFaultPoint::Prepared
                | PublicationFaultPoint::BytesStaged
                | PublicationFaultPoint::PayloadPublished => {
                    assert_eq!(report.pending, vec![transaction]);
                }
                PublicationFaultPoint::RevisionCommitted
                | PublicationFaultPoint::ProjectionWriting
                | PublicationFaultPoint::ProjectionApplied => {
                    assert_eq!(report.committed, vec![transaction]);
                }
                PublicationFaultPoint::Completed => {
                    assert_eq!(report.completed, vec![transaction]);
                    assert!(
                        !root
                            .path()
                            .join(".transactions")
                            .join(format!("{transaction}.json"))
                            .exists()
                    );
                }
            }
        }
    }
}
