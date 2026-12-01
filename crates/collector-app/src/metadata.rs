//! Metadata authority and deterministic display resolution. Provider transport
//! belongs in adapters; this module consumes already-bounded observations.

mod maintenance;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use chrono::Utc;
use collector_core::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{
    AssetState, CollectionService, CommandContext, CreateAssetCommand, FrozenAcquisitionJob,
    FrozenMetadataResolution, JobClaim, MetadataAuthorityRecord, Principal, ProcessingPort,
    ProviderRequest, SnapshotQuery, deterministic_inventory_uuid,
};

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
fn deserialize_domain_override<'de, D: serde::Deserializer<'de>>(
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
    pub discs: Vec<MetadataMediumLayout>,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataMediumLayout {
    pub position: u16,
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
fn music_layout(candidate: &MetadataCandidateObservation) -> Option<MetadataMusicLayout> {
    if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return None;
    }
    let release: collector_modules::music::MusicBrainzReleaseObservation =
        candidate.observation.parse().ok()?;
    if release.validate().is_err() || release.release_id != candidate.identity.provider_record_id {
        return None;
    }
    Some(MetadataMusicLayout {
        release_id: release.release_id,
        album_id: release.release_group_id,
        artist: release.artist_credit,
        edition: release.disambiguation,
        discs: release
            .media
            .into_iter()
            .map(|medium| MetadataMediumLayout {
                position: medium.position,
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

/// Words and ways out for a reason in a collection of this type. `None` when
/// the type does not use the reason.
pub fn review_reason_view(
    module: &str,
    reason: ReviewReason,
    facts: &ReviewReasonFacts,
) -> Option<ReviewReasonView> {
    let text = collector_modules::review::describe(
        module,
        reason,
        &collector_modules::review::ReasonFacts {
            import_name: facts.import_name.as_deref(),
            files: facts.files.as_deref(),
            systems: facts.systems.as_deref(),
            work: facts.work.as_deref(),
            cause: facts.cause.as_deref(),
            retryable: facts.retryable,
            files_saved: facts.files_saved,
            only_import: facts.only_import,
        },
    )?;
    Some(ReviewReasonView {
        code: reason,
        level: text.level,
        label: text.label,
        sentence: text.sentence,
        ways_out: text.ways_out,
        detail: facts.detail.clone(),
        discs: facts.discs.clone(),
        import_id: facts.import_id,
        job_id: facts.job_id,
    })
}

/// Views of an entry's reasons: each code once (the first facts win), words
/// from the type, most urgent first, then in the type's own order. The
/// Review list and the entry's own review both build them here.
pub fn review_reason_views(
    module: &str,
    found: Vec<(ReviewReason, ReviewReasonFacts)>,
) -> Vec<ReviewReasonView> {
    let mut seen = std::collections::BTreeSet::new();
    let mut views = Vec::new();
    for (reason, facts) in found {
        // Several imports can each have stopped; other reasons appear once.
        let key = (reason, facts.import_id);
        if !seen.insert(key) {
            continue;
        }
        if let Some(view) = review_reason_view(module, reason, &facts) {
            views.push(view);
        }
    }
    let order = collector_modules::review::reasons_for(module);
    views.sort_by_key(|view| {
        (
            view.level,
            order.iter().position(|reason| *reason == view.code),
        )
    });
    views
}

/// The plain name of a kind of background work, from the type that runs it.
pub fn review_work_name(module: &str, kind: &str) -> Option<&'static str> {
    collector_modules::review::work_name(module, kind)
}

/// Facts saved with an entry's reasons when it is projected, so the Review
/// list words them exactly as the entry's own review does.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredReasonFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub systems: Option<String>,
    /// The import a reason is about, for reasons worked out after the
    /// tracks are read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_id: Option<ImportId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

impl StoredReasonFacts {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    pub fn facts(&self) -> ReviewReasonFacts {
        ReviewReasonFacts {
            files: self.files.clone(),
            systems: self.systems.clone(),
            import_id: self.import_id,
            retryable: self.retryable,
            cause: self.cause.clone(),
            ..Default::default()
        }
    }
}

/// The facts one saved reason carries: the file count for "nothing to
/// play" reasons, the systems a setup reason waits for.
pub fn stored_reason_facts(
    module: &str,
    reason: ReviewReason,
    missing: Option<&(ReviewReason, String)>,
    identification: Option<&collector_modules::games::GameIdentification>,
) -> StoredReasonFacts {
    StoredReasonFacts {
        files: missing
            .filter(|(missing, _)| *missing == reason)
            .map(|(_, files)| files.clone()),
        systems: identification
            .filter(|_| review_reason_level(module, reason) == ReviewLevel::Setup)
            .map(|value| catalog_wait_names(&catalog_wait_key(value)).join(" or "))
            .filter(|names| !names.is_empty()),
        ..Default::default()
    }
}

/// Reasons, in the type's order, that a Review filter may offer.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct ReviewReasonOption {
    pub code: ReviewReason,
    pub level: ReviewLevel,
    pub label: String,
}

pub fn review_reason_options(module: &str) -> Vec<ReviewReasonOption> {
    collector_modules::review::reasons_for(module)
        .iter()
        .filter_map(|reason| {
            review_reason_view(module, *reason, &ReviewReasonFacts::default()).map(|view| {
                ReviewReasonOption {
                    code: view.code,
                    level: view.level,
                    label: view.label,
                }
            })
        })
        .collect()
}

/// Everything the shared reason policy needs about one entry. Both the detail
/// review and the catalog's list rows use it, so they cannot disagree.
pub struct MetadataHealthInput<'a> {
    pub module: &'a str,
    pub authority: &'a MetadataAuthority,
    pub display: &'a ResolvedMetadataDisplay,
    pub current_candidates: &'a [MetadataCandidateObservation],
    pub language: &'a str,
    pub has_cover: bool,
    pub last_lookup_no_match: bool,
    pub identification: Option<&'a collector_modules::games::GameIdentification>,
    /// A saved format covers fewer tracks than the album plays.
    pub partial_saved_format: bool,
    /// The entry's files hold nothing the type can play; a short count of
    /// what they are.
    pub missing_audio: Option<(ReviewReason, &'a str)>,
    /// How many imports of the album need a disc number, when any do.
    pub unnumbered_discs: Option<usize>,
    /// Reasons from recorded checks of the files (an AccurateRip mismatch).
    pub checks: &'a [ReviewReason],
}

/// Whether an entry's original files hold nothing its collection type can
/// play or check, with a short count of what they are. Names only.
/// Whether any import of the entry holds original files. Names only.
pub fn entry_has_originals(item: &Item) -> bool {
    item.captures
        .iter()
        .flat_map(|capture| &capture.representations)
        .any(|representation| representation.source.is_none() && !representation.files.is_empty())
}

pub fn entry_missing_audio(item: &Item) -> Option<(ReviewReason, String)> {
    let names = item
        .captures
        .iter()
        .flat_map(|capture| &capture.representations)
        .filter(|representation| representation.source.is_none())
        .flat_map(|representation| &representation.files)
        .map(|file| file.name.as_str())
        .collect::<Vec<_>>();
    collector_modules::review::missing_playable(&item.domain.module.0, &names)
}

pub struct MetadataHealth {
    /// Reasons still open after accepted reviews are removed.
    pub reasons: Vec<MetadataReviewReason>,
    /// Reasons the curator accepted for the current state.
    pub accepted: Vec<MetadataReviewReason>,
    /// Digest of the evidence the reasons were derived from. Accepting a reason
    /// records it; new evidence changes it and the reason returns.
    pub state: String,
}

pub use collector_modules::games::identification_reasons as game_identification_reasons;

/// The one system every recorded identification agrees on, by name, or
/// `None` when there is none or they leave more than one open.
pub fn detected_system(
    identifications: &[collector_modules::games::GameIdentification],
) -> Option<String> {
    let mut systems = std::collections::BTreeMap::new();
    for identification in identifications {
        for system in collector_modules::games::catalog_systems(identification) {
            systems.insert(system.id, system.name);
        }
    }
    (systems.len() == 1)
        .then(|| systems.into_values().next())
        .flatten()
}

/// Which game catalog download an entry waits for, as a stable key: the
/// systems that could settle it, joined, or "unknown".
pub fn catalog_wait_key(identification: &collector_modules::games::GameIdentification) -> String {
    let systems = collector_modules::games::catalog_systems(identification);
    if systems.is_empty() {
        "unknown".into()
    } else {
        systems
            .iter()
            .map(|system| system.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Catalog names for a `catalog_wait_key`.
pub fn catalog_wait_names(key: &str) -> Vec<String> {
    let systems = collector_modules::games::standard_game_systems();
    key.split(',')
        .filter_map(|id| systems.iter().find(|system| system.id == id))
        .map(|system| system.name.clone())
        .collect()
}

pub fn metadata_health(input: MetadataHealthInput<'_>) -> Result<MetadataHealth> {
    let (ranked, uncertain) =
        automatic_metadata_candidate(input.current_candidates, input.language);
    let proposed = input
        .display
        .candidate
        .as_ref()
        .and_then(|id| input.current_candidates.iter().find(|c| &c.identity == id))
        .or(ranked);
    let user_picked = input.authority.selected_candidate.is_some()
        && input.display.candidate == input.authority.selected_candidate;
    let typed_name = input
        .authority
        .field_overrides
        .iter()
        .any(|field| field.field == MetadataField::Title);
    let mut reasons = input
        .identification
        .map(|value| game_identification_reasons(value, user_picked))
        .unwrap_or_default();
    // "Type a name" answers a catalog that matched nothing, or files it
    // can't check.
    if typed_name {
        reasons.retain(|reason| {
            ![
                crate::review_reasons::NO_MATCH,
                collector_modules::games::UNSUPPORTED_FORMAT,
            ]
            .contains(reason)
        });
    }
    // Files with nothing to play say why there is no name, cover or match.
    if let Some((reason, _)) = input.missing_audio {
        reasons.push(reason);
    }
    let game_reason = !reasons.is_empty();
    let named_by_hand = input
        .authority
        .field_overrides
        .iter()
        .any(|field| field.field == MetadataField::Title);
    // A game reason already says why there is no name.
    if input.display.candidate.is_none() && !named_by_hand && !game_reason {
        reasons.push(crate::review_reasons::MISSING_NAME);
    }
    // Only collection types with an automatic artwork source list a missing
    // cover among their reasons; games have none.
    if input.display.artwork.is_none() && !input.has_cover && !game_reason {
        reasons.push(crate::review_reasons::MISSING_ARTWORK);
    }
    if let Some(reason) = uncertain.filter(|_| !user_picked) {
        reasons.push(reason);
    }
    // A name typed by hand answers "no match found" too.
    if input.last_lookup_no_match && !game_reason && !named_by_hand {
        reasons.push(crate::review_reasons::NO_MATCH);
    }
    // A typed name only conflicts with a name from an outside source (a
    // MusicBrainz release, a game catalog). The files' own tags are what the
    // person is correcting, so differing from them asks nothing.
    if let Some(proposed) = proposed
        && proposed.identity.provider.0 != collector_modules::music::FILE_TAGS_PROVIDER_ID
        && input
            .authority
            .field_overrides
            .iter()
            .any(|field| match field.field {
                MetadataField::Title => field.value != proposed.title.value,
                MetadataField::Subtitle => {
                    Some(field.value.as_str())
                        != proposed.subtitle.as_ref().map(|v| v.value.as_str())
                }
            })
    {
        reasons.push(crate::review_reasons::MANUAL_CONFLICT);
    }
    if input.partial_saved_format {
        reasons.push(crate::review_reasons::PARTIAL_SAVED_FORMAT);
    }
    if input.unnumbered_discs.is_some() {
        reasons.push(crate::review_reasons::DISCS_NEED_NUMBERS);
    }
    reasons.extend(input.checks.iter().copied());
    let mut evidence = input
        .current_candidates
        .iter()
        .map(|candidate| &candidate.identity)
        .collect::<Vec<_>>();
    evidence.sort_by_key(|identity| serde_json::to_string(identity).unwrap_or_default());
    let identification = input.identification.map(|value| {
        (
            value.status.clone(),
            value
                .catalogs
                .iter()
                .map(|c| serde_json::to_string(&c.catalog).unwrap_or_default())
                .collect::<Vec<_>>(),
        )
    });
    // A name typed by hand is part of what was accepted: typing a different one
    // asks again.
    let mut typed = input
        .authority
        .field_overrides
        .iter()
        .map(|field| {
            (
                serde_json::to_string(&field.field).unwrap_or_default(),
                &field.value,
            )
        })
        .collect::<Vec<_>>();
    typed.sort();
    let mut digested = serde_json::to_vec(&(
        "review-state-v2",
        &evidence,
        &input.display.candidate,
        input.last_lookup_no_match,
        &identification,
        input.partial_saved_format,
        &typed,
    ))
    .map_err(|error| Error::Storage(error.to_string()))?;
    // Added only when present, so states accepted before this fact existed
    // stay accepted.
    if let Some((_, files)) = input.missing_audio {
        digested.extend_from_slice(b"\0missing-audio\0");
        digested.extend_from_slice(files.as_bytes());
    }
    // A new check result asks again; added only when present, as above.
    for check in input.checks {
        digested.extend_from_slice(b"\0check\0");
        digested.extend_from_slice(check.key().as_bytes());
    }
    let state = hex::encode(&Sha256::digest(&digested)[..16]);
    // A collection type only ever shows the reasons it uses.
    let used = collector_modules::review::reasons_for(input.module);
    reasons.retain(|reason| used.contains(reason));
    let mut accepted = Vec::new();
    reasons.retain(|reason| {
        let taken = collector_modules::review::acceptable(input.module, *reason)
            && input
                .authority
                .accepted_reviews
                .iter()
                .any(|entry| entry.reason == reason.key() && entry.state == state);
        if taken {
            accepted.push(*reason);
        }
        !taken
    });
    Ok(MetadataHealth {
        reasons,
        accepted,
        state,
    })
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

struct LoadedMetadataAuthority {
    revision: Revision,
    authority: MetadataAuthority,
    legacy: Vec<MetadataRefreshObservation>,
    current: Option<Vec<MetadataCandidateIdentity>>,
}

impl CollectionService {
    pub(crate) fn effective_metadata_for_user(
        &self,
        item: &Item,
        user: UserId,
    ) -> Result<ResolvedMetadataDisplay> {
        self.effective_metadata_for_language(item, &self.metadata_language(user)?)
    }

    pub(crate) fn effective_metadata_for_language(
        &self,
        item: &Item,
        language: &str,
    ) -> Result<ResolvedMetadataDisplay> {
        Ok(self.metadata_view_for_language(item, language)?.display)
    }

    pub fn enqueue_musicbrainz_metadata_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        query: collector_modules::music::MusicBrainzQuery,
        context: &CommandContext,
    ) -> Result<JobId> {
        query.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let job = crate::deterministic_job_id(
            actor.user_id,
            "metadata.musicbrainz.acquire",
            context.key(),
        );
        self.execute_command(
            actor,
            context,
            "metadata.musicbrainz.acquire",
            &(item_id, &query),
            |effects| {
        if !self
            .streaming_providers
            .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            || !self
                .catalog_parsers
                .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
        {
            return Err(Error::Unavailable(
                "MusicBrainz is not configured. Add providers.musicbrainz_user_agent to the server configuration and restart the server."
                    .into(),
            ));
        }

                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: item.collection_id,
                        provider: ModuleId(
                            collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into(),
                        ),
                        operation: OperationId::new(
                            collector_modules::music::MUSICBRAINZ_ACQUIRE_OPERATION,
                        )?,
                        source_fingerprint: None,
                        query: RawJson::from_value(
                            serde_json::to_value(&query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes: 8 * 1024 * 1024,
                    },
                    collection_binding: eligibility.binding,
                    item_id: Some(item_id),
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                let spec = self.catalog_acquisition_spec(actor, &frozen, job)?;
                effects.enqueue_job(spec)
            },
        )
    }

    pub fn enqueue_cover_art_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        query: collector_modules::music::CoverArtArchiveQuery,
        context: &CommandContext,
    ) -> Result<JobId> {
        query.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let maximum_response_bytes = if matches!(
            query,
            collector_modules::music::CoverArtArchiveQuery::Listing { .. }
        ) {
            8 * 1024 * 1024
        } else {
            crate::MAX_PROVIDER_ARTWORK_BYTES as u64
        };
        let job =
            crate::deterministic_job_id(actor.user_id, "metadata.cover-art.acquire", context.key());
        self.execute_command(
            actor,
            context,
            "metadata.cover-art.acquire",
            &(item_id, &query),
            |effects| {
        if !self
            .streaming_providers
            .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID)
            || !self
                .catalog_parsers
                .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID)
        {
            return Err(Error::Unavailable(
                "Cover Art Archive is not configured. Configure MusicBrainz provider identification and restart the server."
                    .into(),
            ));
        }

                let frozen = FrozenAcquisitionJob {
                    request: ProviderRequest {
                        collection_id: item.collection_id,
                        provider: ModuleId(
                            collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID.into(),
                        ),
                        operation: OperationId::new(
                            collector_modules::music::COVER_ART_ARCHIVE_ACQUIRE_OPERATION,
                        )?,
                        source_fingerprint: None,
                        query: RawJson::from_value(
                            serde_json::to_value(&query)
                                .map_err(|error| Error::Invalid(error.to_string()))?,
                        ),
                        maximum_response_bytes,
                    },
                    collection_binding: eligibility.binding,
                    item_id: Some(item_id),
                    snapshot_id: SnapshotId(job.0),
                    created_at: self.authentication.now(),
                };
                let spec = self.catalog_acquisition_spec(actor, &frozen, job)?;
                effects.enqueue_job(spec)
            },
        )
    }

    /// Publish a previously acquired Cover Art Archive image as an item Asset.
    pub fn publish_provider_artwork(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: PublishProviderArtworkCommand,
        context: &CommandContext,
    ) -> Result<AssetState> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted || eligibility.owner.0 != "org.junk.music" {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let asset_id = crate::deterministic_new_asset_id(actor.user_id, context.key());
        let request = (item_id, &command);
        self.execute_command(
            actor,
            context,
            "metadata.artwork.publish",
            &request,
            |effects| {
                self.processing.ensure_snapshot_current(item_id, command.snapshot_id)?;
                let snapshot = self.processing.snapshot(SnapshotQuery {
                    collection_id: item.collection_id,
                    snapshot_id: command.snapshot_id,
                })?;
                if snapshot.provider.0
                    != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID
                    || snapshot.bytes.0 > crate::MAX_PROVIDER_ARTWORK_BYTES as u64
                {
                    return Err(Error::Invalid(
                        "metadata artwork requires a bounded Cover Art Archive image snapshot"
                            .into(),
                    ));
                }
                let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
                    snapshot.parsed_observation.parse()?;
                observation.validate()?;
                let (release_id, image_id) = match &observation.query {
                    collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id,
                        image_id,
                    } if matches!(
                        observation.outcome,
                        collector_modules::music::MetadataProviderOutcome::Candidates
                    ) => (release_id, image_id),
                    _ => {
                        return Err(Error::Invalid(
                            "Cover Art Archive snapshot contains no acquired image".into(),
                        ));
                    }
                };
                if observation.media_type.as_deref() != Some(snapshot.media_type.as_str()) {
                    return Err(Error::Invalid(
                        "Cover Art Archive image type disagrees with its observation".into(),
                    ));
                }
                let bytes = read_exact_snapshot_bytes(
                    self.processing.as_ref(),
                    &snapshot,
                    crate::MAX_PROVIDER_ARTWORK_BYTES as u64,
                )?;
                effects.create_asset(
                    asset_id,
                    CreateAssetCommand {
                        collection_id: item.collection_id,
                        subject: AssetSubject::Item { item_id },
                        kind: AssetKind::Cover,
                        visibility: Visibility::Shared,
                        alt_text: format!(
                            "Cover Art Archive image {image_id} for MusicBrainz release {release_id}"
                        ),
                    },
                    &bytes,
                    crate::AssetWriteContext::Item(crate::ItemEffectContext { item_id, generation: item.lifecycle.generation, source: crate::ItemEffectSource::Snapshot(command.snapshot_id) }),
                )
            },
        )
    }

    /// Resolve an immutable acquired snapshot into a fresh item-bound observation,
    /// then share the existing revisioned metadata refresh publication effect.
    pub fn refresh_provider_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: RefreshProviderMetadataCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
        if command.artwork.len() > 128 {
            return Err(Error::Invalid("too many provider artwork links".into()));
        }
        let mut linked = BTreeSet::new();
        if command.artwork.iter().any(|value| {
            value.provider_record_id.is_empty()
                || value.provider_record_id.len() > 1024
                || value.provider_record_id.chars().any(char::is_control)
                || !linked.insert(value.provider_record_id.clone())
        }) {
            return Err(Error::Invalid("invalid provider artwork links".into()));
        }
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, &command);
        self.execute_command(
            actor,
            context,
            "metadata.refresh.provider",
            &request,
            |effects| {
                self.processing
                    .ensure_snapshot_current(item_id, command.snapshot_id)?;
                let snapshot = self.processing.snapshot(SnapshotQuery {
                    collection_id: item.collection_id,
                    snapshot_id: command.snapshot_id,
                })?;
                let observation = self.provider_metadata_observation(
                    &item,
                    &eligibility.owner,
                    &command,
                    provider_observation_id(
                        actor.user_id,
                        item_id,
                        &snapshot.provider,
                        context.key(),
                    ),
                )?;
                let refresh = RefreshMetadataCommand {
                    source_import: None,
                    expected_revision: command.expected_revision,
                    observation,
                };
                self.refresh_metadata_effect(
                    &item,
                    &eligibility.owner,
                    &refresh,
                    &self.metadata_language(actor.user_id)?,
                    None,
                    effects,
                )
            },
        )
    }

    fn provider_metadata_observation(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshProviderMetadataCommand,
        observation_id: ObservationId,
    ) -> Result<MetadataRefreshObservation> {
        self.provider_metadata_observation_controlled(
            item,
            owner,
            command,
            observation_id,
            &mut || Ok(false),
        )
    }

    fn provider_metadata_observation_controlled(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshProviderMetadataCommand,
        observation_id: ObservationId,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<MetadataRefreshObservation> {
        let snapshot_id = command.snapshot_id;
        let source_observation_id = command.source_observation_id;
        let artwork_links = &command.artwork;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let parser = self
            .catalog_parsers
            .get(&snapshot.provider.0)
            .ok_or_else(|| Error::Unavailable("metadata provider parser is unavailable".into()))?;
        let bytes = read_exact_snapshot_bytes_controlled(
            self.processing.as_ref(),
            &snapshot,
            if owner.0 == "org.junk.games" {
                512 * 1024 * 1024
            } else {
                8 * 1024 * 1024
            },
            cancelled,
        )?;
        let parsed =
            parser.parse_snapshot(&snapshot, &mut std::io::Cursor::new(&bytes), cancelled)?;
        let artwork = artwork_links
            .iter()
            .map(|value| (value.provider_record_id.clone(), value.asset_id))
            .collect::<BTreeMap<_, _>>();
        let (candidates, raw_observation) = if owner.0 == "org.junk.music"
            && snapshot.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
        {
            if source_observation_id.is_some() {
                return Err(Error::Invalid(
                    "MusicBrainz metadata does not accept a DAT source observation".into(),
                ));
            }
            let observation: collector_modules::music::MusicBrainzSnapshotObservation =
                parsed.observation.parse()?;
            let mut candidates = collector_modules::music::musicbrainz_metadata_candidates(
                &snapshot.digest,
                &observation,
                &parsed.entries,
                &artwork,
            )?;
            if let collector_modules::music::MusicBrainzQuery::DiscId { disc_id, .. } =
                &observation.query
                && !self.has_computed_disc_id(item, disc_id)?
            {
                for candidate in &mut candidates {
                    candidate.complete_identity = false;
                    candidate.strength = MatchStrength::Name;
                    candidate.identity.provider_record_version = Some(format!(
                        "sha256:{}",
                        Digest::sha256(
                            &serde_json::to_vec(candidate)
                                .map_err(|e| Error::Storage(e.to_string()))?
                        )
                        .hex
                    ));
                }
            }
            let raw = json_or_snapshot_reference(&snapshot, bytes);
            (candidates, raw)
        } else if owner.0 == "org.junk.games"
            && snapshot.provider.0 == "org.junk.providers.local-dat"
        {
            if !artwork.is_empty() {
                return Err(Error::Invalid(
                    "the configured DAT provider does not supply artwork".into(),
                ));
            }
            let source_id = source_observation_id
                .ok_or_else(|| Error::Invalid("DAT metadata requires its catalog match".into()))?;
            let source = self.processing.processing_record(source_id)?.observation;
            if source.collection_id != item.collection_id
                || source.snapshot_id != Some(snapshot.id)
                || source.typed_result.module != *owner
            {
                return Err(Error::Invalid(
                    "DAT metadata source does not match this item and snapshot".into(),
                ));
            }
            let representation = match source.source_fingerprint.source {
                PackageScope::Representation(id) => id,
                _ => {
                    return Err(Error::Invalid(
                        "DAT metadata requires committed Representation evidence".into(),
                    ));
                }
            };
            if !item.captures.iter().any(|capture| {
                capture
                    .representations
                    .iter()
                    .any(|value| value.id == representation)
            }) {
                return Err(Error::Invalid(
                    "DAT metadata evidence is not associated with this item".into(),
                ));
            }
            if self
                .processing
                .recorded_source(item.collection_id, source.source_fingerprint.source)?
                != source.source_fingerprint
            {
                return Err(Error::Conflict);
            }
            let catalog = if source.operation.as_str() == "org.junk.games.catalog-verification" {
                match source
                    .typed_result
                    .payload
                    .parse::<collector_modules::games::GameProcessingResult>()?
                {
                    collector_modules::games::GameProcessingResult::CatalogMatch { catalog } => {
                        catalog
                    }
                    _ => {
                        return Err(Error::Invalid(
                            "DAT metadata requires a catalog match result".into(),
                        ));
                    }
                }
            } else if source.operation.as_str() == "org.junk.games.import-analysis" {
                let value: collector_modules::games::GameImportAnalysisOutput =
                    source.typed_result.payload.parse()?;
                let raw = value.observations.get(1).ok_or_else(|| {
                    Error::Invalid("DAT Import analysis contains no catalog result".into())
                })?;
                match raw.parse::<collector_modules::games::GameProcessingResult>()? {
                    collector_modules::games::GameProcessingResult::CatalogMatch { catalog } => {
                        catalog
                    }
                    _ => {
                        return Err(Error::Invalid(
                            "DAT Import analysis has no catalog match".into(),
                        ));
                    }
                }
            } else {
                return Err(Error::Invalid(
                    "DAT metadata requires catalog or Import analysis evidence".into(),
                ));
            };
            let candidates = collector_modules::games::dat_metadata_candidates(
                snapshot.provider.clone(),
                &snapshot.digest,
                &parsed.entries,
                &catalog,
            )?;
            let raw = RawJson::from_value(serde_json::json!({
                "provider":"org.junk.providers.local-dat",
                "snapshot_id":snapshot.id,
                "snapshot_digest":snapshot.digest,
                "source_observation_id":source_id
            }));
            (candidates, raw)
        } else {
            return Err(Error::Invalid(
                "metadata provider is incompatible with the collection owner".into(),
            ));
        };
        let candidate_ids = candidates
            .iter()
            .map(|candidate| candidate.identity.provider_record_id.as_str())
            .collect::<BTreeSet<_>>();
        if artwork
            .keys()
            .any(|id| !candidate_ids.contains(id.as_str()))
        {
            return Err(Error::Invalid(
                "metadata artwork link does not identify an observed candidate".into(),
            ));
        }
        Ok(MetadataRefreshObservation {
            id: observation_id,
            outcome: if candidates.is_empty() {
                MetadataRefreshOutcome::NoMatch
            } else {
                MetadataRefreshOutcome::Candidates
            },
            candidates,
            raw_observation,
            observed_at: self.authentication.now(),
        })
    }

    /// Curator detail, including raw candidate observations.
    pub fn metadata_view(&self, actor: &Principal, item_id: ItemId) -> Result<MetadataView> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        self.metadata_view_for_language(&item, &self.metadata_language(actor.user_id)?)
    }
    fn metadata_view_for_language(&self, item: &Item, language: &str) -> Result<MetadataView> {
        let generation = self.care.metadata_read_clock()?;
        let key = Digest::sha256(
            &serde_json::to_vec(&(item.id, item.revision, language, &generation))
                .map_err(|e| Error::Storage(e.to_string()))?,
        )
        .hex;
        let cached = self
            .metadata_reads
            .lock()
            .map_err(|_| Error::Unavailable("metadata cache lock failed".into()))?
            .get(&key)
            .map(|(view, _)| view.clone());
        if let Some(view) = cached {
            if generation != self.care.metadata_read_clock()? {
                return Err(Error::CatalogBusy);
            }
            return Ok(view);
        }
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy,
            current,
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        let active = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        self.reassess_music_edition(item, &mut authority, &active, language)?;
        let display = resolve_metadata_display(
            item,
            &authority,
            &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
            language,
        )?;
        let current_candidates = current.unwrap_or_else(|| {
            candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect()
        });
        let preferred = authority
            .selected_candidate
            .iter()
            .chain(display.candidate.iter())
            .chain(authority.automatic_candidate.iter())
            .collect::<Vec<_>>();
        let (candidates, current_candidates) =
            maintenance::consolidate_matches(&candidates, &current_candidates, &preferred)?;
        let view = MetadataView {
            item_id: item.id,
            revision,
            authority,
            display,
            candidates,
            current_candidates,
        };
        if generation != self.care.metadata_read_clock()? {
            return Err(Error::CatalogBusy);
        }
        let bytes = serde_json::to_vec(&view)
            .map_err(|e| Error::Storage(e.to_string()))?
            .len();
        if bytes <= 1024 * 1024 {
            let mut cache = self
                .metadata_reads
                .lock()
                .map_err(|_| Error::Unavailable("metadata cache lock failed".into()))?;
            cache.retain(|_, (v, _)| v.item_id != item.id);
            while cache.len() >= 32
                || cache.values().map(|(_, n)| n).sum::<usize>() + bytes > 8 * 1024 * 1024
            {
                cache.pop_first();
            }
            cache.insert(key, (view.clone(), bytes));
        }
        Ok(view)
    }

    pub(crate) fn has_computed_disc_id(&self, item: &Item, disc_id: &str) -> Result<bool> {
        for representation in item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
        {
            let source = PackageScope::Representation(representation.id);
            let fingerprint = self
                .processing
                .recorded_source(item.collection_id, source)?;
            let mut after = None;
            loop {
                let page = self.processing.observations(&crate::ProcessingQuery {
                    collection_id: item.collection_id,
                    source,
                    source_fingerprint: fingerprint.clone(),
                    operation: None,
                    after,
                    limit: 100,
                })?;
                for observation in &page.items {
                    if observation.source_fingerprint == fingerprint
                        && let Some(collector_modules::music::CdProcessingResult::Layout {
                            disc_ids: Some(ids),
                            ..
                        }) = recorded_music_layout(observation)?
                        && ids.musicbrainz == disc_id
                    {
                        return Ok(true);
                    }
                }
                let Some(cursor) = page.next_cursor else {
                    break;
                };
                after = Some(
                    cursor
                        .parse()
                        .map_err(|_| Error::Storage("invalid layout cursor".into()))?,
                );
            }
        }
        Ok(false)
    }

    pub(crate) fn effective_music_release(
        &self,
        item: &Item,
    ) -> Result<Option<collector_modules::music::MusicBrainzReleaseObservation>> {
        let LoadedMetadataAuthority {
            mut authority,
            legacy,
            current,
            ..
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        let current = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        let language = authority
            .automatic_language
            .as_ref()
            .map_or("en", LanguageTag::as_str)
            .to_owned();
        self.reassess_music_edition(item, &mut authority, &current, &language)?;
        let display = resolve_metadata_display(
            item,
            &authority,
            &current,
            authority
                .automatic_language
                .as_ref()
                .map_or("en", LanguageTag::as_str),
        )?;
        if display.resolution == MetadataResolutionKind::Tentative {
            return Ok(None);
        }
        let Some(identity) = display.candidate else {
            return Ok(None);
        };
        if identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
            return Ok(None);
        }
        current
            .iter()
            .find(|candidate| {
                candidate.identity == identity
                    && (candidate.complete_identity
                        || authority.selected_candidate.as_ref() == Some(&identity))
            })
            .map(|candidate| candidate.observation.parse())
            .transpose()
    }

    /// Registration eligibility follows a refreshed observation of the same
    /// release, even when a curator retains an older immutable metadata choice.
    pub(crate) fn music_release_submission_observation(
        &self,
        item: &Item,
        selected: &collector_modules::music::MusicBrainzReleaseObservation,
    ) -> Result<collector_modules::music::MusicBrainzReleaseObservation> {
        let LoadedMetadataAuthority {
            legacy, current, ..
        } = self.authority_or_inventory(item)?;
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            legacy.iter().flat_map(|value| &value.candidates),
        )?;
        if let Some(current) = current
            && let Some(candidate) = candidates.iter().find(|candidate| {
                candidate.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                    && candidate.identity.provider_record_id == selected.release_id
                    && current.contains(&candidate.identity)
            })
        {
            return candidate.observation.parse();
        }
        Ok(selected.clone())
    }

    pub(crate) fn music_disc_assignments(
        &self,
        item: &Item,
    ) -> Result<Vec<collector_modules::music::MusicDiscAssignment>> {
        let authority = self.authority_or_inventory(item)?.authority;
        authority
            .domain_overrides
            .filter(|data| {
                data.module == item.domain.module
                    && data.schema_version == 1
                    && item.domain.schema_version == 1
            })
            .map(|value| {
                value
                    .payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
                    .map(|value| value.disc_assignments)
            })
            .transpose()
            .map(|value| value.unwrap_or_default())
    }

    pub fn metadata_review(
        &self,
        actor: &Principal,
        item_id: ItemId,
    ) -> Result<MetadataReviewView> {
        let read_revision = self.metadata_read_revision(actor, item_id)?.revision;
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let view = self.metadata_view(actor, item_id)?;
        let current = view.current_candidates.iter().collect::<BTreeSet<_>>();
        let can_update = self
            .content_write_eligibility(actor, item.collection_id)
            .and_then(|eligibility| self.validate_owned_domain(&eligibility, &item.domain))
            .is_ok()
            && !item.deleted;
        let music = item.domain.module.0 == "org.junk.music";
        let games = item.domain.module.0 == "org.junk.games";
        let provider = |id: &str, label: &str, applicable: bool, guidance: &str| {
            let configured =
                self.streaming_providers.contains_key(id) && self.catalog_parsers.contains_key(id);
            MetadataProviderView {
                id: ModuleId(id.into()),
                label: label.into(),
                availability: if !applicable {
                    MetadataProviderAvailability::Inapplicable
                } else if configured {
                    MetadataProviderAvailability::Available
                } else {
                    MetadataProviderAvailability::Unconfigured
                },
                can_acquire: applicable && configured && can_update,
                guidance: if applicable && configured {
                    guidance.into()
                } else if applicable {
                    "Ask the server administrator to configure a meaningful MusicBrainz User-Agent, then restart the server. Copies, original files and existing covers stay available."
                        .into()
                } else {
                    "This provider does not apply to this collection type.".into()
                },
            }
        };
        let mut lookup_choices = Vec::new();
        if music {
            for identity in &item.identifiers {
                let release = collector_modules::music::MusicBrainzQuery::ReleaseId {
                    release_id: identity.value.clone(),
                    refresh: false,
                };
                let disc = collector_modules::music::MusicBrainzQuery::DiscId {
                    disc_id: identity.value.clone(),
                    refresh: false,
                };
                let (kind, label) = if identity.provider.0.contains("musicbrainz")
                    && identity.provider.0.contains("disc")
                    && disc.validate().is_ok()
                {
                    (MetadataLookupKind::DiscId, "Recorded disc identifier")
                } else if identity.provider.0.contains("musicbrainz") && release.validate().is_ok()
                {
                    (
                        MetadataLookupKind::ReleaseId,
                        "Recorded MusicBrainz release",
                    )
                } else {
                    continue;
                };
                let digest = Digest::sha256(
                    format!("{}:{}", identity.provider.0, identity.value).as_bytes(),
                );
                lookup_choices.push(MetadataLookupChoice {
                    id: format!("recorded:{}", digest.hex),
                    kind,
                    label: format!("{label}: {}", identity.value),
                    value: identity.value.clone(),
                    recommended: false,
                });
            }
            for capture in &item.captures {
                for representation in &capture.representations {
                    let source = PackageScope::Representation(representation.id);
                    let fingerprint = self
                        .processing
                        .recorded_source(item.collection_id, source)?;
                    let mut after = None;
                    loop {
                        let page = self.processing.observations(&crate::ProcessingQuery {
                            collection_id: item.collection_id,
                            source,
                            source_fingerprint: fingerprint.clone(),
                            operation: None,
                            after,
                            limit: 100,
                        })?;
                        let next = page.items.last().map(|o| o.id);
                        let mut found = false;
                        for observation in page.items {
                            if observation.source_fingerprint != fingerprint {
                                continue;
                            }
                            if let Some(collector_modules::music::CdProcessingResult::Layout {
                                disc_ids: Some(ids),
                                ..
                            }) = recorded_music_layout(&observation)?
                            {
                                if !lookup_choices.iter().any(|choice| {
                                    choice.kind == MetadataLookupKind::DiscId
                                        && choice.value == ids.musicbrainz
                                }) {
                                    lookup_choices.push(MetadataLookupChoice {
                                        id: format!("layout:{}", observation.id),
                                        kind: MetadataLookupKind::DiscId,
                                        label: format!(
                                            "Disc identifier from recorded layout: {}",
                                            ids.musicbrainz
                                        ),
                                        value: ids.musicbrainz,
                                        recommended: false,
                                    });
                                }
                                found = true;
                                break;
                            }
                        }
                        if found || page.next_cursor.is_none() {
                            break;
                        }
                        after = next;
                    }
                }
            }
            let search_value = [view.display.title.value.as_str()]
                .into_iter()
                .chain(
                    view.display
                        .subtitle
                        .as_ref()
                        .map(|value| value.value.as_str()),
                )
                .collect::<Vec<_>>()
                .join(" ");
            let search_value = search_value
                .chars()
                .scan(0usize, |bytes, character| {
                    *bytes += character.len_utf8();
                    (*bytes <= 255).then_some(character)
                })
                .collect::<String>();
            lookup_choices.push(MetadataLookupChoice {
                id: format!("search:{}", Digest::sha256(search_value.as_bytes()).hex),
                kind: MetadataLookupKind::Search,
                label: format!("Search by current text: {search_value}"),
                value: search_value,
                recommended: false,
            });
            let recorded = lookup_choices
                .iter()
                .filter(|choice| choice.kind != MetadataLookupKind::Search)
                .count();
            if recorded == 1 {
                if let Some(choice) = lookup_choices
                    .iter_mut()
                    .find(|choice| choice.kind != MetadataLookupKind::Search)
                {
                    choice.recommended = true;
                }
            } else if recorded == 0
                && let Some(choice) = lookup_choices
                    .iter_mut()
                    .find(|choice| choice.kind == MetadataLookupKind::Search)
            {
                choice.recommended = true;
            }
        }
        let mut catalog_sources = Vec::new();
        if games {
            for capture in &item.captures {
                for representation in &capture.representations {
                    let source = PackageScope::Representation(representation.id);
                    let source_fingerprint = self
                        .processing
                        .recorded_source(item.collection_id, source)?;
                    let page = self.processing.observations(&crate::ProcessingQuery {
                        collection_id: item.collection_id,
                        source,
                        source_fingerprint: source_fingerprint.clone(),
                        operation: Some(OperationId::new("org.junk.games.catalog-verification")?),
                        after: None,
                        limit: 200,
                    })?;
                    for observation in page.items {
                        let Some(snapshot_id) = observation.snapshot_id else {
                            continue;
                        };
                        if observation.typed_result.module.0 != "org.junk.games"
                            || observation
                                .typed_result
                                .payload
                                .parse::<collector_modules::games::GameProcessingResult>()
                                .is_err()
                        {
                            continue;
                        }
                        catalog_sources.push(MetadataCatalogSourceView {
                            observation_id: observation.id,
                            snapshot_id,
                            label: format!(
                                "Recorded DAT result from {}",
                                observation.created_at.format("%Y-%m-%d %H:%M UTC")
                            ),
                            current: observation.source_fingerprint == source_fingerprint,
                        });
                    }
                }
            }
        }
        catalog_sources.sort_by(|left, right| {
            right
                .current
                .cmp(&left.current)
                .then_with(|| left.observation_id.cmp(&right.observation_id))
        });
        let preferred_language = LanguageTag::new(self.metadata_language(actor.user_id)?)?;
        let current_candidates = view
            .candidates
            .iter()
            .filter(|candidate| current.contains(&candidate.identity))
            .cloned()
            .collect::<Vec<_>>();
        let (ranked, _) =
            automatic_metadata_candidate(&current_candidates, preferred_language.as_str());
        let proposed = view
            .display
            .candidate
            .as_ref()
            .and_then(|id| {
                current_candidates
                    .iter()
                    .find(|candidate| &candidate.identity == id)
            })
            .or(ranked);
        let last_lookup_no_match = self
            .processing
            .last_metadata_refresh_no_match(item.collection_id, item.id)?;
        let proposed_candidate = proposed.map(|value| value.identity.clone());
        // A label for every provider the page can name: each match's, and
        // whichever one the shown name and fields come from.
        let provider_labels = view
            .candidates
            .iter()
            .map(|candidate| &candidate.identity.provider)
            .chain(
                std::iter::once(&view.display.title)
                    .chain(view.display.subtitle.as_ref())
                    .chain(view.display.domain_fields.values())
                    .filter_map(|text| match &text.source {
                        MetadataValueSource::Candidate { identity } => Some(&identity.provider),
                        _ => None,
                    }),
            )
            .chain(
                view.display
                    .candidate
                    .iter()
                    .map(|identity| &identity.provider),
            )
            .map(|provider| {
                (
                    provider.0.clone(),
                    collector_modules::metadata_provider_label(&provider.0),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let candidates = view
            .candidates
            .into_iter()
            .map(|candidate| MetadataCandidateView {
                current: current.contains(&candidate.identity),
                selected: view.authority.selected_candidate.as_ref() == Some(&candidate.identity),
                unmatched: (view.authority.selected_candidate.as_ref()
                    == Some(&candidate.identity)
                    || view.authority.automatic_candidate.as_ref() == Some(&candidate.identity))
                    && !current.contains(&candidate.identity),
                provider_priority: candidate.provider_priority,
                details: safe_candidate_details(&candidate),
                music_layout: music_layout(&candidate),
                accepted_automatically: view.authority.selected_candidate.is_none()
                    && view.display.candidate.as_ref() == Some(&candidate.identity),
                provider_label: collector_modules::metadata_provider_label(
                    &candidate.identity.provider.0,
                ),
                identity: candidate.identity,
                title: candidate.title,
                subtitle: candidate.subtitle,
                artwork: candidate.artwork,
                complete_identity: candidate.complete_identity,
                strength: candidate.strength,
            })
            .collect();
        let identification = if games {
            self.recorded_game_identifications(&item)?
                .into_iter()
                .next()
        } else {
            None
        };
        let missing_audio = entry_missing_audio(&item);
        // Albums made of several imports: whether, and which, need numbers.
        let disc_choices = if review_reasons_for(&item.domain.module.0)
            .contains(&review_reasons::DISCS_NEED_NUMBERS)
        {
            let sources = self.music_disc_sources(&item)?;
            let overrides = crate::disc_numbering::read_music_overrides(
                view.authority.domain_overrides.as_ref(),
            )
            .unwrap_or_default();
            if crate::disc_numbering::discs_unnumbered(&sources, &overrides) {
                crate::disc_numbering::disc_choices(&sources, &overrides)
            } else {
                vec![]
            }
        } else {
            vec![]
        };
        let health = metadata_health(MetadataHealthInput {
            module: &item.domain.module.0,
            authority: &view.authority,
            display: &view.display,
            current_candidates: &current_candidates,
            language: preferred_language.as_str(),
            has_cover: item
                .assets
                .iter()
                .any(|asset| asset.kind == AssetKind::Cover),
            last_lookup_no_match,
            identification: identification.as_ref(),
            partial_saved_format: self.care.partial_saved_format(item.id)?,
            missing_audio: missing_audio
                .as_ref()
                .map(|(reason, files)| (*reason, files.as_str())),
            unnumbered_discs: (!disc_choices.is_empty()).then_some(disc_choices.len()),
            checks: &self.recorded_audio_check_reasons(&item)?,
        })?;
        // The same facts and words the Review list shows for this entry.
        let module = item.domain.module.0.as_str();
        let mut facts = health
            .reasons
            .iter()
            .map(|reason| {
                let stored = stored_reason_facts(
                    module,
                    *reason,
                    missing_audio.as_ref(),
                    identification.as_ref(),
                );
                let mut facts = stored.facts();
                if *reason == review_reasons::DISCS_NEED_NUMBERS {
                    facts.discs = Some(disc_choices.clone());
                }
                (*reason, facts)
            })
            .collect::<Vec<_>>();
        let mut live = self
            .care
            .live_review_reasons(actor.user_id, item.id, module)?;
        // The reasons known once the tracks are read are saved only when the
        // background library build reaches the entry, so right after a
        // change the saved copy is missing or old. The entry's own review
        // works them out now from recorded results instead. While an import
        // of it still works they are not known yet, as in the Review list.
        let mut track_reasons_pending = false;
        let mut album_playback_note = None;
        // While an import works: why the album can't play as a whole.
        let mut pending_issue = None;
        if self.modules.supports_listening(&item.domain.module) {
            let derived = crate::review_states::derived_reasons();
            live.retain(|(reason, _)| !derived.contains(reason));
            let playback = self.entry_album_playback(actor, &item)?;
            if self.care.entry_import_working(actor.user_id, item.id)? {
                track_reasons_pending = true;
                if let Some(collector_api_types::AlbumPlaybackReadiness::NeedsAttention {
                    sentence,
                    issue,
                    ..
                }) = playback
                {
                    album_playback_note = Some(sentence);
                    pending_issue = Some(issue);
                }
            } else {
                let found = self.track_reading_reasons(actor, item.id, playback.as_ref())?;
                facts.extend(
                    found
                        .reasons
                        .into_iter()
                        .map(|(reason, stored)| (reason, stored.facts())),
                );
                album_playback_note = found.playback_note;
            }
        }
        facts.extend(live);
        // A reason the entry already shows (such as discs that need
        // numbers) may say the same thing as the album's sentence; then the
        // sentence is left out.
        if let Some(code) = pending_issue.and_then(crate::review_states::playback_reason)
            && facts.iter().any(|(reason, _)| *reason == code)
        {
            album_playback_note = None;
        }
        let review_reasons = review_reason_views(module, facts);
        let accepted_reasons = health
            .accepted
            .iter()
            .filter_map(|reason| review_reason_view(module, *reason, &ReviewReasonFacts::default()))
            .collect::<Vec<_>>();
        if read_revision != self.metadata_read_revision(actor, item_id)?.revision {
            return Err(Error::CatalogBusy);
        }
        Ok(MetadataReviewView {
            track_reasons_pending,
            album_playback_note,
            read_revision,
            terms: self
                .modules
                .descriptors()
                .into_iter()
                .find(|descriptor| descriptor.id == item.domain.module)
                .map_or_else(
                    || collector_modules::metadata_terms(&item.domain.module.0),
                    |descriptor| descriptor.metadata_terms,
                ),
            recognized_systems: if item.domain.module.0 == "org.junk.games" {
                collector_modules::games::standard_game_systems()
            } else {
                vec![]
            },
            catalog_identification: games,
            provider_labels,
            domain_schema_version: self
                .modules
                .descriptors()
                .into_iter()
                .find(|descriptor| descriptor.id == item.domain.module)
                .map(|descriptor| descriptor.schema_version),
            identification,
            item_id,
            revision: view.revision,
            authority: view.authority,
            display: view.display,
            candidates,
            providers: vec![
                provider(
                    collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
                    &collector_modules::metadata_provider_label(
                        collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
                    ),
                    music,
                    "Search by disc ID or album name.",
                ),
                provider(
                    collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
                    &collector_modules::metadata_provider_label(
                        collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID,
                    ),
                    music,
                    "Find cover art, save an image, then choose it as the cover.",
                ),
            ],
            lookup_choices,
            catalog_sources,
            digital_source_eligible: digital_source_eligible(&item),
            permissions: MetadataPermissions { can_update },
            review_reasons,
            accepted_reasons,
            review_state: health.state,
            proposed_candidate,
            preferred_language,
        })
    }

    /// Dispatch one completed acquisition to its result action.
    pub fn complete_metadata_acquisition(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: CompleteMetadataAcquisitionCommand,
        context: &CommandContext,
    ) -> Result<CompletedMetadataAcquisition> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let job = self.job(actor, command.job_id)?;
        if job.item_id != Some(item_id) || job.collection_id != Some(item.collection_id) {
            return Err(Error::NotFound);
        }
        if job.state != crate::JobState::Completed {
            return Err(Error::Conflict);
        }
        let Some(crate::JobResultView::CatalogSnapshot { snapshot_id, .. }) = job.result else {
            return Err(Error::Invalid("job has no metadata snapshot".into()));
        };
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        if snapshot.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
            let record = self.refresh_provider_metadata(
                actor,
                item_id,
                RefreshProviderMetadataCommand {
                    expected_revision: command.expected_revision,
                    snapshot_id,
                    source_observation_id: None,
                    artwork: Vec::new(),
                },
                context,
            )?;
            let outcome = record
                .observations
                .last()
                .ok_or_else(|| Error::Invalid("metadata refresh has no observation".into()))?
                .outcome;
            return Ok(CompletedMetadataAcquisition::Metadata {
                review: Box::new(self.metadata_review(actor, item_id)?),
                outcome,
            });
        }
        if snapshot.provider.0 != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID {
            return Err(Error::Invalid("job is not a metadata acquisition".into()));
        }
        let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
            snapshot.parsed_observation.parse()?;
        observation.validate()?;
        match observation.query {
            collector_modules::music::CoverArtArchiveQuery::Listing { .. } => {
                Ok(CompletedMetadataAcquisition::ArtworkOptions {
                    options: self.metadata_artwork_options(actor, item_id, snapshot_id)?,
                })
            }
            collector_modules::music::CoverArtArchiveQuery::Image { .. } => {
                let asset = self.publish_provider_artwork(
                    actor,
                    item_id,
                    PublishProviderArtworkCommand { snapshot_id },
                    context,
                )?;
                Ok(CompletedMetadataAcquisition::ArtworkPublished {
                    asset: Box::new(self.asset_presented(
                        actor,
                        item.collection_id,
                        asset.asset.id,
                    )?),
                })
            }
        }
    }

    pub fn acquire_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: AcquireMetadataCommand,
        context: &CommandContext,
    ) -> Result<JobId> {
        match command {
            AcquireMetadataCommand::DigitalAlbumChoice { .. } => Err(Error::Invalid(
                "Use the metadata resolution workflow for a digital album choice".into(),
            )),
            AcquireMetadataCommand::MusicBrainzRelease {
                release_id,
                refresh,
            } => self.enqueue_musicbrainz_metadata_acquisition(
                actor,
                item_id,
                collector_modules::music::MusicBrainzQuery::ReleaseId {
                    release_id,
                    refresh,
                },
                context,
            ),
            AcquireMetadataCommand::MusicBrainzDisc { disc_id, refresh } => self
                .enqueue_musicbrainz_metadata_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::MusicBrainzQuery::DiscId { disc_id, refresh },
                    context,
                ),
            AcquireMetadataCommand::MusicBrainzSearch { query, refresh } => self
                .enqueue_musicbrainz_metadata_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::MusicBrainzQuery::Search { query, refresh },
                    context,
                ),
            AcquireMetadataCommand::CoverArtRelease {
                release_id,
                image_id,
            } => {
                let query = match image_id {
                    Some(image_id) => collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id,
                        image_id,
                    },
                    None => collector_modules::music::CoverArtArchiveQuery::Listing { release_id },
                };
                self.enqueue_cover_art_acquisition(actor, item_id, query, context)
            }
            AcquireMetadataCommand::CoverArtListing { candidate } => {
                self.validate_musicbrainz_candidate(actor, item_id, &candidate)?;
                self.enqueue_cover_art_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::CoverArtArchiveQuery::Listing {
                        release_id: candidate.provider_record_id,
                    },
                    context,
                )
            }
            AcquireMetadataCommand::CoverArtImage {
                candidate,
                image_id,
            } => {
                self.validate_musicbrainz_candidate(actor, item_id, &candidate)?;
                self.enqueue_cover_art_acquisition(
                    actor,
                    item_id,
                    collector_modules::music::CoverArtArchiveQuery::Image {
                        release_id: candidate.provider_record_id,
                        image_id,
                    },
                    context,
                )
            }
        }
    }

    pub fn apply_metadata_snapshot(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: ApplyMetadataSnapshotCommand,
        context: &CommandContext,
    ) -> Result<MetadataReviewView> {
        self.refresh_provider_metadata(
            actor,
            item_id,
            RefreshProviderMetadataCommand {
                expected_revision: command.expected_revision,
                snapshot_id: command.snapshot_id,
                source_observation_id: command.source_observation_id,
                artwork: command.artwork,
            },
            context,
        )?;
        self.metadata_review(actor, item_id)
    }

    pub fn with_artwork_source(mut self, provider: std::sync::Arc<dyn ArtworkSourcePort>) -> Self {
        self.artwork_source = Some(provider);
        self
    }

    pub fn metadata_artwork_preview(
        &self,
        actor: &Principal,
        item_id: ItemId,
        snapshot_id: SnapshotId,
        image_id: &str,
        cancelled: &dyn Fn() -> Result<bool>,
    ) -> Result<ArtworkPreview> {
        // Reuse collection authorization and verified listing parsing. A caller
        // cannot turn this into an arbitrary URL/image proxy.
        let option = self
            .metadata_artwork_options(actor, item_id, snapshot_id)?
            .into_iter()
            .find(|option| option.image_id == image_id)
            .ok_or(Error::NotFound)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        let preview = self
            .artwork_source
            .as_ref()
            .ok_or_else(|| Error::Unavailable("Cover previews are not set up.".into()))?
            .preview(&option.release_id, &option.image_id, cancelled)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if preview.bytes.is_empty()
            || preview.bytes.len() as u64 > MAX_ARTWORK_PREVIEW_BYTES
            || !matches!(
                preview.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/webp"
            )
        {
            return Err(Error::Unavailable(
                "Invalid or oversized cover preview.".into(),
            ));
        }
        Ok(preview)
    }

    pub fn metadata_artwork_options(
        &self,
        actor: &Principal,
        item_id: ItemId,
        snapshot_id: SnapshotId,
    ) -> Result<Vec<MetadataArtworkOption>> {
        let item = self.reader.item(item_id)?;
        self.authorize(actor, item.collection_id, Action::Curate)?;
        let snapshot = self.processing.snapshot(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        if snapshot.provider.0 != collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID {
            return Err(Error::Invalid(
                "artwork choices require a Cover Art Archive listing".into(),
            ));
        }
        let parser = self
            .catalog_parsers
            .get(&snapshot.provider.0)
            .ok_or_else(|| Error::Unavailable("artwork provider parser is unavailable".into()))?;
        let mut reader = self.processing.snapshot_bytes(SnapshotQuery {
            collection_id: item.collection_id,
            snapshot_id,
        })?;
        let parsed = parser.parse_snapshot(&snapshot, reader.as_mut(), &mut || Ok(false))?;
        let observation: collector_modules::music::CoverArtArchiveSnapshotObservation =
            parsed.observation.parse()?;
        if !matches!(
            observation.query,
            collector_modules::music::CoverArtArchiveQuery::Listing { .. }
        ) {
            return Err(Error::Invalid(
                "artwork choices require a Cover Art Archive listing".into(),
            ));
        }
        parsed
            .entries
            .into_iter()
            .map(|raw| {
                let option: collector_modules::music::CoverArtObservation = raw.parse()?;
                option.validate()?;
                Ok(MetadataArtworkOption {
                    snapshot_id,
                    release_id: option.release_id,
                    image_id: option.image_id,
                    front: option.front,
                    back: option.back,
                    approved: option.approved,
                    types: option.types,
                })
            })
            .collect()
    }

    fn validate_musicbrainz_candidate(
        &self,
        actor: &Principal,
        item_id: ItemId,
        candidate: &MetadataCandidateIdentity,
    ) -> Result<()> {
        if candidate.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID
            || !self
                .metadata_view(actor, item_id)?
                .candidates
                .iter()
                .any(|value| &value.identity == candidate)
        {
            return Err(Error::Invalid(
                "artwork lookup requires an observed MusicBrainz release candidate".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn apply_import_album_selection(
        &self,
        intent: &crate::GuidedIngestIntent,
        import: &crate::ImportRecord,
        item: &Item,
    ) -> Result<()> {
        // A folder of an album group: once its files are read, the album's
        // discs are numbered (tags, then folder names, then listing order).
        let grouped = intent
            .bulk_context
            .as_ref()
            .is_some_and(|context| context.album_order.is_some());
        if !grouped
            && !import
                .view
                .files
                .iter()
                .any(|file| file.album_selected.is_some())
        {
            return Ok(());
        }
        let Some(manifest) =
            self.recorded_file_tracks(item.collection_id, import.view.representation_id)?
        else {
            return Ok(());
        };
        let actor = Principal {
            user_id: intent.user_id,
            administrator: false,
            device_id: None,
        };
        let context = CommandContext::new(format!("import-album-selection-{}", intent.import_id))?;
        self.execute_command(
            &actor,
            &context,
            "import.album-selection",
            &(intent.import_id, &import.view.files),
            |effects| {
                let item = self.reader.item(item.id)?;
                self.content_write_eligibility(&actor, item.collection_id)?;
                let LoadedMetadataAuthority {
                    revision,
                    mut authority,
                    legacy,
                    current,
                } = self.authority_or_inventory(&item)?;
                let mut overrides = crate::disc_numbering::read_music_overrides(
                    authority.domain_overrides.as_ref(),
                )?;
                let previous = overrides.track_overrides.clone();
                let positions = previous
                    .iter()
                    .enumerate()
                    .filter(|(_, edit)| {
                        edit.source_representation_id == import.view.representation_id
                    })
                    .map(|(index, edit)| (edit.track_position, index))
                    .collect::<BTreeMap<_, _>>();
                for track in &manifest.tracks {
                    let file = import
                        .view
                        .files
                        .get(track.file_index)
                        .ok_or(Error::Conflict)?;
                    // A reviewed choice; tags, folder names and order are
                    // settled for the whole album below.
                    let disc = file.album_disc_position;
                    if file.album_selected.is_none() && disc.is_none() {
                        continue;
                    }
                    let selected = file.album_selected;
                    if let Some(index) = positions.get(&track.position) {
                        let edit = &mut overrides.track_overrides[*index];
                        if let Some(selected) = selected {
                            edit.album_selected.get_or_insert(selected);
                        }
                        if edit.disc_position.is_none() {
                            edit.disc_position = disc;
                        }
                        if edit.display_position.is_none() {
                            edit.display_position = file.album_display_position;
                        }
                    } else {
                        overrides.track_overrides.push(
                            collector_modules::disc_audio::TrackMetadataOverride {
                                source_representation_id: import.view.representation_id,
                                track_position: track.position,
                                album_selected: selected,
                                disc_position: disc,
                                display_position: file.album_display_position,
                                title: None,
                            },
                        );
                    }
                }
                if grouped {
                    let sources = self.music_disc_sources(&item)?;
                    crate::disc_numbering::number_automatically(&mut overrides, &sources, true);
                }
                authority.domain_overrides = Some(ModuleData {
                    module: item.domain.module.clone(),
                    schema_version: item.domain.schema_version,
                    payload: RawJson::from_value(
                        serde_json::to_value(overrides)
                            .map_err(|error| Error::Invalid(error.to_string()))?,
                    ),
                });
                self.modules
                    .validate_metadata_authority(&item.domain.module, &authority)
                    .map_err(Error::from)?;
                self.validate_listening_track_edits(&item, &authority, &previous)?;
                let candidates = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?;
                let active =
                    current_metadata_candidates(&authority, &candidates, current.as_deref())?;
                let record = MetadataAuthorityRecord {
                    resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                    inventory: Some((&item).into()),
                    collection_id: item.collection_id,
                    item_id: item.id,
                    revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                    display: Some(resolve_metadata_display(
                        &item,
                        &authority,
                        &active,
                        &self.metadata_language(actor.user_id)?,
                    )?),
                    authority,
                    observations: legacy,
                    current_candidates: current,
                    updated_at: self.authentication.now(),
                };
                effects.publish_metadata_authority(
                    TransactionId::new(),
                    record,
                    Some(crate::ItemEffectContext {
                        item_id: item.id,
                        generation: item.lifecycle.generation,
                        source: crate::ItemEffectSource::GuidedImport(intent.import_id),
                    }),
                )
            },
        )
    }

    pub fn update_metadata_authority(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: UpdateMetadataAuthorityCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, &command);
        self.execute_command(
            actor,
            context,
            "metadata.authority.update",
            &request,
            |effects| {
                let LoadedMetadataAuthority {
                    revision,
                    mut authority,
                    legacy,
                    current,
                } = self.authority_or_inventory(&item)?;
                if revision != command.expected_revision {
                    return Err(Error::Conflict);
                }
                let previous_music_overrides = authority
                    .domain_overrides
                    .as_ref()
                    .and_then(|overrides| {
                        overrides
                            .payload
                            .parse::<collector_modules::music::MusicMetadataOverrides>()
                            .ok()
                    })
                    .unwrap_or_default();
                let mut candidates = self
                    .processing
                    .metadata_candidates(item.collection_id, item.id)?;
                merge_metadata_candidates(
                    &mut candidates,
                    legacy.iter().flat_map(|value| &value.candidates),
                )?;
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetAlbumOverrides { .. }
                ) && item.domain.module.0 != "org.junk.music"
                {
                    return Err(Error::Invalid(
                        "album overrides require a music album".into(),
                    ));
                }
                if let MetadataAuthorityChange::AcceptReview { reason, .. } = &command.change
                    && !collector_modules::review::acceptable(&item.domain.module.0, *reason)
                {
                    return Err(Error::Invalid(
                        "this review reason must be fixed, not accepted".into(),
                    ));
                }
                if let MetadataAuthorityChange::KeepSeparate { item_ids } = &command.change {
                    for id in item_ids {
                        let other = self.reader.item(*id)?;
                        if *id == item.id || other.collection_id != item.collection_id {
                            return Err(Error::Invalid(
                                "Only other entries of this collection can be kept separate."
                                    .into(),
                            ));
                        }
                    }
                }
                if let MetadataAuthorityChange::NumberDiscs { discs } = &command.change {
                    if !collector_modules::review::reasons_for(&item.domain.module.0)
                        .contains(&crate::review_reasons::DISCS_NEED_NUMBERS)
                    {
                        return Err(Error::Invalid(
                            "Only albums made of several discs can be numbered.".into(),
                        ));
                    }
                    let sources = self.music_disc_sources(&item)?;
                    // Read the saved choices strictly: writing back a default
                    // would lose names, versions and disc choices we could
                    // not read.
                    let mut overrides = crate::disc_numbering::read_music_overrides(
                        authority.domain_overrides.as_ref(),
                    )?;
                    let changed = if discs.is_empty() {
                        // Only numbers the rules can give without guessing;
                        // otherwise say so, so the form asks a person.
                        let changed = crate::disc_numbering::number_automatically(
                            &mut overrides,
                            &sources,
                            false,
                        );
                        if crate::disc_numbering::discs_unnumbered(&sources, &overrides) {
                            return Err(Error::Invalid(
                                "Some imports can't be numbered automatically. Give each one its disc number."
                                    .into(),
                            ));
                        }
                        changed
                    } else {
                        crate::disc_numbering::number_explicitly(&mut overrides, &sources, discs)?
                    };
                    if changed {
                        authority.domain_overrides = Some(ModuleData {
                            module: item.domain.module.clone(),
                            schema_version: item.domain.schema_version,
                            payload: RawJson::from_value(
                                serde_json::to_value(&overrides)
                                    .map_err(|error| Error::Invalid(error.to_string()))?,
                            ),
                        });
                    }
                }
                apply_authority_change(&mut authority, &command.change, &candidates)?;
                self.modules
                    .validate_metadata_authority(&eligibility.owner, &authority)
                    .map_err(Error::from)?;
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetDomainOverrides { .. }
                        | MetadataAuthorityChange::SetAlbumOverrides {
                            digital_source: Some(_),
                            ..
                        }
                ) && item.domain.module.0 == "org.junk.music"
                {
                    let next: collector_modules::music::MusicMetadataOverrides = authority
                        .domain_overrides
                        .as_ref()
                        .ok_or(Error::Conflict)?
                        .payload
                        .parse()?;
                    if next.digital_source.is_some()
                        && next.digital_source != previous_music_overrides.digital_source
                        && !digital_source_eligible(&item)
                    {
                        return Err(Error::Invalid(
                            "digital source requires a digital-only album".into(),
                        ));
                    }
                    self.validate_listening_track_edits(
                        &item,
                        &authority,
                        &previous_music_overrides.track_overrides,
                    )?;
                    validate_music_disc_assignment_change(
                        &item,
                        &authority,
                        &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
                        &previous_music_overrides.disc_assignments,
                    )?;
                }
                if matches!(
                    &command.change,
                    MetadataAuthorityChange::SetDomainOverrides { .. }
                ) && item.domain.module.0 == "org.junk.games"
                {
                    let previous = self.listening_track_overrides(&item)?;
                    self.validate_listening_track_edits(&item, &authority, &previous)?;
                }
                if let MetadataAuthorityChange::SetArtworkChoice { asset_id } = &command.change
                    && !self
                        .content
                        .asset_states_for_item(item.id)?
                        .iter()
                        .any(|state| {
                            !state.deleted
                                && state.asset.id == *asset_id
                                && state.asset.kind != AssetKind::Document
                        })
                {
                    return Err(Error::Invalid(
                        "metadata artwork choice is not an active asset for this item".into(),
                    ));
                }
                authority.automatic_language =
                    Some(LanguageTag::new(self.metadata_language(actor.user_id)?)?);
                let active =
                    current_metadata_candidates(&authority, &candidates, current.as_deref())?;
                self.reassess_music_edition(
                    &item,
                    &mut authority,
                    &active,
                    &self.metadata_language(actor.user_id)?,
                )?;
                let record = MetadataAuthorityRecord {
                    resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                    inventory: Some((&item).into()),
                    collection_id: item.collection_id,
                    item_id,
                    revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                    display: Some(resolve_metadata_display(
                        &item,
                        &authority,
                        &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
                        &self.metadata_language(actor.user_id)?,
                    )?),
                    authority,
                    observations: legacy,
                    current_candidates: current,
                    updated_at: Utc::now(),
                };
                record.validate()?;
                effects.publish_metadata_authority(TransactionId::new(), record.clone(), None)?;
                Ok(record)
            },
        )
    }

    pub fn refresh_metadata(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: RefreshMetadataCommand,
        context: &CommandContext,
    ) -> Result<MetadataAuthorityRecord> {
        command.observation.validate()?;
        let item = self.reader.item(item_id)?;
        let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::NotFound);
        }
        self.validate_owned_domain(&eligibility, &item.domain)?;
        let request = (item_id, &command);
        self.execute_command(actor, context, "metadata.refresh", &request, |effects| {
            self.refresh_metadata_effect(
                &item,
                &eligibility.owner,
                &command,
                &self.metadata_language(actor.user_id)?,
                None,
                effects,
            )
        })
    }

    pub(crate) fn refresh_metadata_effect(
        &self,
        item: &Item,
        owner: &ModuleId,
        command: &RefreshMetadataCommand,
        preferred_language: &str,
        claim: Option<&JobClaim>,
        effects: &dyn ProcessingPort,
    ) -> Result<MetadataAuthorityRecord> {
        command.observation.validate()?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: mut observations,
            current,
        } = self.authority_or_inventory(item)?;
        if revision != command.expected_revision {
            return Err(Error::Conflict);
        }
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            observations.iter().flat_map(|value| &value.candidates),
        )?;
        let assets = self.content.asset_states_for_item(item.id)?;
        if command
            .observation
            .candidates
            .iter()
            .filter_map(|candidate| candidate.artwork)
            .any(|id| {
                !assets
                    .iter()
                    .any(|state| !state.deleted && state.asset.id == id)
            })
        {
            return Err(Error::Invalid(
                "metadata artwork is not an active asset for this item".into(),
            ));
        }
        let previous_current = current.unwrap_or_else(|| {
            candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect()
        });
        let previous_choice = authority
            .selected_candidate
            .as_ref()
            .and_then(|identity| candidates.iter().find(|value| &value.identity == identity))
            .cloned();
        let available = command.observation.outcome != MetadataRefreshOutcome::Unavailable;
        let mut current = if available {
            command
                .observation
                .candidates
                .iter()
                .map(|candidate| candidate.identity.clone())
                .collect::<Vec<_>>()
        } else {
            previous_current.clone()
        };
        // Disc-by-disc lookups contribute to one evolving edition decision.
        // Replace returned release versions, but keep other current strong matches;
        // a response for disc 2 must not erase viable editions learned from disc 1.
        if available && item.domain.module.0 == "org.junk.music" {
            let incoming = command
                .observation
                .candidates
                .iter()
                .map(|candidate| {
                    (
                        &candidate.identity.provider,
                        &candidate.identity.provider_record_id,
                    )
                })
                .collect::<BTreeSet<_>>();
            for id in &previous_current {
                if !incoming.contains(&(&id.provider, &id.provider_record_id))
                    && candidates.iter().any(|candidate| {
                        &candidate.identity == id
                            && candidate.complete_identity
                            && candidate.strength != MatchStrength::Name
                    })
                {
                    current.push(id.clone());
                }
            }
        }
        current.sort();
        current.dedup();
        merge_metadata_candidates(&mut candidates, &command.observation.candidates)?;
        if let Some(previous) = previous_choice.filter(|_| available) {
            authority.selected_candidate = Some(
                command
                    .observation
                    .candidates
                    .iter()
                    .find(|incoming| {
                        metadata_candidates_equivalent(&previous, incoming)
                            || metadata_candidate_adds_artwork(&previous, incoming)
                            || metadata_candidate_adds_track_lengths(&previous, incoming)
                    })
                    .map(|incoming| incoming.identity.clone())
                    .unwrap_or(previous.identity),
            );
        }
        authority.automatic_language = Some(LanguageTag::new(preferred_language)?);
        if available && authority.selected_candidate.is_none() {
            let (automatic, _) =
                automatic_metadata_candidate(&command.observation.candidates, preferred_language);
            if let Some(automatic) = automatic {
                authority.automatic_candidate = Some(automatic.identity.clone());
            }
        }
        let active = current_metadata_candidates(&authority, &candidates, Some(&current))?;
        self.reassess_music_edition(item, &mut authority, &active, preferred_language)?;
        let preferred = authority
            .selected_candidate
            .iter()
            .chain(authority.automatic_candidate.iter())
            .collect::<Vec<_>>();
        let (_, consolidated) =
            maintenance::consolidate_matches(&candidates, &current, &preferred)?;
        current = consolidated;
        observations.push(command.observation.clone());
        self.modules
            .validate_metadata_authority(owner, &authority)
            .map_err(Error::from)?;
        let record = MetadataAuthorityRecord {
            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
            inventory: Some(item.into()),
            collection_id: item.collection_id,
            item_id: item.id,
            revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
            display: Some(resolve_metadata_display(
                item,
                &authority,
                &current_metadata_candidates(&authority, &candidates, Some(&current))?,
                preferred_language,
            )?),
            authority,
            observations,
            current_candidates: Some(current),
            updated_at: self.authentication.now(),
        };
        record.validate()?;
        if let Some(old) = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
        {
            let same_observation = match (old.observations.last(), record.observations.last()) {
                (Some(old), Some(new)) => {
                    let normalize =
                        |observation: &MetadataRefreshObservation| -> Result<serde_json::Value> {
                            let mut value = serde_json::to_value(observation)
                                .map_err(|e| Error::Invalid(e.to_string()))?;
                            if let Some(object) = value.as_object_mut() {
                                object.remove("id");
                                object.remove("observed_at");
                            }
                            // Snapshot references for empty/non-JSON responses describe
                            // content and interpretation, rather than an occurrence ID.
                            if let Some(raw) = value
                                .get_mut("raw_observation")
                                .and_then(|v| v.as_object_mut())
                                && raw.get("provider").and_then(|v| v.as_str())
                                    == Some(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
                                && raw.keys().all(|key| {
                                    matches!(
                                        key.as_str(),
                                        "provider"
                                            | "snapshot_id"
                                            | "snapshot_digest"
                                            | "outcome"
                                            | "observation"
                                    )
                                })
                                && let Some(id) = raw.get("snapshot_id").and_then(|v| {
                                    serde_json::from_value::<SnapshotId>(v.clone()).ok()
                                })
                                && let Ok(snapshot) = self.processing.snapshot(SnapshotQuery {
                                    collection_id: item.collection_id,
                                    snapshot_id: id,
                                })
                                && raw.get("snapshot_digest")
                                    == Some(
                                        &serde_json::to_value(&snapshot.digest)
                                            .map_err(|e| Error::Invalid(e.to_string()))?,
                                    )
                                && snapshot.provider.0
                                    == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                            {
                                let mut interpretation = snapshot.parsed_observation.value()?;
                                if let Some(query) = interpretation
                                    .get_mut("query")
                                    .and_then(|v| v.as_object_mut())
                                {
                                    query.remove("refresh");
                                }
                                raw.remove("snapshot_id");
                                raw.insert("observation".into(), interpretation);
                                raw.insert(
                                    "media_type".into(),
                                    serde_json::json!(snapshot.media_type),
                                );
                                raw.insert("bytes".into(), serde_json::json!(snapshot.bytes));
                            }
                            Ok(value)
                        };
                    normalize(old)? == normalize(new)?
                }
                _ => false,
            };
            if same_observation
                && serde_json::to_value(&old.inventory)
                    .map_err(|e| Error::Invalid(e.to_string()))?
                    == serde_json::to_value(&record.inventory)
                        .map_err(|e| Error::Invalid(e.to_string()))?
                && serde_json::to_value(&old.authority)
                    .map_err(|e| Error::Invalid(e.to_string()))?
                    == serde_json::to_value(&record.authority)
                        .map_err(|e| Error::Invalid(e.to_string()))?
                && old.display == record.display
                && old.current_candidates == record.current_candidates
                && old.resolution_policy == record.resolution_policy
            {
                return Ok(old);
            }
        }
        if let Some(claim) = claim {
            effects.publish_metadata_for_job(claim, record.clone())?;
        } else {
            effects.publish_metadata_authority(
                TransactionId::new(),
                record.clone(),
                command
                    .source_import
                    .map(|import| crate::ItemEffectContext {
                        item_id: item.id,
                        generation: item.lifecycle.generation,
                        source: crate::ItemEffectSource::GuidedImport(import),
                    }),
            )?;
        }
        Ok(record)
    }

    pub(crate) fn freeze_existing_dat_metadata(
        &self,
        user: UserId,
        item: &Item,
        job_id: collector_core::JobId,
    ) -> Result<crate::FrozenJobInput> {
        let eligibility = self.content_write_eligibility_for_user(user, item.collection_id)?;
        for representation in item.captures.iter().flat_map(|c| &c.representations) {
            let source = PackageScope::Representation(representation.id);
            let fingerprint = self
                .processing
                .recorded_source(item.collection_id, source)?;
            let mut after = None;
            loop {
                let page = self.processing.observations(&crate::ProcessingQuery {
                    collection_id: item.collection_id,
                    source,
                    source_fingerprint: fingerprint.clone(),
                    operation: None,
                    after,
                    limit: 100,
                })?;
                for observation in page.items {
                    if observation.source_fingerprint == fingerprint
                        && observation.typed_result.module.0 == "org.junk.games"
                        && matches!(
                            observation.operation.as_str(),
                            "org.junk.games.catalog-verification"
                                | "org.junk.games.import-analysis"
                        )
                        && let Some(snapshot_id) = observation.snapshot_id
                    {
                        self.processing
                            .ensure_snapshot_current(item.id, snapshot_id)?;
                        return Ok(crate::FrozenJobInput::ExistingMetadata(
                            crate::FrozenExistingMetadata {
                                job_id,
                                item_id: item.id,
                                collection_id: item.collection_id,
                                inventory_revision: item.revision,
                                generation: item.lifecycle.generation,
                                snapshot_id,
                                source_observation_id: observation.id,
                                source: fingerprint,
                                binding: eligibility.binding,
                                language: LanguageTag::new(self.metadata_language(user)?)?,
                            },
                        ));
                    }
                }
                let Some(next) = page.next_cursor else {
                    break;
                };
                after = Some(
                    next.parse()
                        .map_err(|_| Error::Storage("invalid DAT observation cursor".into()))?,
                );
            }
        }
        Err(Error::Unavailable(
            "Check the original files against a game catalog before looking up names again.".into(),
        ))
    }
    pub(crate) fn run_existing_metadata(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        let Some(crate::FrozenJobInput::ExistingMetadata(frozen)) = &claim.frozen_input else {
            return Err(Error::Conflict);
        };
        frozen.validate()?;
        let item = self.reader.item(frozen.item_id)?;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        self.validate_frozen_binding(&eligibility, &frozen.binding)?;
        if item.deleted
            || item.revision != frozen.inventory_revision
            || item.lifecycle.generation != frozen.generation
            || self
                .processing
                .recorded_source(item.collection_id, frozen.source.source)?
                != frozen.source
        {
            return Err(Error::Conflict);
        }
        self.processing
            .ensure_snapshot_current(item.id, frozen.snapshot_id)?;
        let observation_id = ObservationId(claim.id.0);
        if !self.processing.metadata_refresh_observed(
            item.collection_id,
            item.id,
            observation_id,
        )? {
            let revision = self.authority_or_inventory(&item)?.revision;
            let observation = self.provider_metadata_observation_controlled(
                &item,
                &eligibility.owner,
                &RefreshProviderMetadataCommand {
                    expected_revision: revision,
                    snapshot_id: frozen.snapshot_id,
                    source_observation_id: Some(frozen.source_observation_id),
                    artwork: vec![],
                },
                observation_id,
                &mut || {
                    self.jobs
                        .cancellation_requested(claim.id, &claim.claim_token)
                },
            )?;
            self.refresh_metadata_effect(
                &item,
                &eligibility.owner,
                &RefreshMetadataCommand {
                    source_import: None,
                    expected_revision: revision,
                    observation,
                },
                frozen.language.as_str(),
                Some(claim),
                self.processing.as_ref(),
            )?;
        }
        Ok(serde_json::json!({"item_id":item.id,"snapshot_id":frozen.snapshot_id}))
    }

    pub(crate) fn refresh_resolution_metadata(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
        artwork: Vec<ProviderArtworkLink>,
        stage: &str,
    ) -> Result<(MetadataAuthorityRecord, MetadataRefreshOutcome)> {
        // Discs of one album resolve in parallel jobs that save to the same
        // entry, so another job can save between reading the revision and
        // saving here. This save carries no curator decision: it applies a
        // stored provider response, which merges with what the other discs
        // found. Read the entry again and retry rather than failing the step.
        const ATTEMPTS: usize = 5;
        for attempt in 1.. {
            match self.refresh_resolution_metadata_once(
                claim,
                frozen,
                snapshot_id,
                artwork.clone(),
                stage,
            ) {
                Err(Error::Conflict) if attempt < ATTEMPTS => continue,
                result => return result,
            }
        }
        unreachable!("the retry loop returns on its last attempt")
    }

    fn refresh_resolution_metadata_once(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        snapshot_id: SnapshotId,
        artwork: Vec<ProviderArtworkLink>,
        stage: &str,
    ) -> Result<(MetadataAuthorityRecord, MetadataRefreshOutcome)> {
        let item = self.resolution_item(claim, frozen)?;
        let observation_id = ObservationId(deterministic_inventory_uuid(
            claim.user_id,
            stage,
            &claim.id.to_string(),
        ));
        let revision = self.authority_or_inventory(&item)?.revision;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
        let observation = self.provider_metadata_observation_controlled(
            &item,
            &eligibility.owner,
            &RefreshProviderMetadataCommand {
                expected_revision: revision,
                snapshot_id,
                source_observation_id: None,
                artwork,
            },
            observation_id,
            &mut || {
                self.jobs
                    .cancellation_requested(claim.id, &claim.claim_token)
            },
        )?;
        // A resumed text stage must recover its outcome from the validated
        // snapshot, not the authority's disposable observation list. Otherwise
        // yielding for artwork acquisition can silently skip artwork on resume.
        let outcome = observation.outcome;
        if self
            .processing
            .metadata_refresh_observed(item.collection_id, item.id, observation_id)?
        {
            let record = self
                .processing
                .metadata_authority(item.collection_id, item.id)?
                .ok_or(Error::Conflict)?;
            return Ok((record, outcome));
        }
        let record = self.refresh_metadata_effect(
            &item,
            &eligibility.owner,
            &RefreshMetadataCommand {
                source_import: None,
                expected_revision: revision,
                observation,
            },
            frozen.language.as_str(),
            Some(claim),
            self.processing.as_ref(),
        )?;
        Ok((record, outcome))
    }

    pub(crate) fn select_resolution_artwork(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        asset: AssetId,
    ) -> Result<()> {
        let item = self.resolution_item(claim, frozen)?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: observations,
            current,
        } = self.authority_or_inventory(&item)?;
        if authority.artwork_choice == Some(asset) {
            return Ok(());
        }
        if revision != frozen.authority_revision {
            return Err(Error::Conflict);
        }
        let mut candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        merge_metadata_candidates(
            &mut candidates,
            observations.iter().flat_map(|value| &value.candidates),
        )?;
        apply_authority_change(
            &mut authority,
            &MetadataAuthorityChange::SetArtworkChoice { asset_id: asset },
            &candidates,
        )?;
        let display = resolve_metadata_display(
            &item,
            &authority,
            &current_metadata_candidates(&authority, &candidates, current.as_deref())?,
            frozen.language.as_str(),
        )?;
        let published = self.processing.publish_metadata_for_job(
            claim,
            MetadataAuthorityRecord {
                resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                inventory: Some((&item).into()),
                collection_id: item.collection_id,
                item_id: item.id,
                revision: Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?),
                authority,
                observations,
                current_candidates: current,
                display: Some(display),
                updated_at: self.authentication.now(),
            },
        );
        match published {
            Err(Error::Conflict) => {
                // A concurrent equal selection can commit after our read. Only
                // accept the requested choice; never replay stale other fields.
                let current = self.resolution_item(claim, frozen)?;
                if self
                    .authority_or_inventory(&current)?
                    .authority
                    .artwork_choice
                    == Some(asset)
                {
                    Ok(())
                } else {
                    Err(Error::Conflict)
                }
            }
            result => result,
        }
    }

    fn authority_or_inventory(&self, item: &Item) -> Result<LoadedMetadataAuthority> {
        if let Some(record) = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
        {
            let authority = metadata_authority_for_inventory(item, &record)?;
            return Ok(LoadedMetadataAuthority {
                revision: record.revision,
                authority,
                legacy: Vec::new(),
                current: if record.revision.0 <= item.lifecycle.automatic_metadata_through
                    && item.lifecycle.automatic_metadata_through > 0
                {
                    Some(vec![])
                } else {
                    record.current_candidates
                },
            });
        }
        let mut authority = MetadataAuthority {
            field_overrides: vec![MetadataFieldOverride {
                field: MetadataField::Title,
                value: item.title.clone(),
                language: None,
            }],
            ..Default::default()
        };
        if !item.subtitle.is_empty() {
            authority.field_overrides.push(MetadataFieldOverride {
                field: MetadataField::Subtitle,
                value: item.subtitle.clone(),
                language: None,
            });
        }
        for (field, value) in &item.metadata.overrides {
            authority
                .preserved_field_overrides
                .push(RawJson::from_value(
                    serde_json::json!({"field": field, "value": value}),
                ));
        }
        let mut legacy_candidates = item
            .metadata
            .candidates
            .iter()
            .map(|candidate| MetadataCandidateObservation {
                identity: MetadataCandidateIdentity {
                    provider: candidate.provider.clone(),
                    provider_record_id: candidate.id.clone(),
                    provider_record_version: None,
                },
                title: MetadataText {
                    value: candidate.title.clone(),
                    language: Some(candidate.language.clone()),
                },
                subtitle: (!candidate.subtitle.is_empty()).then(|| MetadataText {
                    value: candidate.subtitle.clone(),
                    language: Some(candidate.language.clone()),
                }),
                artwork: None,
                complete_identity: candidate.strength == MatchStrength::CompleteHashes,
                strength: candidate.strength,
                provider_priority: u16::MAX,
                observation: candidate.observation.clone(),
            })
            .collect::<Vec<_>>();
        legacy_candidates.sort_by(|left, right| left.identity.cmp(&right.identity));
        if let Some(selected) = &item.metadata.selected {
            let mut matches = legacy_candidates
                .iter()
                .filter(|candidate| candidate.identity.provider_record_id == *selected);
            if let Some(candidate) = matches.next()
                && matches.next().is_none()
            {
                authority.selected_candidate = Some(candidate.identity.clone());
            }
        }
        authority.validate()?;
        let observations = if legacy_candidates.is_empty() && item.metadata.overrides.is_empty() {
            Vec::new()
        } else {
            vec![MetadataRefreshObservation {
                id: legacy_observation_id(item.id),
                outcome: if legacy_candidates.is_empty() {
                    MetadataRefreshOutcome::NoMatch
                } else {
                    MetadataRefreshOutcome::Candidates
                },
                candidates: legacy_candidates,
                raw_observation: RawJson::from_value(
                    serde_json::to_value(&item.metadata)
                        .map_err(|error| Error::Invalid(error.to_string()))?,
                ),
                observed_at: item.updated_at,
            }]
        };
        Ok(LoadedMetadataAuthority {
            revision: Revision(0),
            authority,
            legacy: observations,
            current: None,
        })
    }
}

