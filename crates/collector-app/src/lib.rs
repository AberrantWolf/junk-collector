//! Shared use cases. Every adapter and frontend crosses this authorization boundary.
mod email_purchases;
pub use email_purchases::*;
mod disc_audio;
mod local_playback;
pub use disc_audio::game_audio_search_projection;
mod acoustid_submission;
mod digital_matching;
pub use acoustid_submission::*;
mod digital_pipeline;
pub use digital_matching::*;
pub use digital_pipeline::DigitalMatchingProgress;
mod disc_numbering;
pub mod review_states;
pub use collector_modules::games::extension_system;
pub use collector_modules::music::MusicImportAnalysisOutput;
pub use collector_modules::music::files::FileTrackManifest;
pub use disc_numbering::{DiscSource, disc_sources, discs_unnumbered};
mod file_music;
mod music_export;
mod music_stream;
mod video_playback;
pub use file_music::{
    UpdateDigitalPurchase, file_music_search_projection, import_preservation_format,
};
pub use music_stream::*;
pub use video_playback::*;
mod documents;
pub use documents::*;
mod backup_reminder;
pub use backup_reminder::*;
mod backup;
pub use backup::*;
mod archive_export;
pub use archive_export::*;
mod game_identification;
pub use game_identification::*;
mod acquisitions;
pub use acquisitions::*;
mod music_search;
pub use music_search::*;
mod collection_lists;
pub use collection_lists::*;
mod account_access;
pub use account_access::*;
mod collection_management;
pub use collection_management::*;
mod bulk_library;
pub use bulk_library::*;
mod bulk_intake;
pub use bulk_intake::*;
mod album_grouping;
pub use album_grouping::*;
mod automatic_album_grouping;
pub use automatic_album_grouping::AutomaticAlbumGroupCandidate;
mod album_preparation;
pub use album_preparation::*;
mod collection_types;
pub use collection_types::*;
mod derivatives;
mod remote_media;
pub use derivatives::*;
mod guided_ingest;
mod inbox_cleanup;
pub use guided_ingest::{is_inbox_cleanup_directory, is_intake_housekeeping};
pub use inbox_cleanup::*;
mod item_lifecycle;
pub use item_lifecycle::{
    ItemPurgeResult, PurgeItemFiles, UnfinishedPurge, prepare_clean_reimport,
};
mod cd_checks;
pub use cd_checks::*;
mod library_settings;
pub use library_settings::*;
mod library;
mod library_care;
mod saved_formats;
pub use library::*;
pub use saved_formats::*;
mod metadata_resolution;
pub use library_care::*;
pub use metadata_resolution::*;
mod metadata;
pub use metadata::*;
mod work_history;
pub use work_history::*;
mod scans;
pub use scans::*;
mod processing;
mod processing_cancellation;
use processing_cancellation::ProcessingCancellation;
pub mod security;

use chrono::{DateTime, Utc};
use collector_core::*;
pub use collector_modules::video::{
    DvdChapter, DvdInspection, DvdReadMap, DvdSource, DvdTitle, DvdTrack, dvd_source,
    reader_members,
};
use collector_modules::{
    CapabilityId, CatalogSnapshotInput, DomainEdit, JobSubmission, ModuleDescriptor, ModuleError,
    ModuleHost, ModulePresentation, ModuleResult, OperationEntity, OperationRequest, PackageAccess,
    Registry, RepresentationReader,
};
pub use processing::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::io::{Read, Seek};
use std::sync::Arc;

/// Module-owned descriptive fields used by the rebuildable browse projection.
/// Unknown schemas keep their generic, authorized browsing behavior.
pub fn browse_sort_fields(item: &Item) -> (String, String) {
    match (item.domain.module.0.as_str(), item.domain.schema_version) {
        ("org.junk.music", 1) => (
            item.domain
                .payload
                .parse::<collector_modules::music::MusicItemData>()
                .ok()
                .and_then(|v| v.artist)
                .unwrap_or_default(),
            String::new(),
        ),
        ("org.junk.games", 1) => (
            String::new(),
            item.domain
                .payload
                .parse::<collector_modules::games::GameItemData>()
                .ok()
                .and_then(|v| v.platform)
                .unwrap_or_default(),
        ),
        _ => (String::new(), String::new()),
    }
}

/// Combined storage port. Application services prefer the narrower ports below.
pub trait Catalog: Send + Sync {
    fn collections(&self, user: UserId) -> Result<Vec<Collection>>;
    fn collections_page(
        &self,
        user: UserId,
        search: &str,
        cursor: Option<CollectionId>,
        limit: u16,
        min_role: Option<u8>,
        module: Option<&str>,
    ) -> Result<Page<Collection>>;
    fn collection(&self, id: CollectionId) -> Result<Collection>;
    fn create_collection(&self, user: UserId, collection: Collection) -> Result<Collection>;
    fn role(&self, user: UserId, collection: CollectionId) -> Result<Role>;
    fn grant(&self, collection: CollectionId, user: UserId, role: Role) -> Result<()>;
    fn browse(&self, user: UserId, query: BrowseQuery) -> Result<Page<Item>>;
    fn music_search(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicSearchQuery,
    ) -> Result<Page<MusicSearchRecord>>;
    fn item(&self, id: ItemId) -> Result<Item>;
    /// A permanent deletion of this entry that is past deleting its rows.
    fn unfinished_purge(&self, id: ItemId) -> Result<Option<UnfinishedPurge>>;
    fn save(&self, item: Item, expected: Revision) -> Result<Item>;
    fn set_item_removed(&self, id: ItemId, expected: Revision, removed: bool) -> Result<Item>;
    /// Permanently delete a removed entry and the data it owns, recording
    /// `requester` with the deletion. Refuses entries that were part of a
    /// combined album.
    fn purge_removed_item(
        &self,
        id: ItemId,
        expected: Revision,
        requester: UserId,
    ) -> Result<ItemPurgeResult>;
    /// Permanently delete chosen originals of an entry that stays, and with
    /// `remove_copies` the copy records they alone came from.
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
    ) -> Result<ItemPurgeResult>;
    /// Entries with a saved permanent deletion that isn't settled yet.
    fn unfinished_entry_deletions(&self) -> Result<Vec<ItemId>>;
    /// Settle one saved permanent deletion as startup would; returns whether
    /// it is settled.
    fn finish_entry_deletion(&self, id: ItemId) -> Result<bool>;
    /// Compare the complete hydrated item and authority revision under the writer lock.
    fn retire_item_if_unchanged(
        &self,
        item: Item,
        authority_revision: Option<Revision>,
    ) -> Result<()>;
    fn work(&self, id: WorkId) -> Result<Work>;
    fn save_work(&self, work: Work, expected: Revision) -> Result<Work>;
    fn edition(&self, id: EditionId) -> Result<Edition>;
    fn save_edition(&self, edition: Edition, expected: Revision) -> Result<Edition>;
    fn capture(&self, id: CaptureId) -> Result<Capture>;
    fn captures_page(
        &self,
        _collection: CollectionId,
        _after: Option<CaptureId>,
        _limit: u16,
        _include_removed_entries: bool,
    ) -> Result<Page<Capture>> {
        Err(Error::Unavailable("Capture listing is unavailable".into()))
    }

    fn save_capture(&self, capture: Capture, expected: Revision) -> Result<Capture>;
    fn evidence(&self, item: ItemId) -> Result<Vec<Evidence>>;
}

/// Reads without authorization; callers apply role policy.
pub trait CollectionReadPort: Send + Sync {
    fn collections(&self, user: UserId) -> Result<Vec<Collection>>;
    fn collections_page(
        &self,
        user: UserId,
        search: &str,
        cursor: Option<CollectionId>,
        limit: u16,
        min_role: Option<u8>,
        module: Option<&str>,
    ) -> Result<Page<Collection>>;
    fn collection(&self, id: CollectionId) -> Result<Collection>;
    fn role(&self, user: UserId, collection: CollectionId) -> Result<Role>;
    fn browse(&self, user: UserId, query: BrowseQuery) -> Result<Page<Item>>;
    fn music_search(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicSearchQuery,
    ) -> Result<Page<MusicSearchRecord>>;
    fn item(&self, id: ItemId) -> Result<Item>;
    /// A permanent deletion of this entry that is past deleting its rows.
    fn unfinished_purge(&self, id: ItemId) -> Result<Option<UnfinishedPurge>>;
    fn work(&self, id: WorkId) -> Result<Work>;
    fn edition(&self, id: EditionId) -> Result<Edition>;
    fn capture(&self, id: CaptureId) -> Result<Capture>;
    fn captures_page(
        &self,
        _collection: CollectionId,
        _after: Option<CaptureId>,
        _limit: u16,
        _include_removed_entries: bool,
    ) -> Result<Page<Capture>> {
        Err(Error::Unavailable("Capture listing is unavailable".into()))
    }

    fn evidence(&self, item: ItemId) -> Result<Vec<Evidence>>;
}

impl<T: Catalog + ?Sized> CollectionReadPort for T {
    fn collections(&self, user: UserId) -> Result<Vec<Collection>> {
        Catalog::collections(self, user)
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
        Catalog::collections_page(self, user, search, cursor, limit, min_role, module)
    }
    fn collection(&self, id: CollectionId) -> Result<Collection> {
        Catalog::collection(self, id)
    }
    fn role(&self, user: UserId, collection: CollectionId) -> Result<Role> {
        Catalog::role(self, user, collection)
    }
    fn browse(&self, user: UserId, query: BrowseQuery) -> Result<Page<Item>> {
        Catalog::browse(self, user, query)
    }
    fn music_search(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicSearchQuery,
    ) -> Result<Page<MusicSearchRecord>> {
        Catalog::music_search(self, collection, user, query)
    }
    fn item(&self, id: ItemId) -> Result<Item> {
        Catalog::item(self, id)
    }
    fn unfinished_purge(&self, id: ItemId) -> Result<Option<UnfinishedPurge>> {
        Catalog::unfinished_purge(self, id)
    }
    fn work(&self, id: WorkId) -> Result<Work> {
        Catalog::work(self, id)
    }
    fn edition(&self, id: EditionId) -> Result<Edition> {
        Catalog::edition(self, id)
    }
    fn capture(&self, id: CaptureId) -> Result<Capture> {
        Catalog::capture(self, id)
    }
    fn captures_page(
        &self,
        collection: CollectionId,
        after: Option<CaptureId>,
        limit: u16,
        include_removed_entries: bool,
    ) -> Result<Page<Capture>> {
        Catalog::captures_page(self, collection, after, limit, include_removed_entries)
    }

    fn evidence(&self, item: ItemId) -> Result<Vec<Evidence>> {
        Catalog::evidence(self, item)
    }
}

pub trait CollectionWritePort: Send + Sync {
    fn create_collection(&self, user: UserId, collection: Collection) -> Result<Collection>;
    fn save(&self, item: Item, expected: Revision) -> Result<Item>;
    fn set_item_removed(&self, id: ItemId, expected: Revision, removed: bool) -> Result<Item>;
    /// Permanently delete a removed entry and the data it owns, recording
    /// `requester` with the deletion. Refuses entries that were part of a
    /// combined album.
    fn purge_removed_item(
        &self,
        id: ItemId,
        expected: Revision,
        requester: UserId,
    ) -> Result<ItemPurgeResult>;
    /// Permanently delete chosen originals of an entry that stays, and with
    /// `remove_copies` the copy records they alone came from.
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
    ) -> Result<ItemPurgeResult>;
    /// Entries with a saved permanent deletion that isn't settled yet.
    fn unfinished_entry_deletions(&self) -> Result<Vec<ItemId>>;
    /// Settle one saved permanent deletion as startup would; returns whether
    /// it is settled.
    fn finish_entry_deletion(&self, id: ItemId) -> Result<bool>;
    /// Compare the complete hydrated item and authority revision under the writer lock.
    fn retire_item_if_unchanged(
        &self,
        item: Item,
        authority_revision: Option<Revision>,
    ) -> Result<()>;
    fn save_work(&self, work: Work, expected: Revision) -> Result<Work>;
    fn save_edition(&self, edition: Edition, expected: Revision) -> Result<Edition>;
    fn save_capture(&self, capture: Capture, expected: Revision) -> Result<Capture>;
}

