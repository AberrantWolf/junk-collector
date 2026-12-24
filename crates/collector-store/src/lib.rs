//! Portable immutable revisions plus local SQLite projections and private operational state.
mod acquisitions;
mod album_grouping;
mod archive_export;
mod archive_v3;
mod asset_purge;
mod auth;
mod backup;
mod digital_pipeline;
mod email_purchases;
pub use archive_export::{import_archive, validate_archive_export};
pub use backup::read_backup_history;
mod browse;
mod bulk_intake;
mod bulk_library;
mod collection_lists;
mod collection_management;
mod commands;
mod derivative_migration;
mod derivatives;
pub use derivative_migration::{
    DerivativeImportOutcome, DerivativeMigrationReport, LegacyDerivativeEntry,
};
mod faults;
mod files;
mod group_publication;
mod index_checkpoint;
mod item_lifecycle;
mod item_purge;
mod jobs;
mod library;
mod library_care;
mod library_settings;
mod migration;
mod migration_v3;
mod music_credits;
mod music_search;
pub use backup::{restore_backup, validate_backup};
mod snapshot_compaction;
pub use snapshot_compaction::{SnapshotDuplicate, SnapshotDuplicatePlan};
mod inbox_cleanup;
mod pending_deletes;
mod processing;
mod provisional_imports;
mod publication;
mod read_pool;
mod storage_guard;
mod work_history;
mod write_admission;
pub(crate) use chrono::Utc;
pub(crate) use collector_app::{
    AccessPort, AccountView, AdministrationPort, AssetState, AuthenticatedPrincipal,
    AuthenticationPort, Catalog, CollectionTypeAuthorityFact, CollectionTypePendingReference,
    CollectionTypePort, CollectionTypeSnapshot, ContentPort, CreateAssetCommand, CredentialKind,
    EnrollmentPort, EnrollmentStart, EnrollmentView, FrozenJobInput, GrantView, IdempotencyPort,
    ImportPort, JobClaim, JobPort, JobRecord, JobSpec, MediaResource, MetadataAuthorityRecord,
    NativeCredentialIssue, NativeDeviceView, ReceiptDecision, SessionView, StoredPasskey,
};
pub use collector_app::{Upload, UploadFile};
pub(crate) use collector_core::*;
pub(crate) use fs2::FileExt;
pub use publication::{
    NoPublicationFault, PublicationFaultInjector, PublicationFaultPoint, RecoveryReport,
};
pub(crate) use rusqlite::{Connection, OptionalExtension, params};
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard},
};
pub use storage_guard::{ArchiveMount, validate_remote_archive_target};

pub(crate) const PRIVATE_SCHEMA: u32 = 25;

pub(crate) fn storage(e: impl std::fmt::Display) -> Error {
    let message = e.to_string();
    if message.contains(collection_management::DELETED_COLLECTION) {
        return Error::Invalid(
            "This collection was deleted, so nothing more can be added to it.".into(),
        );
    }
    if message.contains(collection_management::MISSING_COLLECTION) {
        return Error::NotFound;
    }
    Error::Storage(message)
}

mod ports;
mod projection;
mod schema;
mod store_core;
mod sync;

pub(crate) use projection::*;
pub(crate) use schema::*;
pub(crate) use sync::*;

#[derive(Clone)]
pub struct Store {
    pub(crate) archive: PathBuf,
    pub(crate) archive_guard: Arc<storage_guard::ArchiveGuard>,
    pub(crate) state: PathBuf,
    // Drop the readers before the final writer so SQLite can close the WAL.
    pub(crate) readers: Arc<read_pool::ReadPool>,
    pub(crate) db: Arc<Mutex<Connection>>,
    pub(crate) writer: Arc<Mutex<()>>,
    pub(crate) uploads: Arc<Mutex<()>>,
    pub(crate) job_publication_gate: Arc<Mutex<()>>,
    pub(crate) job_dispatch: Arc<Mutex<collector_app::JobDispatchPolicy>>,
    pub(crate) recovery_report: RecoveryReport,
    pub(crate) catalog_reused: bool,
    pub(crate) receipt: Option<collector_app::CommandReceipt>,
    pub(crate) command_result: Option<serde_json::Value>,
    pub(crate) publication_fault: std::sync::Arc<dyn PublicationFaultInjector>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) _archive_lock: Arc<ProcessLock>,
    pub(crate) _private_lock: Arc<ProcessLock>,
}

// Release ownership explicitly when the last Store clone drops. Closing alone
// can leave flock held by a duplicate descriptor (including a concurrent fork).

pub trait Clock: Send + Sync {
    fn now(&self) -> chrono::DateTime<Utc>;
    fn monotonic_millis(&self) -> u64;
}

pub struct SystemClock {
    started: std::time::Instant,
}

impl Store {
    pub fn state_dir(&self) -> &Path {
        &self.state
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started: std::time::Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> chrono::DateTime<Utc> {
        Utc::now()
    }

    fn monotonic_millis(&self) -> u64 {
        self.started
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Manifest {
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entity_type: Option<String>,
    item_id: ItemId,
    collection_id: CollectionId,
    revision: Revision,
    record_sha256: String,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct RevisionRecord {
    item: Item,
    evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy: Option<LegacyRevisionLocator>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct LegacyRevisionLocator {
    relative_path: String,
    record_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CollectionCreateRecovery {
    pub(crate) collection: Collection,
    pub(crate) owner_user_id: UserId,
    pub(crate) relative_path: String,
}