fn metadata_candidates_equivalent(
    left: &MetadataCandidateObservation,
    right: &MetadataCandidateObservation,
) -> bool {
    left.identity.provider == right.identity.provider
        && left.identity.provider_record_id == right.identity.provider_record_id
        && left.title == right.title
        && left.subtitle == right.subtitle
        && left.artwork == right.artwork
        && left.complete_identity == right.complete_identity
        && left.strength == right.strength
        && left.provider_priority == right.provider_priority
        && left.observation.parse::<serde_json::Value>().ok()
            == right.observation.parse::<serde_json::Value>().ok()
}

// Filling an absent cover enriches the accepted choice without changing its
// text, ranking or source content. Keep both immutable versions; never use this
// to replace an already accepted cover or advance unrelated metadata changes.
fn metadata_candidate_adds_artwork(
    previous: &MetadataCandidateObservation,
    incoming: &MetadataCandidateObservation,
) -> bool {
    if previous.artwork.is_some() || incoming.artwork.is_none() {
        return false;
    }
    let mut enriched = previous.clone();
    enriched.artwork = incoming.artwork;
    metadata_candidates_equivalent(&enriched, incoming)
}

// A release read again from a newer MusicBrainz snapshot can differ from the
// accepted version only by the track lengths the older snapshot didn't keep.
// That is the same release, so the choice moves to the version with lengths
// (artwork may be filled in at the same time). Both versions stay stored.
fn metadata_candidate_adds_track_lengths(
    previous: &MetadataCandidateObservation,
    incoming: &MetadataCandidateObservation,
) -> bool {
    fn strip(value: &mut serde_json::Value) -> bool {
        let mut removed = false;
        if let Some(media) = value.get_mut("media").and_then(|m| m.as_array_mut()) {
            for medium in media {
                if let Some(tracks) = medium.get_mut("tracks").and_then(|t| t.as_array_mut()) {
                    for track in tracks {
                        if let Some(track) = track.as_object_mut() {
                            removed |= track.remove("length_ms").is_some();
                        }
                    }
                }
            }
        }
        removed
    }
    if previous.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return false;
    }
    let (Ok(mut old), Ok(mut new)) = (
        previous.observation.parse::<serde_json::Value>(),
        incoming.observation.parse::<serde_json::Value>(),
    ) else {
        return false;
    };
    // The accepted version must have had no lengths, and the new one some.
    if strip(&mut old) || !strip(&mut new) || old != new {
        return false;
    }
    let mut enriched = previous.clone();
    enriched.observation = incoming.observation.clone();
    metadata_candidates_equivalent(&enriched, incoming)
        || metadata_candidate_adds_artwork(&enriched, incoming)
}