pub trait AccessPort: Send + Sync {
    fn grant_for_user(&self, collection: CollectionId, user: UserId) -> Result<Option<GrantView>>;
    fn grants(
        &self,
        collection: CollectionId,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<GrantView>>;
    /// Give, change or remove (`None`) `user`'s role in `collection`, as
    /// `by`. The change is recorded in the security audit log in the same
    /// transaction; a refused change records nothing.
    fn set_grant(
        &self,
        by: UserId,
        collection: CollectionId,
        user: UserId,
        expected: Revision,
        role: Option<Role>,
    ) -> Result<Option<GrantView>>;
    /// Every role `user` holds, in any collection.
    fn account_grants(&self, user: UserId) -> Result<Vec<AccountGrant>>;
    /// Apply [`Self::set_grant`] for each change in one transaction: every
    /// change is made, or none is. Each change is recorded in the security
    /// audit log as made by the administrator `by`, in the same transaction.
    fn set_account_grants(
        &self,
        by: UserId,
        user: UserId,
        changes: &[AccountAccessChange],
    ) -> Result<()>;
}

pub trait MediaReader: Read + Seek + Send {}
impl<T: Read + Seek + Send> MediaReader for T {}

pub struct MediaResource {
    pub visibility: Visibility,
    pub reader: Box<dyn MediaReader>,
    pub length: u64,
    pub media_type: String,
    pub digest: Digest,
    pub download_name: String,
}

impl MediaResource {
    /// Consume an already-authorized representation as an opaque audio source.
    /// Archive paths remain confined to the storage adapter.
    pub fn into_audio_source(self) -> junk_libs_audio::ByteSource {
        let extension = self
            .download_name
            .rsplit_once('.')
            .map(|(_, extension)| extension);
        junk_libs_audio::ByteSource::new(
            self.reader,
            junk_libs_audio::MediaHint::new(Some(self.length), extension, Some(&self.media_type)),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AssetState {
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub asset: Asset,
    pub deleted: bool,
    pub updated_at: DateTime<Utc>,
}

/// An attachment hidden with the older archive action, and the space
/// deleting it now would free.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct HiddenAttachment {
    pub asset: PresentedAsset,
    /// Measured the same way the delete measures what it frees; files
    /// another record still uses are not counted.
    pub frees_bytes: u64,
}

/// What deleting an attachment did.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AssetPurgeResult {
    /// Disk space given back by removing the attachment's stored files.
    pub freed_bytes: u64,
    /// The attachment is deleted, but some of its files couldn't be removed
    /// yet. Asking again, saving anything under the same id, or the next
    /// start finishes it.
    pub cleanup_pending: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedAsset {
    pub id: AssetId,
    pub revision: Revision,
    pub subject: AssetSubject,
    pub kind: AssetKind,
    pub media_type: String,
    pub alt_text: String,
    pub updated_at: DateTime<Utc>,
    pub archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Visibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<StoredFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<StoredFile>,
}

impl PresentedAsset {
    fn from_state(state: AssetState, role: Role) -> Self {
        let private = role != Role::Viewer;
        Self {
            id: state.asset.id,
            revision: state.revision,
            subject: state.asset.subject,
            kind: state.asset.kind,
            media_type: state.asset.media_type,
            alt_text: state.asset.alt_text,
            updated_at: state.updated_at,
            archived: state.deleted,
            visibility: private.then_some(state.asset.visibility),
            original: private.then_some(state.asset.file),
            thumbnail: private.then_some(state.asset.thumbnail).flatten(),
        }
    }
}

/// Persistence for effects already authorized by application policy.
#[derive(Clone, Copy, Debug)]
pub enum AssetWriteContext {
    /// A direct, authorized upload, unrelated to a background workflow.
    Manual,
    Item(ItemEffectContext),
}

#[derive(Clone, Copy, Debug)]
pub struct ItemEffectContext {
    pub item_id: ItemId,
    pub generation: u64,
    pub source: ItemEffectSource,
}

#[derive(Clone, Copy, Debug)]
pub enum ItemEffectSource {
    Command,
    Snapshot(SnapshotId),
    GuidedImport(ImportId),
    Job { id: JobId, claim: TransactionId },
}

pub trait ContentPort: Send + Sync {
    fn save_mail_connection(
        &self,
        _connection: &MailConnection,
        _rescan: bool,
    ) -> Result<MailConnection> {
        Err(Error::Unavailable("Email receipts are unavailable".into()))
    }
    fn reopen_purchase_suggestion(
        &self,
        _suggestion: &PurchaseSuggestion,
        _item: Item,
        _expected: Revision,
    ) -> Result<Item> {
        Err(Error::Unavailable("Email receipts are unavailable".into()))
    }
    fn restore_purchase_suggestion(&self, _suggestion: &PurchaseSuggestion) -> Result<()> {
        Err(Error::Unavailable("Email receipts are unavailable".into()))
    }
    fn dismiss_purchase_suggestion(&self, _suggestion: &PurchaseSuggestion) -> Result<()> {
        Err(Error::Unavailable("Email receipts are unavailable".into()))
    }
    fn accept_purchase_suggestion(
        &self,
        _suggestion: &PurchaseSuggestion,
        _item: Item,
        _expected: Revision,
    ) -> Result<Item> {
        Err(Error::Unavailable("Email receipts are unavailable".into()))
    }

    fn remote_media_file(
        &self,
        target: &collector_api_types::PlaybackTarget,
    ) -> Result<collector_api_types::MediaFile>;
    fn activity(&self, user: UserId, item: ItemId) -> Result<serde_json::Value>;
    fn save_activity(&self, user: UserId, item: ItemId, value: serde_json::Value) -> Result<()>;
    fn representation(
        &self,
        item: ItemId,
        representation: RepresentationId,
        index: usize,
    ) -> Result<MediaResource>;
    fn asset_resource(
        &self,
        asset: AssetId,
        thumbnail: bool,
        revision: Revision,
    ) -> Result<MediaResource>;
    fn asset_state(&self, asset: AssetId) -> Result<AssetState>;
    fn asset_states_for_item(&self, item: ItemId) -> Result<Vec<AssetState>>;
    fn archived_item_cover_revisions(
        &self,
        item: ItemId,
        limit: u16,
    ) -> Result<Vec<(AssetId, Revision)>>;
    fn asset_subject_collection(&self, subject: AssetSubject) -> Result<CollectionId>;
    fn asset_subject_item(&self, subject: AssetSubject) -> Result<Option<ItemId>>;
    fn create_asset(
        &self,
        asset: AssetId,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: AssetWriteContext,
    ) -> Result<AssetState>;
    /// Atomically create or reuse matching item-owned provider artwork. Only an
    /// explicitly authorized selection may restore the exact archived revision.
    fn materialize_provider_artwork(
        &self,
        asset: AssetId,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: ItemEffectContext,
        restore_archived: Option<Revision>,
    ) -> Result<AssetState>;
    fn update_asset(
        &self,
        asset: AssetId,
        expected: Revision,
        visibility: Visibility,
        alt_text: String,
    ) -> Result<AssetState>;
    fn tombstone_asset(&self, asset: AssetId, expected: Revision) -> Result<AssetState>;
    /// Delete one attachment of `collection` for good, with its stored files
    /// unless another record still names them; returns the bytes freed.
    /// Asking again after it is done returns the same answer.
    fn purge_asset(
        &self,
        _collection: CollectionId,
        _asset: AssetId,
        _expected: Revision,
    ) -> Result<AssetPurgeResult> {
        Err(Error::Unavailable(
            "Deleting attachments is unavailable".into(),
        ))
    }
    /// The bytes [`ContentPort::purge_asset`] would free now, from file sizes
    /// alone.
    fn asset_purge_bytes(&self, _asset: AssetId) -> Result<u64> {
        Err(Error::Unavailable(
            "Deleting attachments is unavailable".into(),
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Visibility>,
    pub name: String,
    pub bytes: ByteLength,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Upload {
    pub id: JobId,
    pub user_id: UserId,
    pub item_id: ItemId,
    pub expected_revision: Revision,
    pub representation_id: RepresentationId,
    pub capture_id: CaptureId,
    pub files: Vec<UploadFile>,
    pub offsets: Vec<u64>,
    pub state: JobState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportPhase {
    Staging,
    Analyzing,
    AwaitingReview,
    Publishing,
    Published,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportSourceKind {
    Browser,
    Inbox,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSourceSummary {
    pub kind: ImportSourceKind,
    pub label: Option<String>,
    pub package_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportDeclaredFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_selected: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_disc_position: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_display_position: Option<u16>,
    #[serde(default, skip_serializing_if = "Visibility::is_shared")]
    pub visibility: Visibility,
    pub name: String,
    pub bytes: ByteLength,
    pub received_bytes: ByteLength,
    pub digest: Option<Digest>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportCandidate {
    pub key: String,
    pub module: ModuleId,
    pub label: String,
    #[schema(value_type = serde_json::Value)]
    pub observation: RawJson,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "identity", rename_all = "snake_case")]
pub enum ImportIdentityDecision {
    Candidate { key: String },
    Unidentified,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportReviewDecision {
    pub identity: ImportIdentityDecision,
    pub association: CaptureAssociation,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewImportCommand {
    pub expected_revision: u64,
    pub identity: ImportIdentityDecision,
    pub association: CaptureAssociation,
    pub expected_item_revision: Option<Revision>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CreateImportCommand {
    pub collection_id: CollectionId,
    pub source: ImportSourceSummary,
    pub files: Vec<UploadFile>,
    pub association: CaptureAssociation,
    pub expected_item_revision: Option<Revision>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ImportView {
    pub id: ImportId,
    pub revision: u64,
    pub collection_id: CollectionId,
    pub source: ImportSourceSummary,
    pub files: Vec<ImportDeclaredFile>,
    pub capture_id: CaptureId,
    pub representation_id: RepresentationId,
    pub association: CaptureAssociation,
    pub expected_item_revision: Option<Revision>,
    pub candidates: Vec<ImportCandidate>,
    pub limitations: Vec<String>,
    pub review: Option<ImportReviewDecision>,
    pub analysis_job_id: Option<JobId>,
    pub phase: ImportPhase,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportRecord {
    pub user_id: UserId,
    pub view: ImportView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IngestEnrichmentPolicy {
    Automatic,
    None,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IngestAnalysisPolicy {
    #[default]
    Automatic,
    PreserveOnly,
}

pub use collector_modules::games::GameIdentification;
pub use collector_modules::{IngestAnchorChoice, IngestBlocker, IngestBlockerKind};

/// Which imports a listing returns. Imports are listed oldest first, except
/// `Added` and `InboxFiles`, which list the newest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IngestListStatus {
    /// Still saving originals, identifying or preparing audio.
    Active,
    /// A failed step, a failed lookup or preparation, or waiting for a choice.
    Attention,
    /// Finished cleanly and attached to an entry.
    Added,
    /// From a server folder, saved and settled, whose files are still in
    /// that folder: no removal finished or is under way. A removal that
    /// failed or was cancelled is listed again, since asking again resumes it.
    InboxFiles,
}

/// Filters for listing guided imports. Each is optional.
#[derive(Clone, Debug, Default)]
pub struct IngestListFilter {
    pub collection: Option<CollectionId>,
    pub status: Option<IngestListStatus>,
    /// Only packages from this batch import.
    pub intake: Option<JobId>,
    /// With `Attention`: words in the folder name, as Review's Needs you
    /// search matches them.
    pub search: String,
    /// With `Attention`: only imports carrying this Review reason. A reason
    /// an import can never carry lists none.
    pub reason: Option<MetadataReviewReason>,
    /// With `Attention`: only imports into collections of this type.
    pub module: Option<ModuleId>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestPlanPackage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_tracks: Option<Vec<collector_modules::music::files::MusicImportTrack>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_layout: Option<collector_modules::music::files::MusicImportLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    // Retained private intake plans may predate this presentation capability.
    #[serde(default)]
    pub music_actions_available: bool,
    pub position: u16,
    pub source: ImportSourceSummary,
    pub files: Vec<UploadFile>,
    pub default_title: String,
    pub anchors: Vec<IngestAnchorChoice>,
    pub blockers: Vec<IngestBlocker>,
    pub analysis_available: bool,
    pub metadata_available: bool,
    pub artwork_available: bool,
    pub preparation_available: bool,
    pub preparation_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscoverIngestCommand {
    pub collection_id: CollectionId,
    /// Selected browser directory, excluded only while determining package boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    pub files: Vec<UploadFile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanIngestCommand {
    pub collection_id: CollectionId,
    pub packages: Vec<IngestPackageSelection>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IngestPackageSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_tracks: Option<Vec<collector_modules::music::files::MusicImportTrack>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    pub source: ImportSourceSummary,
    pub files: Vec<UploadFile>,
    #[serde(default)]
    pub anchor_file_index: Option<usize>,
}

/// Packages found in one inbox entry, and the files that belong to none.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DiscoveredIngestPlan {
    pub plan: Option<IngestPlan>,
    pub unassigned_files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestPlan {
    pub collection_id: CollectionId,
    pub token: String,
    pub packages: Vec<IngestPlanPackage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opus_import: Option<OpusImportDefault>,
    /// Why no folder can get a FLAC copy on this server (no FLAC encoder).
    /// Said once for the whole import, and only worth showing when someone
    /// asks for FLAC; rows then carry no FLAC warning of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flac_unavailable: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartIngestCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    #[serde(default)]
    pub clean_reimport: Option<CleanReimportOptions>,
    pub plan: IngestPlan,
    #[serde(default)]
    pub analysis: IngestAnalysisPolicy,
    pub enrichment: IngestEnrichmentPolicy,
    #[serde(default)]
    pub prepare_music: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_preparation: Option<ImportAudioPreparation>,
    #[serde(default)]
    pub destination: Option<IngestDestination>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanReimportOptions {
    pub replace_captures: Vec<CaptureId>,
    pub retained_representation: Option<RepresentationId>,
    pub reset_metadata: bool,
    pub reset_artwork: bool,
    pub expected_metadata_revision: Revision,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IngestDestination {
    pub item_id: ItemId,
    pub expected_revision: Revision,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuidedBulkContext {
    pub intake_id: JobId,
    #[serde(default)]
    pub copy_id: Option<SpecimenId>,
    pub copy_label: String,
    #[serde(default)]
    pub manual_title: Option<String>,
    /// Where this folder was listed among its album group's folders, so
    /// discs can be numbered in the order the person saw them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_order: Option<u32>,
    /// The one-time check for an importer-suggested title saved as typed
    /// is done for this entry, so a title typed later is never touched.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_release_checked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GuidedIngestIntent {
    #[serde(default)]
    pub cd_check_settings: Option<CdLibrarySettings>,
    #[serde(default)]
    pub cd_check_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    #[serde(default)]
    pub bulk_context: Option<GuidedBulkContext>,
    pub clean_reimport: Option<CleanReimportOptions>,
    pub import_id: ImportId,
    pub user_id: UserId,
    pub plan_token: String,
    pub target_item_id: ItemId,
    pub created_item: bool,
    pub default_title: String,
    pub anchor_file_index: Option<usize>,
    pub analysis: IngestAnalysisPolicy,
    pub enrichment: IngestEnrichmentPolicy,
    pub enrichment_error: Option<String>,
    pub prepare_music: bool,
    #[serde(default)]
    pub opus_bitrate_kbps: Option<u16>,
    pub preparation_batch_id: Option<JobId>,
    pub preparation_error: Option<String>,
    pub settled: bool,
    pub cancelled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AcceptedIngest {
    pub imports: Vec<IngestSummary>,
    pub rejected: Vec<IngestRejectedPackage>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestRejectedPackage {
    pub position: u16,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IngestStepState {
    Pending,
    Active,
    NeedsInput,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestStepView {
    pub step: String,
    pub state: IngestStepState,
    pub job_id: Option<JobId>,
    pub attempt: Option<u32>,
    pub message: Option<String>,
    pub retryable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestAttemptView {
    pub job_id: JobId,
    pub step: String,
    pub attempt: u32,
    pub state: JobState,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestPermissions {
    pub can_clean_inbox: bool,
    pub can_resume_upload: bool,
    pub can_cancel: bool,
    pub can_discard: bool,
    pub can_correct_association: bool,
}

/// Current execution only; workflow outcome and preservation are independent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IngestWorkState {
    Running,
    Queued,
    Waiting,
    Cancelling,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestWork {
    pub shared: bool,
    pub state: IngestWorkState,
    pub kind: String,
    pub phase: String,
    pub jobs: u32,
}

/// Mechanism projection, grouped without reading payloads or frozen media inputs.
pub struct IngestWorkRecord {
    pub shared: bool,
    pub state: JobState,
    pub kind: String,
    pub phase: String,
    pub jobs: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestSummary {
    // Older completed admission receipts have no transient execution projection.
    #[serde(default)]
    #[schema(required = true)]
    pub work: Vec<IngestWork>,
    pub import_id: ImportId,
    pub collection_id: CollectionId,
    pub package_name: String,
    /// Where the files come from: a browser upload or a server folder. The
    /// copying step is named by it ("Uploading files" or copying from the
    /// server folder).
    pub source: ImportSourceKind,
    /// A browser upload that stopped: still receiving files, and nothing
    /// arrived for it (or another folder of its batch) for a while. False
    /// while the upload is still arriving. Activity's status and Review's
    /// lists read the same rule. Resuming is allowed either way
    /// (`permissions.can_resume_upload`).
    pub upload_stopped: bool,
    pub file_count: u32,
    pub total_bytes: ByteLength,
    pub target_item_id: Option<ItemId>,
    pub capture_id: CaptureId,
    pub capture_revision: Option<Revision>,
    pub phase: ImportPhase,
    pub outcome: IngestStepState,
    pub enrichment: IngestEnrichmentPolicy,
    pub prepare_music: bool,
    pub preparation_profile: Option<ConversionProfile>,
    /// How the extra format asked for this import went: `succeeded` only once
    /// it was made, `failed` when it could not be, `active` while it is still
    /// to come, `cancelled` with the import, `skipped` when none can be made
    /// for these files (`preparation_note` says why). None when none was
    /// asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation: Option<IngestStepState>,
    /// Why no extra format was made, in plain words, when that is not a
    /// failure: the import kept its original files only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation_note: Option<String>,
    pub updated_at: DateTime<Utc>,
    pub permissions: IngestPermissions,
    /// For an import that needs the user and never became an entry: its
    /// reasons, in the same words as reasons on entries. Empty otherwise
    /// (an entry's import is a reason on the entry).
    #[serde(default)]
    pub reasons: Vec<crate::ReviewReasonView>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestDetail {
    pub inbox_cleanup: Option<InboxCleanupView>,
    pub summary: IngestSummary,
    pub import: ImportView,
    pub steps: Vec<IngestStepView>,
    pub attempts: Vec<IngestAttemptView>,
    pub cleanup: Option<IngestDiscardResult>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestDiscardResult {
    pub import_id: ImportId,
    pub reclaimed_bytes: ByteLength,
    pub pending_bytes: ByteLength,
    pub cleanup_pending: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectIngestAssociationCommand {
    pub expected_capture_revision: Revision,
    pub association: CaptureAssociation,
    pub expected_item_revision: Option<Revision>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RetryIngestCommand {
    pub job_id: Option<JobId>,
}

/// For each capture: the import it came from, its folder name and its
/// listing order in an album group.
/// How an entry is identified, from what its metadata shows. Imports leave
/// the stored identity unidentified and name the entry through its metadata,
/// so a game the catalog recognized would otherwise read "Unidentified".
pub fn presented_identity(
    stored: IdentityState,
    display: &ResolvedMetadataDisplay,
) -> IdentityState {
    if stored != IdentityState::Unidentified || display.candidate.is_none() {
        return stored;
    }
    match display.resolution {
        collector_core::MetadataResolutionKind::Selected => IdentityState::Selected,
        // Matched without anyone choosing it.
        _ => IdentityState::Tentative,
    }
}

pub type ImportOrigins = std::collections::BTreeMap<CaptureId, (ImportId, String, Option<u32>)>;

pub trait ProvisionalImportPort: Send + Sync {
    /// Derived activity for an authorized album, excluding cancelled, settled or
    /// terminally blocked imports.
    fn item_has_active_ingest(&self, item: ItemId) -> Result<bool>;
    fn items_with_active_ingest(&self, items: &[ItemId]) -> Result<Vec<ItemId>>;
    /// Entries a batch import created with a title its album group gave,
    /// not yet checked for a released suggestion: (user, batch, entry,
    /// title), one per entry.
    fn album_group_titles(&self) -> Result<Vec<(UserId, JobId, ItemId, String)>>;
    /// Record that the entry's suggested-title check is done, so it is
    /// never repeated.
    fn mark_album_group_title_checked(&self, intake: JobId, item: ItemId) -> Result<()>;
    /// The import, folder name and album listing order each of these
    /// captures came from, when known.
    fn import_names_for_captures(&self, captures: &[CaptureId]) -> Result<ImportOrigins>;
    /// Where each of these captures' files came from (a server folder, an
    /// upload, or the saved originals of an earlier import), when an import
    /// recorded it.
    fn import_sources_for_captures(
        &self,
        captures: &[CaptureId],
    ) -> Result<std::collections::BTreeMap<CaptureId, CaptureSource>>;
    /// Those of these captures whose import is still being published into
    /// an entry now at `item_revision`: their files are saved, but the entry
    /// has not yet taken them in. A publication that failed or stopped hides
    /// nothing.
    fn captures_still_publishing(
        &self,
        captures: &[CaptureId],
        item_revision: Revision,
    ) -> Result<std::collections::BTreeSet<CaptureId>>;
    /// A browser upload nothing has arrived for in ten minutes, for it or
    /// any other folder of its batch import.
    fn upload_interrupted(&self, id: ImportId) -> Result<bool>;
    fn queue_inbox_cleanup(&self, id: ImportId, source: String, spec: JobSpec) -> Result<JobId>;
    fn inbox_cleanup_status(&self, id: ImportId) -> Result<Option<InboxCleanupView>>;
    fn clean_inbox_source(
        &self,
        id: ImportId,
        claim: &JobClaim,
        guard: &mut dyn FnMut() -> Result<()>,
    ) -> Result<InboxCleanupView>;
    fn create_import(&self, record: ImportRecord) -> Result<ImportRecord>;
    fn import_record(&self, id: ImportId) -> Result<ImportRecord>;
    fn save_import(&self, record: ImportRecord, expected_revision: u64) -> Result<ImportRecord>;
    fn stage_import_chunk(
        &self,
        id: ImportId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<ImportRecord>;
    fn stage_retained_import(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        representation: RepresentationId,
    ) -> Result<ImportRecord>;
    fn stage_inbox_import(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        source_locator: &str,
        accepts_selected_files: bool,
    ) -> Result<ImportRecord>;
    fn reconcile_import_publication_stages(&self) -> Result<()>;
    fn prepare_import_publication(&self, id: ImportId, job: JobId, claim_token: &str)
    -> Result<()>;
    /// Recheck application policy after staging, immediately before a new Capture
    /// commits. Do not call the guard when reconciling an existing commit.
    fn publish_import_for_job(
        &self,
        id: ImportId,
        job: JobId,
        claim_token: &str,
        before_publish: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ImportRecord>;
    fn cancel_import(&self, id: ImportId) -> Result<ImportRecord>;
    fn accept_guided_imports(
        &self,
        records: Vec<ImportRecord>,
        intents: Vec<GuidedIngestIntent>,
    ) -> Result<Vec<ImportView>>;
    fn guided_ingest_intent(&self, id: ImportId) -> Result<Option<GuidedIngestIntent>>;
    fn resumable_guided_ingest_ids(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportId>>;
    fn resumable_guided_inbox_records(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportRecord>>;
    fn reconcile_guided_cleanup(&self) -> Result<()>;
    fn reconcile_removed_item_work(&self) -> Result<()>;
    fn cleanup_import(&self, id: ImportId) -> Result<IngestDiscardResult>;
    fn guided_cleanup_status(&self, id: ImportId) -> Result<Option<IngestDiscardResult>>;
    fn save_guided_ingest_intent(&self, intent: GuidedIngestIntent) -> Result<()>;
    /// Whether another import that hasn't finished still targets this entry.
    fn unsettled_guided_intent_targets(&self, item: ItemId, except: ImportId) -> Result<bool>;
    fn guided_import_records(
        &self,
        user: UserId,
        filter: &IngestListFilter,
        cursor: Option<ImportId>,
        limit: u16,
    ) -> Result<Page<ImportRecord>>;
    fn import_job_records(&self, id: ImportId, user: UserId) -> Result<Vec<JobRecord>>;
    fn import_work_records(&self, id: ImportId, user: UserId) -> Result<Vec<IngestWorkRecord>>;
    fn discard_guided_import(
        &self,
        id: ImportId,
        expected_revision: u64,
    ) -> Result<IngestDiscardResult>;
    fn cancel_guided_import(&self, id: ImportId, expected_revision: u64) -> Result<ImportRecord>;
}

pub trait ImportPort: Send + Sync {
    fn create_upload(
        &self,
        user: UserId,
        item: ItemId,
        expected: Revision,
        files: Vec<UploadFile>,
    ) -> Result<Upload>;
    fn upload(&self, id: JobId) -> Result<Upload>;
    fn upload_chunk(&self, id: JobId, index: usize, offset: u64, bytes: &[u8]) -> Result<Upload>;
    fn cancel_upload(&self, id: JobId) -> Result<()>;
    fn commit_upload(&self, id: JobId) -> Result<Item>;
    /// Recheck application policy before a new Capture commit, never during
    /// completion of an already committed publication.
    fn commit_upload_for_job(
        &self,
        id: JobId,
        claim_token: &str,
        before_publish: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Item>;
    fn queue_upload(&self, id: JobId) -> Result<JobId>;
    fn queue_inbox_upload(&self, id: JobId, source_locator: &str) -> Result<JobId>;
    fn retry_upload(&self, id: JobId) -> Result<JobId>;
    fn fail_upload(&self, id: JobId, message: &str) -> Result<()>;
    fn verify_integrity(&self, item: ItemId) -> Result<Item>;
    fn verify_integrity_for_job(
        &self,
        item: ItemId,
        job: JobId,
        claim_token: &str,
        created_at: DateTime<Utc>,
        progress: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Item>;
    fn jobs(&self, user: UserId) -> Result<Vec<Job>>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobSpec {
    pub id: JobId,
    pub user_id: UserId,
    pub collection_id: Option<CollectionId>,
    pub item_id: Option<ItemId>,
    pub kind: String,
    pub phase: String,
    pub total_units: u64,
    pub request: serde_json::Value,
    pub frozen_input: Option<FrozenJobInput>,
}

#[derive(Clone, Debug)]
pub struct JobClaim {
    pub id: JobId,
    pub user_id: UserId,
    pub collection_id: Option<CollectionId>,
    pub item_id: Option<ItemId>,
    pub kind: String,
    pub request: serde_json::Value,
    pub claim_token: String,
    pub attempt: u32,
    pub phase: String,
    pub completed_units: u64,
    pub created_at: chrono::DateTime<Utc>,
    pub frozen_input: Option<FrozenJobInput>,
}

#[derive(Clone, Debug)]
pub struct JobRecord {
    pub id: JobId,
    pub user_id: UserId,
    pub collection_id: Option<CollectionId>,
    pub item_id: Option<ItemId>,
    pub kind: String,
    pub state: JobState,
    pub phase: String,
    pub completed_units: u64,
    pub total_units: u64,
    pub attempt: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub error: Option<String>,
    pub limitation: Option<String>,
    pub result: Option<serde_json::Value>,
}

pub fn metadata_artwork_error<'a>(
    kind: &str,
    result: Option<&'a serde_json::Value>,
) -> Option<&'a str> {
    if kind != "metadata_resolution" {
        return None;
    }
    let result = result.map(|value| value.get("completion").unwrap_or(value))?;
    result.get("artwork_error")?.as_str()
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobResultView {
    GameIdentification {
        status: collector_modules::games::GameDetectionStatus,
        observation_id: ObservationId,
    },
    GameCatalogScan {
        completed: u64,
    },
    CatalogSnapshot {
        snapshot_id: SnapshotId,
        response_status: Option<ProviderResponseStatus>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobProgressKind {
    Measured,
    Indeterminate,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct JobView {
    pub provider_status: Option<ProviderResponseStatus>,
    pub id: JobId,
    pub progress_kind: JobProgressKind,
    pub collection_id: Option<CollectionId>,
    pub item_id: Option<ItemId>,
    pub kind: String,
    pub state: JobState,
    pub phase: String,
    pub completed_units: u64,
    pub total_units: u64,
    pub attempt: u32,
    pub cancellable: bool,
    pub retryable: bool,
    pub error: Option<String>,
    pub limitation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<JobResultView>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<JobRecord> for JobView {
    fn from(record: JobRecord) -> Self {
        let cancellable = matches!(record.state, JobState::Queued | JobState::Running)
            && record.phase != "revision_committed";
        let retryable = record.state == JobState::Failed
            && matches!(
                record.kind.as_str(),
                "integrity_verification"
                    | "preservation_import"
                    | "import_staging"
                    | "import_analysis"
                    | "import_publication"
                    | "catalog_acquisition"
                    | "processing_operation"
                    | "digital_album_matching"
                    | "accuraterip_check"
                    | "music_derivative"
                    | "music_derivative_batch"
                    | "metadata_resolution"
                    | "bulk_intake"
                    | "metadata_existing"
                    | "game_identification"
                    | "game_catalog_scan"
            )
            || record.state == JobState::Completed
                && metadata_artwork_error(&record.kind, record.result.as_ref()).is_some();
        let result = safe_job_result(&record.kind, record.result.as_ref());
        let progress_kind = if matches!(
            record.kind.as_str(),
            "processing_operation"
                | "accuraterip_check"
                | "digital_album_matching"
                | "inbox_cleanup"
        ) && matches!(
            record.state,
            JobState::Queued | JobState::Running | JobState::CancelRequested
        ) {
            JobProgressKind::Indeterminate
        } else {
            JobProgressKind::Measured
        };
        Self {
            provider_status: if record.phase == "waiting_provider" {
                Some(ProviderResponseStatus::Waiting)
            } else if record.phase == "waiting_shared_provider" {
                Some(ProviderResponseStatus::Shared)
            } else {
                record
                    .result
                    .as_ref()
                    .and_then(|v| v.get("completion").or(Some(v)))
                    .and_then(|v| v.get("response_status"))
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
            },
            progress_kind,
            id: record.id,
            collection_id: record.collection_id,
            item_id: record.item_id,
            kind: record.kind,
            state: record.state,
            phase: record.phase,
            completed_units: record.completed_units.min(record.total_units),
            total_units: record.total_units,
            attempt: record.attempt,
            cancellable,
            retryable,
            error: record.error.map(|value| value.chars().take(512).collect()),
            limitation: record
                .limitation
                .map(|value| value.chars().take(512).collect()),
            result,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

fn safe_job_result(kind: &str, result: Option<&serde_json::Value>) -> Option<JobResultView> {
    if kind == "game_identification" {
        let result = result?;
        return Some(JobResultView::GameIdentification {
            status: serde_json::from_value(result.get("status")?.clone()).ok()?,
            observation_id: result.get("observation_id")?.as_str()?.parse().ok()?,
        });
    }
    if kind == "game_catalog_scan" {
        return Some(JobResultView::GameCatalogScan {
            completed: result?.get("completed")?.as_u64()?,
        });
    }
    if kind != "catalog_acquisition" {
        return None;
    }
    let result = result.and_then(|value| value.get("completion").or(Some(value)))?;
    let snapshot_id = result.get("snapshot_id")?.as_str()?.parse().ok()?;
    Some(JobResultView::CatalogSnapshot {
        snapshot_id,
        response_status: result
            .get("response_status")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok()),
    })
}

mod job_dispatch;
pub use job_dispatch::{IMPORT_COPY_JOB_KIND, JobDispatchPolicy, JobSettings, PROVIDER_JOB_SLOTS};

/// Runtime admission for general work and verified archive commits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobLane {
    Any,
    Background,
    Publication,
}

pub trait JobPort: Send + Sync {
    fn job_settings(&self) -> Result<JobSettings>;
    fn work_job_records(&self, user: UserId, query: &WorkJobsQuery) -> Result<Page<JobRecord>>;
    fn work_page(&self, user: UserId, query: &WorkQuery) -> Result<Page<WorkEntry>>;
    fn work_entry(&self, user: UserId, target: &WorkTarget) -> Result<WorkEntry>;
    fn change_work_history(&self, user: UserId, command: &WorkHistoryCommand) -> Result<()>;
    fn reconcile_work_history(
        &self,
        settle: &mut dyn FnMut(UserId, &WorkTarget) -> Result<bool>,
    ) -> Result<()>;
    fn scan_jobs(&self, user: UserId, key: &str) -> Result<Vec<JobRecord>>;
    fn game_scan_member(
        &self,
        user: UserId,
        parent: JobId,
        item: ItemId,
        representation: RepresentationId,
    ) -> Result<Option<JobRecord>>;
    fn game_import_job(&self, user: UserId, import: ImportId) -> Result<Option<JobRecord>>;
    fn game_scan_page(&self, claim: &JobClaim, after: Option<ItemId>) -> Result<Vec<ItemId>>;
    fn game_scan_status(&self, user: UserId, parent: JobId) -> Result<GameScanStatus>;
    fn reconcile_game_scans(&self) -> Result<()>;
    fn checkpoint_game_scan(
        &self,
        claim: &JobClaim,
        after: Option<ItemId>,
        admissions_done: bool,
    ) -> Result<()>;

    fn enqueue_job(&self, spec: JobSpec) -> Result<JobId>;
    fn enqueue_game_identifications(&self, specs: Vec<JobSpec>) -> Result<Vec<JobId>>;
    fn enqueue_preparation_member(
        &self,
        batch: JobId,
        claim_token: &str,
        spec: JobSpec,
    ) -> Result<JobId>;
    fn digital_checkpoint(&self, id: JobId, user: UserId) -> Result<Option<serde_json::Value>>;
    fn wait_digital(
        &self,
        claim: &JobClaim,
        checkpoint: serde_json::Value,
        waiting: &[JobId],
    ) -> Result<()>;
    fn acquisition_for_job(
        &self,
        claim: &JobClaim,
        frozen: &FrozenAcquisitionJob,
    ) -> Result<Option<SnapshotId>>;
    /// Freeze the chosen image before child acquisition; later continuations
    /// reuse it even if advisory HTTP lengths change.
    fn metadata_artwork_selection(
        &self,
        claim: &JobClaim,
        proposed: Option<&RawJson>,
    ) -> Result<Option<RawJson>>;
    fn acquisition_owners(&self, claim: &JobClaim) -> Result<Vec<JobRecord>>;
    fn acquisition_response_status(
        &self,
        claim: &JobClaim,
    ) -> Result<Option<ProviderResponseStatus>>;
    fn acquisition_committed_snapshot(&self, claim: &JobClaim) -> Result<Option<SnapshotId>>;
    fn reconcile_acquisitions(&self) -> Result<()>;
    fn claim_job(&self, worker_instance: &str, lease_seconds: i64) -> Result<Option<JobClaim>> {
        self.claim_job_in_lane(worker_instance, lease_seconds, JobLane::Any)
    }
    fn claim_job_in_lane(
        &self,
        worker_instance: &str,
        lease_seconds: i64,
        lane: JobLane,
    ) -> Result<Option<JobClaim>>;
    fn renew_job_lease(&self, id: JobId, claim_token: &str, lease_seconds: i64) -> Result<()>;
    fn heartbeat_job(
        &self,
        id: JobId,
        claim_token: &str,
        phase: &str,
        completed_units: u64,
        lease_seconds: i64,
    ) -> Result<()>;
    fn complete_job(&self, id: JobId, claim_token: &str, result: serde_json::Value) -> Result<()>;
    fn fail_job(&self, id: JobId, claim_token: &str, message: &str) -> Result<()>;
    /// Yield transient catalog contention without creating a failed attempt.
    /// Preserve committed publication checkpoints and settle concurrent cancellation.
    fn defer_busy_job(&self, id: JobId, claim_token: &str) -> Result<()>;
    fn cancel_claimed_job(&self, id: JobId, claim_token: &str) -> Result<()>;
    fn cancellation_requested(&self, id: JobId, claim_token: &str) -> Result<bool>;
    fn request_job_cancellation(&self, id: JobId, user: UserId) -> Result<()>;
    fn job_record(&self, id: JobId, user: UserId) -> Result<JobRecord>;
    fn job_records(
        &self,
        user: UserId,
        cursor: Option<JobId>,
        limit: u16,
    ) -> Result<Page<JobRecord>>;
    fn retry_failed_job(&self, id: JobId, user: UserId) -> Result<JobId>;
    /// Private derivative inputs; callers reduce these to a viewer-safe state.
    fn active_derivative_jobs(&self, capture: CaptureId) -> Result<Vec<ActiveDerivativeJob>>;
    fn frozen_job_input(&self, id: JobId, user: UserId) -> Result<Option<FrozenJobInput>>;
    fn preparation_batch_records(
        &self,
        user: UserId,
        item: ItemId,
        limit: u16,
    ) -> Result<Vec<JobRecord>>;
    fn cancel_preparation_batch(&self, id: JobId, user: UserId) -> Result<()>;
    fn retry_preparation_batch(&self, id: JobId, user: UserId) -> Result<()>;
}

pub trait AdministrationPort: Send + Sync {
    fn audio_connection_settings(&self, default_allowed: bool) -> Result<AudioConnectionSettings>;
    fn save_audio_connection_settings(
        &self,
        default_allowed: bool,
        command: &UpdateAudioConnectionSettings,
    ) -> Result<AudioConnectionSettings>;
    fn worker_settings(&self) -> Result<WorkerSettings>;
    fn save_worker_settings(&self, command: &UpdateWorkerSettings) -> Result<WorkerSettings>;
    fn default_username(&self) -> Result<String>;
    fn default_user_id(&self) -> Result<UserId>;
    fn create_user(&self, username: &str, password: &str, administrator: bool) -> Result<UserId>;
    fn reindex(&self) -> Result<()>;
    fn accounts_page(
        &self,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<AccountView>>;
    fn account(&self, user: UserId) -> Result<AccountView>;
    fn update_account(
        &self,
        user: UserId,
        expected: Revision,
        display_name: &str,
        enabled: bool,
        administrator: bool,
    ) -> Result<AccountView>;
    fn reassign_default(&self, user: UserId) -> Result<()>;
    /// Enabled accounts that are server administrators.
    fn enabled_administrators(&self) -> Result<u64>;
    /// Sets another account's password and signs that account out of every
    /// browser and app (`security::CredentialChange::AdministratorReset`).
    fn reset_password(
        &self,
        by: UserId,
        user: UserId,
        expected: Revision,
        password: &str,
    ) -> Result<AccountView>;
    fn activate_catalog_snapshot(
        &self,
        collection: CollectionId,
        provider: &ModuleId,
        snapshot: SnapshotId,
        identification: JobSpec,
    ) -> Result<CatalogSnapshotStatus>;
}

pub trait AuthenticationPort: Send + Sync {
    fn authenticate_reference(
        &self,
        kind: CredentialKind,
        user: UserId,
        device: DeviceId,
    ) -> Result<(AuthenticatedPrincipal, chrono::DateTime<Utc>)>;
    /// Slow deterministic password binding for the new password-change receipt.
    fn password_change_binding(&self, user: UserId, key: &str, password: &str) -> Result<String>;
    fn change_password(
        &self,
        user: UserId,
        session: DeviceId,
        expected: Revision,
        password: &str,
    ) -> Result<Revision>;
    fn revoke_other_access(&self, user: UserId, session: DeviceId) -> Result<()>;
    fn now(&self) -> chrono::DateTime<Utc>;
    fn login(
        &self,
        username: &str,
        password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)>;
    fn authenticate(&self, token: &str) -> Result<AuthenticatedPrincipal>;
    fn authenticate_native(&self, credential: &str) -> Result<AuthenticatedPrincipal>;
    fn revoke_session(&self, user: UserId, device: DeviceId) -> Result<()>;
    fn sessions(&self, user: UserId, current: Option<DeviceId>) -> Result<Vec<SessionView>>;
    fn sessions_page(
        &self,
        user: UserId,
        current: Option<DeviceId>,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<SessionView>>;
    fn replace_recovery_codes(&self, user: UserId) -> Result<Vec<String>>;
    fn recovery_codes_record(&self, user: UserId) -> Result<RecoveryCodesRecord>;
    /// Remembers that the person answered "not now", so they are not asked again.
    fn dismiss_recovery_prompt(&self, user: UserId) -> Result<()>;
    fn consume_recovery_code(
        &self,
        username: &str,
        code: &str,
        new_password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)>;
    fn username(&self, user: UserId) -> Result<String>;
    fn user_by_name(&self, username: &str) -> Result<UserId>;
    fn passkeys(&self, user: UserId) -> Result<Vec<StoredPasskey>>;
    fn passkeys_page(
        &self,
        user: UserId,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<PasskeyView>>;
    fn insert_passkey(
        &self,
        user: UserId,
        credential_id: &str,
        credential: serde_json::Value,
    ) -> Result<()>;
    fn complete_passkey_authentication(
        &self,
        user: UserId,
        passkey: PasskeyId,
        expected_revision: Revision,
        expected_record: serde_json::Value,
        credential: serde_json::Value,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)>;
    fn revoke_passkey(&self, user: UserId, passkey: PasskeyId, expected: Revision) -> Result<()>;
    fn issue_session(&self, user: UserId, label: &str) -> Result<(String, AuthenticatedPrincipal)>;
}

pub trait EnrollmentPort: Send + Sync {
    fn start_enrollment(
        &self,
        user: Option<UserId>,
        label: &str,
        verification_url: &str,
    ) -> Result<EnrollmentStart>;
    fn preview_enrollment(&self, user: UserId, code: &str) -> Result<EnrollmentView>;
    fn enrollment_status(
        &self,
        id: EnrollmentId,
        secret: &str,
        cancel: bool,
    ) -> Result<EnrollmentView>;
    fn approve_enrollment(&self, user: UserId, user_code: &str) -> Result<EnrollmentView>;
    fn cancel_enrollment(&self, user: UserId, enrollment: EnrollmentId) -> Result<()>;
    fn complete_enrollment(
        &self,
        enrollment: EnrollmentId,
        completion_secret: &str,
    ) -> Result<NativeCredentialIssue>;
    fn native_devices(&self, user: UserId) -> Result<Vec<NativeDeviceView>>;
    fn native_devices_page(
        &self,
        user: UserId,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<NativeDeviceView>>;
    fn revoke_native_device(
        &self,
        user: UserId,
        credential: NativeCredentialId,
        expected: Revision,
    ) -> Result<()>;
}

#[derive(Clone, Debug)]
pub struct CommandContext {
    key: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    BrowserSession,
    NativeCredential,
    TestLocal,
}

#[derive(Clone, Debug)]
pub struct AuthenticatedPrincipal {
    pub principal: Principal,
    pub credential_kind: CredentialKind,
    pub authenticated_at: chrono::DateTime<Utc>,
}

impl AuthenticatedPrincipal {
    pub fn require_recent_at(&self, now: chrono::DateTime<Utc>) -> Result<()> {
        const RECENT_SECONDS: i64 = 5 * 60;
        let age = now
            .signed_duration_since(self.authenticated_at)
            .num_seconds();
        if (0..RECENT_SECONDS).contains(&age) {
            Ok(())
        } else {
            Err(Error::RecentAuthenticationRequired)
        }
    }
}

#[derive(Clone, Debug)]
pub enum LocalAccountSelector {
    Id(UserId),
    Username(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalAccount {
    pub id: UserId,
    pub username: String,
    pub enabled: bool,
    pub administrator: bool,
    pub is_default: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountView {
    pub id: UserId,
    pub username: String,
    pub display_name: String,
    pub administrator: bool,
    pub enabled: bool,
    pub revision: Revision,
}

#[derive(Clone, Debug, Serialize)]
pub struct AccountUpdate {
    pub user: UserId,
    pub expected_revision: Revision,
    pub display_name: String,
    pub enabled: bool,
    pub administrator: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GrantView {
    pub collection_id: CollectionId,
    pub user_id: UserId,
    pub username: String,
    pub role: Role,
    pub revision: Revision,
    /// This person is the collection's only enabled Owner, so the server
    /// refuses to lower their role or remove their access until someone
    /// else is an Owner. Older saved command answers lack it.
    #[serde(default)]
    pub only_owner: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SessionView {
    pub id: SessionId,
    pub label: String,
    pub created_at: chrono::DateTime<Utc>,
    pub expires_at: chrono::DateTime<Utc>,
    pub current: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PasskeyView {
    pub id: PasskeyId,
    pub label: String,
    pub revision: Revision,
    pub created_at: chrono::DateTime<Utc>,
}

/// What a person's recovery codes look like now, without the codes themselves:
/// they are shown once, when made, and never again.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RecoveryCodesStatus {
    /// Codes from the current set that have not been used.
    pub unused: u32,
    /// When the current set was made; absent when there is none.
    pub made_at: Option<chrono::DateTime<Utc>>,
    /// True once the person has made codes at least once, even if that set
    /// has since been used or cancelled.
    pub ever_made: bool,
    /// True until the person has either made codes or said not now, so the
    /// app asks them once.
    pub ask: bool,
}

/// The stored facts behind [`RecoveryCodesStatus`]; the service decides from
/// them whether to ask.
#[derive(Clone, Debug)]
pub struct RecoveryCodesRecord {
    pub unused: u32,
    pub made_at: Option<chrono::DateTime<Utc>>,
    pub ever_made: bool,
    /// The person answered "not now".
    pub dismissed: bool,
}

#[derive(Clone, Debug)]
pub struct StoredPasskey {
    pub view: PasskeyView,
    pub credential_id: String,
    pub record: serde_json::Value,
}

pub use collector_api_types::{
    AlbumPlaybackIssue, AlbumPlaybackReadiness, EnrollmentPhase, EnrollmentStart, EnrollmentView,
    MediaFile, NativeCredentialIssue, PlaybackTarget,
};

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct NativeDeviceView {
    pub id: NativeCredentialId,
    pub label: String,
    pub revision: Revision,
    pub created_at: chrono::DateTime<Utc>,
    pub expires_at: chrono::DateTime<Utc>,
}
impl CommandContext {
    pub fn new(key: impl Into<String>) -> Result<Self> {
        let key = key.into();
        if key.is_empty() || key.len() > 128 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(Error::Invalid(
                "Idempotency-Key must be 1–128 visible ASCII characters".into(),
            ));
        }
        Ok(Self { key })
    }
    pub fn key(&self) -> &str {
        &self.key
    }
}

pub enum ReceiptDecision {
    Execute,
    Replay(serde_json::Value),
}

/// Per-command scope. Every durable effect commits its receipt atomically, or
/// prepares an outcome tied to an immutable archive commit point.
pub trait CommandEffects:
    CollectionWritePort
    + ContentPort
    + ImportPort
    + AdministrationPort
    + AuthenticationPort
    + EnrollmentPort
    + AccessPort
    + JobPort
    + ProvisionalImportPort
    + ProcessingPort
    + LibraryCarePort
    + AlbumGroupingPort
    + BulkIntakePort
    + BulkLibraryPort
    + CollectionListPort
    + CollectionManagementPort
{
}
impl<T> CommandEffects for T where
    T: CollectionWritePort
        + ContentPort
        + ImportPort
        + AdministrationPort
        + AuthenticationPort
        + EnrollmentPort
        + AccessPort
        + JobPort
        + ProvisionalImportPort
        + ProcessingPort
        + LibraryCarePort
        + AlbumGroupingPort
        + BulkIntakePort
        + BulkLibraryPort
        + CollectionListPort
        + CollectionManagementPort
{
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandReceipt {
    pub user: UserId,
    pub api_major: u16,
    pub operation: String,
    pub key: String,
    pub request_sha256: String,
}

pub trait IdempotencyPort: Send + Sync {
    fn command_effects(&self, receipt: CommandReceipt) -> Box<dyn CommandEffects>;

    fn begin_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
    ) -> Result<ReceiptDecision>;
    fn complete_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
        result: serde_json::Value,
    ) -> Result<()>;
    fn abandon_command(
        &self,
        user: UserId,
        api_major: u16,
        operation: &str,
        key: &str,
        request_sha256: &str,
    ) -> Result<()>;
}

impl<T: Catalog + ?Sized> CollectionWritePort for T {
    fn create_collection(&self, user: UserId, collection: Collection) -> Result<Collection> {
        Catalog::create_collection(self, user, collection)
    }
    fn save(&self, item: Item, expected: Revision) -> Result<Item> {
        Catalog::save(self, item, expected)
    }
    fn set_item_removed(&self, id: ItemId, expected: Revision, removed: bool) -> Result<Item> {
        Catalog::set_item_removed(self, id, expected, removed)
    }
    fn purge_removed_item(
        &self,
        id: ItemId,
        expected: Revision,
        requester: UserId,
    ) -> Result<ItemPurgeResult> {
        Catalog::purge_removed_item(self, id, expected, requester)
    }
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
    ) -> Result<ItemPurgeResult> {
        Catalog::purge_item_files(self, id, expected, captures, remove_copies, requester)
    }
    fn unfinished_entry_deletions(&self) -> Result<Vec<ItemId>> {
        Catalog::unfinished_entry_deletions(self)
    }
    fn finish_entry_deletion(&self, id: ItemId) -> Result<bool> {
        Catalog::finish_entry_deletion(self, id)
    }
    fn retire_item_if_unchanged(
        &self,
        item: Item,
        authority_revision: Option<Revision>,
    ) -> Result<()> {
        Catalog::retire_item_if_unchanged(self, item, authority_revision)
    }
    fn save_work(&self, work: Work, expected: Revision) -> Result<Work> {
        Catalog::save_work(self, work, expected)
    }
    fn save_edition(&self, edition: Edition, expected: Revision) -> Result<Edition> {
        Catalog::save_edition(self, edition, expected)
    }
    fn save_capture(&self, capture: Capture, expected: Revision) -> Result<Capture> {
        Catalog::save_capture(self, capture, expected)
    }
}

#[derive(Clone)]
pub struct CollectionService {
    metadata_reads:
        Arc<std::sync::Mutex<std::collections::BTreeMap<String, (MetadataView, usize)>>>,
    remote_media_grants: Arc<remote_media::RemoteMediaGrants>,
    browser_media_grants: Arc<local_playback::BrowserMediaGrants>,
    reader: Arc<dyn CollectionReadPort>,
    writer: Arc<dyn CollectionWritePort>,
    guided_transitions: Arc<std::sync::Mutex<()>>,
    access: Arc<dyn AccessPort>,
    content: Arc<dyn ContentPort>,
    imports: Arc<dyn ImportPort>,
    provisional_imports: Arc<dyn ProvisionalImportPort>,
    administration: Arc<dyn AdministrationPort>,
    authentication: Arc<dyn AuthenticationPort>,
    enrollments: Arc<dyn EnrollmentPort>,
    idempotency: Arc<dyn IdempotencyPort>,
    jobs: Arc<dyn JobPort>,
    processing: Arc<dyn ProcessingPort>,
    care: Arc<dyn LibraryCarePort>,
    grouping: Arc<dyn AlbumGroupingPort>,
    intake_port: Arc<dyn BulkIntakePort>,
    bulk_port: Arc<dyn BulkLibraryPort>,
    lists: Arc<dyn CollectionListPort>,
    management: Arc<dyn CollectionManagementPort>,
    audio_converter: Option<Arc<dyn AudioConversionPort>>,
    artwork_source: Option<Arc<dyn ArtworkSourcePort>>,
    catalog_uploads: Option<Arc<dyn UploadedCatalogPort>>,
    backup_history: Option<Arc<dyn BackupHistoryPort>>,
    purchase_inbox: Option<Arc<dyn PurchaseInboxPort>>,
    mail_provider: Option<Arc<dyn MailProviderPort>>,
    mail_setup: Option<Arc<dyn MailSetupPort>>,
    catalog_inspector: Option<Arc<dyn CatalogUploadInspectionPort>>,
    streaming_providers: Arc<std::collections::BTreeMap<String, Arc<dyn StreamingProviderPort>>>,
    acoustid_submitter: Option<Arc<dyn AcoustIdSubmissionPort>>,
    catalog_parsers: Arc<std::collections::BTreeMap<String, Arc<dyn CatalogParserPort>>>,
    modules: Arc<Registry>,
}

#[derive(Clone, Debug)]
struct ContentWriteEligibility {
    binding: CollectionBinding,
    owner: ModuleId,
    schema_version: u32,
}

struct ProcessingHost<'a> {
    port: &'a dyn ProcessingPort,
    access: PackageAccess,
    source_fingerprint: &'a SourceFingerprint,
    frozen_snapshot_id: Option<SnapshotId>,
    catalog_parsers: &'a std::collections::BTreeMap<String, Arc<dyn CatalogParserPort>>,
    cancellation: Arc<ProcessingCancellation>,
    validated_input: bool,
}

struct DurableProcessingContext {
    progress_base: u64,
    frozen: FrozenJobInput,
    jobs: Arc<dyn JobPort>,
    id: JobId,
    claim_token: String,
}

struct JobHeartbeat {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<Result<()>>>,
}

impl JobHeartbeat {
    fn stop(mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| Error::Unavailable("job heartbeat worker panicked".into()))??;
        }
        Ok(())
    }
}

impl Drop for JobHeartbeat {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl ProcessingExecutionContext for DurableProcessingContext {
    fn frozen_job(&self) -> &FrozenJobInput {
        &self.frozen
    }

    fn report_progress(
        &mut self,
        phase: &str,
        completed_units: u64,
        total_units: u64,
    ) -> Result<()> {
        if total_units == 0 || completed_units > total_units {
            return Err(Error::Invalid("processing progress is invalid".into()));
        }
        self.jobs.heartbeat_job(
            self.id,
            &self.claim_token,
            phase,
            self.progress_base
                .checked_add(completed_units)
                .ok_or(Error::Conflict)?,
            30,
        )
    }

    fn cancellation_requested(&self) -> Result<bool> {
        self.jobs.cancellation_requested(self.id, &self.claim_token)
    }
}

fn processing_module_error(error: Error) -> ModuleError {
    match error {
        Error::Forbidden => ModuleError::AccessDenied,
        Error::NotFound => ModuleError::Invalid("package source is missing".into()),
        error => ModuleError::HostError(error),
    }
}

struct ProcessingReader {
    reader: Box<dyn RepresentationReader>,
    cancellation: Arc<ProcessingCancellation>,
}

impl std::io::Read for ProcessingReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self
            .cancellation
            .requested()
            .map_err(std::io::Error::other)?
        {
            return Err(std::io::Error::other("processing cancelled"));
        }
        self.reader.read(buffer)
    }
}

impl std::io::Seek for ProcessingReader {
    fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
        self.reader.seek(position)
    }
}

impl ModuleHost for ProcessingHost<'_> {
    fn inspect_dvd(
        &self,
        access: PackageAccess,
    ) -> ModuleResult<collector_modules::video::DvdInspection> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        self.port
            .inspect_dvd(access.collection_id, access.scope, &mut || {
                if self.cancellation.requested()? {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            })
            .map_err(processing_module_error)
    }

    fn checkpoint(&self) -> ModuleResult<()> {
        if self
            .cancellation
            .requested()
            .map_err(processing_module_error)?
        {
            return Err(ModuleError::FailedOperation("processing cancelled".into()));
        }
        Ok(())
    }

    fn package_inventory(&self, access: PackageAccess) -> ModuleResult<PackageInventory> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        self.port
            .package_inventory(access.collection_id, access.scope)
            .map_err(processing_module_error)
    }

    fn package_file(
        &self,
        access: PackageAccess,
        id: PackageFileId,
    ) -> ModuleResult<Box<dyn RepresentationReader>> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        (if self.validated_input {
            let file = self
                .source_fingerprint
                .files
                .iter()
                .find(|f| f.id == id)
                .ok_or(ModuleError::AccessDenied)?;
            self.port.validated_fingerprint_file(
                access.collection_id,
                access.scope,
                file,
                &mut || {
                    if self.cancellation.requested()? {
                        Err(Error::JobCancelled)
                    } else {
                        Ok(())
                    }
                },
            )
        } else {
            self.port
                .package_file(access.collection_id, access.scope, id)
        })
        .map(|reader| {
            Box::new(ProcessingReader {
                reader: Box::new(reader),
                cancellation: self.cancellation.clone(),
            }) as Box<dyn RepresentationReader>
        })
        .map_err(processing_module_error)
    }

    fn representation_access(&self, id: RepresentationId) -> ModuleResult<PackageAccess> {
        if self.access.scope == PackageScope::Representation(id) {
            Ok(self.access)
        } else {
            Err(ModuleError::AccessDenied)
        }
    }

    fn source_fingerprint(&self, access: PackageAccess) -> ModuleResult<SourceFingerprint> {
        if access != self.access {
            return Err(ModuleError::AccessDenied);
        }
        Ok(self.source_fingerprint.clone())
    }

    fn catalog_snapshot(&self, id: SnapshotId) -> ModuleResult<CatalogSnapshotInput> {
        if self.frozen_snapshot_id != Some(id) {
            return Err(ModuleError::Invalid(
                "operation requested a catalog snapshot that was not frozen with its job".into(),
            ));
        }
        let query = SnapshotQuery {
            collection_id: self.access.collection_id,
            snapshot_id: id,
        };
        let record = self.port.snapshot(query).map_err(processing_module_error)?;
        let parser = self
            .catalog_parsers
            .get(&record.provider.0)
            .ok_or_else(|| {
                ModuleError::UnavailableCapability(format!(
                    "catalog parser {} is unavailable",
                    record.provider.0
                ))
            })?;
        let mut reader = self
            .port
            .snapshot_bytes(query)
            .map_err(processing_module_error)?;
        let parsed = parser
            .parse_snapshot(&record, reader.as_mut(), &mut || {
                self.cancellation.requested()
            })
            .map_err(processing_module_error)?;
        parsed.validate().map_err(processing_module_error)?;
        Ok(CatalogSnapshotInput {
            id,
            provider: record.provider,
            digest: record.digest,
            observation: parsed.observation,
            entries: parsed.entries,
        })
    }

    fn submit_job(&self, _request: JobSubmission) -> ModuleResult<JobId> {
        Err(ModuleError::Invalid(
            "import analysis cannot recursively submit jobs".into(),
        ))
    }
}

#[derive(Clone, Copy, Debug, Serialize, utoipa::ToSchema)]
pub struct EffectivePermissions {
    pub role: Role,
    pub can_browse: bool,
    pub can_curate: bool,
    pub can_manage_access: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentAvailabilityStatus {
    Available,
    LegacyUnassigned,
    OwnerUnavailable,
    ItemSchemaUnsupported,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct ContentPermissions {
    pub can_edit: bool,
    pub status: ContentAvailabilityStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub administrator_commands: Vec<String>,
}
impl From<Role> for EffectivePermissions {
    fn from(role: Role) -> Self {
        Self {
            role,
            can_browse: role.allows(Action::Browse),
            can_curate: role.allows(Action::Curate),
            can_manage_access: role.allows(Action::ManageAccess),
        }
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedCollection {
    pub supports_listening: bool,
    pub id: CollectionId,
    pub revision: Revision,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub binding: CollectionBinding,
    pub effective_permissions: EffectivePermissions,
    pub content_permissions: ContentPermissions,
}

/// The module is required so new collections are never `LegacyUnassigned`.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CreateCollectionCommand {
    pub name: String,
    pub module: ModuleId,
}

impl CreateCollectionCommand {
    pub fn validate(&self) -> Result<()> {
        validate_collection_name(&self.name)?;
        self.module.validate()
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedModuleData {
    pub module: ModuleId,
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<serde_json::Value>)]
    pub payload: Option<RawJson>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedSpecimen {
    pub id: SpecimenId,
    pub label: String,
    pub condition: Condition,
    pub ownership: Ownership,
    pub possession: Possession,
    pub components: Vec<Component>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acquisition: Option<Acquisition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loans: Option<Vec<Loan>>,
}

impl PresentedSpecimen {
    fn from_stored(specimen: Specimen, private: bool) -> Self {
        Self {
            id: specimen.id,
            label: specimen.label,
            condition: specimen.condition,
            ownership: specimen.ownership,
            possession: specimen.possession,
            components: specimen.components,
            acquisition: private.then_some(specimen.acquisition).flatten(),
            private_notes: private.then_some(specimen.private_notes).flatten(),
            loans: private.then_some(specimen.loans),
        }
    }
}

/// Where an import's files came from, so the import can be named by its
/// source and date rather than by an id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureSource {
    /// A server folder, by the name it has in the server's settings.
    ServerFolder { folder: Option<String> },
    /// Files sent from a browser.
    Upload,
    /// "Run this import again": the saved originals of an earlier import,
    /// imported again with nothing uploaded. `first` is where those files
    /// first came from, when known.
    SavedOriginals { first: Option<FirstImportSource> },
}

/// Where an import's files first came from, before any re-run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FirstImportSource {
    ServerFolder { folder: Option<String> },
    Upload,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct CaptureSummary {
    pub id: CaptureId,
    pub item_id: Option<ItemId>,
    pub name: Option<String>,
    pub representation_ids: Vec<RepresentationId>,
    pub supplied_source: Option<SuppliedSource>,
}

fn capture_summary(capture: Capture, role: Role) -> CaptureSummary {
    let mut visible = capture
        .representations
        .iter()
        .flat_map(|rep| &rep.files)
        .filter(|file| role != Role::Viewer || file.visibility == Visibility::Shared);
    let first = visible.clone().next();
    let name = visible
        .find(|file| {
            let lower = file.name.to_ascii_lowercase();
            lower.ends_with(".iso") || lower.rsplit('/').next() == Some("video_ts.ifo")
        })
        .or(first)
        .map(|file| file.name.clone());
    CaptureSummary {
        id: capture.id,
        item_id: capture.association.item_id,
        name,
        representation_ids: capture
            .representations
            .iter()
            .map(|value| value.id)
            .collect(),
        supplied_source: capture.supplied_source,
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedCapture {
    pub supplied_source: Option<SuppliedSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchase: Option<DigitalPurchase>,
    /// Where the files came from. Absent for viewers, and for files that
    /// arrived without an import record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CaptureSource>,
    pub id: CaptureId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub association: CaptureAssociation,
    pub created_at: DateTime<Utc>,
    pub representations: Vec<PresentedRepresentation>,
}

impl From<Capture> for PresentedCapture {
    fn from(capture: Capture) -> Self {
        Self {
            supplied_source: capture.supplied_source,
            purchase: capture.purchase,
            origin: None,
            id: capture.id,
            collection_id: capture.collection_id,
            revision: capture.revision,
            association: capture.association,
            created_at: capture.created_at,
            representations: capture
                .representations
                .into_iter()
                .map(|r| PresentedRepresentation {
                    id: r.id,
                    role: r.role,
                    format: r.format,
                    source: r.source,
                    profile: r.profile,
                    files: r
                        .files
                        .into_iter()
                        .enumerate()
                        .map(|(index, file)| PresentedFile {
                            index,
                            visibility: file.visibility,
                            name: file.name,
                            bytes: file.bytes,
                            digest: file.digest,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedFile {
    pub index: usize,
    pub visibility: Visibility,
    pub name: String,
    pub bytes: ByteLength,
    pub digest: Digest,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedRepresentation {
    pub id: RepresentationId,
    pub role: RepresentationRole,
    pub format: String,
    pub source: Option<RepresentationId>,
    pub profile: Option<ConversionProfile>,
    pub files: Vec<PresentedFile>,
}

impl PresentedCapture {
    fn for_role(capture: Capture, role: Role, origin: Option<CaptureSource>) -> Self {
        let mut capture = Self::from(capture);
        capture.origin = origin;
        if role == Role::Viewer {
            capture.purchase = None;
            capture.origin = None;
            for representation in &mut capture.representations {
                representation
                    .files
                    .retain(|file| file.visibility == Visibility::Shared);
            }
        }
        capture
    }
}

/// Recorded checks for visible, currently associated originals.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PresentedAudioCheck {
    pub source_id: RepresentationId,
    pub status: Option<collector_modules::music::AudioVerificationStatus>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedItem {
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub purchase_orders: Vec<PurchaseOrder>,
    pub import_in_progress: bool,
    pub album_playback: Option<collector_api_types::AlbumPlaybackReadiness>,
    /// When the album can't play as a whole: the ways out of the Review
    /// reason that says so, best first for this entry, so a refused Play
    /// leads with the fix that applies now. The entry's problem strip shows
    /// all of them. Empty when it plays, or when the
    /// type has no such reason. Kept beside `album_playback` because that
    /// is also saved in library rows, which don't need it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub album_playback_ways_out: Vec<ReviewWayOut>,
    /// Set when the entry's files hold nothing to play: a short count of
    /// what they are ("1 text file"). A normal state ("Files only"), not a
    /// problem; Review asks once, as "No audio".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_only: Option<String>,
    /// A game's system as its files suggest (their header or a
    /// system-specific extension), such as "Nintendo - Super Nintendo
    /// Entertainment System". Only when the files point to one system. It
    /// is a detection, not a catalog match: the confirmed system is the
    /// metadata's `platform` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_system: Option<String>,
    pub supports_listening: bool,
    pub digital_audio: bool,
    pub workflow_generation: u64,
    pub merged_into: Option<ItemId>,
    pub merge_group: Option<TransactionId>,
    /// The viewer's own replacement of this entry's files that is still under
    /// way (not swapped in yet and not cancelled).
    pub reimport_import_id: Option<ImportId>,
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub title: String,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_subtitle: Option<String>,
    pub identity_link: ItemIdentityLink,
    pub domain: PresentedModuleData,
    pub identity: IdentityState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accuraterip: Option<Vec<PresentedAudioCheck>>,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub specimens: Vec<PresentedSpecimen>,
    pub wishlist: bool,
    pub captures: Vec<PresentedCapture>,
    pub assets: Vec<PresentedAsset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_artwork: Option<AssetId>,
    pub effective_metadata: ResolvedMetadataDisplay,
    pub deleted: bool,
    pub updated_at: DateTime<Utc>,
    pub presentation: ModulePresentation,
    pub effective_permissions: EffectivePermissions,
    pub content_permissions: ContentPermissions,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PresentedEvidence {
    pub id: EvidenceId,
    pub item_id: ItemId,
    pub representation_id: RepresentationId,
    pub kind: EvidenceKind,
    pub outcome: EvidenceOutcome,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<Digest>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<CatalogSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub provenance_limitation: Option<String>,
}

/// Editable inventory fields. Revision, timestamps, deletion state, metadata
/// observations, Evidence, Assets, and Capture representations are server-owned.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveItemCommand {
    pub collection_id: CollectionId,
    pub title: String,
    pub subtitle: String,
    pub identity_link: ItemIdentityLink,
    pub domain: ModuleData,
    pub identity: IdentityState,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub wishlist: bool,
}

/// Item form input whose domain changes are applied by the owning module. The
/// client can edit declared scalar fields without replacing preserved raw data.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveItemEditCommand {
    pub collection_id: CollectionId,
    pub title: String,
    pub subtitle: String,
    pub identity_link: ItemIdentityLink,
    pub domain_edit: DomainEdit,
    pub identity: IdentityState,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
    pub wishlist: bool,
}

impl From<Item> for SaveItemCommand {
    fn from(item: Item) -> Self {
        Self {
            collection_id: item.collection_id,
            title: item.title,
            subtitle: item.subtitle,
            identity_link: item.identity_link,
            domain: item.domain,
            identity: item.identity,
            translations: item.translations,
            identifiers: item.identifiers,
            wishlist: item.wishlist,
        }
    }
}

pub use collector_core::{ActiveOwnership, HoldingBefore};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnedPossession {
    Present,
    Elsewhere,
    Unknown,
}

impl From<ReturnedPossession> for Possession {
    fn from(value: ReturnedPossession) -> Self {
        match value {
            ReturnedPossession::Present => Self::Present,
            ReturnedPossession::Elsewhere => Self::Elsewhere,
            ReturnedPossession::Unknown => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecimenDetails {
    pub label: String,
    pub condition: Condition,
    pub ownership: ActiveOwnership,
    pub possession: Possession,
    pub acquisition: Option<Acquisition>,
    pub private_notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CarrierDetails {
    pub label: String,
    pub kind: CarrierKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ComponentDetails {
    pub label: String,
    pub kind: ComponentKind,
    pub position: u16,
    pub carrier: Option<CarrierDetails>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartLoanCommand {
    pub contact: String,
    pub lent_at: chrono::NaiveDate,
    pub due_at: Option<chrono::NaiveDate>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnLoanCommand {
    pub returned_at: chrono::NaiveDate,
    pub possession: ReturnedPossession,
}

/// Corrects a recorded loan in place: who has it and its dates. A returned
/// loan can be made current again (a return recorded by mistake) when the
/// copy has no other current loan; making a loan returned uses the return
/// command, which also records where the copy is now.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectLoanCommand {
    pub contact: String,
    pub lent_at: chrono::NaiveDate,
    pub due_at: Option<chrono::NaiveDate>,
    pub returned_at: Option<chrono::NaiveDate>,
}

/// Undoes a record that a copy is gone. `ownership` and `possession` are
/// read only for a disposal recorded before the copy's earlier state was
/// kept; otherwise the kept state is restored and these are ignored.
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UndoDisposalCommand {
    #[serde(default)]
    pub ownership: Option<ActiveOwnership>,
    #[serde(default)]
    pub possession: Option<ReturnedPossession>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DisposeSpecimenCommand {
    pub date: chrono::NaiveDate,
    pub reason: String,
    pub possession: ReturnedPossession,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAssetCommand {
    pub collection_id: CollectionId,
    pub subject: AssetSubject,
    pub kind: AssetKind,
    pub visibility: Visibility,
    pub alt_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAssetCommand {
    pub visibility: Visibility,
    pub alt_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkCommand {
    pub collection_id: CollectionId,
    pub provisional: bool,
    pub title: String,
    pub translations: Vec<LocalizedText>,
    pub identifiers: Vec<ProviderIdentity>,
}
impl From<Work> for SaveWorkCommand {
    fn from(work: Work) -> Self {
        Self {
            collection_id: work.collection_id,
            provisional: work.provisional,
            title: work.title,
            translations: work.translations,
            identifiers: work.identifiers,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveEditionCommand {
    pub collection_id: CollectionId,
    pub work_id: Option<WorkId>,
    pub provisional: bool,
    pub title: String,
    pub expected_components: Vec<ExpectedComponent>,
    pub identifiers: Vec<ProviderIdentity>,
}
impl From<Edition> for SaveEditionCommand {
    fn from(edition: Edition) -> Self {
        Self {
            collection_id: edition.collection_id,
            work_id: edition.work_id,
            provisional: edition.provisional,
            title: edition.title,
            expected_components: edition.expected_components,
            identifiers: edition.identifiers,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveCaptureCommand {
    #[serde(default)]
    pub supplied_source: Option<SuppliedSource>,
    pub collection_id: CollectionId,
    pub association: CaptureAssociation,
}
impl From<Capture> for SaveCaptureCommand {
    fn from(capture: Capture) -> Self {
        Self {
            supplied_source: capture.supplied_source,
            collection_id: capture.collection_id,
            association: capture.association,
        }
    }
}

impl CollectionService {
    pub fn new<C>(catalog: Arc<C>, modules: Arc<Registry>) -> Self
    where
        C: CollectionReadPort
            + CollectionWritePort
            + AccessPort
            + ContentPort
            + ImportPort
            + AdministrationPort
            + AuthenticationPort
            + EnrollmentPort
            + IdempotencyPort
            + JobPort
            + ProvisionalImportPort
            + ProcessingPort
            + LibraryCarePort
            + AlbumGroupingPort
            + BulkIntakePort
            + BulkLibraryPort
            + CollectionListPort
            + CollectionManagementPort
            + 'static,
    {
        let reader: Arc<dyn CollectionReadPort> = catalog.clone();
        let writer: Arc<dyn CollectionWritePort> = catalog.clone();
        let content: Arc<dyn ContentPort> = catalog.clone();
        let imports: Arc<dyn ImportPort> = catalog.clone();
        let provisional_imports: Arc<dyn ProvisionalImportPort> = catalog.clone();
        let administration: Arc<dyn AdministrationPort> = catalog.clone();
        let authentication: Arc<dyn AuthenticationPort> = catalog.clone();
        let enrollments: Arc<dyn EnrollmentPort> = catalog.clone();
        let idempotency: Arc<dyn IdempotencyPort> = catalog.clone();
        let jobs: Arc<dyn JobPort> = catalog.clone();
        let access: Arc<dyn AccessPort> = catalog.clone();
        let processing: Arc<dyn ProcessingPort> = catalog.clone();
        let care: Arc<dyn LibraryCarePort> = catalog.clone();
        let grouping: Arc<dyn AlbumGroupingPort> = catalog.clone();
        let intake_port: Arc<dyn BulkIntakePort> = catalog.clone();
        let bulk_port: Arc<dyn BulkLibraryPort> = catalog.clone();
        let lists: Arc<dyn CollectionListPort> = catalog.clone();
        let management: Arc<dyn CollectionManagementPort> = catalog.clone();
        Self {
            reader,
            browser_media_grants: Arc::new(Default::default()),
            metadata_reads: Arc::new(Default::default()),
            remote_media_grants: Arc::new(Default::default()),
            writer,
            guided_transitions: Arc::new(std::sync::Mutex::new(())),
            access,
            content,
            imports,
            provisional_imports,
            administration,
            authentication,
            enrollments,
            idempotency,
            jobs,
            processing,
            care,
            grouping,
            intake_port,
            bulk_port,
            lists,
            management,
            audio_converter: None,
            artwork_source: None,
            catalog_uploads: None,
            backup_history: None,
            purchase_inbox: None,
            mail_provider: None,
            mail_setup: None,
            catalog_inspector: None,
            streaming_providers: Arc::new(Default::default()),
            acoustid_submitter: None,
            catalog_parsers: Arc::new(Default::default()),
            modules,
        }
    }
    pub fn with_streaming_provider(
        mut self,
        id: ModuleId,
        provider: Arc<dyn StreamingProviderPort>,
    ) -> Result<Self> {
        id.validate()?;
        let mut providers = (*self.streaming_providers).clone();
        if providers.insert(id.0, provider).is_some() {
            return Err(Error::Invalid("duplicate streaming provider".into()));
        }
        self.streaming_providers = Arc::new(providers);
        Ok(self)
    }

    pub fn with_catalog_parser(
        mut self,
        id: ModuleId,
        parser: Arc<dyn CatalogParserPort>,
    ) -> Result<Self> {
        id.validate()?;
        let mut parsers = (*self.catalog_parsers).clone();
        if parsers.insert(id.0, parser).is_some() {
            return Err(Error::Invalid("duplicate catalog parser".into()));
        }
        self.catalog_parsers = Arc::new(parsers);
        Ok(self)
    }
    fn execute_command<Request, Response>(
        &self,
        actor: &Principal,
        context: &CommandContext,
        operation: &str,
        request: &Request,
        effect: impl FnOnce(&dyn CommandEffects) -> Result<Response>,
    ) -> Result<Response>
    where
        Request: Serialize,
        Response: Serialize + DeserializeOwned,
    {
        let request = serde_json::to_vec(&(operation, request))
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let request_sha256 = Digest::sha256(&request).hex;
        match self.idempotency.begin_command(
            actor.user_id,
            1,
            operation,
            context.key(),
            &request_sha256,
        )? {
            ReceiptDecision::Replay(value) => serde_json::from_value(value)
                .map_err(|error| Error::Storage(format!("invalid command receipt: {error}"))),
            ReceiptDecision::Execute => match effect(
                self.idempotency
                    .command_effects(CommandReceipt {
                        user: actor.user_id,
                        api_major: 1,
                        operation: operation.into(),
                        key: context.key().into(),
                        request_sha256: request_sha256.clone(),
                    })
                    .as_ref(),
            ) {
                Ok(result) => {
                    let value = serde_json::to_value(&result)
                        .map_err(|error| Error::Storage(error.to_string()))?;
                    self.idempotency.complete_command(
                        actor.user_id,
                        1,
                        operation,
                        context.key(),
                        &request_sha256,
                        value,
                    )?;
                    Ok(result)
                }
                Err(error) => {
                    let _ = self.idempotency.abandon_command(
                        actor.user_id,
                        1,
                        operation,
                        context.key(),
                        &request_sha256,
                    );
                    Err(error)
                }
            },
        }
    }
    pub fn collections(&self, actor: &Principal) -> Result<Vec<PresentedCollection>> {
        self.reader
            .collections(actor.user_id)?
            .into_iter()
            .map(|collection| self.present_collection(actor, collection))
            .collect()
    }

    fn present_collection(
        &self,
        actor: &Principal,
        collection: Collection,
    ) -> Result<PresentedCollection> {
        let role = self.reader.role(actor.user_id, collection.id)?;
        let (effective_permissions, content_permissions) =
            self.presented_content_permissions(role, &collection, None);
        let supports_listening = matches!(&collection.binding, CollectionBinding::Assigned { module } if self.modules.supports_listening(module))
            || !self
                .reader
                .browse(
                    actor.user_id,
                    BrowseQuery {
                        listening_only: true,
                        collection_id: Some(collection.id),
                        limit: Some(1),
                        ..Default::default()
                    },
                )?
                .items
                .is_empty();
        Ok(PresentedCollection {
            supports_listening,
            id: collection.id,
            revision: collection.revision,
            name: collection.name,
            created_at: collection.created_at,
            binding: collection.binding,
            effective_permissions,
            content_permissions,
        })
    }

    pub fn collections_page(
        &self,
        actor: &Principal,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
        min_role: Option<u8>,
        module: Option<&str>,
    ) -> Result<Page<PresentedCollection>> {
        if !(1..=100).contains(&limit)
            || min_role.is_some_and(|value| value > 2)
            || module.is_some_and(|value| value.len() > 256)
        {
            return Err(Error::Invalid(
                "invalid collection search or page size".into(),
            ));
        }
        let cursor = cursor
            .map(str::parse::<CollectionId>)
            .transpose()
            .map_err(|_| Error::Invalid("invalid collection cursor".into()))?;
        let page =
            self.reader
                .collections_page(actor.user_id, search, cursor, limit, min_role, module)?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|collection| self.present_collection(actor, collection))
                .collect::<Result<_>>()?,
            next_cursor: page.next_cursor,
        })
    }

    pub fn presented_collection(
        &self,
        actor: &Principal,
        id: CollectionId,
    ) -> Result<PresentedCollection> {
        self.authorize(actor, id, Action::Browse)?;
        self.present_collection(actor, self.reader.collection(id)?)
    }

    pub fn create_collection(
        &self,
        authenticated: &AuthenticatedPrincipal,
        command: CreateCollectionCommand,
        context: &CommandContext,
    ) -> Result<Collection> {
        authenticated.require_recent_at(self.authentication.now())?;
        let actor = &authenticated.principal;
        if !actor.administrator {
            return Err(Error::Forbidden);
        }
        command.validate()?;
        if !self.modules.has_module(&command.module) {
            return Err(Error::Unavailable(format!(
                "collection module {} is not registered",
                command.module.0
            )));
        }
        let name = validate_collection_name(&command.name)?;
        let collection = Collection {
            id: deterministic_collection_id(actor.user_id, context.key()),
            revision: Revision(1),
            name: name.clone(),
            created_at: self.authentication.now(),
            binding: CollectionBinding::Assigned {
                module: command.module.clone(),
            },
        };
        let command = CreateCollectionCommand {
            name,
            module: command.module,
        };
        self.execute_command(actor, context, "collection.create", &command, |effects| {
            // The store refuses an id that belonged to a deleted collection.
            self.require_distinct_collection_name(actor, &collection.name, collection.id, true)?;
            effects.create_collection(actor.user_id, collection.clone())
        })
    }
    /// The person's role in a collection. Someone with no access to it at
    /// all gets the same answer as for a collection or entry that doesn't
    /// exist, so they can't tell which ids exist; callers answer Forbidden
    /// only to someone who can see it but lacks the role for an action.
    pub(crate) fn visible_role(&self, user: UserId, collection: CollectionId) -> Result<Role> {
        self.reader
            .role(user, collection)
            .map_err(|error| match error {
                Error::Forbidden => Error::NotFound,
                other => other,
            })
    }
    pub fn authorize(
        &self,
        actor: &Principal,
        collection: CollectionId,
        action: Action,
    ) -> Result<Role> {
        let role = self.visible_role(actor.user_id, collection)?;
        if !role.allows(action) {
            return Err(Error::Forbidden);
        }
        Ok(role)
    }
    /// Presentation is calculated after role-based redaction.
    pub fn browse_presented(
        &self,
        actor: &Principal,
        query: BrowseQuery,
    ) -> Result<Page<PresentedItem>> {
        if let Some(collection) = query.collection_id {
            self.authorize(
                actor,
                collection,
                if query.filter == BrowseFilter::Removed {
                    Action::Curate
                } else {
                    Action::Browse
                },
            )?;
        }
        let page = self.reader.browse(actor.user_id, query)?;
        let mut items = Vec::with_capacity(page.items.len());
        for item in page.items {
            let role = self.authorize(actor, item.collection_id, Action::Browse)?;
            let effective_metadata = self.effective_metadata_for_user(&item, actor.user_id)?;
            items.push(self.presented(item, role, actor, effective_metadata)?);
        }
        let next_cursor = page.next_cursor;
        Ok(Page { items, next_cursor })
    }
    pub fn item_presented(&self, actor: &Principal, id: ItemId) -> Result<PresentedItem> {
        let item = self.reader.item(id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let effective_metadata = self.effective_metadata_for_user(&item, actor.user_id)?;
        self.presented(item, role, actor, effective_metadata)
    }
    /// Whether the entry's album plays as a whole. An entry with no
    /// imported files (a wishlist or hand-entered album) has no album to
    /// play, and nothing about its playback is wrong. Files with nothing to
    /// play have none either; their entry says "No audio" instead. Reads
    /// recorded results only.
    pub(crate) fn entry_album_playback(
        &self,
        actor: &Principal,
        item: &Item,
    ) -> Result<Option<collector_api_types::AlbumPlaybackReadiness>> {
        if !item.deleted
            && item.domain.module.0 == "org.junk.music"
            && crate::entry_has_originals(item)
            && crate::entry_missing_audio(item).is_none()
        {
            Ok(Some(self.album_playback_readiness(actor, item)?))
        } else {
            Ok(None)
        }
    }
    fn presented(
        &self,
        mut item: Item,
        role: Role,
        actor: &Principal,
        mut effective_metadata: ResolvedMetadataDisplay,
    ) -> Result<PresentedItem> {
        let user = actor.user_id;
        // An import's files are saved a moment before the entry takes them
        // in (its next revision). Until then the entry is shown as it is at
        // this revision, without them, so anything started from what is
        // shown, such as "Run this import again", names the right revision.
        let publishing = self.provisional_imports.captures_still_publishing(
            &item.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
            item.revision,
        )?;
        item.captures
            .retain(|capture| !publishing.contains(&capture.id));
        let import_in_progress = !item.deleted
            && item.domain.module.0 == "org.junk.music"
            && self.provisional_imports.item_has_active_ingest(item.id)?;
        let album_playback = self.entry_album_playback(actor, &item)?;
        let album_playback_ways_out = match &album_playback {
            Some(collector_api_types::AlbumPlaybackReadiness::NeedsAttention { issue, .. }) => {
                crate::review_states::playback_ways_out(
                    &item.domain.module.0,
                    *issue,
                    // A release counts as chosen once it is no longer only a
                    // suggestion.
                    effective_metadata.candidate.is_some()
                        && effective_metadata.resolution != MetadataResolutionKind::Tentative,
                )
            }
            _ => Vec::new(),
        };
        item.redact_for(role);
        let collection = self.reader.collection(item.collection_id)?;
        let (effective_permissions, content_permissions) =
            self.presented_content_permissions(role, &collection, Some(&item.domain));
        let mut presentation = self.modules.presentation(&item.domain);
        if presentation.available && item.domain.module.0 == "org.junk.games" {
            for (key, value) in &effective_metadata.domain_fields {
                if let Some(field) = presentation
                    .values
                    .iter_mut()
                    .find(|v| v.label.eq_ignore_ascii_case(key))
                {
                    field.value = serde_json::Value::String(value.value.clone());
                } else {
                    presentation
                        .values
                        .push(collector_modules::PresentationValue {
                            label: "Platform".into(),
                            value: serde_json::Value::String(value.value.clone()),
                        });
                }
            }
        }
        let mut asset_states = self
            .content
            .asset_states_for_item(item.id)?
            .into_iter()
            .filter(|state| {
                !state.deleted
                    && (role != Role::Viewer || state.asset.visibility == Visibility::Shared)
            })
            .collect::<Vec<_>>();
        presentation.artwork.retain(|reference| {
            asset_states.iter().any(|state| {
                state.asset.id == reference.asset_id && state.asset.kind != AssetKind::Document
            })
        });
        let module_artwork = presentation.artwork.first().map(|value| value.asset_id);
        let mut fallback = asset_states
            .iter()
            .filter(|state| {
                state.asset.kind == AssetKind::Cover
                    && matches!(
                        state.asset.subject,
                        AssetSubject::Item { .. }
                            | AssetSubject::Edition { .. }
                            | AssetSubject::Work { .. }
                    )
            })
            .collect::<Vec<_>>();
        fallback.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.asset.id.cmp(&right.asset.id))
        });
        let primary_artwork =
            module_artwork.or_else(|| fallback.first().map(|state| state.asset.id));
        if role == Role::Viewer && !presentation.available {
            presentation.values.clear();
        }
        let private = role != Role::Viewer;
        asset_states.sort_by_key(|state| state.asset.id);
        effective_metadata.artwork = effective_metadata.artwork.filter(|asset_id| {
            asset_states
                .iter()
                .any(|state| state.asset.id == *asset_id && state.asset.kind != AssetKind::Document)
        });
        let primary_artwork = effective_metadata.artwork.or(primary_artwork);
        let mut digital_audio = false;
        let accuraterip = if item.domain.module.0 == "org.junk.music" {
            let mut checks = Vec::new();
            for capture in item
                .captures
                .iter()
                .filter(|capture| capture.association.item_id == Some(item.id))
            {
                for source in capture
                    .representations
                    .iter()
                    .filter(|source| source.role == RepresentationRole::PreservationMaster)
                {
                    if source.format == "original-file-audio-package"
                        || self
                            .recorded_file_tracks(item.collection_id, source.id)?
                            .is_some()
                    {
                        digital_audio = true;
                        continue;
                    }
                    let status = match self.latest_music_result(
                        item.collection_id,
                        source.id,
                        collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION,
                    )? {
                        Some((
                            _,
                            collector_modules::music::CdProcessingResult::AudioVerification {
                                verification,
                            },
                        )) => Some(verification.status),
                        _ => None,
                    };
                    checks.push(PresentedAudioCheck {
                        source_id: source.id,
                        status,
                    });
                }
            }
            Some(checks)
        } else {
            None
        };
        let has_cd_audio_input = item
            .captures
            .iter()
            .flat_map(|c| &c.representations)
            .any(|r| {
                r.role == RepresentationRole::PreservationMaster
                    && r.files
                        .iter()
                        .any(|f| f.name.to_ascii_lowercase().ends_with(".cue"))
            });
        let supports_listening = !item.deleted
            && ((self.modules.supports_listening(&item.domain.module)
                && (item.domain.module.0 == "org.junk.music" || has_cd_audio_input))
                || !self
                    .music_track_availability_recorded(user, &item)?
                    .is_empty());
        let files_only = crate::entry_missing_audio(&item).map(|(_, files)| files);
        let detected_system = if item.domain.module.0 == "org.junk.games" {
            self.detected_game_system(&item)?
        } else {
            None
        };
        let mut origins = self.capture_origins(
            role,
            &item.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
        )?;
        let inventory_title = item.title;
        let inventory_subtitle = item.subtitle;
        Ok(PresentedItem {
            purchase_orders: item.purchase_orders,
            import_in_progress,
            album_playback,
            album_playback_ways_out,
            files_only,
            detected_system,
            supports_listening,
            digital_audio,
            workflow_generation: item.lifecycle.generation,
            merged_into: item.lifecycle.merged_into,
            merge_group: item.lifecycle.merge_group,
            reimport_import_id: if private {
                item.lifecycle
                    .reimport
                    .as_ref()
                    // Only a replacement still under way: not yet swapped in,
                    // and not cancelled.
                    .filter(|value| !value.completed)
                    .filter(|value| {
                        self.provisional_imports
                            .import_record(value.import_id)
                            .is_ok_and(|record| {
                                record.user_id == user
                                    && record.view.phase != ImportPhase::Cancelled
                            })
                    })
                    .map(|value| value.import_id)
            } else {
                None
            },
            id: item.id,
            collection_id: item.collection_id,
            revision: item.revision,
            title: effective_metadata.title.value.clone(),
            subtitle: effective_metadata
                .subtitle
                .as_ref()
                .map(|value| value.value.clone())
                .unwrap_or_default(),
            inventory_title: private.then_some(inventory_title),
            inventory_subtitle: private.then_some(inventory_subtitle),
            identity_link: item.identity_link,
            domain: PresentedModuleData {
                module: item.domain.module,
                schema_version: item.domain.schema_version,
                payload: private.then_some(item.domain.payload),
            },
            identity: presented_identity(item.identity, &effective_metadata),
            translations: item.translations,
            identifiers: item.identifiers,
            specimens: item
                .specimens
                .into_iter()
                .map(|specimen| PresentedSpecimen::from_stored(specimen, private))
                .collect(),
            wishlist: item.wishlist,
            accuraterip,
            captures: item
                .captures
                .into_iter()
                .map(|capture| {
                    let origin = origins.remove(&capture.id);
                    PresentedCapture::for_role(capture, role, origin)
                })
                .collect(),
            assets: asset_states
                .into_iter()
                .map(|state| PresentedAsset::from_state(state, role))
                .collect(),
            primary_artwork,
            effective_metadata,
            deleted: item.deleted,
            updated_at: item.updated_at,
            presentation,
            effective_permissions,
            content_permissions,
        })
    }

    pub fn save_item_edit(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemEditCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, expected, command.clone());
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        if command.domain_edit.module != eligibility.owner {
            return Err(Error::Invalid(format!(
                "domain edit owner {} conflicts with collection owner {}",
                command.domain_edit.module.0, eligibility.owner.0
            )));
        }
        let current_domain = match self.reader.item(id) {
            Ok(previous) => {
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "moving items across collections is not supported".into(),
                    ));
                }
                if previous.deleted {
                    return Err(Error::Conflict);
                }
                self.validate_owned_domain(&eligibility, &previous.domain)?;
                previous.domain
            }
            Err(Error::NotFound) if expected == Revision(0) => ModuleData {
                module: eligibility.owner.clone(),
                schema_version: eligibility.schema_version,
                payload: RawJson::from_json("{}")?,
            },
            Err(error) => return Err(error),
        };
        let domain = self.modules.edit(&current_domain, command.domain_edit)?;
        self.save_item_with_receipt(
            actor,
            id,
            SaveItemCommand {
                collection_id: command.collection_id,
                title: command.title,
                subtitle: command.subtitle,
                identity_link: command.identity_link,
                domain,
                identity: command.identity,
                translations: command.translations,
                identifiers: command.identifiers,
                wishlist: command.wishlist,
            },
            expected,
            context,
            ("item.edit", &request),
        )
    }
    pub fn save_item(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, expected, command.clone());
        self.save_item_with_receipt(
            actor,
            id,
            command,
            expected,
            context,
            ("item.save", &request),
        )
    }

    fn save_item_with_receipt<Request: Serialize>(
        &self,
        actor: &Principal,
        id: ItemId,
        command: SaveItemCommand,
        expected: Revision,
        context: &CommandContext,
        receipt: (&str, &Request),
    ) -> Result<Item> {
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        self.validate_owned_domain(&eligibility, &command.domain)?;
        let (
            lifecycle,
            specimens,
            captures,
            assets,
            metadata,
            deleted,
            revision,
            updated_at,
            purchase_orders,
        ) = match self.reader.item(id) {
            Ok(previous) => {
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "moving items across collections is not supported".into(),
                    ));
                }
                if previous.deleted {
                    return Err(Error::Conflict);
                }
                self.validate_owned_domain(&eligibility, &previous.domain)?;
                (
                    previous.lifecycle,
                    previous.specimens,
                    previous.captures,
                    previous.assets,
                    previous.metadata,
                    previous.deleted,
                    previous.revision,
                    previous.updated_at,
                    previous.purchase_orders,
                )
            }
            Err(Error::NotFound) => (
                ItemLifecycle::default(),
                vec![],
                vec![],
                vec![],
                MetadataState::default(),
                false,
                Revision(0),
                Utc::now(),
                vec![],
            ),
            Err(error) => return Err(error),
        };
        let item = Item {
            purchase_orders,
            lifecycle,
            id,
            collection_id: command.collection_id,
            revision,
            title: command.title,
            subtitle: command.subtitle,
            identity_link: command.identity_link,
            domain: command.domain,
            identity: command.identity,
            translations: command.translations,
            identifiers: command.identifiers,
            specimens,
            wishlist: command.wishlist,
            captures,
            assets,
            metadata,
            deleted,
            updated_at,
        };
        item.validate()?;
        self.execute_command(actor, context, receipt.0, receipt.1, |effects| {
            effects.save(item, expected)
        })
    }

    fn update_inventory<Request: Serialize>(
        &self,
        actor: &Principal,
        target: (ItemId, Revision),
        context: &CommandContext,
        operation: &str,
        request: &Request,
        change: impl FnOnce(&mut Item) -> Result<()>,
    ) -> Result<Item> {
        let (id, expected) = target;
        let mut item = self.reader.item(id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        self.execute_command(actor, context, operation, request, move |effects| {
            // A request made from an older version is a revision clash, never
            // a rule refusal: the rules below are checked against the version
            // the person saw. Rule refusals are `Invalid` with a sentence, so
            // the page can tell them apart from a clash.
            if item.revision != expected {
                return Err(Error::Conflict);
            }
            if item.deleted {
                return Err(Error::Invalid(
                    "This entry is removed. Restore it to change its copies.".into(),
                ));
            }
            change(&mut item)?;
            item.validate()?;
            effects.save(item, expected)
        })
    }

    pub fn create_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        expected: Revision,
        details: SpecimenDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_specimen_details(&details)?;
        if details.possession == Possession::Lent {
            return Err(Error::Invalid(
                "a new specimen cannot be lent without starting a loan".into(),
            ));
        }
        let specimen_id = deterministic_specimen_id(actor.user_id, context.key());
        let request = (id, expected, specimen_id, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.create",
            &request,
            move |item| {
                item.specimens.push(Specimen {
                    id: specimen_id,
                    label: details.label,
                    condition: details.condition,
                    ownership: details.ownership.into(),
                    possession: details.possession,
                    components: vec![],
                    acquisition: details.acquisition,
                    private_notes: details.private_notes,
                    loans: vec![],
                });
                Ok(())
            },
        )
    }

    pub fn update_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        details: SpecimenDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_specimen_details(&details)?;
        let request = (id, specimen_id, expected, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.update",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if matches!(specimen.ownership, Ownership::Disposed { .. }) {
                    return Err(Error::Invalid(
                        "disposed specimens are corrected through the disposal command".into(),
                    ));
                }
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none())
                    && details.possession != Possession::Lent
                {
                    return Err(Error::Invalid(
                        "an active loan keeps possession lent until it is returned".into(),
                    ));
                }
                if !specimen.loans.iter().any(|loan| loan.returned_at.is_none())
                    && details.possession == Possession::Lent
                {
                    return Err(Error::Invalid(
                        "start a loan before setting possession to lent".into(),
                    ));
                }
                specimen.label = details.label;
                specimen.condition = details.condition;
                specimen.ownership = details.ownership.into();
                specimen.possession = details.possession;
                specimen.acquisition = details.acquisition;
                specimen.private_notes = details.private_notes;
                Ok(())
            },
        )
    }

    pub fn create_component(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        details: ComponentDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        validate_component_details(&details)?;
        let component_id = deterministic_component_id(actor.user_id, context.key());
        let carrier_id = details
            .carrier
            .as_ref()
            .map(|_| deterministic_carrier_id(actor.user_id, context.key()));
        let request = (
            id,
            specimen_id,
            component_id,
            carrier_id,
            expected,
            details.clone(),
        );
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.create",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                specimen.components.push(Component {
                    id: component_id,
                    label: details.label,
                    kind: details.kind,
                    position: details.position,
                    carrier: details.carrier.map(|carrier| Carrier {
                        id: carrier_id.expect("carrier identity was derived"),
                        label: carrier.label,
                        kind: carrier.kind,
                    }),
                    migration_provenance: None,
                });
                specimen
                    .components
                    .sort_by_key(|component| component.position);
                Ok(())
            },
        )
    }

    pub fn update_component(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, ComponentId),
        expected: Revision,
        details: ComponentDetails,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, component_id) = target;
        validate_component_details(&details)?;
        let new_carrier_id = deterministic_carrier_id(actor.user_id, context.key());
        let request = (id, specimen_id, component_id, expected, details.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.update",
            &request,
            move |item| {
                let current = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == component_id)
                    })
                    .cloned()
                    .ok_or(Error::NotFound)?;
                if current.carrier.is_some()
                    && details.carrier.is_none()
                    && item.captures.iter().any(|capture| {
                        capture.association.carrier_id
                            == current.carrier.as_ref().map(|carrier| carrier.id)
                    })
                {
                    return Err(Error::Invalid(
                        "Imported files belong to this part, so it must stay a kind that holds data."
                            .into(),
                    ));
                }
                let specimen = specimen_mut(item, specimen_id)?;
                let component = specimen
                    .components
                    .iter_mut()
                    .find(|component| component.id == component_id)
                    .ok_or(Error::NotFound)?;
                let carrier_id = component
                    .carrier
                    .as_ref()
                    .map(|carrier| carrier.id)
                    .unwrap_or(new_carrier_id);
                component.label = details.label;
                component.kind = details.kind;
                component.position = details.position;
                component.carrier = details.carrier.map(|carrier| Carrier {
                    id: carrier_id,
                    label: carrier.label,
                    kind: carrier.kind,
                });
                specimen
                    .components
                    .sort_by_key(|component| component.position);
                Ok(())
            },
        )
    }

    pub fn remove_component(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        component_id: ComponentId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let request = (id, specimen_id, component_id, expected);
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "component.remove",
            &request,
            move |item| {
                let component = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == component_id)
                    })
                    .ok_or(Error::NotFound)?;
                let carrier_id = component.carrier.as_ref().map(|carrier| carrier.id);
                if item.captures.iter().any(|capture| {
                    capture.association.component_id == Some(component_id)
                        || carrier_id.is_some_and(|carrier_id| {
                            capture.association.carrier_id == Some(carrier_id)
                        })
                }) || item
                    .assets
                    .iter()
                    .any(|asset| asset.subject == AssetSubject::Component { component_id })
                {
                    return Err(Error::Invalid(
                        "Imported files or attachments belong to this part, so it can't be removed."
                            .into(),
                    ));
                }
                let specimen = specimen_mut(item, specimen_id)?;
                specimen
                    .components
                    .retain(|component| component.id != component_id);
                Ok(())
            },
        )
    }

    pub fn start_loan(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        command: StartLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        if command.contact.trim().is_empty()
            || command.contact.len() > 4096
            || command.due_at.is_some_and(|due| due < command.lent_at)
        {
            return Err(Error::Invalid("loan details are invalid".into()));
        }
        let loan_id = deterministic_loan_id(actor.user_id, context.key());
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.start",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if matches!(specimen.ownership, Ownership::Disposed { .. }) {
                    return Err(Error::Invalid("A copy that is gone can't be lent.".into()));
                }
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "This copy is already lent. Mark it as returned first.".into(),
                    ));
                }
                specimen.loans.push(Loan {
                    id: loan_id,
                    contact: command.contact,
                    lent_at: command.lent_at,
                    due_at: command.due_at,
                    returned_at: None,
                });
                specimen.possession = Possession::Lent;
                Ok(())
            },
        )
    }

    pub fn return_loan(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, LoanId),
        expected: Revision,
        command: ReturnLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, loan_id) = target;
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.return",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let loan = specimen
                    .loans
                    .iter_mut()
                    .find(|loan| loan.id == loan_id)
                    .ok_or(Error::NotFound)?;
                if loan.returned_at.is_some() {
                    return Err(Error::Invalid("This loan was already returned.".into()));
                }
                if command.returned_at < loan.lent_at {
                    return Err(Error::Invalid(
                        "The return date is before the day it was lent.".into(),
                    ));
                }
                loan.returned_at = Some(command.returned_at);
                specimen.possession = command.possession.into();
                Ok(())
            },
        )
    }

    pub fn correct_loan(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId, LoanId),
        expected: Revision,
        command: CorrectLoanCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id, loan_id) = target;
        if command.contact.trim().is_empty() || command.contact.len() > 4096 {
            return Err(Error::Invalid("Say who has the copy.".into()));
        }
        if command.due_at.is_some_and(|due| due < command.lent_at) {
            return Err(Error::Invalid(
                "The due date is before the day it was lent.".into(),
            ));
        }
        if command
            .returned_at
            .is_some_and(|returned| returned < command.lent_at)
        {
            return Err(Error::Invalid(
                "The return date is before the day it was lent.".into(),
            ));
        }
        let request = (id, specimen_id, loan_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "loan.correct",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let other_active = specimen
                    .loans
                    .iter()
                    .any(|loan| loan.id != loan_id && loan.returned_at.is_none());
                let disposed = matches!(specimen.ownership, Ownership::Disposed { .. });
                let loan = specimen
                    .loans
                    .iter_mut()
                    .find(|loan| loan.id == loan_id)
                    .ok_or(Error::NotFound)?;
                let reopening = loan.returned_at.is_some() && command.returned_at.is_none();
                if loan.returned_at.is_none() && command.returned_at.is_some() {
                    return Err(Error::Invalid(
                        "Use Mark as returned to record a return.".into(),
                    ));
                }
                if reopening && (other_active || disposed) {
                    return Err(Error::Invalid(
                        "This loan can't be current again: the copy is lent to someone else or is gone."
                            .into(),
                    ));
                }
                loan.contact = command.contact;
                loan.lent_at = command.lent_at;
                loan.due_at = command.due_at;
                loan.returned_at = command.returned_at;
                if reopening {
                    specimen.possession = Possession::Lent;
                }
                Ok(())
            },
        )
    }

    pub fn dispose_specimen(
        &self,
        actor: &Principal,
        id: ItemId,
        specimen_id: SpecimenId,
        expected: Revision,
        command: DisposeSpecimenCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        if command.reason.trim().is_empty() || command.reason.len() > 4096 {
            return Err(Error::Invalid(
                "disposal reason is required and bounded".into(),
            ));
        }
        let request = (id, specimen_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.dispose",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "Mark the loan as returned before recording that this copy is gone.".into(),
                    ));
                }
                // The first record keeps how the copy was held, so it can be
                // undone exactly; a correction keeps what the first kept.
                let before = match &specimen.ownership {
                    Ownership::Disposed { before, .. } => before.clone(),
                    held => Some(HoldingBefore {
                        ownership: held.active().ok_or(Error::Conflict)?,
                        possession: specimen.possession.clone(),
                    }),
                };
                specimen.ownership = Ownership::Disposed {
                    date: command.date,
                    reason: command.reason,
                    before,
                };
                specimen.possession = command.possession.into();
                Ok(())
            },
        )
    }

    /// Undo a record that a copy is gone: the copy is held again exactly as
    /// it was before. Its parts, loans and purchase details were never
    /// changed by the record. A disposal recorded before the earlier state
    /// was kept needs the person to say how the copy is held now.
    pub fn undo_disposal(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId),
        expected: Revision,
        command: UndoDisposalCommand,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id) = target;
        let request = (id, specimen_id, expected, command.clone());
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.undo_disposal",
            &request,
            move |item| {
                let specimen = specimen_mut(item, specimen_id)?;
                let Ownership::Disposed { before, .. } = &specimen.ownership else {
                    return Err(Error::Invalid("This copy isn't recorded as gone.".into()));
                };
                let (ownership, possession) = match (before, command.ownership, command.possession)
                {
                    (Some(before), _, _) => (before.ownership, before.possession.clone()),
                    (None, Some(ownership), Some(possession)) => (ownership, possession.into()),
                    (None, _, _) => {
                        return Err(Error::Invalid(
                            "This copy was recorded as gone before its earlier state was kept. Say whether you own it and where it is."
                                .into(),
                        ));
                    }
                };
                specimen.ownership = ownership.into();
                specimen.possession = possession;
                Ok(())
            },
        )
    }

    /// Delete a copy's record for good: its parts, loans and purchase
    /// details. Imported files, attachments and the entry's other copies are
    /// never touched, so a copy that files or attachments belong to, or that
    /// is lent out, is refused with what to do first.
    pub fn delete_specimen(
        &self,
        actor: &Principal,
        target: (ItemId, SpecimenId),
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Item> {
        let (id, specimen_id) = target;
        let request = (id, specimen_id, expected);
        self.update_inventory(
            actor,
            (id, expected),
            context,
            "specimen.delete",
            &request,
            move |item| {
                let specimen = item
                    .specimens
                    .iter()
                    .find(|specimen| specimen.id == specimen_id)
                    .ok_or(Error::NotFound)?;
                if specimen.loans.iter().any(|loan| loan.returned_at.is_none()) {
                    return Err(Error::Invalid(
                        "This copy is lent out. Mark it as returned before deleting it, so you don't lose track of who has it."
                            .into(),
                    ));
                }
                let components = specimen
                    .components
                    .iter()
                    .map(|component| component.id)
                    .collect::<std::collections::BTreeSet<_>>();
                let carriers = specimen
                    .components
                    .iter()
                    .filter_map(|component| component.carrier.as_ref().map(|carrier| carrier.id))
                    .collect::<std::collections::BTreeSet<_>>();
                if item.captures.iter().any(|capture| {
                    capture.association.specimen_id == Some(specimen_id)
                        || capture
                            .association
                            .component_id
                            .is_some_and(|id| components.contains(&id))
                        || capture
                            .association
                            .carrier_id
                            .is_some_and(|id| carriers.contains(&id))
                }) {
                    return Err(Error::Invalid(
                        "Imported files belong to this copy. Delete them on the Files tab, which can delete the copy with them."
                            .into(),
                    ));
                }
                if item.assets.iter().any(|asset| match asset.subject {
                    AssetSubject::Specimen { specimen_id: owner } => owner == specimen_id,
                    AssetSubject::Component { component_id } => components.contains(&component_id),
                    _ => false,
                }) {
                    return Err(Error::Invalid(
                        "Attachments belong to this copy or its parts. Delete them on the Attachments tab first."
                            .into(),
                    ));
                }
                item.specimens.retain(|specimen| specimen.id != specimen_id);
                Ok(())
            },
        )
    }
    pub fn adapt_wave1_item_save(
        &self,
        actor: &Principal,
        path_id: ItemId,
        item: Item,
        expected: Revision,
    ) -> Result<SaveItemCommand> {
        if path_id != item.id {
            return Err(Error::Invalid("item ID mismatch".into()));
        }
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        match self.reader.item(path_id) {
            Ok(current) => {
                let current_eligibility =
                    self.content_write_eligibility(actor, current.collection_id)?;
                self.validate_owned_domain(&current_eligibility, &current.domain)?;
                let submitted_owned = serde_json::to_value((
                    item.revision,
                    &item.specimens,
                    &item.captures,
                    &item.assets,
                    &item.metadata,
                    &item.lifecycle,
                    item.deleted,
                    item.updated_at,
                ))
                .map_err(|error| Error::Invalid(error.to_string()))?;
                let canonical_owned = serde_json::to_value((
                    current.revision,
                    &current.specimens,
                    &current.captures,
                    &current.assets,
                    &current.metadata,
                    &current.lifecycle,
                    current.deleted,
                    current.updated_at,
                ))
                .map_err(|error| Error::Storage(error.to_string()))?;
                if item.collection_id != current.collection_id
                    || expected != current.revision
                    || submitted_owned != canonical_owned
                {
                    return Err(Error::Invalid(
                        "This save changes server-owned fields. Refresh and try again.".into(),
                    ));
                }
            }
            Err(Error::NotFound)
                if expected == Revision(0)
                    && item.revision == Revision(0)
                    && item.specimens.is_empty()
                    && item.captures.is_empty()
                    && item.assets.is_empty()
                    && !item.deleted
                    && serde_json::to_value(&item.lifecycle)
                        .map_err(|error| Error::Invalid(error.to_string()))?
                        == serde_json::to_value(ItemLifecycle::default())
                            .map_err(|error| Error::Invalid(error.to_string()))?
                    && serde_json::to_value(&item.metadata)
                        .map_err(|error| Error::Invalid(error.to_string()))?
                        == serde_json::to_value(MetadataState::default())
                            .map_err(|error| Error::Storage(error.to_string()))? => {}
            Err(Error::NotFound) => {
                return Err(Error::Invalid(
                    "A new entry cannot include server-owned fields.".into(),
                ));
            }
            Err(error) => return Err(error),
        }
        Ok(item.into())
    }
    fn capture_read_role(
        &self,
        actor: &Principal,
        capture: &Capture,
        download: bool,
    ) -> Result<Role> {
        let role = self.authorize(actor, capture.collection_id, Action::Browse)?;
        if let Some(id) = capture.association.item_id {
            let item = self.reader.item(id)?;
            if item.lifecycle.has_pending_capture(capture.id) {
                return Err(Error::NotFound);
            }
            if item.deleted && (role == Role::Viewer || download) {
                return Err(if role == Role::Viewer {
                    Error::Forbidden
                } else {
                    Error::NotFound
                });
            }
        }
        Ok(role)
    }

    pub fn capture(&self, actor: &Principal, id: CaptureId) -> Result<PresentedCapture> {
        let capture = self.reader.capture(id)?;
        let role = self.capture_read_role(actor, &capture, false)?;
        let origin = self
            .capture_origins(role, &[capture.id])?
            .remove(&capture.id);
        Ok(PresentedCapture::for_role(capture, role, origin))
    }
    /// Where these captures' files came from, for anyone but a viewer.
    pub(crate) fn capture_origins(
        &self,
        role: Role,
        captures: &[CaptureId],
    ) -> Result<std::collections::BTreeMap<CaptureId, CaptureSource>> {
        if role == Role::Viewer || captures.is_empty() {
            return Ok(Default::default());
        }
        self.provisional_imports
            .import_sources_for_captures(captures)
    }

    /// The Video archive screens read and edit captures directly. Other
    /// collection types reach theirs through entry and import flows.
    pub fn video_capture(&self, actor: &Principal, id: CaptureId) -> Result<PresentedCapture> {
        let capture = self.capture(actor, id)?;
        self.ensure_video_collection(capture.collection_id)?;
        Ok(capture)
    }

    /// Edits an existing Video capture; imports create captures.
    pub fn save_video_capture(
        &self,
        actor: &Principal,
        id: CaptureId,
        command: SaveCaptureCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Capture> {
        let current = self.reader.capture(id)?;
        self.ensure_video_collection(current.collection_id)?;
        if expected == Revision(0) {
            return Err(Error::NotFound);
        }
        self.save_capture(actor, id, command, expected, context)
    }
    /// The capture routes serve Video archives only. Other collection types
    /// reach their captures through their own entry and import flows.
    fn ensure_video_collection(&self, collection: CollectionId) -> Result<()> {
        if self.is_video_collection(collection)? {
            Ok(())
        } else {
            Err(Error::NotFound)
        }
    }

    pub fn is_video_collection(&self, collection: CollectionId) -> Result<bool> {
        Ok(
            matches!(self.reader.collection(collection)?.binding, CollectionBinding::Assigned { module } if module.0 == collector_modules::video::MODULE),
        )
    }

    pub fn inbox_accepts_selected_files(&self, collection: CollectionId) -> Result<bool> {
        let CollectionBinding::Assigned { module } = self.reader.collection(collection)?.binding
        else {
            return Ok(false);
        };
        Ok(self
            .modules
            .ingest_policy(&module)
            .is_ok_and(|policy| policy.accepts_selected_inbox_files))
    }

    pub fn captures_page(
        &self,
        actor: &Principal,
        collection: CollectionId,
        after: Option<CaptureId>,
        limit: u16,
    ) -> Result<Page<CaptureSummary>> {
        let role = self.authorize(actor, collection, Action::Browse)?;
        self.ensure_video_collection(collection)?;
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid("Page size must be 1–100".into()));
        }
        let page = self
            .reader
            .captures_page(collection, after, limit, role != Role::Viewer)?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|capture| capture_summary(capture, role))
                .collect(),
            next_cursor: page.next_cursor,
        })
    }

    pub fn capture_file(
        &self,
        actor: &Principal,
        id: CaptureId,
        representation: RepresentationId,
        index: usize,
    ) -> Result<MediaResource> {
        let capture = self.reader.capture(id)?;
        let role = self.capture_read_role(actor, &capture, true)?;
        self.ensure_video_collection(capture.collection_id)?;
        let file = capture
            .representations
            .iter()
            .find(|value| value.id == representation)
            .and_then(|value| value.files.get(index))
            .ok_or(Error::NotFound)?;
        if role == Role::Viewer && file.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        let scope = PackageScope::Representation(representation);
        let inventory = self
            .processing
            .package_inventory(capture.collection_id, scope)?;
        let member = inventory.files.get(index).ok_or(Error::NotFound)?;
        Ok(MediaResource {
            visibility: file.visibility,
            length: file.bytes.0,
            digest: file.digest.clone(),
            download_name: file.name.clone(),
            media_type: "application/octet-stream".into(),
            reader: self
                .processing
                .package_file(capture.collection_id, scope, member.id)?,
        })
    }

    pub fn work(&self, actor: &Principal, id: WorkId) -> Result<Work> {
        let work = self.reader.work(id)?;
        self.authorize(actor, work.collection_id, Action::Browse)?;
        Ok(work)
    }
    pub fn save_work(
        &self,
        actor: &Principal,
        id: WorkId,
        command: SaveWorkCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Work> {
        let request = (id, expected, command.clone());
        self.content_write_eligibility(actor, command.collection_id)?;
        let (revision, migration_provenance, deleted, updated_at) = match self.reader.work(id) {
            Ok(previous) => {
                self.content_write_eligibility(actor, previous.collection_id)?;
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid("work cannot move across collections".into()));
                }
                (
                    previous.revision,
                    previous.migration_provenance,
                    previous.deleted,
                    previous.updated_at,
                )
            }
            Err(Error::NotFound) => (Revision(0), vec![], false, Utc::now()),
            Err(error) => return Err(error),
        };
        let work = Work {
            id,
            collection_id: command.collection_id,
            revision,
            provisional: command.provisional,
            title: command.title,
            translations: command.translations,
            identifiers: command.identifiers,
            migration_provenance,
            deleted,
            updated_at,
        };
        work.validate()?;
        self.execute_command(actor, context, "work.save", &request, |effects| {
            effects.save_work(work, expected)
        })
    }
    pub fn edition(&self, actor: &Principal, id: EditionId) -> Result<Edition> {
        let edition = self.reader.edition(id)?;
        self.authorize(actor, edition.collection_id, Action::Browse)?;
        Ok(edition)
    }
    pub fn save_edition(
        &self,
        actor: &Principal,
        id: EditionId,
        command: SaveEditionCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Edition> {
        let request = (id, expected, command.clone());
        self.content_write_eligibility(actor, command.collection_id)?;
        let (revision, migration_provenance, deleted, updated_at) = match self.reader.edition(id) {
            Ok(previous) => {
                self.content_write_eligibility(actor, previous.collection_id)?;
                if previous.collection_id != command.collection_id {
                    return Err(Error::Invalid(
                        "edition cannot move across collections".into(),
                    ));
                }
                (
                    previous.revision,
                    previous.migration_provenance,
                    previous.deleted,
                    previous.updated_at,
                )
            }
            Err(Error::NotFound) => (Revision(0), vec![], false, Utc::now()),
            Err(error) => return Err(error),
        };
        let edition = Edition {
            id,
            collection_id: command.collection_id,
            revision,
            work_id: command.work_id,
            provisional: command.provisional,
            title: command.title,
            expected_components: command.expected_components,
            identifiers: command.identifiers,
            migration_provenance,
            deleted,
            updated_at,
        };
        edition.validate()?;
        self.execute_command(actor, context, "edition.save", &request, |effects| {
            effects.save_edition(edition, expected)
        })
    }
    pub fn save_capture(
        &self,
        actor: &Principal,
        id: CaptureId,
        command: SaveCaptureCommand,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<Capture> {
        let request = (id, expected, command.clone());
        let (revision, created_at, representations, purchase, dvd_selections) =
            match self.reader.capture(id) {
                Ok(previous) => {
                    self.content_write_eligibility(actor, previous.collection_id)?;
                    if previous.collection_id != command.collection_id {
                        return Err(Error::Invalid(
                            "capture cannot move across collections".into(),
                        ));
                    }
                    if let Some(item) = previous.association.item_id
                        && self.reader.item(item)?.lifecycle.has_pending_capture(id)
                    {
                        return Err(Error::NotFound);
                    }
                    (
                        previous.revision,
                        previous.created_at,
                        previous.representations,
                        previous.purchase,
                        previous.dvd_selections,
                    )
                }
                Err(Error::NotFound) => (Revision(0), Utc::now(), vec![], None, vec![]),
                Err(error) => return Err(error),
            };
        self.content_write_eligibility(actor, command.collection_id)?;
        let capture = Capture {
            dvd_selections,
            supplied_source: command.supplied_source,
            purchase,
            id,
            collection_id: command.collection_id,
            revision,
            association: command.association,
            created_at,
            representations,
        };
        capture.validate()?;
        self.execute_command(actor, context, "capture.save", &request, |effects| {
            effects.save_capture(capture, expected)
        })
    }
    pub fn evidence(&self, actor: &Principal, id: ItemId) -> Result<Vec<PresentedEvidence>> {
        let item = self.reader.item(id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let private = role != Role::Viewer;
        Ok(self
            .reader
            .evidence(id)?
            .into_iter()
            .map(|evidence| PresentedEvidence {
                id: evidence.id,
                item_id: evidence.item_id,
                representation_id: evidence.representation_id,
                kind: evidence.kind,
                outcome: evidence.outcome,
                created_at: evidence.created_at,
                inputs: private.then_some(evidence.inputs),
                implementation: private.then_some(evidence.implementation),
                implementation_version: private.then_some(evidence.implementation_version),
                catalog: if private { evidence.catalog } else { None },
                details: private.then_some(evidence.details),
                provenance_limitation: Some(
                    "Recorded by an older version; source details are incomplete.".into(),
                ),
            })
            .collect())
    }
    pub fn processing_summaries(
        &self,
        actor: &Principal,
        query: ProcessingQuery,
    ) -> Result<Page<ProcessingSummary>> {
        query.validate()?;
        self.authorize(actor, query.collection_id, Action::Curate)?;
        let current_source = self
            .processing
            .recorded_source(query.collection_id, query.source)?;
        let page = self.processing.grouped_observations(&query)?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|group| self.present_processing_group(group, &current_source))
                .collect::<Result<Vec<_>>>()?,
            next_cursor: page.next_cursor,
        })
    }

    pub fn capture_processing_summaries(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        representation_id: RepresentationId,
        after: Option<ObservationId>,
        limit: u16,
    ) -> Result<Page<ProcessingSummary>> {
        let capture = self.reader.capture(capture_id)?;
        if !capture
            .representations
            .iter()
            .any(|representation| representation.id == representation_id)
        {
            return Err(Error::NotFound);
        }
        self.authorize(actor, capture.collection_id, Action::Curate)?;
        let source = PackageScope::Representation(representation_id);
        let source_fingerprint = self
            .processing
            .recorded_source(capture.collection_id, source)?;
        self.processing_summaries(
            actor,
            ProcessingQuery {
                collection_id: capture.collection_id,
                source,
                source_fingerprint,
                operation: None,
                after,
                limit,
            },
        )
    }
    pub fn activity(&self, actor: &Principal, id: ItemId) -> Result<serde_json::Value> {
        let item = self.reader.item(id)?;
        self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        self.content.activity(actor.user_id, id)
    }
    pub fn save_activity(
        &self,
        actor: &Principal,
        id: ItemId,
        value: serde_json::Value,
        context: &CommandContext,
    ) -> Result<()> {
        let item = self.reader.item(id)?;
        self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::Conflict);
        }
        if serde_json::to_vec(&value)
            .map_err(|error| Error::Invalid(error.to_string()))?
            .len()
            > 8192
        {
            return Err(Error::Invalid("activity too large".into()));
        }
        let request = (id, value.clone());
        self.execute_command(actor, context, "activity.save", &request, |effects| {
            effects.save_activity(actor.user_id, id, value)
        })
    }
    pub fn representation(
        &self,
        actor: &Principal,
        item_id: ItemId,
        representation: RepresentationId,
        index: usize,
    ) -> Result<MediaResource> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(actor, item.collection_id, Action::Browse)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        let resource = self
            .content
            .representation(item_id, representation, index)?;
        if resource.visibility == Visibility::Curators && role == Role::Viewer {
            return Err(Error::Forbidden);
        }
        Ok(resource)
    }
    pub fn asset(
        &self,
        actor: &Principal,
        item_id: ItemId,
        asset_id: AssetId,
        thumbnail: bool,
    ) -> Result<MediaResource> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(
            actor,
            item.collection_id,
            if item.deleted {
                Action::Curate
            } else {
                Action::Browse
            },
        )?;
        let state = self
            .content
            .asset_states_for_item(item_id)?
            .into_iter()
            .find(|state| state.asset.id == asset_id && !state.deleted)
            .ok_or(Error::NotFound)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        self.content
            .asset_resource(asset_id, thumbnail, state.revision)
    }
    pub fn asset_presented(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
    ) -> Result<PresentedAsset> {
        let state = self.content.asset_state(asset_id)?;
        if state.collection_id != collection_id || state.deleted {
            return Err(Error::NotFound);
        }
        let role = self.asset_read_role(actor, collection_id, state.asset.subject)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn asset_resource(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
        thumbnail: bool,
        expected_revision: Option<Revision>,
    ) -> Result<MediaResource> {
        let state = self.content.asset_state(asset_id)?;
        if state.collection_id != collection_id {
            return Err(Error::NotFound);
        }
        // A picture hidden with the older archive action stays hidden, except
        // its thumbnail for curators, so they can see what they are about to
        // delete. Anyone else is told it doesn't exist.
        if state.deleted
            && !(thumbnail && self.authorize(actor, collection_id, Action::Curate).is_ok())
        {
            return Err(Error::NotFound);
        }
        let role = self.asset_read_role(actor, collection_id, state.asset.subject)?;
        if role == Role::Viewer && state.asset.visibility == Visibility::Curators {
            return Err(Error::Forbidden);
        }
        if expected_revision.is_some_and(|revision| revision != state.revision) {
            return Err(Error::Conflict);
        }
        self.content
            .asset_resource(asset_id, thumbnail, state.revision)
    }
    pub fn create_asset(
        &self,
        actor: &Principal,
        command: CreateAssetCommand,
        bytes: &[u8],
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        let role = self.authorize(actor, command.collection_id, Action::Curate)?;
        validate_asset_upload(&command.kind, &command.alt_text, bytes)?;
        self.content_write_eligibility(actor, command.collection_id)?;
        let subject_collection = self.content.asset_subject_collection(command.subject)?;
        if subject_collection != command.collection_id {
            return Err(Error::Invalid(
                "asset subject is outside the selected collection".into(),
            ));
        }
        let asset_id = deterministic_new_asset_id(actor.user_id, context.key());
        let request = (asset_id, command.clone(), Digest::sha256(bytes));
        let state = self.execute_command(actor, context, "asset.create", &request, |effects| {
            effects.create_asset(asset_id, command, bytes, AssetWriteContext::Manual)
        })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn update_asset(
        &self,
        actor: &Principal,
        asset_id: AssetId,
        expected: Revision,
        command: UpdateAssetCommand,
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        if command.alt_text.len() > 4096 {
            return Err(Error::Invalid("alt text exceeds upload limit".into()));
        }
        let current = self.content.asset_state(asset_id)?;
        let role = self.authorize(actor, current.collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, current.collection_id)?;
        if current.deleted {
            return Err(Error::NotFound);
        }
        let request = (asset_id, expected, command.clone());
        let state = self.execute_command(actor, context, "asset.update", &request, |effects| {
            effects.update_asset(asset_id, expected, command.visibility, command.alt_text)
        })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    pub fn tombstone_asset(
        &self,
        actor: &Principal,
        asset_id: AssetId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<PresentedAsset> {
        let current = self.content.asset_state(asset_id)?;
        let role = self.authorize(actor, current.collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, current.collection_id)?;
        if current.deleted {
            return Err(Error::NotFound);
        }
        let request = (asset_id, expected);
        let state =
            self.execute_command(actor, context, "asset.tombstone", &request, |effects| {
                effects.tombstone_asset(asset_id, expected)
            })?;
        Ok(PresentedAsset::from_state(state, role))
    }
    /// Photos, scans and documents of an entry that were hidden with the older
    /// archive action. Their files still take space, so curators can find and
    /// delete them. Hidden covers are left out: Find cover art can still bring
    /// them back.
    pub fn hidden_attachments(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<Vec<HiddenAttachment>> {
        self.hidden_assets(actor, item_id, false)
    }
    /// Covers of an entry hidden with the older archive action, still taking
    /// space, so curators can delete them from the Identity tab. Curators
    /// only.
    pub fn hidden_covers(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<Vec<HiddenAttachment>> {
        self.hidden_assets(actor, item_id, true)
    }
    fn hidden_assets(
        &self,
        actor: &Principal,
        item_id: ItemId,
        covers: bool,
    ) -> Result<Vec<HiddenAttachment>> {
        let item = self.reader.item(item_id)?;
        let role = self.authorize(actor, item.collection_id, Action::Curate)?;
        self.content
            .asset_states_for_item(item_id)?
            .into_iter()
            .filter(|state| {
                state.deleted
                    && state.collection_id == item.collection_id
                    && (state.asset.kind == AssetKind::Cover) == covers
            })
            .map(|state| {
                let frees_bytes = self.content.asset_purge_bytes(state.asset.id)?;
                Ok(HiddenAttachment {
                    asset: PresentedAsset::from_state(state, role),
                    frees_bytes,
                })
            })
            .collect()
    }
    /// Delete one attachment for good: its record and its stored files, so
    /// the space comes back. This can't be undone. Curators only, the same as
    /// changing or hiding an attachment.
    pub fn purge_asset(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        asset_id: AssetId,
        expected: Revision,
    ) -> Result<AssetPurgeResult> {
        self.authorize(actor, collection_id, Action::Curate)?;
        self.content_write_eligibility(actor, collection_id)?;
        self.content.purge_asset(collection_id, asset_id, expected)
    }
    pub fn publish_cover(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
        bytes: &[u8],
        alt_text: String,
        context: &CommandContext,
    ) -> Result<Item> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        let asset_id = deterministic_asset_id(actor.user_id, context.key());
        validate_asset_upload(&AssetKind::Cover, &alt_text, bytes)?;
        let request = (item_id, expected, Digest::sha256(bytes), alt_text.clone());
        self.execute_command(
            actor,
            context,
            "asset.create.compat-cover",
            &request,
            |effects| {
                effects.create_asset(
                    asset_id,
                    CreateAssetCommand {
                        collection_id: item.collection_id,
                        subject: AssetSubject::Item { item_id },
                        kind: AssetKind::Cover,
                        visibility: Visibility::Shared,
                        alt_text,
                    },
                    bytes,
                    AssetWriteContext::Item(ItemEffectContext {
                        item_id,
                        generation: item.lifecycle.generation,
                        source: ItemEffectSource::Command,
                    }),
                )
            },
        )?;
        self.reader.item(item_id)
    }
    fn authorized_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
    ) -> Result<ImportRecord> {
        let record = self.provisional_imports.import_record(id)?;
        if record.user_id != actor.user_id {
            return Err(Error::NotFound);
        }
        self.authorize(actor, record.view.collection_id, Action::Curate)?;
        Ok(record)
    }
    fn provisional_import_for_write(
        &self,
        actor: &Principal,
        id: ImportId,
    ) -> Result<(ImportRecord, ContentWriteEligibility)> {
        let record = self.authorized_provisional_import(actor, id)?;
        let eligibility = self.content_write_eligibility(actor, record.view.collection_id)?;
        Ok((record, eligibility))
    }
    pub fn create_provisional_import(
        &self,
        actor: &Principal,
        command: CreateImportCommand,
        context: &CommandContext,
    ) -> Result<ImportView> {
        let CreateImportCommand {
            collection_id,
            source,
            files,
            association,
            expected_item_revision,
        } = command;
        let eligibility = self.content_write_eligibility(actor, collection_id)?;
        let item = self.validate_import_association(collection_id, association)?;
        if let Some(item) = &item {
            self.validate_owned_domain(&eligibility, &item.domain)?;
        }
        if item.is_some() != expected_item_revision.is_some() {
            return Err(Error::Invalid(
                "an Item association requires its expected revision".into(),
            ));
        }
        if let (Some(item), Some(expected)) = (item, expected_item_revision)
            && item.revision != expected
        {
            return Err(Error::Conflict);
        }
        let request = (
            collection_id,
            source.clone(),
            files.clone(),
            association,
            expected_item_revision,
        );
        let file_audio = eligibility.owner.0 == "org.junk.music"
            && collector_modules::music::files::is_file_package(
                &files
                    .iter()
                    .map(|f| PackageFileName::new(&f.name))
                    .collect::<Result<Vec<_>>>()?,
            );
        let empty_digest = Digest::sha256(b"");
        let declared_files = files
            .into_iter()
            .map(|file| {
                let supplied_digest = file
                    .sha256
                    .map(|value| Digest::new(HashAlgorithm::Sha256, value))
                    .transpose()?;
                let digest = if file.bytes.0 == 0 {
                    if supplied_digest
                        .as_ref()
                        .is_some_and(|digest| digest != &empty_digest)
                    {
                        return Err(Error::Invalid(
                            "declared digest does not match the empty file".into(),
                        ));
                    }
                    Some(empty_digest.clone())
                } else {
                    supplied_digest
                };
                Ok(ImportDeclaredFile {
                    album_selected: None,
                    album_disc_position: None,
                    album_display_position: None,
                    visibility: file
                        .visibility
                        .unwrap_or_else(|| default_import_visibility(file_audio, &file.name)),
                    name: file.name,
                    bytes: file.bytes,
                    received_bytes: ByteLength(0),
                    digest,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let phase = if declared_files.iter().all(|file| file.bytes.0 == 0) {
            ImportPhase::Analyzing
        } else {
            ImportPhase::Staging
        };
        let now = self.authentication.now();
        let record = ImportRecord {
            user_id: actor.user_id,
            view: ImportView {
                id: ImportId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-create",
                    context.key(),
                )),
                revision: 1,
                collection_id,
                source,
                files: declared_files,
                capture_id: CaptureId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-capture",
                    context.key(),
                )),
                representation_id: RepresentationId(deterministic_inventory_uuid(
                    actor.user_id,
                    "import-representation",
                    context.key(),
                )),
                association,
                expected_item_revision,
                candidates: vec![],
                limitations: vec![],
                review: None,
                analysis_job_id: None,
                phase,
                created_at: now,
                updated_at: now,
            },
        };
        self.execute_command(actor, context, "import.create", &request, |effects| {
            effects.create_import(record).map(|record| record.view)
        })
    }
    pub fn provisional_import(&self, actor: &Principal, id: ImportId) -> Result<ImportView> {
        let mut view = self.authorized_provisional_import(actor, id)?.view;
        if view.phase == ImportPhase::Analyzing {
            view.analysis_job_id = self
                .provisional_imports
                .import_job_records(id, actor.user_id)?
                .into_iter()
                .filter(|job| job.kind == "import_analysis")
                .max_by_key(|job| {
                    (
                        matches!(
                            job.state,
                            JobState::Queued | JobState::Running | JobState::CancelRequested
                        ),
                        job.created_at,
                        job.updated_at,
                        job.id,
                    )
                })
                .map(|job| job.id)
                .or(view.analysis_job_id);
        }
        Ok(view)
    }
    pub fn stage_provisional_import_chunk(
        &self,
        actor: &Principal,
        id: ImportId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<ImportView> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        if record.view.source.kind == ImportSourceKind::Inbox {
            return Err(Error::Invalid(
                "configured inbox imports stage files on the server".into(),
            ));
        }
        self.provisional_imports
            .stage_import_chunk(id, index, offset, bytes)?;
        self.reconcile_guided_ingest(id)?;
        self.provisional_imports
            .import_record(id)
            .map(|record| record.view)
    }
    pub fn enqueue_inbox_import_staging(
        &self,
        actor: &Principal,
        id: ImportId,
        source_locator: &str,
        context: &CommandContext,
    ) -> Result<JobId> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        if record.view.source.kind != ImportSourceKind::Inbox {
            return Err(Error::Invalid(
                "only configured inbox Imports can stage from an inbox source".into(),
            ));
        }
        let job = JobId::new();
        let total_units = record.view.files.iter().map(|file| file.bytes.0).sum();
        let spec = JobSpec {
            id: job,
            user_id: actor.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: None,
            kind: "import_staging".into(),
            phase: "queued".into(),
            total_units,
            request: serde_json::json!({
                "import_id": id,
                "source_locator": source_locator,
            }),
            frozen_input: None,
        };
        self.execute_command(
            actor,
            context,
            "import.inbox.stage.enqueue",
            &(id, source_locator),
            |effects| effects.enqueue_job(spec),
        )
    }
    pub fn enqueue_import_analysis(
        &self,
        actor: &Principal,
        id: ImportId,
        module: ModuleId,
        context: &CommandContext,
    ) -> Result<JobId> {
        module.validate()?;
        let (record, eligibility) = self.provisional_import_for_write(actor, id)?;
        self.execute_command(
            actor,
            context,
            "import.analyze.enqueue",
            &(id, module.clone()),
            |effects| {
                let job = deterministic_job_id(actor.user_id, "import.analyze", context.key());
                let capability = CapabilityId::new(format!("{}.import-analysis", module.0))?;
                let contract = self.modules.capability_contract(&capability)?;
                if contract.scope != collector_modules::OperationScope::CollectionDomain
                    || contract.owner != eligibility.owner
                    || module != eligibility.owner
                {
                    return Err(Error::Invalid(
                        "import identity analysis must be owned by the collection module".into(),
                    ));
                }
                let operation_version = contract.schema_version;
                let inventory = self
                    .processing
                    .package_inventory(record.view.collection_id, PackageScope::Import(id))?;
                let source_fingerprint = self
                    .processing
                    .recorded_source(record.view.collection_id, inventory.scope)?;
                let provider = ModuleId("org.junk.providers.local-dat".into());
                let domain = record
                    .view
                    .association
                    .item_id
                    .map(|item| self.reader.item(item).map(|item| item.domain))
                    .transpose()?;
                let snapshot_id = if module.0 == "org.junk.games" {
                    let system = domain
                        .as_ref()
                        .and_then(|d| {
                            d.payload
                                .parse::<collector_modules::games::GameItemData>()
                                .ok()
                        })
                        .and_then(|d| d.platform)
                        .and_then(|p| collector_modules::games::standard_system(&p));
                    let mut compatible = vec![];
                    if let Some(system) = system {
                        for id in self
                            .processing
                            .active_game_snapshots(record.view.collection_id)?
                        {
                            let snapshot = self.processing.snapshot(SnapshotQuery {
                                collection_id: record.view.collection_id,
                                snapshot_id: id,
                            })?;
                            if game_catalog_slot(&snapshot)?.is_some_and(|slot| {
                                slot.system == system.id
                                    && slot.byte_domain == "org.junk.game.raw-bytes"
                            }) {
                                compatible.push(id);
                            }
                        }
                    }
                    (compatible.len() == 1).then(|| compatible[0])
                } else {
                    self.processing
                        .active_snapshot(record.view.collection_id, &provider)?
                };
                let mut selection = serde_json::json!({
                    "import_id": id,
                    "representation_id": record.view.representation_id,
                    "snapshot_id": snapshot_id,
                    "system": null,
                    "domain": domain,
                });
                guided_ingest::set_import_analysis_files(
                    &mut selection,
                    &module,
                    &inventory,
                    &record.view.files,
                );
                let selection = RawJson::from_value(selection);
                let selection = match self
                    .modules
                    .scan_inputs(&capability, &inventory, &selection)
                {
                    Ok(planned) if planned.blockers.is_empty() => planned.selection,
                    _ => selection, // Optional import analysis must still allow preserving unsupported bytes.
                };
                let frozen = FrozenProcessingJob {
                    collection_id: record.view.collection_id,
                    collection_binding: eligibility.binding,
                    operation: capability,
                    operation_version,
                    source: PackageScope::Import(id),
                    source_fingerprint,
                    snapshot_id,
                    observation_id: ObservationId(job.0),
                    selection,
                    created_at: self.authentication.now(),
                };
                frozen.validate()?;
                let spec = JobSpec {
                    id: job,
                    user_id: actor.user_id,
                    collection_id: Some(record.view.collection_id),
                    item_id: record.view.association.item_id,
                    kind: "import_analysis".into(),
                    phase: "queued".into(),
                    total_units: 1,
                    request: serde_json::json!({"import_id":id,"module":module}),
                    frozen_input: Some(FrozenJobInput::Processing(frozen)),
                };
                if effects.import_record(id)?.view.phase != ImportPhase::Analyzing {
                    return Err(Error::Conflict);
                }
                effects.enqueue_job(spec)
            },
        )
    }
    fn analyze_import_for_job(&self, claim: &JobClaim) -> Result<ImportView> {
        let id: ImportId = claim
            .request
            .get("import_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Storage("analysis job has no Import identity".into()))?
            .parse()
            .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
        let frozen = match claim.frozen_input.as_ref() {
            Some(FrozenJobInput::Processing(value)) => value,
            _ => {
                return Err(Error::Storage(
                    "analysis job has no frozen processing input".into(),
                ));
            }
        };
        frozen.validate()?;
        let (module, operation_version) = self.modules.capability_owner(&frozen.operation)?;
        if operation_version != frozen.operation_version
            || frozen.source != PackageScope::Import(id)
        {
            return Err(Error::Conflict);
        }
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let mut record = self.provisional_imports.import_record(id)?;
        if record.user_id != claim.user_id {
            return Err(Error::Conflict);
        }
        if record.view.phase == ImportPhase::Published
            && module.0 == "org.junk.music"
            && collector_modules::music::files::is_file_package(
                &record
                    .view
                    .files
                    .iter()
                    .map(|file| PackageFileName::new(file.name.clone()))
                    .collect::<Result<Vec<_>>>()?,
            )
        {
            return self.analyze_preserved_import_for_job(claim, frozen, record);
        }
        if record.view.phase != ImportPhase::Analyzing {
            return Err(Error::Conflict);
        }
        if record.view.collection_id != frozen.collection_id
            || !self
                .reader
                .role(claim.user_id, frozen.collection_id)?
                .allows(Action::Curate)
        {
            return Err(Error::Forbidden);
        }
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, frozen.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.collection_binding)?;
        let contract = self.modules.capability_contract(&frozen.operation)?;
        if contract.scope != collector_modules::OperationScope::CollectionDomain
            || contract.owner != eligibility.owner
            || contract.owner != module
        {
            return Err(Error::Conflict);
        }
        let inventory = self
            .processing
            .package_inventory(frozen.collection_id, frozen.source)?;
        frozen.source_fingerprint.validate_inventory(&inventory)?;
        self.report_processing_phase(claim, "validating_source")?;
        if self.fingerprint_inventory_checked(&inventory, &mut || {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                Err(Error::JobCancelled)
            } else {
                Ok(())
            }
        })? != frozen.source_fingerprint
        {
            return Err(Error::Conflict);
        }
        self.report_processing_phase(claim, "processing_files")?;
        let host = ProcessingHost {
            port: self.processing.as_ref(),
            access: PackageAccess {
                collection_id: frozen.collection_id,
                scope: frozen.source,
            },
            source_fingerprint: &frozen.source_fingerprint,
            validated_input: false,
            frozen_snapshot_id: frozen.snapshot_id,
            catalog_parsers: self.catalog_parsers.as_ref(),
            cancellation: Arc::new(ProcessingCancellation::new(
                self.jobs.clone(),
                claim.id,
                claim.claim_token.clone(),
            )),
        };
        let analyzed = self.modules.operate(
            OperationRequest {
                capability: frozen.operation.clone(),
                input: frozen.selection.clone(),
                collection_id: frozen.collection_id,
                entity: OperationEntity::Import(id),
                idempotency_key: claim.id.to_string(),
            },
            &host,
        );
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let (support, typed_result, limitations) = match analyzed {
            Ok(output) => {
                let parsed: collector_modules::ImportAnalysisSummary = output.value.parse()?;
                record.view.candidates = parsed
                    .candidates
                    .into_iter()
                    .map(|candidate| ImportCandidate {
                        key: candidate.key,
                        module: module.clone(),
                        label: candidate.label,
                        observation: candidate.observation,
                    })
                    .collect();
                record.view.limitations = parsed.limitations.clone();
                (
                    OperationSupport::Supported,
                    ModuleData {
                        module: module.clone(),
                        schema_version: operation_version,
                        payload: output.value,
                    },
                    parsed.limitations,
                )
            }
            Err(ModuleError::UnavailableCapability(limitation)) => {
                record.view.candidates.clear();
                record.view.limitations = vec![limitation.clone()];
                (
                    OperationSupport::UnavailableDependency {
                        dependency: module.0.clone(),
                        reason: limitation.clone(),
                    },
                    ModuleData {
                        module: module.clone(),
                        schema_version: operation_version,
                        payload: RawJson::from_value(serde_json::json!({"unavailable":limitation})),
                    },
                    vec![limitation],
                )
            }
            Err(error) => return Err(error.into()),
        };
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        let current =
            self.content_write_eligibility_for_user(claim.user_id, frozen.collection_id)?;
        self.validate_frozen_binding(&current, &frozen.collection_binding)?;
        let current_contract = self.modules.capability_contract(&frozen.operation)?;
        if current_contract.scope != collector_modules::OperationScope::CollectionDomain
            || current_contract.owner != current.owner
            || current_contract.owner != module
            || current_contract.schema_version != frozen.operation_version
        {
            return Err(Error::Conflict);
        }
        self.report_processing_phase(claim, "rechecking_source")?;
        if self.fingerprint_inventory_checked(&inventory, &mut || {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                Err(Error::JobCancelled)
            } else {
                Ok(())
            }
        })? != frozen.source_fingerprint
        {
            return Err(Error::Conflict);
        }
        let observation = ProcessingObservation {
            id: frozen.observation_id,
            collection_id: frozen.collection_id,
            operation: frozen.operation.clone(),
            operation_version: frozen.operation_version,
            source_fingerprint: frozen.source_fingerprint.clone(),
            snapshot_id: frozen.snapshot_id,
            support,
            raw_observations: vec![],
            typed_result,
            limitations,
            created_at: self
                .processing
                .provisional_observations(id)?
                .into_iter()
                .find(|prior| prior.id == frozen.observation_id)
                .map_or_else(|| self.authentication.now(), |prior| prior.created_at),
        };
        observation.validate()?;
        self.report_processing_phase(claim, "recording_check")?;
        self.processing
            .save_provisional_observation(id, claim.id, &observation)?;
        record.view.analysis_job_id = Some(claim.id);
        record.view.phase = ImportPhase::AwaitingReview;
        let revision = record.view.revision;
        Ok(self.provisional_imports.save_import(record, revision)?.view)
    }

    fn fingerprint_inventory_checked(
        &self,
        inventory: &PackageInventory,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<SourceFingerprint> {
        inventory.validate()?;
        let mut files = Vec::with_capacity(inventory.files.len());
        for file in &inventory.files {
            checkpoint()?;
            let mut reader =
                self.processing
                    .package_file(inventory.collection_id, inventory.scope, file.id)?;
            let mut bytes = 0_u64;
            let mut hasher = sha2::Sha256::new();
            let mut buffer = vec![0; 1024 * 1024];
            loop {
                checkpoint()?;
                let read = reader
                    .read(&mut buffer)
                    .map_err(|error| Error::Storage(error.to_string()))?;
                if read == 0 {
                    break;
                }
                bytes = bytes
                    .checked_add(read as u64)
                    .ok_or_else(|| Error::Invalid("package length overflow".into()))?;
                if bytes > file.bytes.0 {
                    return Err(Error::Conflict);
                }
                use sha2::Digest as _;
                hasher.update(&buffer[..read]);
            }
            if bytes != file.bytes.0 {
                return Err(Error::Conflict);
            }
            files.push(PackageFileFingerprint {
                id: file.id,
                bytes: file.bytes,
                sha256: Digest::new(HashAlgorithm::Sha256, hex::encode(hasher.finalize()))?,
            });
        }
        SourceFingerprint::calculate(inventory.scope, files, None, Default::default())
    }
    fn validate_import_association(
        &self,
        collection: CollectionId,
        association: CaptureAssociation,
    ) -> Result<Option<Item>> {
        let Some(item_id) = association.item_id else {
            if association.specimen_id.is_some()
                || association.component_id.is_some()
                || association.carrier_id.is_some()
            {
                return Err(Error::Invalid(
                    "physical Import association requires its enclosing Item".into(),
                ));
            }
            return Ok(None);
        };
        let item = self.reader.item(item_id)?;
        if item.collection_id != collection {
            return Err(Error::NotFound);
        }
        if item.deleted {
            return Err(Error::Conflict);
        }
        let specimen = association
            .specimen_id
            .map(|id| {
                item.specimens
                    .iter()
                    .find(|specimen| specimen.id == id)
                    .ok_or(Error::NotFound)
            })
            .transpose()?;
        if association.component_id.is_some() && specimen.is_none() {
            return Err(Error::Invalid(
                "component association requires its enclosing specimen".into(),
            ));
        }
        let component = association
            .component_id
            .map(|id| {
                specimen
                    .and_then(|specimen| {
                        specimen
                            .components
                            .iter()
                            .find(|component| component.id == id)
                    })
                    .ok_or(Error::NotFound)
            })
            .transpose()?;
        if association.carrier_id.is_some() && component.is_none() {
            return Err(Error::Invalid(
                "carrier association requires its enclosing component".into(),
            ));
        }
        if let Some(carrier_id) = association.carrier_id
            && component
                .and_then(|value| value.carrier.as_ref())
                .map(|value| value.id)
                != Some(carrier_id)
        {
            return Err(Error::NotFound);
        }
        Ok(Some(item))
    }
    pub fn review_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
        command: ReviewImportCommand,
        context: &CommandContext,
    ) -> Result<ImportView> {
        let (current, eligibility) = self.provisional_import_for_write(actor, id)?;
        if !matches!(
            current.view.phase,
            ImportPhase::Analyzing | ImportPhase::AwaitingReview
        ) {
            return Err(Error::Conflict);
        }
        let item =
            self.validate_import_association(current.view.collection_id, command.association)?;
        if let Some(item) = &item {
            self.validate_owned_domain(&eligibility, &item.domain)?;
        }
        if item.is_some() != command.expected_item_revision.is_some() {
            return Err(Error::Invalid(
                "an Item association requires its expected revision".into(),
            ));
        }
        if let (Some(item), Some(expected)) = (&item, command.expected_item_revision)
            && item.revision != expected
        {
            if current.view.revision == command.expected_revision {
                let mut preserved = current;
                preserved.view.association = command.association;
                preserved.view.expected_item_revision = Some(expected);
                preserved.view.review = Some(ImportReviewDecision {
                    identity: command.identity.clone(),
                    association: command.association,
                });
                preserved.view.phase = ImportPhase::AwaitingReview;
                let revision = preserved.view.revision;
                self.provisional_imports.save_import(preserved, revision)?;
            }
            return Err(Error::Conflict);
        }
        if let ImportIdentityDecision::Candidate { key } = &command.identity {
            let candidate = current
                .view
                .candidates
                .iter()
                .find(|candidate| &candidate.key == key)
                .ok_or_else(|| Error::Invalid("selected import candidate is unavailable".into()))?;
            if candidate.module != eligibility.owner {
                return Err(Error::Invalid(
                    "selected import candidate conflicts with the collection owner".into(),
                ));
            }
        }
        self.execute_command(actor, context, "import.review", &(id, &command), |effects| {
            let mut record = effects.import_record(id)?;
            if record.view.revision != command.expected_revision
                || !matches!(
                    record.view.phase,
                    ImportPhase::Analyzing | ImportPhase::AwaitingReview
                )
            {
                return Err(Error::Conflict);
            }
            if record.view.phase == ImportPhase::Analyzing && record.view.limitations.is_empty() {
                record.view.limitations.push(
                    "No analyzer was selected; review continued unidentified or by manual association."
                        .into(),
                );
            }
            record.view.association = command.association;
            record.view.expected_item_revision = command.expected_item_revision;
            record.view.review = Some(ImportReviewDecision {
                identity: command.identity.clone(),
                association: command.association,
            });
            record.view.phase = ImportPhase::AwaitingReview;
            effects
                .save_import(record, command.expected_revision)
                .map(|record| record.view)
        })
    }
    pub fn enqueue_import_publication(
        &self,
        actor: &Principal,
        id: ImportId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        let job = deterministic_job_id(actor.user_id, "import.publish", context.key());
        let spec = JobSpec {
            id: job,
            user_id: actor.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: record.view.association.item_id,
            kind: "import_publication".into(),
            phase: "queued".into(),
            total_units: record.view.files.iter().map(|file| file.bytes.0).sum(),
            request: serde_json::json!({"import_id":id}),
            frozen_input: None,
        };
        self.execute_command(actor, context, "import.publish.enqueue", &id, |effects| {
            let current = effects.import_record(id)?;
            if current.view.phase != ImportPhase::AwaitingReview || current.view.review.is_none() {
                return Err(Error::Conflict);
            }
            effects.enqueue_job(spec)
        })
    }
    fn authorized_upload(&self, actor: &Principal, id: JobId) -> Result<Upload> {
        let upload = self.imports.upload(id)?;
        if upload.user_id != actor.user_id {
            return Err(Error::Forbidden);
        }
        let item = self.reader.item(upload.item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        Ok(upload)
    }
    fn upload_for_write(
        &self,
        actor: &Principal,
        id: JobId,
    ) -> Result<(Upload, ContentWriteEligibility)> {
        let upload = self.authorized_upload(actor, id)?;
        let item = self.reader.item(upload.item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        Ok((upload, eligibility))
    }
    pub fn create_upload(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
        files: Vec<UploadFile>,
        context: &CommandContext,
    ) -> Result<Upload> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, expected, files.clone());
        self.execute_command(actor, context, "upload.create", &request, |effects| {
            effects.create_upload(actor.user_id, item_id, expected, files)
        })
    }
    pub fn authorize_import(
        &self,
        actor: &Principal,
        item_id: ItemId,
        expected: Revision,
    ) -> Result<()> {
        self.require_administrator(actor)?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        if item.revision != expected {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub fn upload(&self, actor: &Principal, id: JobId) -> Result<Upload> {
        self.authorized_upload(actor, id)
    }
    pub fn upload_chunk(
        &self,
        actor: &Principal,
        id: JobId,
        index: usize,
        offset: u64,
        bytes: &[u8],
    ) -> Result<Upload> {
        self.upload_for_write(actor, id)?;
        self.imports.upload_chunk(id, index, offset, bytes)
    }
    pub fn cancel_upload(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<()> {
        self.authorized_upload(actor, id)?;
        self.execute_command(actor, context, "upload.cancel", &id, |effects| {
            effects.request_job_cancellation(id, actor.user_id)
        })
    }
    pub fn commit_upload(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<Item> {
        self.upload_for_write(actor, id)?;
        let result = self.execute_command(actor, context, "upload.commit", &id, |effects| {
            effects.commit_upload(id)
        });
        if let Err(error) = &result
            && !matches!(error, Error::IdempotencyConflict | Error::CommandInProgress)
        {
            let _ = self.imports.fail_upload(
                id,
                "Saving the original files failed. Check the server logs and retry the upload.",
            );
        }
        result
    }
    pub fn enqueue_upload_commit(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.upload_for_write(actor, id)?;
        self.execute_command(actor, context, "upload.commit.enqueue", &id, |effects| {
            effects.queue_upload(id)
        })
    }
    pub fn retry_upload_job(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.upload_for_write(actor, id)?;
        self.execute_command(actor, context, "upload.retry", &id, |effects| {
            effects.retry_upload(id)
        })
    }
    pub fn enqueue_inbox_upload(
        &self,
        actor: &Principal,
        id: JobId,
        source_locator: &str,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.require_administrator(actor)?;
        self.upload_for_write(actor, id)?;
        let request = (id, source_locator);
        self.execute_command(
            actor,
            context,
            "upload.inbox.enqueue",
            &request,
            |effects| effects.queue_inbox_upload(id, source_locator),
        )
    }
    pub fn cancel_provisional_import(
        &self,
        actor: &Principal,
        id: ImportId,
        context: &CommandContext,
    ) -> Result<ImportView> {
        self.authorized_provisional_import(actor, id)?;
        self.execute_command(actor, context, "import.cancel", &id, |effects| {
            effects.cancel_import(id).map(|record| record.view)
        })
    }
    pub fn fail_upload(&self, actor: &Principal, id: JobId, message: &str) -> Result<()> {
        self.upload_for_write(actor, id)?;
        self.imports.fail_upload(id, message)
    }
    pub fn verify_integrity(
        &self,
        actor: &Principal,
        item_id: ItemId,
        context: &CommandContext,
    ) -> Result<Item> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        self.execute_command(actor, context, "integrity.verify", &item_id, |effects| {
            effects.verify_integrity(item_id)
        })
    }

    pub fn enqueue_integrity_verification(
        &self,
        actor: &Principal,
        item_id: ItemId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let id = deterministic_job_id(actor.user_id, "integrity.verify", context.key());
        let spec = JobSpec {
            id,
            user_id: actor.user_id,
            collection_id: Some(item.collection_id),
            item_id: Some(item_id),
            kind: "integrity_verification".into(),
            phase: "queued".into(),
            total_units: item
                .captures
                .iter()
                .flat_map(|capture| &capture.representations)
                .flat_map(|representation| &representation.files)
                .count() as u64,
            request: serde_json::json!({"item_id":item_id}),
            frozen_input: None,
        };
        if spec.total_units == 0 {
            return Err(Error::Invalid(
                "integrity verification requires at least one stored file".into(),
            ));
        }
        self.execute_command(
            actor,
            context,
            "job.integrity.enqueue",
            &item_id,
            |effects| effects.enqueue_job(spec),
        )
    }

    pub fn enqueue_catalog_acquisition(
        &self,
        actor: &Principal,
        frozen: FrozenAcquisitionJob,
        context: &CommandContext,
    ) -> Result<JobId> {
        let id = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
        self.execute_command(
            actor,
            context,
            "catalog.acquire.enqueue",
            &(frozen.request.clone(), frozen.item_id),
            |effects| effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, id)?),
        )
    }

    fn catalog_acquisition_spec(
        &self,
        actor: &Principal,
        frozen: &FrozenAcquisitionJob,
        id: JobId,
    ) -> Result<JobSpec> {
        frozen.request.validate()?;
        let eligibility = self.content_write_eligibility(actor, frozen.request.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.collection_binding)?;
        if let Some(item_id) = frozen.item_id {
            let item = self.reader.item(item_id)?;
            if item.deleted || item.collection_id != frozen.request.collection_id {
                return Err(Error::Invalid(
                    "catalog acquisition item does not belong to its collection".into(),
                ));
            }
        }
        let input = FrozenJobInput::Acquisition(frozen.clone());
        input.validate()?;
        let spec = JobSpec {
            id,
            user_id: actor.user_id,
            collection_id: Some(frozen.request.collection_id),
            item_id: frozen.item_id,
            kind: "catalog_acquisition".into(),
            phase: "queued".into(),
            total_units: frozen.request.maximum_response_bytes,
            request: serde_json::json!({
                "provider": frozen.request.provider,
                "snapshot_id": frozen.snapshot_id,
            }),
            frozen_input: Some(input),
        };
        Ok(spec)
    }

    pub fn enqueue_accuraterip_acquisition(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        command: AcquireAccurateRipCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.execute_command(
            actor,
            context,
            "accuraterip.acquire",
            &(capture_id, &command),
            |effects| {
                let capture = self.reader.capture(capture_id)?;
                let eligibility = self.content_write_eligibility(actor, capture.collection_id)?;
                if eligibility.owner.0 != "org.junk.music"
                    || !capture
                        .representations
                        .iter()
                        .any(|value| value.id == command.representation_id)
                {
                    return Err(Error::NotFound);
                }
                let structure = self
                    .processing
                    .processing_record(command.structure_observation_id)?
                    .observation;
                if structure.collection_id != capture.collection_id
                    || !matches!(
                        structure.operation.as_str(),
                        collector_modules::music::CD_STRUCTURE_OPERATION
                            | "org.junk.music.import-analysis"
                    )
                    || structure.operation_version != eligibility.schema_version
                    || structure.typed_result.module != eligibility.owner
                    || structure.typed_result.schema_version != eligibility.schema_version
                    || structure.source_fingerprint.source
                        != PackageScope::Representation(command.representation_id)
                    || !matches!(structure.support, OperationSupport::Supported)
                {
                    return Err(Error::Invalid(
                        "AccurateRip needs a CD structure check of these files first".into(),
                    ));
                }
                let inventory = self.processing.package_inventory(
                    capture.collection_id,
                    PackageScope::Representation(command.representation_id),
                )?;
                structure
                    .source_fingerprint
                    .validate_inventory(&inventory)?;
                if self
                    .processing
                    .recorded_source(capture.collection_id, inventory.scope)?
                    != structure.source_fingerprint
                {
                    return Err(Error::Conflict);
                }
                let result = cd_checks::recorded_cd_layout_observation(&structure)?;
                let query = collector_modules::music::accuraterip_query_from_structure(&result)
                    .map_err(|error| Error::Invalid(error.to_string()))?;
                let job = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: capture.collection_id,
                        provider: ModuleId("org.junk.providers.accuraterip".into()),
                        operation: OperationId::new("org.junk.providers.accuraterip.acquire")?,
                        source_fingerprint: Some(structure.source_fingerprint),
                        query: RawJson::from_value(
                            serde_json::to_value(query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes: 8 * 1024 * 1024,
                    },
                    collection_binding: eligibility.binding,
                    item_id: None,
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, job)?)
            },
        )
    }

    pub fn import_catalog_snapshot(
        &self,
        actor: &Principal,
        command: ImportCatalogSnapshotCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.require_administrator(actor)?;
        command.validate()?;
        if command.provider.0 != "org.junk.providers.local-dat" {
            return Err(Error::Invalid(
                "the configured DAT import route requires the local DAT provider".into(),
            ));
        }
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        if eligibility.owner.0 != "org.junk.games" {
            return Err(Error::Invalid(
                "DAT catalogs can only be imported for a Games collection".into(),
            ));
        }
        let job = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
        let frozen = FrozenAcquisitionJob {
            request: ProviderRequest {
                collection_id: command.collection_id,
                provider: command.provider,
                operation: OperationId::new("org.junk.providers.local-dat.acquire")?,
                source_fingerprint: None,
                query: RawJson::from_value(serde_json::json!({"source":command.source})),
                maximum_response_bytes: 512 * 1024 * 1024,
            },
            collection_binding: eligibility.binding,
            item_id: None,
            snapshot_id: SnapshotId(job.0),
            created_at: self.authentication.now(),
        };
        self.enqueue_catalog_acquisition(actor, frozen, context)
    }

    pub fn with_catalog_uploads(mut self, uploads: Arc<dyn UploadedCatalogPort>) -> Self {
        self.catalog_uploads = Some(uploads);
        self
    }
    pub fn upload_dat_catalog(
        &self,
        actor: &Principal,
        collection: CollectionId,
        metadata: DatUploadMetadata,
        bytes: &[u8],
        context: &CommandContext,
    ) -> Result<JobId> {
        self.validate_dat_upload(actor, collection, &metadata)?;
        let port = self
            .catalog_uploads
            .as_ref()
            .ok_or_else(|| Error::Unavailable("DAT upload storage is unavailable.".into()))?;
        if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
            return Err(Error::Invalid("ZIP uploads are not supported. Extract the archive on your computer and upload the individual DAT file.".into()));
        }
        let digest = port.stage_uploaded_catalog(bytes)?;
        self.import_uploaded_catalog(
            actor,
            collection,
            UploadedDatCatalog {
                metadata,
                digest,
                bytes: ByteLength(bytes.len() as u64),
            },
            context,
        )
    }

    pub fn validate_dat_upload(
        &self,
        actor: &Principal,
        collection: CollectionId,
        metadata: &DatUploadMetadata,
    ) -> Result<()> {
        self.require_administrator(actor)?;
        metadata.validate()?;
        let eligibility = self.content_write_eligibility(actor, collection)?;
        if eligibility.owner.0 != "org.junk.games" {
            return Err(Error::Invalid(
                "DAT catalogs require a Games collection.".into(),
            ));
        }
        Ok(())
    }

    pub fn import_uploaded_catalog(
        &self,
        actor: &Principal,
        collection: CollectionId,
        upload: UploadedDatCatalog,
        context: &CommandContext,
    ) -> Result<JobId> {
        self.validate_dat_upload(actor, collection, &upload.metadata)?;
        upload.validate()?;
        // Bind receipts to submitted metadata and bytes, before resolving mutable binding/time.
        self.execute_command(
            actor,
            context,
            "catalog.upload.enqueue",
            &(collection, upload.clone()),
            |effects| {
                let eligibility = self.content_write_eligibility(actor, collection)?;
                let id = deterministic_job_id(actor.user_id, "catalog.acquire", context.key());
                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: collection,
                        provider: ModuleId("org.junk.providers.local-dat".into()),
                        operation: OperationId::new("org.junk.providers.local-dat.acquire")?,
                        source_fingerprint: None,
                        query: RawJson::from_value(serde_json::json!({"upload":upload})),
                        maximum_response_bytes: MAX_DAT_UPLOAD_BYTES as u64,
                    },
                    collection_binding: eligibility.binding,
                    item_id: None,
                    snapshot_id: SnapshotId(id.0),
                    created_at: self.authentication.now(),
                };
                effects.enqueue_job(self.catalog_acquisition_spec(actor, &frozen, id)?)
            },
        )
    }

    pub fn catalog_snapshots(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        self.require_administrator(actor)?;
        self.authorize(actor, collection_id, Action::Curate)?;
        self.catalog_snapshot_page(collection_id, after, limit)
    }

    pub fn curation_catalog_snapshots(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        self.authorize(actor, collection_id, Action::Curate)?;
        self.catalog_snapshot_page(collection_id, after, limit)
    }

    fn catalog_snapshot_page(
        &self,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<CatalogSnapshotStatus>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid("snapshot page limit must be 1..=200".into()));
        }
        let page = self.processing.snapshots(collection_id, after, limit)?;
        let mut items = Vec::with_capacity(page.items.len());
        for snapshot in page.items {
            let active = if snapshot.provider.0 == "org.junk.providers.local-dat" {
                self.processing
                    .active_game_snapshots(collection_id)?
                    .contains(&snapshot.id)
            } else {
                self.processing
                    .active_snapshot(collection_id, &snapshot.provider)?
                    == Some(snapshot.id)
            };
            let inactive_reason = if game_catalog_slot(&snapshot)?.is_none() {
                Some("Historical system, convention or byte variant is unsupported; retained inactive".into())
            } else {
                None
            };
            items.push(CatalogSnapshotStatus {
                snapshot,
                active,
                identification_job_id: None,
                inactive_reason,
            });
        }
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }

    pub fn activate_catalog_snapshot(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
        snapshot_id: SnapshotId,
        context: &CommandContext,
    ) -> Result<CatalogSnapshotStatus> {
        self.require_administrator(actor)?;
        self.content_write_eligibility(actor, collection_id)?;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id,
            snapshot_id,
        })?;
        let provider = snapshot.provider.clone();
        self.execute_command(
            actor,
            context,
            "catalog.snapshot.activate",
            &(collection_id, snapshot_id),
            |effects| {
                let eligibility = self.content_write_eligibility(actor, collection_id)?;
                let scan = FrozenGameCatalogScan {
                    collection_id,
                    collection_binding: eligibility.binding,
                    activated_snapshot: snapshot_id,
                };
                effects.activate_catalog_snapshot(
                    collection_id,
                    &provider,
                    snapshot_id,
                    JobSpec {
                        id: deterministic_job_id(actor.user_id, "game.catalog.scan", context.key()),
                        user_id: actor.user_id,
                        collection_id: Some(collection_id),
                        item_id: None,
                        kind: "game_catalog_scan".into(),
                        phase: "queued".into(),
                        total_units: 0,
                        request: serde_json::json!({"snapshot_id":snapshot_id}),
                        frozen_input: Some(FrozenJobInput::GameCatalogScan(scan)),
                    },
                )
            },
        )
    }

    pub fn enqueue_processing_operation(
        &self,
        actor: &Principal,
        capture_id: CaptureId,
        command: StartProcessingCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        let capture = self.reader.capture(capture_id)?;
        self.content_write_eligibility(actor, capture.collection_id)?;
        self.execute_command(
            actor,
            context,
            "processing.operation.enqueue",
            &(capture_id, command.clone()),
            |effects| {
                let plan = self.processing_plan(actor, capture_id, command)?;
                if !plan.blockers.is_empty() {
                    return Err(Error::Invalid(plan.blockers.join(" ")));
                }
                let id = deterministic_job_id(actor.user_id, "processing.operation", context.key());
                effects.enqueue_job(self.processing_operation_spec(
                    actor.user_id,
                    &capture,
                    plan.command,
                    id,
                    self.authentication.now(),
                    None,
                )?)
            },
        )
    }

    pub(crate) fn processing_operation_spec(
        &self,
        user: UserId,
        capture: &Capture,
        command: StartProcessingCommand,
        id: JobId,
        created_at: DateTime<Utc>,
        import: Option<ImportId>,
    ) -> Result<JobSpec> {
        let eligibility = self.content_write_eligibility_for_user(user, capture.collection_id)?;
        if !capture
            .representations
            .iter()
            .any(|representation| representation.id == command.representation_id)
            || self.validate_operation_eligibility(&eligibility, &command.operation)?
                != command.operation_version
        {
            return Err(Error::Conflict);
        }
        let source = PackageScope::Representation(command.representation_id);
        let fingerprint = self
            .processing
            .recorded_source(capture.collection_id, source)?;
        let total_units = fingerprint.files.iter().map(|file| file.bytes.0).sum();
        let frozen = FrozenProcessingJob {
            collection_id: capture.collection_id,
            collection_binding: eligibility.binding,
            operation: command.operation,
            operation_version: command.operation_version,
            source,
            source_fingerprint: fingerprint,
            snapshot_id: command.snapshot_id,
            observation_id: ObservationId(id.0),
            selection: command.selection,
            created_at,
        };
        frozen.validate()?;
        Ok(JobSpec {
            id,
            user_id: user,
            collection_id: Some(capture.collection_id),
            item_id: capture.association.item_id,
            kind: "processing_operation".into(),
            phase: "queued".into(),
            total_units,
            request: serde_json::json!({"capture_id":capture.id,"observation_id":frozen.observation_id,"import_id":import}),
            frozen_input: Some(FrozenJobInput::Processing(frozen)),
        })
    }

    fn report_processing_phase(&self, claim: &JobClaim, phase: &str) -> Result<()> {
        if self
            .jobs
            .cancellation_requested(claim.id, &claim.claim_token)?
        {
            return Err(Error::JobCancelled);
        }
        match self.jobs.heartbeat_job(
            claim.id,
            &claim.claim_token,
            phase,
            claim.completed_units,
            30,
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Cancellation can arrive between the checkpoint and phase write.
                if self
                    .jobs
                    .cancellation_requested(claim.id, &claim.claim_token)?
                {
                    Err(Error::JobCancelled)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub fn job_settings(&self) -> Result<JobSettings> {
        self.jobs.job_settings()
    }

    pub fn run_next_job(&self, worker_instance: &str) -> Result<bool> {
        self.run_next_job_in_lane(worker_instance, JobLane::Any)
    }

    pub fn run_next_job_in_lane(&self, worker_instance: &str, lane: JobLane) -> Result<bool> {
        let Some(claim) = self.jobs.claim_job_in_lane(worker_instance, 30, lane)? else {
            return Ok(false);
        };
        self.jobs.heartbeat_job(
            claim.id,
            &claim.claim_token,
            &claim.phase,
            claim.completed_units,
            30,
        )?;
        let (stop_heartbeat, heartbeat_stop) = std::sync::mpsc::channel();
        let heartbeat_jobs = self.jobs.clone();
        let heartbeat_id = claim.id;
        let heartbeat_token = claim.claim_token.clone();
        let heartbeat = std::thread::Builder::new()
            .name(format!("collector-job-heartbeat-{heartbeat_id}"))
            .spawn(move || {
                loop {
                    match heartbeat_stop.recv_timeout(std::time::Duration::from_secs(5)) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            heartbeat_jobs.renew_job_lease(heartbeat_id, &heartbeat_token, 30)?;
                        }
                    }
                }
                Ok(())
            })
            .map_err(|error| Error::Unavailable(error.to_string()))?;
        let heartbeat = JobHeartbeat {
            stop: Some(stop_heartbeat),
            thread: Some(heartbeat),
        };
        let guided_import_id = claim
            .request
            .get("import_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|value| value.parse::<ImportId>().ok());
        let guided_import_id = match guided_import_id {
            Some(id) if self.provisional_imports.guided_ingest_intent(id)?.is_some() => Some(id),
            _ => None,
        };
        let result = match claim.kind.as_str() {
            "inbox_cleanup" => self.run_inbox_cleanup(&claim),
            "integrity_verification" => (|| {
                if claim.phase == "revision_committed" {
                    let item = self.reader.item(claim.item_id.ok_or_else(|| {
                        Error::Storage("integrity job has no Item identity".into())
                    })?)?;
                    return Ok(serde_json::json!({"item_id":item.id,"revision":item.revision}));
                }
                self.content_write_eligibility_for_job(
                    claim.user_id,
                    claim.collection_id,
                    claim.item_id,
                )?;
                let item_id = claim
                    .item_id
                    .ok_or_else(|| Error::Storage("integrity job has no Item identity".into()))?;
                let progress_jobs = self.jobs.clone();
                let progress_token = claim.claim_token.clone();
                let mut progress = |completed_units| {
                    self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        claim.item_id,
                    )?;
                    if progress_jobs.cancellation_requested(claim.id, &progress_token)? {
                        return Err(Error::JobCancelled);
                    }
                    progress_jobs.heartbeat_job(
                        claim.id,
                        &progress_token,
                        "verifying_integrity",
                        completed_units,
                        30,
                    )
                };
                self.imports
                    .verify_integrity_for_job(
                        item_id,
                        claim.id,
                        &claim.claim_token,
                        claim.created_at,
                        &mut progress,
                    )
                    .map(|item| serde_json::json!({"item_id":item.id,"revision":item.revision}))
            })(),
            "preservation_import" => (|| {
                if claim.phase != "revision_committed" {
                    self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        claim.item_id,
                    )?;
                }
                self.imports
                    .commit_upload_for_job(claim.id, &claim.claim_token, &mut || {
                        self.content_write_eligibility_for_job(
                            claim.user_id,
                            claim.collection_id,
                            claim.item_id,
                        )
                        .map(|_| ())
                    })
                    .map(|item| serde_json::json!({"item_id":item.id,"revision":item.revision}))
            })(),
            "import_staging" => (|| {
                self.content_write_eligibility_for_job(
                    claim.user_id,
                    claim.collection_id,
                    claim.item_id,
                )?;
                let import_id = claim
                    .request
                    .get("import_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("staging job has no Import identity".into()))?
                    .parse()
                    .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
                if let Some(representation) = claim
                    .request
                    .get("retained_representation_id")
                    .and_then(serde_json::Value::as_str)
                {
                    return self
                        .provisional_imports
                        .stage_retained_import(
                            import_id,
                            claim.id,
                            &claim.claim_token,
                            representation.parse().map_err(|_| Error::Conflict)?,
                        )
                        .map(|record| serde_json::json!({"import_id": record.view.id}));
                }
                let source_locator = claim
                    .request
                    .get("source_locator")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("staging job has no source locator".into()))?;
                let record = self.provisional_imports.import_record(import_id)?;
                if claim.collection_id != Some(record.view.collection_id) {
                    return Err(Error::Conflict);
                }
                self.provisional_imports
                    .stage_inbox_import(
                        import_id,
                        claim.id,
                        &claim.claim_token,
                        source_locator,
                        self.inbox_accepts_selected_files(record.view.collection_id)?,
                    )
                    .map(|record| serde_json::json!({"import_id":record.view.id}))
            })(),
            "import_analysis" => self
                .analyze_import_for_job(&claim)
                .map(|view| serde_json::json!({"import_id":view.id,"revision":view.revision})),
            "import_publication" => (|| {
                let import_id = claim
                    .request
                    .get("import_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| Error::Storage("publication job has no Import identity".into()))?
                    .parse()
                    .map_err(|error| Error::Storage(format!("invalid Import identity: {error}")))?;
                let record = self.provisional_imports.import_record(import_id)?;
                let collection_id = record.view.collection_id;
                if claim.collection_id != Some(collection_id) {
                    return Err(Error::Conflict);
                }
                // Archive publication is irreversible. If a crash left the
                // private receipt behind, finish that receipt even after the
                // Item was removed or the submitting grant was revoked.
                let capture_committed = match self.reader.capture(record.view.capture_id) {
                    Ok(_) => true,
                    Err(Error::NotFound) => false,
                    Err(error) => return Err(error),
                };
                if !capture_committed {
                    if !self
                        .reader
                        .role(claim.user_id, collection_id)?
                        .allows(Action::Curate)
                    {
                        return Err(Error::Forbidden);
                    }
                    let eligibility = self.content_write_eligibility_for_job(
                        claim.user_id,
                        claim.collection_id,
                        record.view.association.item_id,
                    )?;
                    if let Some(ImportReviewDecision {
                        identity: ImportIdentityDecision::Candidate { key },
                        ..
                    }) = &record.view.review
                    {
                        let candidate = record
                            .view
                            .candidates
                            .iter()
                            .find(|candidate| &candidate.key == key)
                            .ok_or_else(|| {
                                Error::Invalid("selected import candidate is unavailable".into())
                            })?;
                        if candidate.module != eligibility.owner {
                            return Err(Error::Invalid(
                                "selected import candidate conflicts with the collection owner"
                                    .into(),
                            ));
                        }
                    }
                }
                if lane == JobLane::Background {
                    self.provisional_imports.prepare_import_publication(
                        import_id,
                        claim.id,
                        &claim.claim_token,
                    )?;
                    return Ok(serde_json::Value::Null);
                }
                self.provisional_imports
                    .publish_import_for_job(import_id, claim.id, &claim.claim_token, &mut || {
                        let record = self.provisional_imports.import_record(import_id)?;
                        self.content_write_eligibility_for_job(
                            claim.user_id,
                            claim.collection_id,
                            record.view.association.item_id,
                        )
                        .map(|_| ())
                    })
                    .map(|record| {
                        serde_json::json!({
                            "import_id":record.view.id,
                            "capture_id":record.view.capture_id,
                            "representation_id":record.view.representation_id
                        })
                    })
            })(),
            "catalog_acquisition" | "provider_acquisition" => (|| {
                let frozen = match claim.frozen_input.clone() {
                    Some(FrozenJobInput::Acquisition(value)) => value,
                    _ => return Err(Error::Storage("acquisition job has no frozen input".into())),
                };
                let snapshot_id = self.acquire_snapshot_for_job(&claim, &frozen)?;
                let response_status = if claim.kind == "provider_acquisition" {
                    Some(if snapshot_id == frozen.snapshot_id {
                        ProviderResponseStatus::Downloaded
                    } else {
                        ProviderResponseStatus::Unchanged
                    })
                } else {
                    self.jobs.acquisition_response_status(&claim)?
                };
                Ok(serde_json::json!({"snapshot_id":snapshot_id,"response_status":response_status}))
            })(),
            "metadata_resolution" => self.run_metadata_resolution(&claim),
            "digital_album_matching" => self.run_digital_matching(&claim),
            "bulk_intake" => self.run_bulk_intake(&claim),
            "bulk_library" => self.run_bulk_library(&claim),
            "game_identification" => self.run_game_identification(&claim),
            "game_catalog_scan" => self.run_game_catalog_scan(&claim),
            "metadata_existing" => self.run_existing_metadata(&claim),
            "music_derivative" => self.run_music_derivative(&claim),
            "music_derivative_batch" => self.run_music_derivative_batch(&claim),
            "accuraterip_check" => self.run_accuraterip_check(&claim),
            "processing_operation" => match claim.frozen_input.clone() {
                Some(FrozenJobInput::Processing(frozen)) => {
                    self.run_frozen_processing(&claim, frozen)
                }
                _ => Err(Error::Storage("processing job has no frozen input".into())),
            },
            _ => Err(Error::Unavailable(format!(
                "job kind {} has no registered executor",
                claim.kind
            ))),
        };
        let heartbeat_result = heartbeat.stop();
        // A lost lease after a successful effect leaves the claim recoverable
        // rather than failed. If execution also failed, keep that error.
        if result.is_ok() {
            heartbeat_result?;
        }
        match result {
            Ok(result) => {
                if lane == JobLane::Background && claim.kind == "import_publication" {
                    self.jobs.defer_busy_job(claim.id, &claim.claim_token)?;
                    return Ok(true);
                }
                if claim.kind == "bulk_library"
                    && result.get("yielded").and_then(serde_json::Value::as_bool) == Some(true)
                {
                    self.bulk_port.yield_bulk_library(&claim)?;
                    return Ok(true);
                }
                self.jobs
                    .complete_job(claim.id, &claim.claim_token, result)?;
            }
            Err(Error::CommandInProgress) if claim.kind == "game_catalog_scan" => {}
            Err(Error::CommandInProgress)
                if claim.kind == "digital_album_matching"
                    && self.jobs.job_record(claim.id, claim.user_id)?.state == JobState::Queued => {
            }
            Err(Error::CommandInProgress)
                if self
                    .jobs
                    .job_record(claim.id, claim.user_id)?
                    .phase
                    .starts_with("waiting_") => {}
            // A slow archive probe is temporary: requeue without a failed
            // attempt, so imports finish once the archive is confirmed again.
            Err(Error::CatalogBusy | Error::ArchiveCheckOverdue) => {
                self.jobs.defer_busy_job(claim.id, &claim.claim_token)?;
                return Ok(false);
            }
            Err(Error::JobCancelled) => {
                if claim.kind.starts_with("import_")
                    && let Some(import_id) = claim
                        .request
                        .get("import_id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|value| value.parse().ok())
                {
                    let _ = self.provisional_imports.cancel_import(import_id);
                }
                if self.jobs.job_record(claim.id, claim.user_id)?.state == JobState::Running {
                    self.jobs
                        .request_job_cancellation(claim.id, claim.user_id)?;
                }
                self.jobs.cancel_claimed_job(claim.id, &claim.claim_token)?
            }
            Err(error) => {
                if claim.kind == "music_derivative"
                    && self.jobs.job_record(claim.id, claim.user_id)?.phase == "revision_committed"
                {
                    // Keep committed work recoverable; it must never become a fresh encoding attempt.
                    return Err(error);
                }
                if claim.kind == "preservation_import" {
                    let _ = self.imports.fail_upload(claim.id, &error.to_string());
                }
                self.jobs.fail_job(
                    claim.id,
                    &claim.claim_token,
                    &error.to_string().chars().take(512).collect::<String>(),
                )?;
            }
        }
        self.reconcile_background_jobs()?;
        if let Some(id) = guided_import_id {
            self.reconcile_guided_ingest(id)?;
        }
        Ok(true)
    }
    pub(crate) fn acquire_snapshot_for_job(
        &self,
        claim: &JobClaim,
        frozen: &FrozenAcquisitionJob,
    ) -> Result<SnapshotId> {
        if claim.kind != "provider_acquisition" {
            return self
                .jobs
                .acquisition_for_job(claim, frozen)?
                .ok_or(Error::CommandInProgress);
        }
        if let Some(snapshot_id) = self.jobs.acquisition_committed_snapshot(claim)? {
            return Ok(snapshot_id);
        }
        if let Ok(existing) = self.processing.snapshot(SnapshotQuery {
            collection_id: frozen.request.collection_id,
            snapshot_id: frozen.snapshot_id,
        }) {
            return Ok(existing.id);
        }
        FrozenJobInput::Acquisition(frozen.clone()).validate()?;
        self.validate_acquisition_owners(claim, frozen)?;
        let mut execution = DurableProcessingContext {
            progress_base: if claim.kind == "metadata_resolution" {
                self.jobs
                    .job_record(claim.id, claim.user_id)?
                    .completed_units
            } else {
                0
            },
            frozen: FrozenJobInput::Acquisition(frozen.clone()),
            jobs: self.jobs.clone(),
            id: claim.id,
            claim_token: claim.claim_token.clone(),
        };
        if execution.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        let provider = self
            .streaming_providers
            .get(&frozen.request.provider.0)
            .ok_or_else(|| Error::Unavailable("configured provider is unavailable".into()))?;
        self.report_processing_phase(claim, "acquiring")?;
        let mut response = provider.acquire_stream(&frozen.request, &mut execution)?;
        let snapshot = SnapshotRecord {
            acquisition_key: Some(acquisition_key(frozen)?),
            id: frozen.snapshot_id,
            collection_id: frozen.request.collection_id,
            provider: frozen.request.provider.clone(),
            media_type: response.media_type,
            bytes: response.bytes,
            digest: response.digest,
            parsed_observation: response.parsed_observation,
            created_at: frozen.created_at,
        };
        snapshot.validate()?;
        if snapshot.bytes.0 > frozen.request.maximum_response_bytes {
            return Err(Error::Invalid(
                "provider stream exceeds its frozen request limit".into(),
            ));
        }
        self.processing
            .publish_snapshot(claim, snapshot, response.reader.as_mut(), &mut || {
                self.validate_acquisition_owners(claim, frozen)?;
                execution.cancellation_requested()
            })
    }
    pub fn jobs(&self, actor: &Principal) -> Result<Vec<Job>> {
        let jobs = self.imports.jobs(actor.user_id)?;
        if jobs.iter().any(|job| job.user_id != actor.user_id) {
            return Err(Error::Storage(
                "job adapter returned another user's private record".into(),
            ));
        }
        Ok(jobs)
    }
    pub fn job(&self, actor: &Principal, id: JobId) -> Result<JobView> {
        self.jobs.job_record(id, actor.user_id).map(Into::into)
    }
    pub fn job_page(
        &self,
        actor: &Principal,
        cursor: Option<JobId>,
        limit: Option<u16>,
    ) -> Result<Page<JobView>> {
        let page = self
            .jobs
            .job_records(actor.user_id, cursor, limit.unwrap_or(50).min(100))?;
        Ok(Page {
            items: page.items.into_iter().map(Into::into).collect(),
            next_cursor: page.next_cursor,
        })
    }
    pub fn cancel_job(&self, actor: &Principal, id: JobId, context: &CommandContext) -> Result<()> {
        let job = self.jobs.job_record(id, actor.user_id)?;
        self.execute_command(actor, context, "job.cancel", &id, |effects| {
            if job.kind == "music_derivative_batch" {
                effects.cancel_preparation_batch(id, actor.user_id)
            } else {
                effects.request_job_cancellation(id, actor.user_id)
            }
        })
    }
    pub fn retry_job(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<JobId> {
        let job = self.jobs.job_record(id, actor.user_id)?;
        if matches!(
            job.kind.as_str(),
            "preservation_import"
                | "integrity_verification"
                | "import_staging"
                | "import_analysis"
                | "import_publication"
                | "catalog_acquisition"
                | "processing_operation"
                | "accuraterip_check"
                | "music_derivative"
                | "music_derivative_batch"
                | "digital_album_matching"
                | "metadata_resolution"
                | "bulk_intake"
                | "metadata_existing"
                | "game_identification"
                | "game_catalog_scan"
        ) {
            self.content_write_eligibility_for_job(actor.user_id, job.collection_id, job.item_id)?;
        }
        self.execute_command(actor, context, "job.retry", &id, |effects| {
            if job.state != JobState::Failed
                && !(job.state == JobState::Completed
                    && metadata_artwork_error(&job.kind, job.result.as_ref()).is_some())
            {
                return Err(Error::Conflict);
            }
            match job.kind.as_str() {
                "preservation_import" => effects.retry_upload(id),
                "digital_album_matching" => {
                    let Some(FrozenJobInput::DigitalMatching(frozen)) =
                        self.jobs.frozen_job_input(id, actor.user_id)?
                    else {
                        return Err(Error::Conflict);
                    };
                    let item = self.reader.item(frozen.item_id)?;
                    if !self.digital_matching_inputs_current(&item, &frozen)? {
                        return Err(Error::Conflict);
                    }
                    effects.retry_failed_job(id, actor.user_id)
                }
                "integrity_verification"
                | "import_staging"
                | "import_analysis"
                | "import_publication"
                | "catalog_acquisition"
                | "metadata_resolution"
                | "bulk_intake"
                | "metadata_existing"
                | "game_identification"
                | "game_catalog_scan"
                | "music_derivative"
                | "processing_operation"
                | "accuraterip_check" => effects.retry_failed_job(id, actor.user_id),
                "music_derivative_batch" => effects
                    .retry_preparation_batch(id, actor.user_id)
                    .map(|()| id),
                _ => Err(Error::Unavailable("this job kind cannot be retried".into())),
            }
        })
    }
    pub fn require_administrator(&self, actor: &Principal) -> Result<()> {
        if actor.administrator {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }
    pub fn require_recent_authentication(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<()> {
        authenticated.require_recent_at(self.authentication.now())
    }
    pub fn create_user(
        &self,
        authenticated: &AuthenticatedPrincipal,
        username: &str,
        password: &str,
        administrator: bool,
        multi_user: bool,
        context: &CommandContext,
    ) -> Result<UserId> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        let request = (username, Digest::sha256(password.as_bytes()), administrator);
        self.execute_command(actor, context, "account.create", &request, |effects| {
            if !multi_user {
                return Err(Error::Invalid(
                    "Account creation is disabled in single-user mode. Set multi_user = true in the server configuration and restart.".into(),
                ));
            }
            effects.create_user(username, password, administrator)
        })
    }
    pub fn accounts(
        &self,
        authenticated: &AuthenticatedPrincipal,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<AccountView>> {
        self.require_administrator(&authenticated.principal)?;
        if search.len() > 256
            || cursor.is_some_and(|value| value.len() > 256)
            || !(1..=100).contains(&limit)
        {
            return Err(Error::Invalid("invalid account search or page size".into()));
        }
        self.administration.accounts_page(search, cursor, limit)
    }
    pub fn update_account(
        &self,
        authenticated: &AuthenticatedPrincipal,
        request: AccountUpdate,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        self.require_administrator(&authenticated.principal)?;
        self.execute_command(
            &authenticated.principal,
            context,
            "account.update",
            &request,
            |effects| {
                effects.update_account(
                    request.user,
                    request.expected_revision,
                    &request.display_name,
                    request.enabled,
                    request.administrator,
                )
            },
        )
    }
    /// An administrator sets another account's password. The receipt holds
    /// a slow hash of the password, never the password itself.
    pub fn reset_account_password(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user: UserId,
        expected: Revision,
        password: &str,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        security::administrator_password_reset(actor.user_id, user, password)?;
        let binding = self
            .authentication
            .password_change_binding(user, context.key(), password)?;
        self.execute_command(
            actor,
            context,
            "account.password.reset",
            &(user, expected, binding),
            |effects| effects.reset_password(actor.user_id, user, expected, password),
        )
    }
    pub fn enabled_administrators(&self, actor: &Principal) -> Result<u64> {
        self.require_administrator(actor)?;
        self.administration.enabled_administrators()
    }
    pub fn update_profile(
        &self,
        authenticated: &AuthenticatedPrincipal,
        expected: Revision,
        display_name: &str,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        let current = self
            .administration
            .account(authenticated.principal.user_id)?;
        let request = (expected, display_name);
        self.execute_command(
            &authenticated.principal,
            context,
            "profile.update",
            &request,
            |effects| {
                effects.update_account(
                    current.id,
                    expected,
                    display_name,
                    current.enabled,
                    current.administrator,
                )
            },
        )
    }
    fn browser_security_session(&self, actor: &AuthenticatedPrincipal) -> Result<DeviceId> {
        if actor.credential_kind != CredentialKind::BrowserSession {
            return Err(Error::Forbidden);
        }
        self.require_recent_authentication(actor)?;
        actor.principal.device_id.ok_or(Error::Unauthenticated)
    }
    pub fn change_password(
        &self,
        actor: &AuthenticatedPrincipal,
        expected: Revision,
        password: &str,
        confirmation: &str,
        context: &CommandContext,
    ) -> Result<Revision> {
        let session = self.browser_security_session(actor)?;
        if password != confirmation || !(12..=1024).contains(&password.len()) {
            return Err(Error::Invalid(
                "Passwords must match and be 12–1024 bytes".into(),
            ));
        }
        let binding = self.authentication.password_change_binding(
            actor.principal.user_id,
            context.key(),
            password,
        )?;
        self.execute_command(
            &actor.principal,
            context,
            "security.password.change",
            &(expected, binding),
            |effects| effects.change_password(actor.principal.user_id, session, expected, password),
        )
    }
    pub fn revoke_other_access(
        &self,
        actor: &AuthenticatedPrincipal,
        context: &CommandContext,
    ) -> Result<()> {
        let session = self.browser_security_session(actor)?;
        self.execute_command(
            &actor.principal,
            context,
            "security.other_access.revoke",
            &session,
            |effects| effects.revoke_other_access(actor.principal.user_id, session),
        )
    }
    /// Single-user presentation intentionally exposes only the configured default login.
    pub fn default_login_username(&self) -> Result<String> {
        self.administration.default_username()
    }
    pub fn default_user_id(&self, actor: &Principal) -> Result<UserId> {
        self.require_administrator(actor)?;
        self.administration.default_user_id()
    }
    pub fn profile(&self, authenticated: &AuthenticatedPrincipal) -> Result<AccountView> {
        self.administration.account(authenticated.principal.user_id)
    }
    pub fn reassign_default(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user: UserId,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        self.require_administrator(&authenticated.principal)?;
        self.execute_command(
            &authenticated.principal,
            context,
            "account.default.reassign",
            &user,
            |effects| effects.reassign_default(user),
        )
    }
    pub fn reindex(
        &self,
        authenticated: &AuthenticatedPrincipal,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        self.execute_command(actor, context, "projection.reindex", &(), |effects| {
            effects.reindex()
        })
    }
    pub fn login(
        &self,
        username: &str,
        password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication.login(username, password, label)
    }
    pub fn authenticate(&self, token: &str) -> Result<AuthenticatedPrincipal> {
        self.authentication.authenticate(token)
    }
    pub fn authenticate_native(&self, credential: &str) -> Result<AuthenticatedPrincipal> {
        self.authentication.authenticate_native(credential)
    }
    pub fn revoke_session(
        &self,
        authenticated: &AuthenticatedPrincipal,
        device: DeviceId,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(actor, context, "session.revoke", &device, |effects| {
            effects.revoke_session(actor.user_id, device)
        })
    }
    pub fn sessions(&self, authenticated: &AuthenticatedPrincipal) -> Result<Vec<SessionView>> {
        self.authentication.sessions(
            authenticated.principal.user_id,
            authenticated.principal.device_id,
        )
    }
    pub fn sessions_page(
        &self,
        authenticated: &AuthenticatedPrincipal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<SessionView>> {
        validate_security_page(cursor, limit)?;
        self.authentication.sessions_page(
            authenticated.principal.user_id,
            authenticated.principal.device_id,
            cursor,
            limit,
        )
    }
    pub fn replace_recovery_codes(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<Vec<String>> {
        self.require_recent_authentication(authenticated)?;
        self.authentication
            .replace_recovery_codes(authenticated.principal.user_id)
    }
    pub fn recovery_codes_status(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<RecoveryCodesStatus> {
        let record = self
            .authentication
            .recovery_codes_record(authenticated.principal.user_id)?;
        // Ask once: until the person has ever made codes or said not now.
        Ok(RecoveryCodesStatus {
            unused: record.unused,
            made_at: record.made_at,
            ever_made: record.ever_made,
            ask: !record.ever_made && !record.dismissed,
        })
    }
    pub fn dismiss_recovery_prompt(&self, authenticated: &AuthenticatedPrincipal) -> Result<()> {
        self.authentication
            .dismiss_recovery_prompt(authenticated.principal.user_id)
    }
    pub fn recover_account(
        &self,
        username: &str,
        code: &str,
        new_password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication
            .consume_recovery_code(username, code, new_password, label)
    }
    pub fn start_enrollment(&self, label: &str, verification_url: &str) -> Result<EnrollmentStart> {
        self.enrollments
            .start_enrollment(None, label, verification_url)
    }
    pub fn preview_enrollment(
        &self,
        actor: &AuthenticatedPrincipal,
        code: &str,
    ) -> Result<EnrollmentView> {
        self.enrollments
            .preview_enrollment(actor.principal.user_id, code)
    }
    pub fn enrollment_status(
        &self,
        id: EnrollmentId,
        secret: &str,
        cancel: bool,
    ) -> Result<EnrollmentView> {
        self.enrollments.enrollment_status(id, secret, cancel)
    }
    pub fn approve_enrollment(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user_code: &str,
    ) -> Result<EnrollmentView> {
        self.require_recent_authentication(authenticated)?;
        self.enrollments
            .approve_enrollment(authenticated.principal.user_id, user_code)
    }
    pub fn cancel_enrollment(
        &self,
        authenticated: &AuthenticatedPrincipal,
        enrollment: EnrollmentId,
    ) -> Result<()> {
        self.enrollments
            .cancel_enrollment(authenticated.principal.user_id, enrollment)
    }
    pub fn complete_enrollment(
        &self,
        enrollment: EnrollmentId,
        completion_secret: &str,
    ) -> Result<NativeCredentialIssue> {
        self.enrollments
            .complete_enrollment(enrollment, completion_secret)
    }
    pub fn native_devices(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<Vec<NativeDeviceView>> {
        self.enrollments
            .native_devices(authenticated.principal.user_id)
    }
    pub fn native_devices_page(
        &self,
        authenticated: &AuthenticatedPrincipal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<NativeDeviceView>> {
        validate_security_page(cursor, limit)?;
        self.enrollments
            .native_devices_page(authenticated.principal.user_id, cursor, limit)
    }
    pub fn revoke_native_device(
        &self,
        authenticated: &AuthenticatedPrincipal,
        credential: NativeCredentialId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(
            actor,
            context,
            "native_credential.revoke",
            &(credential, expected),
            |effects| effects.revoke_native_device(actor.user_id, credential, expected),
        )
    }
    pub fn logout_session(&self, actor: &Principal, device: DeviceId) -> Result<()> {
        self.authentication.revoke_session(actor.user_id, device)
    }
    pub fn username(&self, actor: &Principal) -> Result<String> {
        self.authentication.username(actor.user_id)
    }
    pub fn user_by_name_for_authentication(&self, username: &str) -> Result<UserId> {
        self.authentication.user_by_name(username)
    }
    pub fn passkeys(&self, user: UserId) -> Result<Vec<StoredPasskey>> {
        self.authentication.passkeys(user)
    }
    pub fn passkeys_page(
        &self,
        actor: &Principal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<PasskeyView>> {
        validate_security_page(cursor, limit)?;
        self.authentication
            .passkeys_page(actor.user_id, cursor, limit)
    }
    pub fn register_passkey(
        &self,
        authenticated: &AuthenticatedPrincipal,
        credential_id: &str,
        credential: serde_json::Value,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        self.authentication.insert_passkey(
            authenticated.principal.user_id,
            credential_id,
            credential,
        )
    }
    pub fn complete_verified_passkey_authentication(
        &self,
        user: UserId,
        passkey: PasskeyId,
        expected_revision: Revision,
        expected_record: serde_json::Value,
        credential: serde_json::Value,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication.complete_passkey_authentication(
            user,
            passkey,
            expected_revision,
            expected_record,
            credential,
            label,
        )
    }
    pub fn revoke_passkey(
        &self,
        authenticated: &AuthenticatedPrincipal,
        passkey: PasskeyId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(
            actor,
            context,
            "passkey.revoke",
            &(passkey, expected),
            |effects| effects.revoke_passkey(actor.user_id, passkey, expected),
        )
    }
    pub fn grant(
        &self,
        authenticated: &AuthenticatedPrincipal,
        collection: CollectionId,
        user: UserId,
        role: Role,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.authorize(actor, collection, Action::ManageAccess)?;
        let current = self.access.grant_for_user(collection, user)?;
        let expected = current.map_or(Revision(0), |grant| grant.revision);
        let request = (collection, user, role);
        self.execute_command(actor, context, "grant.set", &request, |effects| {
            effects.set_grant(actor.user_id, collection, user, expected, Some(role))
        })
        .map(|_| ())
    }
    pub fn grants(
        &self,
        actor: &Principal,
        collection: CollectionId,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<GrantView>> {
        self.authorize(actor, collection, Action::ManageAccess)?;
        if search.len() > 256
            || cursor.is_some_and(|value| value.len() > 256)
            || !(1..=100).contains(&limit)
        {
            return Err(Error::Invalid("invalid access search or page size".into()));
        }
        self.access.grants(collection, search, cursor, limit)
    }
    /// The enabled account a collection Owner named when giving access.
    /// The sign-in lookup answers `Unauthenticated` for an unknown name;
    /// here it is a plain "no such account". This tells an Owner no more
    /// than they could learn already: giving access by name works for any
    /// enabled account.
    fn account_named(&self, username: &str) -> Result<UserId> {
        self.authentication
            .user_by_name(username)
            .map_err(|error| match error {
                Error::Unauthenticated => Error::UnknownAccount,
                other => other,
            })
    }
    pub fn grant_for_username(
        &self,
        actor: &Principal,
        collection: CollectionId,
        username: &str,
    ) -> Result<Option<GrantView>> {
        self.authorize(actor, collection, Action::ManageAccess)?;
        let user = self.account_named(username)?;
        self.access.grant_for_user(collection, user)
    }
    pub fn set_grant(
        &self,
        authenticated: &AuthenticatedPrincipal,
        collection: CollectionId,
        username: &str,
        expected: Revision,
        role: Option<Role>,
        context: &CommandContext,
    ) -> Result<Option<GrantView>> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.authorize(actor, collection, Action::ManageAccess)?;
        let user = self.account_named(username)?;
        let request = (collection, user, expected, role);
        self.execute_command(actor, context, "grant.update", &request, |effects| {
            effects.set_grant(actor.user_id, collection, user, expected, role)
        })
    }
}

fn deterministic_collection_id(user: UserId, key: &str) -> CollectionId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] =
        Sha256::digest(format!("junk-collector:collection-create:{user}:{key}"))[..16]
            .try_into()
            .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    CollectionId(uuid::Uuid::from_bytes(bytes))
}

fn deterministic_inventory_uuid(
    owner: impl std::fmt::Display,
    kind: &str,
    key: &str,
) -> uuid::Uuid {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("junk-collector:{kind}:{owner}:{key}"))[..16]
        .try_into()
        .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

fn deterministic_specimen_id(user: UserId, key: &str) -> SpecimenId {
    SpecimenId(deterministic_inventory_uuid(user, "specimen-create", key))
}

fn deterministic_component_id(user: UserId, key: &str) -> ComponentId {
    ComponentId(deterministic_inventory_uuid(user, "component-create", key))
}

fn deterministic_carrier_id(user: UserId, key: &str) -> CarrierId {
    CarrierId(deterministic_inventory_uuid(user, "carrier-create", key))
}

fn deterministic_loan_id(user: UserId, key: &str) -> LoanId {
    LoanId(deterministic_inventory_uuid(user, "loan-start", key))
}

fn validate_bounded_text(value: &str, label: &str, required: bool) -> Result<()> {
    if (required && value.trim().is_empty()) || value.len() > 4096 {
        return Err(Error::Invalid(format!(
            "{label} {} and must be at most 4096 bytes",
            if required {
                "is required"
            } else {
                "is optional"
            }
        )));
    }
    Ok(())
}

fn validate_specimen_details(details: &SpecimenDetails) -> Result<()> {
    validate_bounded_text(&details.label, "specimen label", true)?;
    if let Some(notes) = &details.private_notes {
        validate_bounded_text(notes, "private notes", false)?;
    }
    if let Some(acquisition) = &details.acquisition {
        if let Some(source) = &acquisition.source {
            validate_bounded_text(source, "acquisition source", false)?;
        }
        if let Some(cost) = &acquisition.cost {
            cost.validate()?;
        }
    }
    Ok(())
}

fn validate_component_details(details: &ComponentDetails) -> Result<()> {
    validate_bounded_text(&details.label, "component label", true)?;
    if let Some(carrier) = &details.carrier {
        validate_bounded_text(&carrier.label, "carrier label", true)?;
        if !details.kind.data_bearing() {
            return Err(Error::Invalid(
                "a non-data-bearing component cannot have a carrier".into(),
            ));
        }
        if matches!(carrier.kind, CarrierKind::Case | CarrierKind::Booklet) {
            return Err(Error::Invalid(
                "cases and booklets cannot have carrier identity".into(),
            ));
        }
    }
    Ok(())
}

fn specimen_mut(item: &mut Item, specimen_id: SpecimenId) -> Result<&mut Specimen> {
    item.specimens
        .iter_mut()
        .find(|specimen| specimen.id == specimen_id)
        .ok_or(Error::NotFound)
}

fn deterministic_asset_id(user: UserId, key: &str) -> AssetId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("junk-collector:cover-publish:{user}:{key}"))
        [..16]
        .try_into()
        .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    AssetId(uuid::Uuid::from_bytes(bytes))
}

fn deterministic_new_asset_id(user: UserId, key: &str) -> AssetId {
    AssetId(deterministic_inventory_uuid(user, "asset-create", key))
}

fn validate_asset_upload(kind: &AssetKind, alt_text: &str, bytes: &[u8]) -> Result<()> {
    if !matches!(
        kind,
        AssetKind::Cover | AssetKind::Photo | AssetKind::Scan | AssetKind::Document
    ) {
        return Err(Error::Invalid(
            "asset kind must be cover, photo, scan, or document".into(),
        ));
    }
    if bytes.len() > MAX_ASSET_BYTES || alt_text.len() > 4096 {
        return Err(Error::Invalid("asset exceeds upload limit".into()));
    }
    Ok(())
}

fn deterministic_job_id(user: UserId, operation: &str, key: &str) -> JobId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("{user}:{operation}:{key}").as_bytes())[..16]
        .try_into()
        .expect("SHA-256 prefix");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    JobId(uuid::Uuid::from_bytes(bytes))
}

fn validate_security_page(cursor: Option<&str>, limit: u16) -> Result<()> {
    if cursor.is_some_and(|value| value.len() > 128) || !(1..=100).contains(&limit) {
        return Err(Error::Invalid("invalid security page".into()));
    }
    Ok(())
}

/// New digital packages share playable files and covers; companions need review.
fn default_import_visibility(file_audio: bool, name: &str) -> Visibility {
    let basename = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let ordinary_cover = basename.rsplit_once('.').is_some_and(|(stem, ext)| {
        ["cover", "folder", "front"].contains(&stem)
            && ["jpg", "jpeg", "png", "webp"].contains(&ext)
    });
    if file_audio && !collector_modules::music::files::is_audio_name(name) && !ordinary_cover {
        Visibility::Curators
    } else {
        Visibility::Shared
    }
}
