use std::collections::BTreeMap;

use collector_core::{
    AssetId, Digest, Error, LanguageTag, MatchStrength, MetadataCandidateIdentity,
    MetadataCandidateObservation, MetadataText, RawJson, Result,
};
use serde::{Deserialize, Serialize};

pub const MUSICBRAINZ_PROVIDER_ID: &str = "org.junk.providers.musicbrainz";
/// Names read from the files' own embedded tags (or, failing those, the
/// folder name). They are defaults the files carry, not a match from an
/// outside source.
pub const FILE_TAGS_PROVIDER_ID: &str = "org.junk.music.file-tags";
pub const MUSICBRAINZ_ACQUIRE_OPERATION: &str = "org.junk.providers.musicbrainz.acquire";
pub const COVER_ART_ARCHIVE_PROVIDER_ID: &str = "org.junk.providers.cover-art-archive";
pub const COVER_ART_ARCHIVE_ACQUIRE_OPERATION: &str =
    "org.junk.providers.cover-art-archive.acquire";
/// 3 adds track lengths to the normalized releases; 4 adds each medium's
/// format (such as "CD" or "Digital Media"); 5 adds release dates, labels,
/// external URLs, album/track credits and an explicit `details_fetched` marker;
/// 6 merges redundant credits sharing `(role, person)` on the same scope and
/// omits unused `sort_name` values.
/// Snapshots saved under an older version keep reading the way they were saved,
/// so the releases they describe (and the candidate versions worked out from
/// them) never change.
pub const MUSICBRAINZ_SNAPSHOT_SCHEMA_VERSION: u32 = 6;
pub const COVER_ART_ARCHIVE_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
pub const MUSICBRAINZ_PROVIDER_PRIORITY: u16 = 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MusicBrainzQuery {
    ReleaseGroupReleases {
        release_group_id: String,
        offset: u32,
        #[serde(default)]
        refresh: bool,
    },
    RecordingReleases {
        recording_id: String,
        offset: u32,
        #[serde(default)]
        refresh: bool,
    },
    ReleaseId {
        release_id: String,
        #[serde(default)]
        refresh: bool,
    },
    DiscId {
        disc_id: String,
        #[serde(default)]
        refresh: bool,
    },
    Search {
        query: String,
        #[serde(default)]
        refresh: bool,
    },
}