fn safe_candidate_details(candidate: &MetadataCandidateObservation) -> Option<serde_json::Value> {
    if candidate.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        let release = candidate
            .observation
            .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
            .ok()?;
        release.validate().ok()?;
        if release.release_id != candidate.identity.provider_record_id {
            return None;
        }
        serde_json::to_value(release).ok()
    } else {
        let row = candidate
            .observation
            .parse::<collector_modules::games::DatCatalogEntryObservation>()
            .ok()?;
        if row.record_id != candidate.identity.provider_record_id
            && !candidate
                .identity
                .provider_record_id
                .ends_with(&format!(":{}", row.record_id))
        {
            return None;
        }
        serde_json::to_value(row).ok()
    }
}

fn validate_music_disc_assignment_change(
    item: &Item,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    previous: &[collector_modules::music::MusicDiscAssignment],
) -> Result<()> {
    let Some(overrides) = &authority.domain_overrides else {
        return Ok(());
    };
    let overrides: collector_modules::music::MusicMetadataOverrides = overrides.payload.parse()?;
    let changed = overrides
        .disc_assignments
        .iter()
        .filter(|assignment| !previous.contains(assignment))
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return Ok(());
    }
    let display = resolve_metadata_display(
        item,
        authority,
        candidates,
        authority
            .automatic_language
            .as_ref()
            .map_or("en", LanguageTag::as_str),
    )?;
    let release = display
        .candidate
        .as_ref()
        .filter(|identity| identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
        .and_then(|identity| {
            candidates
                .iter()
                .find(|candidate| &candidate.identity == identity)
        })
        .and_then(|candidate| {
            candidate
                .observation
                .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                .ok()
        })
        .ok_or_else(|| {
            Error::Invalid("select a MusicBrainz release before assigning discs".into())
        })?;
    for assignment in changed {
        if assignment.release_id != release.release_id
            || !release
                .media
                .iter()
                .any(|medium| medium.position == assignment.medium_position)
            || !item.captures.iter().any(|capture| {
                capture.association.item_id == Some(item.id)
                    && capture.representations.iter().any(|representation| {
                        representation.id == assignment.source_representation_id
                            && representation.role
                                == collector_core::RepresentationRole::PreservationMaster
                    })
            })
        {
            return Err(Error::Invalid(
                "disc assignment must reference a current original and release medium".into(),
            ));
        }
    }
    Ok(())
}

