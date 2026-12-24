//! Shared transport contracts; no application policy or storage mechanisms.
use collector_core::*;
use serde::{Deserialize, Serialize};

/// Authenticated control-plane advertisement; each endpoint has the same server identity.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LocalPlaybackDescriptor {
    pub server_id: ServerId,
    pub endpoints: Vec<LocalPlaybackEndpoint>,
    pub remote_media_allowed: bool,
    /// True when this listener serves direct audio streaming and downloads
    /// (always true on private/LAN listeners, or when `remote_media_allowed` is true).
    #[serde(default)]
    pub direct_media_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_media: Option<RemoteMediaEndpoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteMediaEndpoint {
    pub base_url: String,
    pub server_id: ServerId,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteGrantRequest {
    /// None requests a bounded synthetic reachability probe, never library access.
    pub target: Option<PlaybackTarget>,
}

#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RemoteMediaGrant {
    pub token: String,
    pub url: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub server_id: ServerId,
    pub length: u64,
    pub etag: String,
}

#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RemoteMediaSample {
    pub start: u64,
    pub end: u64,
    pub digest: Digest,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RemoteMediaTest {
    pub grant: RemoteMediaGrant,
    pub samples: Vec<RemoteMediaSample>,
}

/// Socket-only DTOs; a media service credential cannot issue user grants.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaAuthorizeRequest {
    pub token: String,
    pub origin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaFile {
    /// Relative to the separately configured read-only archive root.
    pub relative_path: Option<String>,
    /// Synthetic probe only; bounded by the authority client before decoding.
    pub inline: Option<String>,
    pub length: u64,
    pub digest: Digest,
    pub media_type: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaReadTicket {
    pub handle: String,
    pub file: MediaFile,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaHandleRequest {
    pub handle: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LocalPlaybackEndpoint {
    pub https_url: String,
    pub webtransport_url: String,
    pub certificate_pem: String,
    /// SHA-256 of the DER leaf, as required by WebTransport serverCertificateHashes.
    pub certificate_sha256: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaybackTarget {
    pub item_id: ItemId,
    pub representation_id: RepresentationId,
    pub file_index: usize,
}

#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BrowserPlaybackGrant {
    pub token: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionListSummary {
    pub id: CollectionListId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub name: String,
    pub kind: CollectionListKind,
    pub entry_count: u32,
    pub can_edit: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CollectionListsQuery {
    pub search: Option<String>,
    pub cursor: Option<CollectionListId>,
    pub limit: Option<u16>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListEntriesQuery {
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateCollectionList {
    pub kind: Option<CollectionListKind>,
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionListChange {
    Rename {
        name: String,
    },
    Delete,
    Remove {
        entry_id: ListEntryId,
    },
    Move {
        entry_id: ListEntryId,
        before: Option<ListEntryId>,
    },
    Append {
        item_id: ItemId,
        source_representation_id: Option<RepresentationId>,
        track_position: Option<u16>,
    },
    /// Adds several whole entries, in this order, as one change: either all
    /// of them are added or none are.
    AppendEntries {
        item_ids: Vec<ItemId>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCollectionList {
    pub expected_revision: Revision,
    pub change: CollectionListChange,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ListEntryAvailability {
    Entry,
    Streamable,
    SourceUnavailable,
    EntryRemoved,
    ModuleUnavailable,
    Available {
        representation_id: RepresentationId,
        file_index: usize,
        media_type: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PresentedListEntry {
    pub source: Option<ListTarget>,
    pub audio: Option<MusicTrackAvailability>,
    pub id: ListEntryId,
    pub position: u32,
    pub item_id: Option<ItemId>,
    pub title: String,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub disc_position: Option<u16>,
    pub track_position: Option<u16>,
    pub artwork: Option<AssetId>,
    pub availability: ListEntryAvailability,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionListView {
    pub list: CollectionListSummary,
    pub entries: Page<PresentedListEntry>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MusicTrackAvailabilityState {
    Unavailable {
        reason: String,
    },
    Available {
        representation_id: RepresentationId,
        file_id: collector_core::PackageFileId,
        file_index: usize,
        length: ByteLength,
        media_type: String,
        digest: Digest,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicTrackCredit {
    pub role: String,
    pub role_label: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicTrackAvailability {
    #[serde(default)]
    pub album_selection: MusicAlbumSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_position: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_format: Option<MusicAudioFormat>,
    pub capture_id: CaptureId,
    pub source_label: String,
    pub disc_position: Option<u16>,
    pub source_representation_id: RepresentationId,
    pub track_position: u16,
    /// Coordinate in the source PCM timeline at sample_rate(), with native channels.
    pub start_frame: PcmFrame,
    /// Decoded track-local frames; MP3 gapless knowledge is separate in audio_format.
    pub frame_count: PcmFrame,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MusicTrackCredit>,
    pub state: MusicTrackAvailabilityState,
    /// An authorized original can supply audio for cached conversion or streaming.
    #[serde(default)]
    pub can_stream_original: bool,
    /// True when this track comes from a disc image (CD BIN/CUE or game-disc audio)
    /// rather than an individual audio file.
    #[serde(default)]
    pub is_disc_track: bool,
    /// True when this track is lossless and supports tagged FLAC download.
    #[serde(default)]
    pub can_export_flac: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MusicAlbumSelection {
    #[default]
    Included,
    Excluded,
    NeedsReview,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicAudioFormat {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: Option<u32>,
    pub delay_frames: Option<u32>,
    pub padding_frames: Option<u32>,
}
impl MusicTrackAvailability {
    pub fn sample_rate(&self) -> u32 {
        self.audio_format
            .as_ref()
            .map_or(44_100, |format| format.sample_rate)
    }
    pub fn primary_playback(&self) -> bool {
        true
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicSearchQuery {
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicSearchRecord {
    #[serde(default)]
    pub source_representation_id: Option<RepresentationId>,
    pub duration_ms: Option<u64>,
    pub item_id: ItemId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub disc_position: Option<u16>,
    pub track_position: u16,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicCreditPeopleQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicCreditPerson {
    pub person_key: String,
    pub display_name: String,
    pub role: String,
    pub role_label: String,
    pub album_count: u32,
    pub track_count: u32,
}

fn default_include_same_name() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicCreditEntriesQuery {
    pub person_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default = "default_include_same_name")]
    pub include_same_name: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicCreditTrackHit {
    pub disc_position: u16,
    pub track_position: u16,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub sources: Vec<MusicTrackAvailability>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicCreditEntry {
    pub item_id: ItemId,
    pub collection_id: CollectionId,
    pub album_title: String,
    pub album_artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork: Option<AssetId>,
    pub album_credit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_detail: Option<String>,
    #[serde(default)]
    pub name_match_only: bool,
    pub tracks: Vec<MusicCreditTrackHit>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicSearchHit {
    pub song: MusicSearchRecord,
    pub artwork: Option<AssetId>,
    /// Source-specific coordinates; empty when no original has been observed.
    pub sources: Vec<MusicTrackAvailability>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClientCollection {
    pub id: CollectionId,
    pub name: String,
    pub can_browse: bool,
    pub can_play: bool,
    pub can_edit_playlists: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClientAlbum {
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub title: String,
    pub artist: String,
    pub artwork: Option<AssetId>,
    pub row_revision: String,
    pub artwork_revision: Option<Revision>,
    pub summary_pending: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AlbumPlaybackSnapshot {
    pub item_id: ItemId,
    pub collection_id: CollectionId,
    pub title: String,
    pub artist: String,
    pub tracks: Vec<MusicTrackAvailability>,
}

/// Recorded album eligibility, independent of device codecs and network routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AlbumPlaybackReadiness {
    Ready,
    NeedsAttention {
        reason: String,
        /// What kind of problem it is, so Review offers the right way out
        /// without reading the words.
        #[serde(default)]
        issue: AlbumPlaybackIssue,
        /// The whole sentence to show, in the same words as the entry's
        /// Review reason ("This album can't play as a whole yet: …").
        #[serde(default)]
        sentence: String,
    },
}

/// Why an album can't play as a whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlbumPlaybackIssue {
    /// Some imports have no disc number, or share one only by their tags or
    /// folder names. Library records saved when shared disc numbers had
    /// their own issue read as this; startup also rebuilds them.
    #[serde(alias = "duplicate_disc_numbers")]
    DiscsUnnumbered,
    /// CD images can't be placed on discs until a release is chosen.
    CdDiscsUnplaced,
    /// Several imports offer the same disc; one must be chosen to play.
    AlternativeImports,
    /// The tracks have not been read yet.
    TracksNotRead,
    /// Some tracks can't play from their files. Library records saved
    /// before issue codes existed read as this until they are rebuilt.
    #[default]
    TracksUnplayable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentPhase {
    PendingApproval,
    Approved,
    Issued,
    Cancelled,
    Expired,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EnrollmentStart {
    pub id: EnrollmentId,
    pub completion_secret: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EnrollmentView {
    pub user_id: Option<UserId>,
    pub id: EnrollmentId,
    pub requested_label: String,
    pub phase: EnrollmentPhase,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartEnrollment {
    pub device_name: String,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApproveEnrollment {
    pub user_code: String,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompleteEnrollment {
    pub completion_secret: String,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct NativeCredentialIssue {
    pub user_id: UserId,
    pub username: String,
    pub display_name: String,
    pub device_id: NativeCredentialId,
    pub credential: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EnrollmentCompletion<P> {
    #[serde(flatten)]
    pub issue: NativeCredentialIssue,
    pub pairing: P,
}

/// Query facts only: no client refresh session or progress state.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CatalogSummary {
    pub total_items: u64,
    pub total_is_exact: bool,
    pub catalog_revision: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ClientAlbumPage {
    pub items: Vec<ClientAlbum>,
    pub next_cursor: Option<String>,
    pub catalog_revision: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TrackPageQuery {
    pub revision: Option<String>,
    pub cursor: Option<u32>,
    pub max_bytes: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TrackSummary {
    pub tracks_revision: String,
    pub total_items: Option<u64>,
    pub pending: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TrackPage {
    pub summary: TrackSummary,
    pub items: Vec<MusicTrackAvailability>,
    pub next_cursor: Option<u32>,
}
