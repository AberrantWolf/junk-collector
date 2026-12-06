use crate::*;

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
    fn music_credit_people(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicCreditPeopleQuery,
    ) -> Result<Page<MusicCreditPerson>>;
    fn music_credit_entries(
        &self,
        collection: CollectionId,
        user: UserId,
        query: &MusicCreditEntriesQuery,
    ) -> Result<Page<MusicCreditMatchRow>>;
    fn item(&self, id: ItemId) -> Result<Item>;
    /// Who may finish or retry a permanent deletion of this entry that is
    /// past deleting its rows, whether it is still being cleaned up or done.
    fn entry_deletion_access(&self, id: ItemId) -> Result<Option<EntryDeletionAccess>>;
    /// Who may finish or retry a permanent deletion of these originals of an
    /// entry that stays, once all of them are gone from it.
    fn file_deletion_access(
        &self,
        item: ItemId,
        captures: &[CaptureId],
    ) -> Result<Option<EntryDeletionAccess>>;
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
    /// With `retry_only` it only finishes or cleans up after an earlier
    /// deletion of them, and refuses if any is still on the entry.
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
        retry_only: bool,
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
    fn music_credit_people(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicCreditPeopleQuery,
    ) -> Result<Page<MusicCreditPerson>>;
    fn music_credit_entries(
        &self,
        collection: CollectionId,
        user: UserId,
        query: &MusicCreditEntriesQuery,
    ) -> Result<Page<MusicCreditMatchRow>>;
    fn item(&self, id: ItemId) -> Result<Item>;
    /// Who may finish or retry a permanent deletion of this entry that is
    /// past deleting its rows, whether it is still being cleaned up or done.
    fn entry_deletion_access(&self, id: ItemId) -> Result<Option<EntryDeletionAccess>>;
    /// Who may finish or retry a permanent deletion of these originals of an
    /// entry that stays, once all of them are gone from it.
    fn file_deletion_access(
        &self,
        item: ItemId,
        captures: &[CaptureId],
    ) -> Result<Option<EntryDeletionAccess>>;
    fn work(&self, id: WorkId) -> Result<Work>;
    fn edition(&self, id: EditionId) -> Result<Edition>;
    fn capture(&self, id: CaptureId) -> Result<Capture>;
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
    fn music_credit_people(
        &self,
        collection: CollectionId,
        user: UserId,
        query: MusicCreditPeopleQuery,
    ) -> Result<Page<MusicCreditPerson>> {
        Catalog::music_credit_people(self, collection, user, query)
    }
    fn music_credit_entries(
        &self,
        collection: CollectionId,
        user: UserId,
        query: &MusicCreditEntriesQuery,
    ) -> Result<Page<MusicCreditMatchRow>> {
        Catalog::music_credit_entries(self, collection, user, query)
    }
    fn item(&self, id: ItemId) -> Result<Item> {
        Catalog::item(self, id)
    }
    fn entry_deletion_access(&self, id: ItemId) -> Result<Option<EntryDeletionAccess>> {
        Catalog::entry_deletion_access(self, id)
    }
    fn file_deletion_access(
        &self,
        item: ItemId,
        captures: &[CaptureId],
    ) -> Result<Option<EntryDeletionAccess>> {
        Catalog::file_deletion_access(self, item, captures)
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
    /// With `retry_only` it only finishes or cleans up after an earlier
    /// deletion of them, and refuses if any is still on the entry.
    fn purge_item_files(
        &self,
        id: ItemId,
        expected: Revision,
        captures: &[CaptureId],
        remove_copies: bool,
        requester: UserId,
        retry_only: bool,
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
    pub(crate) fn from_state(state: AssetState, role: Role) -> Self {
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
    pub copy_id: SpecimenId,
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
    /// The person skipped making extra formats after it failed. The files it
    /// made were removed, and the import no longer waits on this step.
    #[serde(default)]
    pub preparation_skipped: bool,
    /// The extra formats this skipped step saved and still has to remove.
    /// Recorded once, when the step is skipped; `None` once they are gone.
    /// Saving the intent never writes it.
    #[serde(default)]
    pub preparation_skipped_copies: Option<Vec<RepresentationId>>,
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
    /// The step is optional and failed, so the person may skip it instead
    /// of retrying. The server decides which steps are optional.
    pub skippable: bool,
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

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SkipIngestStepCommand {
    /// The step's name, as `IngestStepView::step` gives it.
    pub step: String,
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
    /// Mark an import's failed extra-format step skipped, in one write:
    /// forget its failure, cancel its batch's queued and running tracks that
    /// no other request shares, and record the copies the step saved, which
    /// the next pass removes once.
    fn skip_guided_preparation(
        &self,
        id: ImportId,
        user: UserId,
        copies: &[RepresentationId],
    ) -> Result<()>;
    /// After the next pass tried to remove a skipped step's copies: with no
    /// error they are gone and nothing is left to remove; with an error the
    /// step says so and a later pass tries again, after a wait that grows
    /// with each failure.
    fn settle_skipped_preparation_removal(&self, id: ImportId, error: Option<String>)
    -> Result<()>;
    /// Whether a skipped step's failed removal has waited long enough to be
    /// tried again.
    fn skipped_preparation_removal_due(&self, id: ImportId) -> Result<bool>;
    /// Let the next pass try a skipped step's removal straight away, when the
    /// person asks for it again.
    fn hasten_skipped_preparation_removal(&self, id: ImportId) -> Result<()>;
    /// Replace an import's saved extra-format failure, only while it still
    /// reads `old` and the step isn't skipped, so it can't undo a skip or
    /// overwrite a newer result.
    fn replace_guided_preparation_error(
        &self,
        id: ImportId,
        old: &str,
        new: Option<String>,
    ) -> Result<()>;
    /// Imports whose extra-format step has a batch and a saved failure,
    /// so a restart can read that failure again under today's rules.
    fn guided_preparation_failures(
        &self,
        after: Option<ImportId>,
        limit: u16,
    ) -> Result<Vec<ImportId>>;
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

pub(crate) fn safe_job_result(
    kind: &str,
    result: Option<&serde_json::Value>,
) -> Option<JobResultView> {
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
    fn dismiss_metadata_lookup(&self, id: JobId, user: UserId) -> Result<()>;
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
    /// Whether a skipped batch may remove this copy: the batch's own track
    /// job finished (so it saved the copy), and nothing else wants it — no
    /// request for that one track, and no other live request of any person
    /// that names the copy, whether it would make it or found it ready.
    fn preparation_copy_removable(
        &self,
        batch: JobId,
        job: JobId,
        copy: RepresentationId,
    ) -> Result<bool>;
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
    fn renew_native_credential(
        &self,
        user: UserId,
        credential: NativeCredentialId,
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
        retry_only: bool,
    ) -> Result<ItemPurgeResult> {
        Catalog::purge_item_files(
            self,
            id,
            expected,
            captures,
            remove_copies,
            requester,
            retry_only,
        )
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