pub fn metadata_authority_for_inventory(
    item: &Item,
    record: &MetadataAuthorityRecord,
) -> Result<MetadataAuthority> {
    let mut authority = record.authority.clone();
    if record.revision.0 <= item.lifecycle.reset_fields_through
        && item.lifecycle.reset_fields_through > 0
    {
        authority.field_overrides.clear();
        authority.selected_candidate = None;
        authority.domain_overrides = None;
    }
    if record.revision.0 <= item.lifecycle.automatic_metadata_through
        && item.lifecycle.automatic_metadata_through > 0
    {
        authority.automatic_candidate = None;
    }
    if record.revision.0 <= item.lifecycle.reset_artwork_through
        && item.lifecycle.reset_artwork_through > 0
    {
        authority.artwork_choice = None;
    }

    if let Some(baseline) = &record.inventory {
        for (field, old, new) in [
            (MetadataField::Title, &baseline.title, &item.title),
            (MetadataField::Subtitle, &baseline.subtitle, &item.subtitle),
        ] {
            if old != new {
                apply_authority_change(
                    &mut authority,
                    &MetadataAuthorityChange::SetFieldOverride {
                        field,
                        value: new.clone(),
                        language: None,
                    },
                    &[],
                )?;
            }
        }
    } else if record.display.is_none() {
        // Contract-only historical authorities predate explicit clearing.
        // Preserve their existing overrides and seed remaining inventory text.
        for (field, value) in [
            (MetadataField::Title, &item.title),
            (MetadataField::Subtitle, &item.subtitle),
        ] {
            if !authority
                .field_overrides
                .iter()
                .any(|entry| entry.field == field)
            {
                apply_authority_change(
                    &mut authority,
                    &MetadataAuthorityChange::SetFieldOverride {
                        field,
                        value: value.clone(),
                        language: None,
                    },
                    &[],
                )?;
            }
        }
    }
    Ok(authority)
}
/// Shared policy for presentation and rebuildable search projection.
pub fn resolve_record_metadata(
    item: &Item,
    record: &MetadataAuthorityRecord,
    history: &[MetadataCandidateObservation],
) -> Result<ResolvedMetadataDisplay> {
    let authority = metadata_authority_for_inventory(item, record)?;
    let current =
        current_metadata_candidates(&authority, history, record_current_candidates(item, record))?;
    resolve_metadata_display(
        item,
        &authority,
        &current,
        authority
            .automatic_language
            .as_ref()
            .map_or("en", LanguageTag::as_str),
    )
}

