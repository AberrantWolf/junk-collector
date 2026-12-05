use super::*;

/// Ephemeral provider thumbnail; never an archived Asset or verification evidence.
pub struct ArtworkPreview {
    pub bytes: Vec<u8>,
    pub media_type: String,
}
pub const MAX_ARTWORK_PREVIEW_BYTES: u64 = 1024 * 1024;
pub trait ArtworkSourcePort: Send + Sync {
    /// Advisory original size, without downloading its body. Unknown lengths
    /// remain unknown; acquisition must enforce its own bound on actual bytes.
    fn original_size(
        &self,
        release_id: &str,
        image_id: &str,
        cancelled: &dyn Fn() -> Result<bool>,
    ) -> Result<Option<u64>>;

    fn preview(
        &self,
        release_id: &str,
        image_id: &str,
        cancelled: &dyn Fn() -> Result<bool>,
    ) -> Result<ArtworkPreview>;
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum MetadataAuthorityChange {
    SelectCandidate {
        candidate: MetadataCandidateIdentity,
    },
    ClearSelectedCandidate,
    /// Explicitly detach from the current MusicBrainz match without falling back to automatic matching.
    /// Set `include_discogs: true` to detach any supplemental Discogs link at the same time.
    DetachMatch {
        #[serde(default)]
        include_discogs: bool,
    },
    /// Detach supplemental Discogs (whether explicitly linked or auto-discovered from MusicBrainz).
    ClearDiscogsLink,
    SetFieldOverride {
        field: MetadataField,
        value: String,
        language: Option<LanguageTag>,
    },
    ClearFieldOverride {
        field: MetadataField,
    },
    SetArtworkChoice {
        asset_id: AssetId,
    },
    ClearArtworkChoice,
    SetDomainOverrides {
        #[serde(deserialize_with = "deserialize_domain_override")]
        overrides: ModuleData,
    },
    ClearDomainOverrides,
    SetAlbumOverrides {
        title: Option<String>,
        artist: Option<String>,
        digital_source: Option<String>,
    },
    /// Accept a review reason as it is for the state the curator saw.
    AcceptReview {
        reason: MetadataReviewReason,
        state: String,
    },
    ClearAcceptedReview {
        reason: MetadataReviewReason,
    },
    /// Record that these entries are separate albums, so "Possibly one album
    /// with another entry" stops asking about them. They can still be
    /// grouped by hand later.
    KeepSeparate {
        item_ids: Vec<ItemId>,
    },
    /// Undo `KeepSeparate` for these entries.
    ClearKeepSeparate {
        item_ids: Vec<ItemId>,
    },
    /// Give each original of a music album a disc number, so the album plays
    /// as a whole. An empty list numbers only what can be numbered without
    /// guessing (from tags or distinct folder names such as "Disc 2") and is
    /// refused when anything would be left unnumbered.
    NumberDiscs {
        #[serde(default)]
        discs: Vec<DiscNumber>,
    },
}

/// One original's disc number in its album.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscNumber {
    pub source_representation_id: RepresentationId,
    pub disc_position: u16,
}