impl MusicBrainzQuery {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::RecordingReleases {
                recording_id,
                offset,
                ..
            } => {
                validate_mbid(recording_id)?;
                if *offset > 10000 {
                    return Err(Error::Invalid("browse offset exceeds bound".into()));
                }
                Ok(())
            }
            Self::ReleaseGroupReleases {
                release_group_id,
                offset,
                ..
            } => {
                validate_mbid(release_group_id)?;
                if *offset > 10000 {
                    return Err(Error::Invalid("browse offset exceeds bound".into()));
                }
                Ok(())
            }
            Self::ReleaseId { release_id, .. } => validate_mbid(release_id),
            Self::DiscId { disc_id, .. } => {
                if disc_id.is_empty()
                    || disc_id.len() > 255
                    || !disc_id.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                    })
                {
                    return Err(Error::Invalid("invalid MusicBrainz disc identifier".into()));
                }
                Ok(())
            }
            Self::Search { query, .. } => {
                if query.trim().is_empty()
                    || query.len() > 255
                    || query.chars().any(char::is_control)
                {
                    return Err(Error::Invalid("invalid MusicBrainz search".into()));
                }
                Ok(())
            }
        }
    }

    pub fn refresh(&self) -> bool {
        match self {
            Self::ReleaseGroupReleases { refresh, .. }
            | Self::RecordingReleases { refresh, .. }
            | Self::ReleaseId { refresh, .. }
            | Self::DiscId { refresh, .. }
            | Self::Search { refresh, .. } => *refresh,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataProviderOutcome {
    Candidates,
    NoMatch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicBrainzSnapshotObservation {
    pub http_status: u16,
    pub schema_version: u32,
    pub query: MusicBrainzQuery,
    pub outcome: MetadataProviderOutcome,
    pub release_count: u16,
}

impl MusicBrainzSnapshotObservation {
    pub fn validate(&self) -> Result<()> {
        self.query.validate()?;
        if !matches!(self.http_status, 200 | 404)
            || (self.http_status == 404 && self.outcome != MetadataProviderOutcome::NoMatch)
            || !matches!(self.schema_version, 1..=6)
            || (matches!(self.outcome, MetadataProviderOutcome::Candidates)
                != (self.release_count > 0))
            || self.release_count > 128
        {
            return Err(Error::Invalid(
                "invalid MusicBrainz snapshot observation".into(),
            ));
        }
        Ok(())
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CreditRole {
    Producer,
    Composer,
    Lyricist,
    Writer,
    Arranger,
    Mixer,
    Mastering,
    Engineer,
    Remixer,
    Performer,
    Other,
}

impl CreditRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Producer => "Producer",
            Self::Composer => "Composer",
            Self::Lyricist => "Lyricist",
            Self::Writer => "Writer",
            Self::Arranger => "Arranger",
            Self::Mixer => "Mixer",
            Self::Mastering => "Mastering",
            Self::Engineer => "Engineer",
            Self::Remixer => "Remixer",
            Self::Performer => "Performer",
            Self::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicCredit {
    pub role: CreditRole,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicReleaseLabel {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicExternalLink {
    pub kind: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicBrainzRelationScope {
    Release,
    Recording,
    Work,
}

/// Map a MusicBrainz artist relationship into a provider-neutral `MusicCredit`.
/// Matches by relationship `type_id` UUID (per scope) and checks `direction == "backward"`,
/// falling back to canonical MusicBrainz relationship names for sub-types.
pub fn map_musicbrainz_artist_relation(
    scope: MusicBrainzRelationScope,
    rel: &junk_libs_music::ArtistRelation,
) -> Option<MusicCredit> {
    if rel.direction != "backward" {
        return None;
    }
    let role = match (scope, rel.type_id.as_str()) {
        // Release-artist UUIDs
        (MusicBrainzRelationScope::Release, "8bf377ba-8d71-4ecc-97f2-7bb2d8a2a75f")
        // Recording-artist UUIDs
        | (MusicBrainzRelationScope::Recording, "5c0ceac3-feb4-41f0-868d-dc06f6e27fc0") => {
            CreditRole::Producer
        }
        // Work-artist UUIDs
        (MusicBrainzRelationScope::Work, "d59d99ea-23d4-4a80-b066-edca32ee158f") => {
            CreditRole::Composer
        }
        (MusicBrainzRelationScope::Work, "3e48faba-ec01-47fd-8e89-30e81161661c") => {
            CreditRole::Lyricist
        }
        (MusicBrainzRelationScope::Work, "a255bca1-b157-4518-9108-7b147dc3fc68") => {
            CreditRole::Writer
        }
        (MusicBrainzRelationScope::Work, "4820daa1-98d6-4f8b-aa4b-6895c5b79b27")
        | (MusicBrainzRelationScope::Release, "34d5334e-a4c8-4b65-a5f8-bbcc9c81d13d")
        | (MusicBrainzRelationScope::Recording, "22661fb8-cdb7-4f67-8385-b2a8be6c9f0d") => {
            CreditRole::Arranger
        }
        (MusicBrainzRelationScope::Release, "3e3102e1-1896-4f50-b5b2-dd9824e46efe")
        | (MusicBrainzRelationScope::Recording, "3e3102e1-1896-4f50-b5b2-dd9824e46efe")
        | (MusicBrainzRelationScope::Recording, "28338ee6-d578-485a-bb53-616d7c920d82") => {
            CreditRole::Mixer
        }
        (MusicBrainzRelationScope::Release, "6f9c8c32-3aae-4dad-b023-56389361cf6b")
        | (MusicBrainzRelationScope::Recording, "89202803-5440-445b-a6a8-83768c083148") => {
            CreditRole::Mastering
        }
        (MusicBrainzRelationScope::Release, "87e922ba-872e-418a-9f41-0a63aa3c30cc")
        | (MusicBrainzRelationScope::Recording, "5dcc52af-7c64-4051-a431-76484b1a367e")
        | (MusicBrainzRelationScope::Recording, "a01ee869-80a8-45ef-9447-c59e91aa7926") => {
            CreditRole::Engineer
        }
        (MusicBrainzRelationScope::Release, "9354f439-8498-4c03-9902-9a3f71225f84")
        | (MusicBrainzRelationScope::Recording, "7950be4d-13a3-48e7-906b-5af562e39544") => {
            CreditRole::Remixer
        }
        (MusicBrainzRelationScope::Release, "67555849-61e5-455b-96e3-29733f0115f5")
        | (MusicBrainzRelationScope::Release, "eb10f8a0-0f4c-4dce-aa47-87bcb2bc42f3")
        | (MusicBrainzRelationScope::Release, "888a2320-52e4-4fe8-a8a0-7a4c8dfde167")
        | (MusicBrainzRelationScope::Recording, "59054b12-01ac-43ee-a618-285fd397e461")
        | (MusicBrainzRelationScope::Recording, "0fdbe3c6-7700-4a31-ae54-b53f06ae1cfa")
        | (MusicBrainzRelationScope::Recording, "628a9658-f54c-4142-b0c0-95f031b544da") => {
            CreditRole::Performer
        }
        _ => match rel.relation_type.to_ascii_lowercase().as_str() {
            "producer" => CreditRole::Producer,
            "composer" => CreditRole::Composer,
            "lyricist" => CreditRole::Lyricist,
            "writer" => CreditRole::Writer,
            "arranger" | "instrument arranger" | "vocal arranger" | "orchestrator" => {
                CreditRole::Arranger
            }
            "mix" | "mix-dj" => CreditRole::Mixer,
            "mastering" => CreditRole::Mastering,
            "engineer" | "recording" | "sound" | "audio" | "balance" => CreditRole::Engineer,
            "remixer" => CreditRole::Remixer,
            "instrument" | "vocal" | "performer" => CreditRole::Performer,
            _ => return None,
        },
    };
    let name = rel
        .credited_as
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&rel.artist_name)
        .trim()
        .to_owned();
    if name.is_empty() {
        return None;
    }
    let detail_parts: Vec<&str> = rel
        .attributes
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let detail = if detail_parts.is_empty() {
        None
    } else {
        Some(detail_parts.join(", "))
    };
    Some(MusicCredit {
        role,
        name,
        sort_name: rel
            .artist_sort_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        entity_id: (!rel.artist_id.trim().is_empty())
            .then(|| format!("musicbrainz:{}", rel.artist_id)),
        detail,
    })
}

fn split_detail_parts(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth_bracket = 0u32;
    let mut depth_paren = 0u32;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '[' => depth_bracket = depth_bracket.saturating_add(1),
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            '(' => depth_paren = depth_paren.saturating_add(1),
            ')' => depth_paren = depth_paren.saturating_sub(1),
            ',' if depth_bracket == 0 && depth_paren == 0 => {
                let piece = input[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Merge redundant credits sharing `(role, person)` on the same scope
/// (release or track) into a single `MusicCredit` with combined, deduplicated
/// `detail` entries. Preserves first-seen order.
pub fn merge_music_credits(credits: &mut Vec<MusicCredit>) {
    let mut merged: Vec<MusicCredit> = Vec::with_capacity(credits.len());
    let mut index_by_key: BTreeMap<(CreditRole, String), usize> = BTreeMap::new();
    for credit in credits.drain(..) {
        let person_key = credit
            .entity_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| credit.name.trim().to_ascii_lowercase());
        let key = (credit.role, person_key);
        if let Some(&idx) = index_by_key.get(&key) {
            let existing = &mut merged[idx];
            if existing.entity_id.is_none() && credit.entity_id.is_some() {
                existing.entity_id = credit.entity_id;
            }
            if let Some(new_detail) = credit.detail {
                let mut parts: Vec<String> = existing
                    .detail
                    .as_deref()
                    .map(|d| {
                        split_detail_parts(d)
                            .into_iter()
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                for part in split_detail_parts(&new_detail) {
                    if !parts.iter().any(|p| p.eq_ignore_ascii_case(part)) {
                        parts.push(part.to_owned());
                    }
                }
                existing.detail = (!parts.is_empty()).then(|| parts.join(", "));
            }
        } else {
            let idx = merged.len();
            index_by_key.insert(key, idx);
            merged.push(credit);
        }
    }
    *credits = merged;
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicBrainzReleaseObservation {
    pub release_id: String,
    pub title: String,
    pub disambiguation: Option<String>,
    pub language: Option<String>,
    pub script: Option<String>,
    pub artist_credit: Option<String>,
    pub artist_ids: Vec<String>,
    pub release_group_id: Option<String>,
    pub disc_ids: Vec<String>,
    /// True only when fetched with the full release-ID `inc=` list (labels,
    /// relationships, URLs). Never set for disc-ID or search snapshots so we
    /// never claim "no credits" when relationships were not requested.
    #[serde(default, skip_serializing_if = "is_false")]
    pub details_fetched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barcode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_group_primary_type: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub release_group_secondary_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<MusicReleaseLabel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MusicCredit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_urls: Vec<MusicExternalLink>,
    #[serde(default)]
    pub media: Vec<MusicBrainzMediumObservation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MusicBrainzReleaseKind {
    PhysicalCd,
    DigitalOnly,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicBrainzMediumObservation {
    pub position: u16,
    /// The medium's format as MusicBrainz lists it (e.g. "CD", "Digital Media"),
    /// from snapshot schema 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub disc_ids: Vec<String>,
    pub tracks: Vec<MusicBrainzTrackObservation>,
}

/// Classify a release's MusicBrainz medium formats into physical CD,
/// digital-only, other physical/mixed format, or unknown (`None`).
pub fn classify_musicbrainz_formats<'a>(
    formats: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<MusicBrainzReleaseKind> {
    let mut saw_any = false;
    let mut saw_unknown = false;
    let mut saw_digital = false;
    let mut saw_cd = false;
    let mut saw_other = false;
    for format in formats {
        saw_any = true;
        let Some(trimmed) = format.map(str::trim).filter(|s| !s.is_empty()) else {
            saw_unknown = true;
            continue;
        };
        if trimmed.eq_ignore_ascii_case("digital media") {
            saw_digital = true;
        } else if is_musicbrainz_cd_format(trimmed) {
            saw_cd = true;
        } else {
            saw_other = true;
        }
    }
    if !saw_any || (!saw_digital && !saw_cd && !saw_other) {
        return None;
    }
    if saw_digital && !saw_cd && !saw_other && !saw_unknown {
        return Some(MusicBrainzReleaseKind::DigitalOnly);
    }
    if saw_cd && !saw_digital {
        return Some(MusicBrainzReleaseKind::PhysicalCd);
    }
    Some(MusicBrainzReleaseKind::Other)
}

pub fn is_musicbrainz_cd_format(format: &str) -> bool {
    if format.eq_ignore_ascii_case("dualdisc") {
        return true;
    }
    let upper = format.to_ascii_uppercase();
    upper.contains("CD") && !upper.contains("VCD")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicBrainzTrackObservation {
    pub position: u16,
    pub title: String,
    /// The track's length as MusicBrainz lists it, from snapshot schema 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<u32>,
    /// Per-track artist credit when present, from snapshot schema 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_credit: Option<String>,
    /// Recording MBID when present, from snapshot schema 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_id: Option<String>,
    /// Track-level credits (recording and linked work relationships), from snapshot schema 5.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MusicCredit>,
}

pub(super) fn validate_credit(credit: &MusicCredit) -> Result<()> {
    validate_text(&credit.name, false)?;
    for value in credit
        .sort_name
        .iter()
        .chain(credit.entity_id.iter())
        .chain(credit.detail.iter())
    {
        validate_text(value, false)?;
    }
    Ok(())
}

impl MusicBrainzReleaseObservation {
    pub fn release_kind(&self) -> Option<MusicBrainzReleaseKind> {
        classify_musicbrainz_formats(self.media.iter().map(|m| m.format.as_deref()))
    }

    pub fn validate(&self) -> Result<()> {
        validate_mbid(&self.release_id)?;
        validate_text(&self.title, false)?;
        for value in self
            .disambiguation
            .iter()
            .chain(self.language.iter())
            .chain(self.script.iter())
            .chain(self.artist_credit.iter())
            .chain(self.release_group_id.iter())
            .chain(self.artist_ids.iter())
            .chain(self.disc_ids.iter())
            .chain(self.date.iter())
            .chain(self.first_release_date.iter())
            .chain(self.country.iter())
            .chain(self.barcode.iter())
            .chain(self.status.iter())
            .chain(self.release_group_primary_type.iter())
            .chain(self.release_group_secondary_types.iter())
        {
            validate_text(value, false)?;
        }
        for label in &self.labels {
            if !label.name.is_empty() {
                validate_text(&label.name, false)?;
            }
            if let Some(cat) = &label.catalog_number {
                validate_text(cat, false)?;
            }
            if let Some(id) = &label.label_id {
                validate_mbid(id)?;
            }
            if label.name.trim().is_empty() && label.catalog_number.is_none() {
                return Err(Error::Invalid("empty release label".into()));
            }
        }
        for credit in &self.credits {
            validate_credit(credit)?;
        }
        for link in &self.external_urls {
            validate_text(&link.kind, false)?;
            validate_text(&link.url, false)?;
        }
        let mut positions = std::collections::BTreeSet::new();
        for medium in &self.media {
            if medium.position == 0 || !positions.insert(medium.position) {
                return Err(Error::Invalid("invalid MusicBrainz medium".into()));
            }
            if let Some(format) = &medium.format {
                validate_text(format, false)?;
            }
            let mut track_positions = std::collections::BTreeSet::new();
            for track in &medium.tracks {
                if track.position == 0 || !track_positions.insert(track.position) {
                    return Err(Error::Invalid("invalid MusicBrainz track position".into()));
                }
                validate_text(&track.title, false)?;
                if let Some(artist) = &track.artist_credit {
                    validate_text(artist, false)?;
                }
                if let Some(rec_id) = &track.recording_id {
                    validate_mbid(rec_id)?;
                }
                for credit in &track.credits {
                    validate_credit(credit)?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case", deny_unknown_fields)]
pub enum CoverArtArchiveQuery {
    Listing {
        release_id: String,
    },
    Image {
        release_id: String,
        image_id: String,
    },
}

impl CoverArtArchiveQuery {
    pub fn validate(&self) -> Result<()> {
        let (release_id, image_id) = match self {
            Self::Listing { release_id } => (release_id, None),
            Self::Image {
                release_id,
                image_id,
            } => (release_id, Some(image_id)),
        };
        validate_mbid(release_id)?;
        if image_id.is_some_and(|value| {
            value.is_empty() || value.len() > 32 || !value.bytes().all(|byte| byte.is_ascii_digit())
        }) {
            return Err(Error::Invalid("invalid Cover Art Archive image id".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverArtArchiveSnapshotObservation {
    pub http_status: u16,
    pub schema_version: u32,
    pub query: CoverArtArchiveQuery,
    pub outcome: MetadataProviderOutcome,
    pub image_count: u16,
    pub media_type: Option<String>,
}

impl CoverArtArchiveSnapshotObservation {
    pub fn validate(&self) -> Result<()> {
        self.query.validate()?;
        let listing = matches!(self.query, CoverArtArchiveQuery::Listing { .. });
        if !matches!(self.http_status, 200 | 404)
            || (self.http_status == 404 && self.outcome != MetadataProviderOutcome::NoMatch)
            || (listing && self.media_type.is_some())
            || (!listing
                && self.http_status == 200
                && !matches!(
                    self.media_type.as_deref(),
                    Some("image/png" | "image/jpeg" | "image/webp")
                ))
            || self.schema_version != COVER_ART_ARCHIVE_SNAPSHOT_SCHEMA_VERSION
            || (listing
                && (matches!(self.outcome, MetadataProviderOutcome::Candidates)
                    != (self.image_count > 0)))
            || (!listing && self.image_count != 0)
            || self
                .media_type
                .as_ref()
                .is_some_and(|value| value.len() > 255 || value.chars().any(char::is_control))
        {
            return Err(Error::Invalid(
                "invalid Cover Art Archive snapshot observation".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverArtObservation {
    pub release_id: String,
    pub image_id: String,
    pub front: bool,
    pub back: bool,
    pub approved: bool,
    pub types: Vec<String>,
    pub comment: String,
    pub edit_id: Option<u64>,
}

impl CoverArtObservation {
    pub fn validate(&self) -> Result<()> {
        CoverArtArchiveQuery::Image {
            release_id: self.release_id.clone(),
            image_id: self.image_id.clone(),
        }
        .validate()?;
        validate_text(&self.comment, true)?;
        if self.types.len() > 32 {
            return Err(Error::Invalid("too many Cover Art Archive types".into()));
        }
        for value in &self.types {
            validate_text(value, false)?;
        }
        Ok(())
    }
}

/// Convert neutral provider observations into music-owned candidate semantics.
/// Search scores and array order never affect authority. The exact response digest
/// participates in the derived version so a raw response cannot silently mutate a
/// previously observed candidate identity.
pub fn musicbrainz_metadata_candidates(
    response_digest: &Digest,
    snapshot: &MusicBrainzSnapshotObservation,
    releases: &[RawJson],
    artwork_by_release: &BTreeMap<String, AssetId>,
) -> Result<Vec<MetadataCandidateObservation>> {
    response_digest.validate()?;
    snapshot.validate()?;
    if releases.len() != usize::from(snapshot.release_count) {
        return Err(Error::Invalid(
            "MusicBrainz entries disagree with snapshot observation".into(),
        ));
    }
    let (complete_identity, strength) = match &snapshot.query {
        MusicBrainzQuery::ReleaseId { .. } => (true, MatchStrength::Identifier),
        MusicBrainzQuery::DiscId { disc_id, .. } => {
            for raw in releases {
                let release: MusicBrainzReleaseObservation = raw.parse()?;
                if !release.disc_ids.iter().any(|value| value == disc_id) {
                    return Err(Error::Invalid(
                        "MusicBrainz disc response does not contain the queried disc".into(),
                    ));
                }
            }
            (true, MatchStrength::DiscLayout)
        }
        MusicBrainzQuery::Search { .. }
        | MusicBrainzQuery::RecordingReleases { .. }
        | MusicBrainzQuery::ReleaseGroupReleases { .. } => (false, MatchStrength::Name),
    };
    let requested_release = match &snapshot.query {
        MusicBrainzQuery::ReleaseId { release_id, .. } => Some(release_id),
        _ => None,
    };
    let mut candidates = Vec::with_capacity(releases.len());
    for raw in releases {
        let release: MusicBrainzReleaseObservation = raw.parse()?;
        release.validate()?;
        if requested_release.is_some_and(|expected| expected != &release.release_id) {
            return Err(Error::Invalid(
                "MusicBrainz release response is misdirected".into(),
            ));
        }
        if let MusicBrainzQuery::ReleaseGroupReleases {
            release_group_id, ..
        } = &snapshot.query
            && release.release_group_id.as_ref() != Some(release_group_id)
        {
            return Err(Error::Invalid(
                "MusicBrainz edition response is misdirected".into(),
            ));
        }
        // A candidate version describes this release, not unrelated response entries.
        let mut version_input =
            serde_json::to_vec(&raw.value()?).map_err(|error| Error::Invalid(error.to_string()))?;
        // Rank and artwork are part of the immutable candidate, even when the
        // upstream response bytes did not change (for example, adding CAA art).
        version_input.extend_from_slice(
            &serde_json::to_vec(&(
                complete_identity,
                strength,
                artwork_by_release.get(&release.release_id),
            ))
            .map_err(|error| Error::Invalid(error.to_string()))?,
        );
        let version = Digest::sha256(&version_input);
        let language = release.language.as_deref().and_then(|value| {
            LanguageTag::new(match value {
                "eng" => "en",
                "jpn" => "ja",
                other => other,
            })
            .ok()
        });
        candidates.push(MetadataCandidateObservation {
            identity: MetadataCandidateIdentity {
                provider: collector_core::ModuleId(MUSICBRAINZ_PROVIDER_ID.into()),
                provider_record_id: release.release_id.clone(),
                provider_record_version: Some(format!("sha256:{}", version.hex)),
            },
            title: MetadataText {
                value: release.title.clone(),
                language: language.clone(),
            },
            subtitle: release.artist_credit.as_ref().map(|value| MetadataText {
                value: value.clone(),
                language,
            }),
            artwork: artwork_by_release.get(&release.release_id).copied(),
            complete_identity,
            strength,
            provider_priority: MUSICBRAINZ_PROVIDER_PRIORITY,
            observation: raw.clone(),
        });
    }
    candidates.sort_by(|left, right| left.identity.cmp(&right.identity));
    Ok(candidates)
}

pub fn parse_musicbrainz_release_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if validate_mbid(&lowered).is_ok() {
        return Some(lowered);
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (host_port, rest) = without_scheme.split_once('/')?;
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let allowed_host = host == "musicbrainz.org" || host.ends_with(".musicbrainz.org");
    if !allowed_host {
        return None;
    }
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for window in segments.windows(2) {
        if window[0].eq_ignore_ascii_case("release") {
            let candidate = window[1].to_ascii_lowercase();
            if validate_mbid(&candidate).is_ok() {
                return Some(candidate);
            }
        }
    }
    None
}

fn validate_mbid(value: &str) -> Result<()> {
    let valid = value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    if valid {
        Ok(())
    } else {
        Err(Error::Invalid("invalid MusicBrainz identifier".into()))
    }
}

fn validate_text(value: &str, empty_allowed: bool) -> Result<()> {
    if (!empty_allowed && value.trim().is_empty())
        || value.len() > 4096
        || value.chars().any(char::is_control)
    {
        Err(Error::Invalid("invalid provider metadata text".into()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_musicbrainz_release_medium_formats() {
        assert_eq!(
            classify_musicbrainz_formats([Some("CD")]),
            Some(MusicBrainzReleaseKind::PhysicalCd)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("SHM-CD"), Some("Enhanced CD")]),
            Some(MusicBrainzReleaseKind::PhysicalCd)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("Hybrid SACD")]),
            Some(MusicBrainzReleaseKind::PhysicalCd)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("CD"), Some("DVD")]),
            Some(MusicBrainzReleaseKind::PhysicalCd)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("DualDisc")]),
            Some(MusicBrainzReleaseKind::PhysicalCd)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("Digital Media")]),
            Some(MusicBrainzReleaseKind::DigitalOnly)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("Digital Media"), Some("Digital Media")]),
            Some(MusicBrainzReleaseKind::DigitalOnly)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("12\" Vinyl")]),
            Some(MusicBrainzReleaseKind::Other)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("VCD")]),
            Some(MusicBrainzReleaseKind::Other)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("CD"), Some("Digital Media")]),
            Some(MusicBrainzReleaseKind::Other)
        );
        assert_eq!(
            classify_musicbrainz_formats([Some("Digital Media"), None]),
            Some(MusicBrainzReleaseKind::Other)
        );
        assert_eq!(classify_musicbrainz_formats([None]), None);
        assert_eq!(classify_musicbrainz_formats(std::iter::empty()), None);
    }

    #[test]
    fn maps_musicbrainz_artist_relations_by_scope_type_id_and_direction() {
        let producer = map_musicbrainz_artist_relation(
            MusicBrainzRelationScope::Recording,
            &junk_libs_music::ArtistRelation {
                type_id: "5c0ceac3-feb4-41f0-868d-dc06f6e27fc0".into(),
                relation_type: "producer".into(),
                direction: "backward".into(),
                artist_id: "00000000-0000-4000-8000-000000000040".into(),
                artist_name: "Tony Visconti".into(),
                artist_sort_name: Some("Visconti, Tony".into()),
                credited_as: Some("T. Visconti".into()),
                attributes: vec!["co".into()],
            },
        )
        .unwrap();
        assert_eq!(producer.role, CreditRole::Producer);
        assert_eq!(producer.name, "T. Visconti");
        assert_eq!(producer.detail.as_deref(), Some("co"));
        assert_eq!(
            producer.entity_id.as_deref(),
            Some("musicbrainz:00000000-0000-4000-8000-000000000040")
        );

        let composer = map_musicbrainz_artist_relation(
            MusicBrainzRelationScope::Work,
            &junk_libs_music::ArtistRelation {
                type_id: "d59d99ea-23d4-4a80-b066-edca32ee158f".into(),
                relation_type: "composer".into(),
                direction: "backward".into(),
                artist_id: "00000000-0000-4000-8000-000000000080".into(),
                artist_name: "Brian Eno".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(composer.role, CreditRole::Composer);
        assert_eq!(composer.name, "Brian Eno");

        // Forward direction is ignored.
        assert!(
            map_musicbrainz_artist_relation(
                MusicBrainzRelationScope::Release,
                &junk_libs_music::ArtistRelation {
                    type_id: "8bf377ba-8d71-4ecc-97f2-7bb2d8a2a75f".into(),
                    relation_type: "producer".into(),
                    direction: "forward".into(),
                    artist_id: "00000000-0000-4000-8000-000000000040".into(),
                    artist_name: "Tony Visconti".into(),
                    ..Default::default()
                },
            )
            .is_none()
        );
    }

    #[test]
    fn merges_duplicate_role_person_credits_and_combines_details() {
        let mut credits = vec![
            MusicCredit {
                role: CreditRole::Performer,
                name: "Motoki Ohmori".into(),
                sort_name: None,
                entity_id: Some("musicbrainz:artist-1".into()),
                detail: Some("vocals".into()),
            },
            MusicCredit {
                role: CreditRole::Performer,
                name: "Motoki Ohmori".into(),
                sort_name: None,
                entity_id: Some("musicbrainz:artist-1".into()),
                detail: Some("acoustic guitar, vocals".into()),
            },
            MusicCredit {
                role: CreditRole::Composer,
                name: "Motoki Ohmori".into(),
                sort_name: None,
                entity_id: Some("musicbrainz:artist-1".into()),
                detail: None,
            },
            MusicCredit {
                role: CreditRole::Performer,
                name: "Motoki Ohmori".into(),
                sort_name: None,
                entity_id: Some("musicbrainz:artist-1".into()),
                detail: Some("electric guitar".into()),
            },
        ];
        merge_music_credits(&mut credits);
        assert_eq!(credits.len(), 2);
        assert_eq!(credits[0].role, CreditRole::Performer);
        assert_eq!(
            credits[0].detail.as_deref(),
            Some("vocals, acoustic guitar, electric guitar")
        );
        assert_eq!(credits[1].role, CreditRole::Composer);
        assert_eq!(credits[1].detail, None);
    }
}