fn record_current_candidates<'a>(
    item: &Item,
    record: &'a MetadataAuthorityRecord,
) -> Option<&'a [MetadataCandidateIdentity]> {
    if record.revision.0 <= item.lifecycle.automatic_metadata_through
        && item.lifecycle.automatic_metadata_through > 0
    {
        Some(&[])
    } else {
        record.current_candidates.as_deref()
    }
}

pub(crate) fn current_metadata_candidates(
    authority: &MetadataAuthority,
    history: &[MetadataCandidateObservation],
    current: Option<&[MetadataCandidateIdentity]>,
) -> Result<Vec<MetadataCandidateObservation>> {
    let Some(current) = current else {
        return Ok(history.to_vec());
    };
    if current.len() > 4096 {
        return Err(Error::Invalid("current metadata exceeds its bound".into()));
    }
    let by_identity = history
        .iter()
        .map(|candidate| (&candidate.identity, candidate))
        .collect::<BTreeMap<_, _>>();
    let mut identities = current.iter().collect::<BTreeSet<_>>();
    if identities.len() != current.len() {
        return Err(Error::Invalid("duplicate current metadata identity".into()));
    }
    for selected in authority
        .selected_candidate
        .iter()
        .chain(authority.automatic_candidate.iter())
    {
        identities.insert(selected);
    }
    identities
        .into_iter()
        .map(|identity| {
            by_identity
                .get(identity)
                .map(|candidate| (*candidate).clone())
                .ok_or_else(|| {
                    Error::Invalid("current metadata identity is absent from history".into())
                })
        })
        .collect()
}