// Internally tagged commands buffer their contents before variant decoding. Decode
// this submitted override through Value because serde's buffer cannot supply the
// RawValue token; immutable archived ModuleData still retains its raw JSON.
pub(super) fn deserialize_domain_override<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<ModuleData, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SubmittedOverride {
        module: ModuleId,
        schema_version: u32,
        payload: serde_json::Value,
    }
    let value = SubmittedOverride::deserialize(deserializer)?;
    Ok(ModuleData {
        module: value.module,
        schema_version: value.schema_version,
        payload: RawJson::from_value(value.payload),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMetadataAuthorityCommand {
    pub expected_revision: Revision,
    pub change: MetadataAuthorityChange,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RefreshMetadataCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_import: Option<ImportId>,
    pub expected_revision: Revision,
    pub observation: MetadataRefreshObservation,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderArtworkLink {
    pub provider_record_id: String,
    pub asset_id: AssetId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshProviderMetadataCommand {
    pub expected_revision: Revision,
    pub snapshot_id: SnapshotId,
    /// Required for DAT-backed metadata: the catalog match that selected it.
    pub source_observation_id: Option<ObservationId>,
    #[serde(default)]
    pub artwork: Vec<ProviderArtworkLink>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishProviderArtworkCommand {
    pub snapshot_id: SnapshotId,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataView {
    pub item_id: ItemId,
    pub revision: Revision,
    pub authority: MetadataAuthority,
    pub display: ResolvedMetadataDisplay,
    pub candidates: Vec<MetadataCandidateObservation>,
    pub current_candidates: Vec<MetadataCandidateIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataProviderAvailability {
    Available,
    Unconfigured,
    Inapplicable,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataProviderView {
    pub id: ModuleId,
    pub label: String,
    pub availability: MetadataProviderAvailability,
    pub can_acquire: bool,
    pub guidance: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataLookupKind {
    ReleaseId,
    DiscId,
    Search,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataLookupChoice {
    pub id: String,
    pub kind: MetadataLookupKind,
    pub label: String,
    pub value: String,
    pub recommended: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataCandidateView {
    pub identity: MetadataCandidateIdentity,
    /// What people call the match's source, such as "MusicBrainz".
    pub provider_label: String,
    pub title: MetadataText,
    pub subtitle: Option<MetadataText>,
    pub artwork: Option<AssetId>,
    pub complete_identity: bool,
    pub strength: MatchStrength,
    pub current: bool,
    pub selected: bool,
    pub accepted_automatically: bool,
    pub music_layout: Option<MetadataMusicLayout>,
    pub unmatched: bool,
    pub provider_priority: u16,
    #[schema(value_type = Object)]
    pub details: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataMusicLayout {
    pub release_id: String,
    pub album_id: Option<String>,
    pub artist: Option<String>,
    pub edition: Option<String>,
    /// Whether MusicBrainz lists this release as a physical CD, digital-only,
    /// or another format, when medium formats are recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_kind: Option<collector_modules::music::MusicBrainzReleaseKind>,
    pub discs: Vec<MetadataMediumLayout>,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataMediumLayout {
    pub position: u16,
    /// The medium format as MusicBrainz lists it (e.g. "CD", "Digital Media").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub disc_ids: Vec<String>,
    pub tracks: Vec<MetadataTrackTitle>,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataTrackTitle {
    pub position: u16,
    pub title: String,
    /// The length the provider lists, when it lists one.
    pub length_ms: Option<u32>,
}
pub(super) fn music_layout(
    candidate: &MetadataCandidateObservation,
) -> Option<MetadataMusicLayout> {
    if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return None;
    }
    let release: collector_modules::music::MusicBrainzReleaseObservation =
        candidate.observation.parse().ok()?;
    if release.validate().is_err() || release.release_id != candidate.identity.provider_record_id {
        return None;
    }
    let release_kind = release.release_kind();
    Some(MetadataMusicLayout {
        release_id: release.release_id,
        album_id: release.release_group_id,
        artist: release.artist_credit,
        edition: release.disambiguation,
        release_kind,
        discs: release
            .media
            .into_iter()
            .map(|medium| MetadataMediumLayout {
                position: medium.position,
                format: medium.format,
                disc_ids: medium.disc_ids,
                tracks: medium
                    .tracks
                    .into_iter()
                    .map(|track| MetadataTrackTitle {
                        position: track.position,
                        title: track.title,
                        length_ms: track.length_ms,
                    })
                    .collect(),
            })
            .collect(),
    })
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataCatalogSourceView {
    pub observation_id: ObservationId,
    pub snapshot_id: SnapshotId,
    pub label: String,
    pub current: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataPermissions {
    pub can_update: bool,
}

pub use crate::disc_numbering::DiscChoice;
pub use collector_modules::review::{
    ReviewAction, ReviewLevel, ReviewReason, ReviewReason as MetadataReviewReason, ReviewWayOut,
    level as review_reason_level, reasons as review_reasons, reasons_for as review_reasons_for,
};

/// One open review reason as a person reads it: the collection type supplies
/// its level, words and the ways out that can work. Both the Review listing
/// and an entry's own review return this shape, with the same words.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct ReviewReasonView {
    pub code: ReviewReason,
    pub level: ReviewLevel,
    /// A few words for chips and filters.
    pub label: String,
    /// A plain sentence a person can act on.
    pub sentence: String,
    /// Ways out that can actually work for this reason, best first. Never
    /// empty: every reason a type lists has at least one.
    pub ways_out: Vec<ReviewWayOut>,
    /// Technical detail (raw error text) for an expandable "details" line;
    /// never part of the sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For `discs_need_numbers`, on the entry's own review: each import of
    /// the album with its folder, track count, current and suggested disc,
    /// to build the "Number the discs" form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discs: Option<Vec<DiscChoice>>,
    /// The import the reason is about (`import_failed`, `import_waiting`,
    /// `upload_interrupted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_id: Option<ImportId>,
    /// The failed work `retry` restarts (`lookup_failed`, `work_failed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
}

/// Recorded facts for one reason that its sentence or ways out depend on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewReasonFacts {
    /// A short count of files by kind ("1 text file").
    pub files: Option<String>,
    /// Systems a game waits for a catalog of.
    pub systems: Option<String>,
    /// What stopped, in plain words.
    pub work: Option<String>,
    /// Why, in plain words.
    pub cause: Option<String>,
    /// Raw technical text, kept out of the sentence.
    pub detail: Option<String>,
    pub import_id: Option<ImportId>,
    pub import_name: Option<String>,
    pub job_id: Option<JobId>,
    pub retryable: bool,
    /// Whether the import's files are saved; `None` when not known.
    pub files_saved: Option<bool>,
    /// The import is the entry's only one.
    pub only_import: bool,
    pub discs: Option<Vec<DiscChoice>>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataReviewView {
    pub digital_source_eligible: bool,
    pub read_revision: String,
    pub item_id: ItemId,
    pub revision: Revision,
    pub authority: MetadataAuthority,
    pub display: ResolvedMetadataDisplay,
    pub candidates: Vec<MetadataCandidateView>,
    /// Open reasons with their words and ways out, most urgent first: the
    /// same list the Review row of this entry shows.
    pub review_reasons: Vec<ReviewReasonView>,
    /// Reasons accepted as they are for the entry's current state.
    pub accepted_reasons: Vec<ReviewReasonView>,
    /// True while an import of the entry still works, so the reasons known
    /// once its tracks are read can't be worked out yet. Read again until
    /// it is false.
    pub track_reasons_pending: bool,
    /// The album's own sentence when it can't play as a whole and no reason
    /// in `review_reasons` says so: its tracks can't be played, none were
    /// read and no import is left to read them, or they aren't known yet
    /// (`track_reasons_pending`). Shown once, with no way out.
    pub album_playback_note: Option<String>,
    /// Digest the client sends back when accepting a reason, so acceptance
    /// applies only to the state the curator saw.
    pub review_state: String,
    pub proposed_candidate: Option<MetadataCandidateIdentity>,
    pub preferred_language: LanguageTag,
    pub providers: Vec<MetadataProviderView>,
    pub lookup_choices: Vec<MetadataLookupChoice>,
    pub catalog_sources: Vec<MetadataCatalogSourceView>,
    pub permissions: MetadataPermissions,
    pub terms: collector_modules::MetadataTerms,
    /// Systems a person may choose for the entry. Empty for a type that has
    /// no system.
    pub recognized_systems: Vec<collector_modules::games::StandardGameSystem>,
    /// Whether the entry can be identified against the collection's game
    /// catalogs (`POST /items/{id}/identify-game`).
    pub catalog_identification: bool,
    /// What people call each provider the page may name (the matches'
    /// sources, and the source of the name and fields shown), by provider id.
    pub provider_labels: BTreeMap<String, String>,
    /// The schema version a `set_domain_overrides` change must carry: the
    /// entry's module's current one. Absent when the module isn't installed.
    pub domain_schema_version: Option<u32>,
    pub identification: Option<collector_modules::games::GameIdentification>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicBrainzEditionSummary {
    pub release_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disambiguation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barcode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub disc_count: u16,
    pub track_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    pub matches_disc_id: bool,
    pub is_current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MusicBrainzEditionsPage {
    pub editions: Vec<MusicBrainzEditionSummary>,
    pub total_count: u32,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicBrainzEditionRecord {
    pub release_id: String,
    pub title: String,
    pub disambiguation: Option<String>,
    pub date: Option<String>,
    pub country: Option<String>,
    pub barcode: Option<String>,
    pub format: Option<String>,
    pub disc_count: u16,
    pub track_count: u32,
    pub labels: Vec<String>,
    pub disc_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicBrainzEditionLookupResult {
    pub editions: Vec<MusicBrainzEditionRecord>,
    pub total_count: u32,
    pub truncated: bool,
}

pub trait MusicBrainzEditionLookupPort: Send + Sync {
    fn release_group_editions(
        &self,
        release_group_id: &str,
    ) -> Result<MusicBrainzEditionLookupResult>;
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum AcquireMetadataCommand {
    DigitalAlbumChoice {
        job_id: JobId,
        release_id: String,
        #[serde(default)]
        assignments: Option<Vec<crate::DigitalTrackAssignment>>,
    },
    MusicBrainzRelease {
        release_id: String,
        #[serde(default)]
        refresh: bool,
        /// When true, immediately select the fetched release (clearing detached state).
        #[serde(default)]
        adopt: bool,
    },
    MusicBrainzDisc {
        disc_id: String,
        #[serde(default)]
        refresh: bool,
    },
    MusicBrainzSearch {
        query: String,
        #[serde(default)]
        refresh: bool,
    },
    /// Fetch supplemental credits, labels, and dates from a Discogs release (ID or URL).
    DiscogsRelease {
        release_id: String,
        #[serde(default)]
        refresh: bool,
        /// True only when the curator manually entered/pasted this release ID or URL.
        #[serde(default)]
        explicit_link: bool,
    },
    CoverArtRelease {
        release_id: String,
        #[serde(default)]
        image_id: Option<String>,
    },
    CoverArtListing {
        candidate: MetadataCandidateIdentity,
    },
    CoverArtImage {
        candidate: MetadataCandidateIdentity,
        image_id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyMetadataSnapshotCommand {
    pub expected_revision: Revision,
    pub snapshot_id: SnapshotId,
    pub source_observation_id: Option<ObservationId>,
    #[serde(default)]
    pub artwork: Vec<ProviderArtworkLink>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MetadataArtworkOption {
    pub snapshot_id: SnapshotId,
    pub release_id: String,
    pub image_id: String,
    pub front: bool,
    pub back: bool,
    pub approved: bool,
    pub types: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompleteMetadataAcquisitionCommand {
    pub job_id: JobId,
    pub expected_revision: Revision,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompletedMetadataAcquisition {
    Metadata {
        review: Box<MetadataReviewView>,
        outcome: MetadataRefreshOutcome,
    },
    ArtworkOptions {
        options: Vec<MetadataArtworkOption>,
    },
    ArtworkPublished {
        asset: Box<crate::PresentedAsset>,
    },
}

pub(super) struct LoadedMetadataAuthority {
    pub(super) revision: Revision,
    pub(super) authority: MetadataAuthority,
    pub(super) legacy: Vec<MetadataRefreshObservation>,
    pub(super) current: Option<Vec<MetadataCandidateIdentity>>,
}