pub fn resolve_metadata_display(
    item: &Item,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    preferred_language: &str,
) -> Result<ResolvedMetadataDisplay> {
    let mut display = resolve_metadata_fields(
        &item.title,
        &item.subtitle,
        authority,
        candidates,
        preferred_language,
    )?;
    resolve_metadata_domain(&item.domain, authority, candidates, &mut display)?;
    Ok(display)
}

pub(crate) fn resolve_metadata_domain(
    domain: &ModuleData,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    display: &mut ResolvedMetadataDisplay,
) -> Result<()> {
    if domain.module.0 == "org.junk.music" && domain.schema_version == 1 {
        let overrides = authority
            .domain_overrides
            .as_ref()
            .filter(|data| data.module == domain.module && data.schema_version == 1)
            .and_then(|data| {
                data.payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
                    .ok()
            });
        if let Some(value) = overrides.and_then(|value| value.digital_source) {
            display.domain_fields.insert(
                "digital_source".into(),
                ResolvedMetadataText {
                    value,
                    language: None,
                    source: MetadataValueSource::Manual,
                },
            );
        }
    }
    if domain.module.0 == "org.junk.games" && domain.schema_version == 1 {
        let overrides = authority
            .domain_overrides
            .as_ref()
            .map(|data| {
                data.payload
                    .parse::<collector_modules::games::GameMetadataOverrides>()
            })
            .transpose()?;
        let automatic = overrides
            .as_ref()
            .is_some_and(|value| value.automatic_platform);
        let manual = overrides
            .as_ref()
            .and_then(|value| value.platform.clone())
            .or_else(|| {
                (!automatic)
                    .then(|| {
                        domain
                            .payload
                            .parse::<collector_modules::games::GameItemData>()
                            .ok()?
                            .platform
                    })
                    .flatten()
            })
            .filter(|value| !value.trim().is_empty());
        let detected = display
            .candidate
            .as_ref()
            .and_then(|identity| candidates.iter().find(|c| &c.identity == identity))
            .filter(|c| {
                c.complete_identity && display.resolution != MetadataResolutionKind::Tentative
            })
            .and_then(|c| {
                c.observation
                    .parse::<collector_modules::games::DatCatalogEntryObservation>()
                    .ok()?
                    .system
                    .map(|system| (system, c.identity.clone()))
            });
        if let Some(value) = manual
            .map(|value| ResolvedMetadataText {
                value,
                language: None,
                source: MetadataValueSource::Manual,
            })
            .or_else(|| {
                detected.map(|(value, identity)| ResolvedMetadataText {
                    value,
                    language: None,
                    source: MetadataValueSource::Candidate { identity },
                })
            })
        {
            display.domain_fields.insert("platform".into(), value);
        }
    }
    Ok(())
}

fn digital_source_eligible(item: &Item) -> bool {
    item.domain.module.0 == "org.junk.music"
        && item.domain.schema_version == 1
        && item.specimens.is_empty()
        && item.captures.iter().any(|capture| {
            capture.representations.iter().any(|representation| {
                representation.format.as_str() == "original-file-audio-package"
            })
        })
}

pub(crate) fn resolve_metadata_fields(
    inventory_title: &str,
    inventory_subtitle: &str,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    preferred_language: &str,
) -> Result<ResolvedMetadataDisplay> {
    resolve_metadata_fields_with_policy(
        inventory_title,
        inventory_subtitle,
        authority,
        candidates,
        preferred_language,
        crate::METADATA_RESOLUTION_POLICY,
    )
}

pub(crate) fn resolve_metadata_fields_with_policy(
    inventory_title: &str,
    inventory_subtitle: &str,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    preferred_language: &str,
    resolution_policy: u32,
) -> Result<ResolvedMetadataDisplay> {
    authority.validate()?;
    let mut checked = Vec::new();
    merge_metadata_candidates(&mut checked, candidates)?;
    let selected = authority
        .selected_candidate
        .as_ref()
        .map(|identity| {
            candidates
                .iter()
                .find(|candidate| &candidate.identity == identity)
                .ok_or_else(|| Error::Invalid("selected metadata candidate is absent".into()))
        })
        .transpose()?;
    let (proposed, uncertain) = if resolution_policy == 1 {
        let best = candidates
            .iter()
            .max_by(|left, right| compare_candidate(left, right, preferred_language));
        let uncertain = best.is_some_and(|best| {
            candidates.iter().any(|other| {
                other.identity != best.identity
                    && policy_rank(other, preferred_language)
                        == policy_rank(best, preferred_language)
            })
        });
        (
            best,
            uncertain.then_some(crate::review_reasons::SEVERAL_MATCHES),
        )
    } else {
        automatic_metadata_candidate(candidates, preferred_language)
    };
    let accepted = authority
        .automatic_candidate
        .as_ref()
        .and_then(|identity| candidates.iter().find(|value| &value.identity == identity));
    // Read language variants only within the accepted album. A candidate for a
    // different album never replaces a recorded automatic decision during reads.
    let automatic = accepted
        .map(|accepted| {
            if resolution_policy >= 4
                && accepted.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
            {
                return accepted;
            }
            candidates
                .iter()
                .filter(|value| {
                    value.complete_identity
                        && value.strength != MatchStrength::Name
                        && same_metadata_album(accepted, value)
                })
                .max_by(|left, right| compare_candidate(left, right, preferred_language))
                .unwrap_or(accepted)
        })
        .or(proposed);
    let candidate = selected.or(automatic);
    let ambiguous = selected.is_none() && accepted.is_none() && uncertain.is_some();
    let field = |kind: MetadataField| {
        authority
            .field_overrides
            .iter()
            .find(|value| value.field == kind)
    };
    let title = field(MetadataField::Title).map_or_else(
        || {
            candidate.map_or(
                ResolvedMetadataText {
                    value: inventory_title.to_owned(),
                    language: None,
                    source: MetadataValueSource::Provisional,
                },
                |candidate| ResolvedMetadataText {
                    value: candidate.title.value.clone(),
                    language: candidate.title.language.clone(),
                    source: MetadataValueSource::Candidate {
                        identity: candidate.identity.clone(),
                    },
                },
            )
        },
        |value| ResolvedMetadataText {
            value: value.value.clone(),
            language: value.language.clone(),
            source: MetadataValueSource::Manual,
        },
    );
    let subtitle = field(MetadataField::Subtitle).map_or_else(
        || {
            if candidate.is_none() && !inventory_subtitle.is_empty() {
                return Some(ResolvedMetadataText {
                    value: inventory_subtitle.to_owned(),
                    language: None,
                    source: MetadataValueSource::Provisional,
                });
            }
            candidate.and_then(|selected_candidate| {
                selected_candidate
                    .subtitle
                    .as_ref()
                    .map(|value| ResolvedMetadataText {
                        value: value.value.clone(),
                        language: value.language.clone(),
                        source: MetadataValueSource::Candidate {
                            identity: selected_candidate.identity.clone(),
                        },
                    })
            })
        },
        |value| {
            (!value.value.is_empty()).then(|| ResolvedMetadataText {
                value: value.value.clone(),
                language: value.language.clone(),
                source: MetadataValueSource::Manual,
            })
        },
    );
    let manual = candidate.is_none()
        || !authority.field_overrides.is_empty()
        || authority.artwork_choice.is_some()
        || authority.domain_overrides.as_ref().is_some_and(|data| {
            !(data.module.0 == "org.junk.games"
                && data.schema_version == 1
                && data
                    .payload
                    .parse::<collector_modules::games::GameMetadataOverrides>()
                    .is_ok_and(|value| value.automatic_platform && value.platform.is_none()))
        });
    Ok(ResolvedMetadataDisplay {
        domain_fields: BTreeMap::new(),
        title,
        subtitle,
        artwork: authority
            .artwork_choice
            .or_else(|| candidate.and_then(|value| value.artwork))
            .or_else(|| {
                candidate
                    .filter(|_| resolution_policy >= 5)
                    .and_then(|value| same_album_artwork(value, candidates, preferred_language))
            }),
        candidate: candidate.map(|value| value.identity.clone()),
        resolution: if ambiguous {
            MetadataResolutionKind::Tentative
        } else if manual {
            MetadataResolutionKind::Manual
        } else if selected.is_some() {
            MetadataResolutionKind::Selected
        } else {
            MetadataResolutionKind::Automatic
        },
    })
}

fn apply_authority_change(
    authority: &mut MetadataAuthority,
    change: &MetadataAuthorityChange,
    candidates: &[MetadataCandidateObservation],
) -> Result<()> {
    match change {
        MetadataAuthorityChange::SelectCandidate { candidate } => {
            if !candidates.iter().any(|value| &value.identity == candidate) {
                return Err(Error::Invalid(
                    "selected metadata candidate has not been observed".into(),
                ));
            }
            authority.selected_candidate = Some(candidate.clone());
        }
        MetadataAuthorityChange::ClearSelectedCandidate => authority.selected_candidate = None,
        MetadataAuthorityChange::SetFieldOverride {
            field,
            value,
            language,
        } => {
            set_field_override(authority, *field, value, language.clone());
        }
        MetadataAuthorityChange::ClearFieldOverride { field } => {
            authority
                .field_overrides
                .retain(|entry| entry.field != *field);
        }
        MetadataAuthorityChange::SetArtworkChoice { asset_id } => {
            authority.artwork_choice = Some(*asset_id);
        }
        MetadataAuthorityChange::ClearArtworkChoice => authority.artwork_choice = None,
        MetadataAuthorityChange::SetDomainOverrides { overrides } => {
            authority.domain_overrides = Some(overrides.clone());
        }
        MetadataAuthorityChange::ClearDomainOverrides => authority.domain_overrides = None,
        MetadataAuthorityChange::SetAlbumOverrides {
            title,
            artist,
            digital_source,
        } => {
            if title.is_none() && artist.is_none() && digital_source.is_none() {
                return Err(Error::Invalid("choose at least one album override".into()));
            }
            if let Some(title) = title {
                set_field_override(authority, MetadataField::Title, title, None);
            }
            if let Some(artist) = artist {
                set_field_override(authority, MetadataField::Subtitle, artist, None);
            }
            if let Some(source) = digital_source {
                authority.domain_overrides = Some(collector_modules::music::set_digital_source(
                    authority.domain_overrides.as_ref(),
                    source,
                )?);
            }
        }
        // The caller checks that the collection type lets this reason be
        // accepted.
        MetadataAuthorityChange::AcceptReview { reason, state } => {
            if state.len() != 32 || !state.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(Error::Invalid("review state is invalid".into()));
            }
            authority
                .accepted_reviews
                .retain(|entry| entry.reason != reason.key());
            authority.accepted_reviews.push(AcceptedReview {
                reason: reason.key().into(),
                state: state.clone(),
            });
        }
        MetadataAuthorityChange::ClearAcceptedReview { reason } => {
            authority
                .accepted_reviews
                .retain(|entry| entry.reason != reason.key());
        }
        MetadataAuthorityChange::KeepSeparate { item_ids } => {
            if item_ids.is_empty() || item_ids.len() > 64 {
                return Err(Error::Invalid("Name 1–64 entries to keep separate.".into()));
            }
            for id in item_ids {
                if !authority.separate_entries.contains(id) {
                    authority.separate_entries.push(*id);
                }
            }
            authority.separate_entries.sort();
        }
        MetadataAuthorityChange::ClearKeepSeparate { item_ids } => {
            authority
                .separate_entries
                .retain(|id| !item_ids.contains(id));
        }
        // The caller turns disc numbers into track overrides; it needs the
        // entry's recorded tracks.
        MetadataAuthorityChange::NumberDiscs { .. } => {}
    }
    authority.field_overrides.sort_by_key(|value| value.field);
    authority.validate()
}

fn set_field_override(
    authority: &mut MetadataAuthority,
    field: MetadataField,
    value: &str,
    language: Option<LanguageTag>,
) {
    authority
        .field_overrides
        .retain(|entry| entry.field != field);
    authority.field_overrides.push(MetadataFieldOverride {
        field,
        value: value.into(),
        language,
    });
}

pub fn merge_metadata_candidates<'a>(
    target: &mut Vec<MetadataCandidateObservation>,
    incoming: impl IntoIterator<Item = &'a MetadataCandidateObservation>,
) -> Result<()> {
    let mut values = BTreeMap::new();
    for candidate in target.iter().cloned().chain(incoming.into_iter().cloned()) {
        candidate.validate()?;
        if let Some(existing) = values.get(&candidate.identity)
            && existing != &candidate
        {
            return Err(Error::Conflict);
        }
        values.insert(candidate.identity.clone(), candidate);
        if values.len() > 4096 {
            return Err(Error::Invalid(
                "metadata candidate history exceeds its bound".into(),
            ));
        }
    }
    *target = values.into_values().collect();
    Ok(())
}

/// Domain identity, not release language or provider array order, defines album
/// ambiguity. A missing release-group identity stays conservatively release-bound.
pub fn same_metadata_album(
    left: &MetadataCandidateObservation,
    right: &MetadataCandidateObservation,
) -> bool {
    if left.identity.provider != right.identity.provider {
        return false;
    }
    if left.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        let parse = |value: &MetadataCandidateObservation| {
            value
                .observation
                .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                .ok()
                .filter(|release| {
                    release.validate().is_ok()
                        && release.release_id == value.identity.provider_record_id
                })
        };
        if let (Some(left), Some(right)) = (parse(left), parse(right)) {
            return left.release_id == right.release_id
                || left.release_group_id.is_some()
                    && left.release_group_id == right.release_group_id;
        }
    }
    left.identity.provider_record_id == right.identity.provider_record_id
        || collector_modules::games::equivalent_game_candidates(left, right)
}

/// A cover saved for another release of the same album, for a match whose own
/// release has none (for example, the Cover Art Archive has no scan of that
/// pressing). Album identity comes from the provider's own album grouping,
/// not from how well each release matched this disc. The cover stays linked
/// to the release it really came from.
fn same_album_artwork(
    candidate: &MetadataCandidateObservation,
    candidates: &[MetadataCandidateObservation],
    language: &str,
) -> Option<AssetId> {
    candidates
        .iter()
        .filter(|other| {
            other.artwork.is_some()
                && other.identity.provider == candidate.identity.provider
                && same_metadata_album(candidate, other)
        })
        .max_by(|left, right| compare_candidate(left, right, language))
        .and_then(|other| other.artwork)
}

/// Releases whose covers may stand in for `chosen`: the chosen release first,
/// then other releases of the same album, best match first, at most `limit`.
pub(crate) fn artwork_releases(
    chosen: &MetadataCandidateIdentity,
    candidates: &[MetadataCandidateObservation],
    language: &str,
    limit: usize,
) -> Vec<String> {
    let mut releases = vec![chosen.provider_record_id.clone()];
    let Some(chosen) = candidates.iter().find(|value| &value.identity == chosen) else {
        return releases;
    };
    let mut siblings = candidates
        .iter()
        .filter(|other| {
            other.identity.provider == chosen.identity.provider
                && same_metadata_album(chosen, other)
        })
        .collect::<Vec<_>>();
    siblings.sort_by(|left, right| compare_candidate(right, left, language));
    for sibling in siblings {
        if releases.len() >= limit {
            break;
        }
        if !releases.contains(&sibling.identity.provider_record_id) {
            releases.push(sibling.identity.provider_record_id.clone());
        }
    }
    releases
}

/// The automatic-match doubt (several albums, or incomplete provider data)
/// that still needs review. Once the user has picked the match being shown,
/// that doubt is answered, even though the provider still lists alternatives.
pub fn unresolved_match_reason(
    authority: &MetadataAuthority,
    display: &ResolvedMetadataDisplay,
    uncertain: Option<MetadataReviewReason>,
) -> Option<MetadataReviewReason> {
    let user_picked =
        authority.selected_candidate.is_some() && display.candidate == authority.selected_candidate;
    uncertain.filter(|_| !user_picked)
}

pub fn automatic_metadata_candidate<'a>(
    candidates: &'a [MetadataCandidateObservation],
    language: &str,
) -> (
    Option<&'a MetadataCandidateObservation>,
    Option<MetadataReviewReason>,
) {
    let eligible = candidates
        .iter()
        .filter(|value| {
            // Preserved file tags supply descriptive defaults, never catalog identity.
            value.identity.provider.0 == collector_modules::music::FILE_TAGS_PROVIDER_ID
                || (value.complete_identity && value.strength != MatchStrength::Name)
        })
        .collect::<Vec<_>>();
    let Some(best) = eligible
        .iter()
        .max_by(|left, right| compare_candidate(left, right, language))
        .copied()
    else {
        return (
            None,
            (!candidates.is_empty()).then_some(crate::review_reasons::INCOMPLETE_MATCH),
        );
    };
    let lacks_album_identity = |candidate: &MetadataCandidateObservation| {
        candidate.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
            && candidate
                .observation
                .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                .ok()
                .is_none_or(|value| value.validate().is_err() || value.release_group_id.is_none())
    };
    if lacks_album_identity(best) {
        return (None, Some(crate::review_reasons::INCOMPLETE_MATCH));
    }
    let alternatives = eligible
        .iter()
        .filter(|other| {
            other.strength == best.strength
                && other.provider_priority == best.provider_priority
                && !same_metadata_album(best, other)
        })
        .collect::<Vec<_>>();
    if alternatives.is_empty() {
        return (Some(best), None);
    }
    let reason = if lacks_album_identity(best)
        || alternatives.iter().any(|other| lacks_album_identity(other))
    {
        crate::review_reasons::INCOMPLETE_MATCH
    } else {
        crate::review_reasons::SEVERAL_MATCHES
    };
    (None, Some(reason))
}

fn compare_candidate(
    left: &MetadataCandidateObservation,
    right: &MetadataCandidateObservation,
    preferred_language: &str,
) -> Ordering {
    policy_rank(left, preferred_language)
        .cmp(&policy_rank(right, preferred_language))
        .then_with(|| right.identity.cmp(&left.identity))
}

fn policy_rank(
    candidate: &MetadataCandidateObservation,
    preferred_language: &str,
) -> (bool, MatchStrength, bool, std::cmp::Reverse<u16>) {
    (
        candidate.complete_identity,
        candidate.strength,
        candidate
            .title
            .language
            .as_ref()
            .is_some_and(|language| language_matches(language.as_str(), preferred_language)),
        std::cmp::Reverse(candidate.provider_priority),
    )
}

fn language_matches(language: &str, preferred: &str) -> bool {
    language.eq_ignore_ascii_case(preferred)
        || language
            .split('-')
            .next()
            .zip(preferred.split('-').next())
            .is_some_and(|(language, preferred)| language.eq_ignore_ascii_case(preferred))
}

fn legacy_observation_id(item: ItemId) -> ObservationId {
    let digest = Sha256::digest(format!("junk-collector:legacy-metadata:{}", item).as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    ObservationId(uuid::Uuid::from_bytes(bytes))
}

fn provider_observation_id(
    user: UserId,
    item: ItemId,
    provider: &ModuleId,
    key: &str,
) -> ObservationId {
    let digest = Sha256::digest(
        format!(
            "junk-collector:metadata-provider-observation:{user}:{item}:{}:{key}",
            provider.0
        )
        .as_bytes(),
    );
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    ObservationId(uuid::Uuid::from_bytes(bytes))
}

pub(crate) fn read_exact_snapshot_bytes(
    processing: &dyn crate::ProcessingPort,
    snapshot: &crate::SnapshotRecord,
    maximum: u64,
) -> Result<Vec<u8>> {
    read_exact_snapshot_bytes_controlled(processing, snapshot, maximum, &mut || Ok(false))
}

pub(crate) fn read_exact_snapshot_bytes_controlled(
    processing: &dyn crate::ProcessingPort,
    snapshot: &crate::SnapshotRecord,
    maximum: u64,
    cancelled: &mut dyn FnMut() -> Result<bool>,
) -> Result<Vec<u8>> {
    if snapshot.bytes.0 > maximum {
        return Err(Error::Invalid(
            "provider snapshot exceeds its resource bound".into(),
        ));
    }
    let mut reader = processing.snapshot_bytes(SnapshotQuery {
        collection_id: snapshot.collection_id,
        snapshot_id: snapshot.id,
    })?;
    let capacity = usize::try_from(snapshot.bytes.0)
        .map_err(|_| Error::Invalid("provider snapshot length does not fit memory".into()))?;
    let mut bytes = Vec::with_capacity(capacity);
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 65536];
    loop {
        if cancelled()? {
            return Err(Error::Unavailable(
                "provider snapshot read cancelled".into(),
            ));
        }
        let allowed = (snapshot.bytes.0 + 1)
            .saturating_sub(bytes.len() as u64)
            .min(buffer.len() as u64) as usize;
        if allowed == 0 {
            break;
        }
        let length = reader
            .read(&mut buffer[..allowed])
            .map_err(|error| Error::Unavailable(format!("provider snapshot read: {error}")))?;
        if length == 0 {
            break;
        }
        hasher.update(&buffer[..length]);
        bytes.extend_from_slice(&buffer[..length]);
    }
    if cancelled()? {
        return Err(Error::Unavailable(
            "provider snapshot read cancelled".into(),
        ));
    }
    if bytes.len() as u64 != snapshot.bytes.0
        || hex::encode(hasher.finalize()) != snapshot.digest.hex
    {
        return Err(Error::Invalid(
            "provider snapshot length or digest mismatch".into(),
        ));
    }
    Ok(bytes)
}

fn json_or_snapshot_reference(snapshot: &crate::SnapshotRecord, bytes: Vec<u8>) -> RawJson {
    if bytes.is_empty() {
        return RawJson::from_value(serde_json::json!({
            "provider":snapshot.provider,
            "snapshot_id":snapshot.id,
            "snapshot_digest":snapshot.digest,
            "outcome":"no_match"
        }));
    }
    // A provider 404 may have an HTML/plain-text body. Its exact bytes remain
    // archived; the authority links that snapshot rather than inventing JSON.
    match String::from_utf8(bytes)
        .ok()
        .and_then(|json| RawJson::from_json(json).ok())
    {
        Some(raw) => raw,
        None => RawJson::from_value(serde_json::json!({
            "provider":snapshot.provider, "snapshot_id":snapshot.id,
            "snapshot_digest":snapshot.digest, "observation":snapshot.parsed_observation
        })),
    }
}

pub(crate) fn recorded_music_layout(
    observation: &collector_core::ProcessingObservation,
) -> Result<Option<collector_modules::music::CdProcessingResult>> {
    if observation.typed_result.module.0 != "org.junk.music"
        || !matches!(
            observation.support,
            collector_core::OperationSupport::Supported
        )
    {
        return Ok(None);
    }
    match observation.operation.as_str() {
        collector_modules::music::CD_STRUCTURE_OPERATION => {
            Ok(Some(observation.typed_result.payload.parse()?))
        }
        "org.junk.music.import-analysis" => {
            let output: collector_modules::music::MusicImportAnalysisOutput =
                observation.typed_result.payload.parse()?;
            output
                .observations
                .first()
                .map(|raw| raw.parse())
                .transpose()
        }
        _ => Ok(None),
    }
}

/// Album identity comes from an accepted provider observation, never title similarity.
pub fn accepted_album_group_key(
    item: &Item,
    record: &MetadataAuthorityRecord,
    candidates: &[MetadataCandidateObservation],
) -> Result<Option<String>> {
    let display = resolve_record_metadata(item, record, candidates)?;
    let Some(identity) = display.candidate else {
        return Ok(None);
    };
    if display.resolution == MetadataResolutionKind::Tentative {
        return Ok(None);
    }
    let Some(candidate) = candidates.iter().find(|v| v.identity == identity) else {
        return Ok(None);
    };
    if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return Ok(None);
    }
    // Historical observations remain selectable even when they predate the
    // module's current release schema. Missing identity cannot propose a merge.
    Ok(candidate
        .observation
        .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
        .ok()
        .filter(|release| release.validate().is_ok())
        .and_then(|release| release.release_group_id))
}

/// Current alternatives relevant to album membership. An explicit/accepted
/// decision restricts identity; otherwise retain all equally strong identities.
pub fn music_membership_candidates(
    item: &Item,
    record: &MetadataAuthorityRecord,
    history: &[MetadataCandidateObservation],
) -> Result<Vec<MetadataCandidateObservation>> {
    let authority = metadata_authority_for_inventory(item, record)?;
    let current =
        current_metadata_candidates(&authority, history, record_current_candidates(item, record))?;
    if let Some(selected) = &authority.selected_candidate {
        return Ok(current
            .into_iter()
            .filter(|candidate| &candidate.identity == selected)
            .collect());
    }
    if let Some(accepted) = authority
        .automatic_candidate
        .as_ref()
        .and_then(|id| current.iter().find(|candidate| &candidate.identity == id))
    {
        return Ok(current
            .iter()
            .filter(|candidate| {
                candidate.complete_identity && same_metadata_album(accepted, candidate)
            })
            .cloned()
            .collect());
    }
    let eligible = current
        .into_iter()
        .filter(|candidate| {
            candidate.complete_identity && candidate.strength != MatchStrength::Name
        })
        .collect::<Vec<_>>();
    let Some(best) = eligible
        .iter()
        .max_by(|left, right| compare_candidate(left, right, "en"))
    else {
        return Ok(vec![]);
    };
    let (strength, priority) = (best.strength, best.provider_priority);
    Ok(eligible
        .into_iter()
        .filter(|candidate| {
            candidate.strength == strength && candidate.provider_priority == priority
        })
        .collect())
}

pub fn music_membership_album_keys(
    item: &Item,
    record: &MetadataAuthorityRecord,
    history: &[MetadataCandidateObservation],
) -> Result<BTreeSet<String>> {
    Ok(music_membership_candidates(item, record, history)?
        .into_iter()
        .filter(|candidate| {
            candidate.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
        })
        .filter_map(|candidate| {
            candidate
                .observation
                .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
                .ok()
                .filter(|release| {
                    release.validate().is_ok()
                        && release.release_id == candidate.identity.provider_record_id
                })
                .and_then(|release| release.release_group_id)
        })
        .collect())
}

impl CollectionService {
    /// The game identifications recorded for the entry's current files, one
    /// per file set that has one, in import order. Reads recorded results
    /// only, never the files.
    pub(crate) fn recorded_game_identifications(
        &self,
        item: &Item,
    ) -> Result<Vec<collector_modules::games::GameIdentification>> {
        let mut found = Vec::new();
        for representation in item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
        {
            let source = PackageScope::Representation(representation.id);
            let fingerprint = self
                .processing
                .recorded_source(item.collection_id, source)?;
            let mut after = None;
            loop {
                let page = self.processing.observations(&crate::ProcessingQuery {
                    collection_id: item.collection_id,
                    source,
                    source_fingerprint: fingerprint.clone(),
                    operation: Some(OperationId::new("org.junk.games.identify")?),
                    after,
                    limit: 100,
                })?;
                if let Some(observation) = page
                    .items
                    .iter()
                    .find(|o| o.source_fingerprint == fingerprint)
                {
                    found.push(observation.typed_result.payload.parse()?);
                    break;
                }
                after = page
                    .next_cursor
                    .map(|value| value.parse())
                    .transpose()
                    .map_err(|_| Error::Conflict)?;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(found)
    }

    /// The one standard system the entry's game files point to, by their
    /// header or their system-specific extension (see `catalog_systems`).
    /// `None` when nothing is recorded, or when the files of any import, or
    /// of several imports together, leave more than one system open. It is
    /// what the files suggest, not a catalog match.
    pub(crate) fn detected_game_system(&self, item: &Item) -> Result<Option<String>> {
        let identifications = self.recorded_game_identifications(item)?;
        Ok(detected_system(&identifications))
    }

    pub(crate) fn apply_reviewed_digital_metadata(
        &self,
        claim: &JobClaim,
        frozen: &FrozenMetadataResolution,
        reviewed: &crate::ReviewedDigitalMatch,
    ) -> Result<MetadataAuthorityRecord> {
        let item = self.resolution_item(claim, frozen)?;
        let LoadedMetadataAuthority {
            revision,
            mut authority,
            legacy: observations,
            current,
        } = self.authority_or_inventory(&item)?;
        let candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        let candidate = candidates
            .iter()
            .filter(|c| {
                c.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                    && c.identity.provider_record_id == reviewed.release_id
            })
            .find(|c| current.as_ref().is_none_or(|ids| ids.contains(&c.identity)))
            .ok_or(Error::Conflict)?;
        let mut overrides = authority
            .domain_overrides
            .as_ref()
            .map(|v| {
                v.payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
            })
            .transpose()?
            .unwrap_or_default();
        let before = serde_json::to_value((&authority, &overrides))
            .map_err(|e| Error::Storage(e.to_string()))?;
        let manual = item
            .domain
            .payload
            .parse::<collector_modules::music::MusicItemData>()?;
        for proposed in &reviewed.tracks {
            if let Some(old) = overrides.track_overrides.iter_mut().find(|v| {
                v.source_representation_id == proposed.source_representation_id
                    && v.track_position == proposed.track_position
            }) {
                // Existing manual values always retain authority.
                if old.title.is_none()
                    && crate::manual_music_track_title(&manual.tracks, proposed.track_position)
                        .is_none()
                {
                    old.title = proposed.title.clone();
                }
                if old.disc_position.is_none() {
                    old.disc_position = proposed.disc_position;
                }
                if old.display_position.is_none() {
                    old.display_position = proposed.display_position;
                }
            } else {
                let mut proposed = proposed.clone();
                if crate::manual_music_track_title(&manual.tracks, proposed.track_position)
                    .is_some()
                {
                    proposed.title = None;
                }
                overrides.track_overrides.push(proposed);
            }
        }
        authority.selected_candidate = Some(candidate.identity.clone());
        authority.domain_overrides = Some(ModuleData {
            module: item.domain.module.clone(),
            schema_version: item.domain.schema_version,
            payload: RawJson::from_value(
                serde_json::to_value(&overrides).map_err(|e| Error::Invalid(e.to_string()))?,
            ),
        });
        let changed = before
            != serde_json::to_value((&authority, &overrides))
                .map_err(|e| Error::Storage(e.to_string()))?;
        self.validate_listening_track_edits(&item, &authority, &[])?;
        let active = current_metadata_candidates(&authority, &candidates, current.as_deref())?;
        let record = MetadataAuthorityRecord {
            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
            inventory: Some((&item).into()),
            collection_id: item.collection_id,
            item_id: item.id,
            revision: if changed {
                Revision(revision.0.checked_add(1).ok_or(Error::Conflict)?)
            } else {
                revision
            },
            display: Some(resolve_metadata_display(
                &item,
                &authority,
                &active,
                frozen.language.as_str(),
            )?),
            authority,
            observations,
            current_candidates: current,
            updated_at: self.authentication.now(),
        };
        if changed {
            self.processing
                .publish_metadata_for_job(claim, record.clone())?;
        }
        Ok(record)
    }
}

#[cfg(test)]
mod candidate_detail_tests {
    use super::*;

    #[test]
    fn details_show_tracks_without_exposing_untyped_provider_fields() {
        let mut candidate = MetadataCandidateObservation {
            identity: MetadataCandidateIdentity {
                provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
                provider_record_id: "11111111-1111-1111-1111-111111111111".into(),
                provider_record_version: Some("one".into()),
            },
            title: MetadataText {
                value: "Album".into(),
                language: None,
            },
            subtitle: None,
            artwork: None,
            complete_identity: true,
            strength: MatchStrength::Identifier,
            provider_priority: 20,
            observation: RawJson::from_value(serde_json::json!({
                "release_id": "11111111-1111-1111-1111-111111111111",
                "title": "Album", "disambiguation": null, "language": "eng", "script": null,
                "artist_credit": "Artist", "artist_ids": [], "release_group_id": null,
                "disc_ids": [], "media": [{"position": 1, "disc_ids": [], "tracks": [{"position": 1, "title": "Opening"}]}]
            })),
        };
        assert_eq!(
            safe_candidate_details(&candidate).unwrap()["media"][0]["tracks"][0]["title"],
            "Opening"
        );
        candidate.observation =
            RawJson::from_value(serde_json::json!({"private_raw_marker": "secret"}));
        assert!(safe_candidate_details(&candidate).is_none());
    }
}

#[cfg(test)]
mod review_health_tests {
    use super::*;
    use collector_modules::games::{GameDetectionStatus, GameIdentification};

    fn display(candidate: Option<MetadataCandidateIdentity>) -> ResolvedMetadataDisplay {
        ResolvedMetadataDisplay {
            domain_fields: Default::default(),
            title: ResolvedMetadataText {
                value: "Imported folder".into(),
                language: None,
                source: MetadataValueSource::Provisional,
            },
            subtitle: None,
            artwork: None,
            candidate,
            resolution: MetadataResolutionKind::Automatic,
        }
    }

    fn identification(status: GameDetectionStatus) -> GameIdentification {
        GameIdentification {
            analyses: vec![],
            status,
            inspections: vec![],
            catalogs: vec![],
            candidates: vec![],
            limitations: vec![],
            detected_system: None,
        }
    }

    #[test]
    fn catalog_waits_are_keyed_by_the_systems_that_could_settle_them() {
        let mut game = identification(GameDetectionStatus::Recognized);
        assert_eq!(catalog_wait_key(&game), "unknown");
        assert!(catalog_wait_names("unknown").is_empty());
        game.detected_system = Some("gba".into());
        assert_eq!(catalog_wait_key(&game), "gba");
        assert_eq!(
            catalog_wait_names("gba"),
            vec!["Nintendo - Game Boy Advance".to_string()]
        );
        game.detected_system = None;
        game.analyses = vec![
            collector_modules::games::GameProcessingResult::TrackHashes {
                tracks: vec![collector_modules::games::GameTrackDigest {
                    track_number: 1,
                    source_file_id: collector_core::PackageFileId::new(),
                    source_byte_offset: 0,
                    bytes: collector_core::ByteLength(2352),
                    synthetic_pregap_frames: 0,
                    synthetic_postgap_frames: 0,
                    domain: collector_modules::games::NormalizedByteDomain {
                        name: "org.junk.game.cd.raw-2352-track".into(),
                        version: 1,
                    },
                    digests: vec![],
                }],
            },
        ];
        assert_eq!(catalog_wait_key(&game), "ps1,saturn,segacd");
    }

    #[test]
    fn a_detected_system_is_claimed_only_when_the_files_agree_on_one() {
        let with = |system: Option<&str>| {
            let mut game = identification(GameDetectionStatus::Recognized);
            game.detected_system = system.map(Into::into);
            game
        };
        let snes = Some("Nintendo - Super Nintendo Entertainment System".to_string());
        assert_eq!(detected_system(&[]), None);
        assert_eq!(detected_system(&[with(Some("snes"))]), snes);
        // An import that says nothing does not contradict one that does.
        assert_eq!(detected_system(&[with(None), with(Some("snes"))]), snes);
        assert_eq!(
            detected_system(&[with(Some("snes")), with(Some("snes"))]),
            snes
        );
        // Two imports that name different systems: no claim.
        assert_eq!(
            detected_system(&[with(Some("snes")), with(Some("n64"))]),
            None
        );
        // Files that could be any of several systems (a raw CD track): no
        // claim either.
        let mut disc = with(None);
        disc.analyses = vec![
            collector_modules::games::GameProcessingResult::TrackHashes {
                tracks: vec![collector_modules::games::GameTrackDigest {
                    track_number: 1,
                    source_file_id: collector_core::PackageFileId::new(),
                    source_byte_offset: 0,
                    bytes: collector_core::ByteLength(2352),
                    synthetic_pregap_frames: 0,
                    synthetic_postgap_frames: 0,
                    domain: collector_modules::games::NormalizedByteDomain {
                        name: "org.junk.game.cd.raw-2352-track".into(),
                        version: 1,
                    },
                    digests: vec![],
                }],
            },
        ];
        assert_eq!(detected_system(std::slice::from_ref(&disc)), None);
        assert_eq!(detected_system(&[disc, with(Some("snes"))]), None);
    }

    fn health(
        module: &str,
        authority: &MetadataAuthority,
        identification: Option<&GameIdentification>,
        no_match: bool,
    ) -> MetadataHealth {
        metadata_health(MetadataHealthInput {
            module,
            authority,
            display: &display(None),
            current_candidates: &[],
            language: "en",
            has_cover: false,
            last_lookup_no_match: no_match,
            identification,
            partial_saved_format: false,
            missing_audio: None,
            unnumbered_discs: None,
            checks: &[],
        })
        .unwrap()
    }

    fn proposal(provider: &str, title: &str, subtitle: &str) -> MetadataCandidateObservation {
        MetadataCandidateObservation {
            identity: MetadataCandidateIdentity {
                provider: ModuleId(provider.into()),
                provider_record_id: "record".into(),
                provider_record_version: None,
            },
            title: MetadataText {
                value: title.into(),
                language: None,
            },
            subtitle: Some(MetadataText {
                value: subtitle.into(),
                language: None,
            }),
            artwork: None,
            complete_identity: true,
            strength: MatchStrength::Identifier,
            provider_priority: 1,
            observation: RawJson::from_value(serde_json::json!({})),
        }
    }

    fn typed(title: Option<&str>, artist: Option<&str>) -> Vec<MetadataFieldOverride> {
        [
            (MetadataField::Title, title),
            (MetadataField::Subtitle, artist),
        ]
        .into_iter()
        .filter_map(|(field, value)| {
            value.map(|value| MetadataFieldOverride {
                field,
                value: value.into(),
                language: None,
            })
        })
        .collect()
    }

    /// Whether "the name you typed differs" is raised for an entry whose
    /// shown candidate is `candidate`, chosen by the person when `picked`.
    fn conflicts(
        module: &str,
        candidate: &MetadataCandidateObservation,
        picked: bool,
        overrides: Vec<MetadataFieldOverride>,
    ) -> bool {
        let authority = MetadataAuthority {
            selected_candidate: picked.then(|| candidate.identity.clone()),
            field_overrides: overrides,
            ..Default::default()
        };
        metadata_health(MetadataHealthInput {
            module,
            authority: &authority,
            display: &display(Some(candidate.identity.clone())),
            current_candidates: std::slice::from_ref(candidate),
            language: "en",
            has_cover: true,
            last_lookup_no_match: false,
            identification: None,
            partial_saved_format: false,
            missing_audio: None,
            unnumbered_discs: None,
            checks: &[],
        })
        .unwrap()
        .reasons
        .contains(&crate::review_reasons::MANUAL_CONFLICT)
    }

    #[test]
    fn a_typed_name_never_conflicts_with_the_files_own_tags() {
        let tags = proposal(
            collector_modules::music::FILE_TAGS_PROVIDER_ID,
            "Tagged album",
            "Tagged artist",
        );
        // An artist set on its own (as "Edit selected" does), a title, or
        // both: none of them asks, chosen automatically or not.
        for picked in [false, true] {
            for overrides in [
                typed(None, Some("Another artist")),
                typed(Some("Another album"), None),
                typed(Some("Another album"), Some("Another artist")),
            ] {
                assert!(
                    !conflicts("org.junk.music", &tags, picked, overrides.clone()),
                    "{overrides:?}"
                );
            }
        }
    }

    #[test]
    fn a_typed_name_that_differs_from_an_outside_match_still_asks() {
        let release = proposal(
            collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
            "Released album",
            "Released artist",
        );
        let catalog = proposal("org.junk.providers.local-dat", "Catalog game", "Europe");
        for picked in [false, true] {
            assert!(conflicts(
                "org.junk.music",
                &release,
                picked,
                typed(None, Some("Another artist"))
            ));
            assert!(conflicts(
                "org.junk.music",
                &release,
                picked,
                typed(Some("Another album"), None)
            ));
            assert!(conflicts(
                "org.junk.games",
                &catalog,
                picked,
                typed(Some("Another game"), None)
            ));
        }
    }

    #[test]
    fn a_typed_name_that_matches_the_outside_match_does_not_ask() {
        let release = proposal(
            collector_modules::music::MUSICBRAINZ_PROVIDER_ID,
            "Released album",
            "Released artist",
        );
        let catalog = proposal("org.junk.providers.local-dat", "Catalog game", "Europe");
        assert!(!conflicts(
            "org.junk.music",
            &release,
            true,
            typed(Some("Released album"), Some("Released artist"))
        ));
        assert!(!conflicts(
            "org.junk.games",
            &catalog,
            true,
            typed(Some("Catalog game"), None)
        ));
    }

    #[test]
    fn a_missing_cover_is_polish_for_music_and_not_a_problem_for_games() {
        let authority = MetadataAuthority::default();
        let music = health("org.junk.music", &authority, None, false);
        assert!(
            music
                .reasons
                .contains(&crate::review_reasons::MISSING_ARTWORK)
        );
        assert_eq!(
            review_reason_level("org.junk.music", crate::review_reasons::MISSING_ARTWORK),
            ReviewLevel::Polish
        );
        let game = health("org.junk.games", &authority, None, false);
        assert!(
            !game
                .reasons
                .contains(&crate::review_reasons::MISSING_ARTWORK)
        );
    }

    #[test]
    fn game_identification_explains_a_missing_name() {
        use collector_modules::games::{
            CatalogMatchResult, GameCatalogIdentification, GameFormatInspection,
            GameProcessingResult, GameTrackDigest, NormalizedByteDomain,
        };
        let authority = MetadataAuthority::default();
        let reasons = |value: &GameIdentification| {
            health("org.junk.games", &authority, Some(value), false).reasons
        };
        let hashed = |status| GameIdentification {
            analyses: vec![GameProcessingResult::TrackHashes {
                tracks: vec![GameTrackDigest {
                    track_number: 1,
                    source_file_id: collector_core::PackageFileId::new(),
                    source_byte_offset: 0,
                    bytes: collector_core::ByteLength(2352),
                    synthetic_pregap_frames: 0,
                    synthetic_postgap_frames: 0,
                    domain: NormalizedByteDomain {
                        name: "org.junk.game.cd.raw-2352-track".into(),
                        version: 1,
                    },
                    digests: vec![],
                }],
            }],
            ..identification(status)
        };
        let with_catalog = |status, catalog| GameIdentification {
            catalogs: vec![GameCatalogIdentification {
                snapshot_id: collector_core::SnapshotId::new(),
                snapshot_digest: collector_core::Digest::sha256(b"catalog"),
                byte_domain: "org.junk.game.cd.raw-2352-track".into(),
                system: "Sony - PlayStation".into(),
                catalog,
            }],
            ..hashed(status)
        };
        // Hashed, but no catalog covers those bytes. Without a catalog the
        // status is never Recognized, so it must not read as unsupported.
        assert_eq!(
            reasons(&hashed(GameDetectionStatus::Unrecognized)),
            vec![collector_modules::games::NO_CATALOG]
        );
        assert_eq!(
            review_reason_level("org.junk.games", collector_modules::games::NO_CATALOG),
            ReviewLevel::Setup
        );
        // A catalog exists but nothing in it matched.
        assert_eq!(
            reasons(&with_catalog(
                GameDetectionStatus::Unrecognized,
                CatalogMatchResult::NoMatch
            )),
            vec![crate::review_reasons::NO_MATCH]
        );
        // Several complete catalog identities: a catalog choice, not a file choice.
        assert_eq!(
            reasons(&with_catalog(
                GameDetectionStatus::Ambiguous,
                CatalogMatchResult::AmbiguousCompleteMatches { candidates: vec![] }
            )),
            vec![collector_modules::games::CATALOG_AMBIGUITY]
        );
        assert!(
            game_identification_reasons(
                &with_catalog(GameDetectionStatus::Recognized, CatalogMatchResult::NoMatch),
                false
            )
            .is_empty()
        );
        // A file's format stopped the check before hashing.
        let unsupported = GameIdentification {
            inspections: vec![GameFormatInspection {
                file_id: collector_core::PackageFileId::new(),
                status: GameDetectionStatus::Malformed,
                reason: "truncated header".into(),
            }],
            ..identification(GameDetectionStatus::Malformed)
        };
        assert_eq!(
            reasons(&unsupported),
            vec![collector_modules::games::UNSUPPORTED_FORMAT]
        );
        // An unrecognized extra file (a readme) doesn't make the format unsupported.
        let with_readme = GameIdentification {
            inspections: vec![GameFormatInspection {
                file_id: collector_core::PackageFileId::new(),
                status: GameDetectionStatus::Unrecognized,
                reason: "no known header".into(),
            }],
            ..identification(GameDetectionStatus::Unrecognized)
        };
        assert_eq!(
            reasons(&with_readme),
            vec![collector_modules::games::NEEDS_MAIN_FILE]
        );
        // Several CUE sheets: nothing is hashed until one is chosen.
        assert_eq!(
            reasons(&identification(GameDetectionStatus::Ambiguous)),
            vec![collector_modules::games::NEEDS_MAIN_FILE]
        );
        assert_eq!(
            review_reason_level("org.junk.games", collector_modules::games::NEEDS_MAIN_FILE),
            ReviewLevel::Blocked
        );
    }

    #[test]
    fn an_accepted_reason_stays_quiet_until_the_evidence_changes() {
        let mut authority = MetadataAuthority::default();
        let before = health("org.junk.music", &authority, None, true);
        assert!(before.reasons.contains(&crate::review_reasons::NO_MATCH));
        apply_authority_change(
            &mut authority,
            &MetadataAuthorityChange::AcceptReview {
                reason: crate::review_reasons::NO_MATCH,
                state: before.state.clone(),
            },
            &[],
        )
        .unwrap();
        let accepted = health("org.junk.music", &authority, None, true);
        assert!(!accepted.reasons.contains(&crate::review_reasons::NO_MATCH));
        assert_eq!(accepted.accepted, vec![crate::review_reasons::NO_MATCH]);
        // A name typed by hand answers "no match found" for good.
        let mut renamed = MetadataAuthority::default();
        renamed.field_overrides.push(MetadataFieldOverride {
            field: MetadataField::Title,
            value: "Typed name".into(),
            language: None,
        });
        assert!(
            !health("org.junk.music", &renamed, None, true)
                .reasons
                .contains(&crate::review_reasons::NO_MATCH)
        );
        // A new lookup outcome changes the evidence, so the acceptance no
        // longer applies; a later no-match brings the reason back.
        let changed = health("org.junk.music", &authority, None, false);
        assert_ne!(changed.state, before.state);
        let mut stale = authority.clone();
        stale.accepted_reviews[0].state = changed.state.clone();
        let returned = health("org.junk.music", &stale, None, true);
        assert!(returned.reasons.contains(&crate::review_reasons::NO_MATCH));
    }

    #[test]
    fn failures_and_setup_gaps_cannot_be_accepted() {
        for (module, reason) in [
            ("org.junk.music", crate::review_reasons::LOOKUP_FAILED),
            ("org.junk.music", crate::review_reasons::IMPORT_FAILED),
            ("org.junk.music", crate::review_reasons::DISCS_NEED_NUMBERS),
            ("org.junk.music", crate::review_reasons::GROUPING_PROPOSAL),
            ("org.junk.games", collector_modules::games::NEEDS_MAIN_FILE),
            ("org.junk.games", collector_modules::games::NO_CATALOG),
        ] {
            assert!(
                !collector_modules::review::acceptable(module, reason),
                "{reason:?}"
            );
        }
        assert!(collector_modules::review::acceptable(
            "org.junk.music",
            collector_modules::music::NO_AUDIO
        ));
    }
}
