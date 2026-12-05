//! Supplemental Discogs release types, URL/ID parsing, and role/track normalization.
//! Pure domain/parsing code with no HTTP or storage dependencies.
use super::metadata::{CreditRole, MusicCredit, MusicReleaseLabel, validate_credit};
use collector_core::{
    Digest, Error, MatchStrength, MetadataCandidateIdentity, MetadataCandidateObservation,
    MetadataText, ModuleId, RawJson, Result,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const DISCOGS_PROVIDER_ID: &str = "org.junk.providers.discogs";
pub const DISCOGS_ACQUIRE_OPERATION: &str = "org.junk.providers.discogs.acquire";
pub const DISCOGS_SNAPSHOT_SCHEMA_VERSION: u16 = 1;
pub const DISCOGS_PROVIDER_PRIORITY: u16 = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscogsQuery {
    ReleaseId {
        release_id: String,
        #[serde(default)]
        refresh: bool,
        /// True only when the curator explicitly pasted/linked a Discogs release URL or ID.
        #[serde(default)]
        explicit_link: bool,
    },
}

impl DiscogsQuery {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::ReleaseId { release_id, .. } => {
                if parse_discogs_release_id(release_id).as_deref() != Some(release_id.as_str()) {
                    return Err(Error::Invalid("invalid Discogs release id".into()));
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscogsTrackObservation {
    pub position: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MusicCredit>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscogsReleaseObservation {
    pub release_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_credit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<MusicReleaseLabel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<MusicCredit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<DiscogsTrackObservation>,
}

impl DiscogsReleaseObservation {
    pub fn validate(&self) -> Result<()> {
        if parse_discogs_release_id(&self.release_id).as_deref() != Some(self.release_id.as_str()) {
            return Err(Error::Invalid("invalid Discogs release id".into()));
        }
        validate_discogs_text(&self.title)?;
        for value in self
            .master_id
            .iter()
            .chain(self.artist_credit.iter())
            .chain(self.released.iter())
            .chain(self.country.iter())
        {
            validate_discogs_text(value)?;
        }
        if let Some(uri) = &self.uri {
            validate_http_url(uri)?;
        }
        for label in &self.labels {
            if !label.name.is_empty() {
                validate_discogs_text(&label.name)?;
            }
            if let Some(cat) = &label.catalog_number {
                validate_discogs_text(cat)?;
            }
        }
        for credit in &self.credits {
            validate_credit(credit)?;
        }
        for track in &self.tracks {
            if !track.position.is_empty() {
                validate_discogs_text(&track.position)?;
            }
            validate_discogs_text(&track.title)?;
            for credit in &track.credits {
                validate_credit(credit)?;
            }
        }
        Ok(())
    }
}

fn validate_http_url(value: &str) -> Result<()> {
    validate_discogs_text(value)?;
    if !value.starts_with("https://") && !value.starts_with("http://") {
        return Err(Error::Invalid("invalid Discogs URL scheme".into()));
    }
    Ok(())
}

fn validate_discogs_text(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(Error::Invalid("invalid Discogs text field".into()));
    }
    Ok(())
}

/// Parse a bare Discogs release ID (`"123456"`) or a Discogs release URL
/// (`https://www.discogs.com/release/123456-Artist-Title`,
/// `https://www.discogs.com/Artist-Title/release/123456`,
/// `https://api.discogs.com/releases/123456`).
/// Rejects master URLs and non-Discogs hosts.
pub fn parse_discogs_release_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_valid_discogs_digits(trimmed) {
        return Some(trimmed.to_owned());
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
    let allowed_host = host == "discogs.com" || host.ends_with(".discogs.com");
    if !allowed_host {
        return None;
    }
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for window in segments.windows(2) {
        if window[0].eq_ignore_ascii_case("release") || window[0].eq_ignore_ascii_case("releases") {
            let candidate = window[1].split('-').next().unwrap_or("");
            if is_valid_discogs_digits(candidate) {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

fn is_valid_discogs_digits(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 15
        && value.bytes().all(|b| b.is_ascii_digit())
        && !value.starts_with('0')
}

/// Strip Discogs numeric artist disambiguation suffixes such as `" (2)"` or `" (14)"`.
/// Leaves non-numeric parentheticals (`"Band (UK)"`) and 4-digit years (`"Live (1999)"`) intact.
pub fn strip_discogs_disambiguation(name: &str) -> String {
    let trimmed = name.trim();
    if let Some(without_close) = trimmed.strip_suffix(')')
        && let Some((prefix, digits)) = without_close.rsplit_once(" (")
        && !prefix.trim().is_empty()
        && !digits.is_empty()
        && digits.len() <= 3
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return prefix.trim_end().to_owned();
    }
    trimmed.to_owned()
}

/// Normalize Discogs release date strings such as `"1997-00-00"` -> `"1997"`,
/// `"1997-05-00"` -> `"1997-05"`, `"1997-05-12"` -> `"1997-05-12"`.
pub fn normalize_discogs_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('-').collect();
    let year = parts.first().copied()?.trim();
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) || year == "0000" {
        return None;
    }
    let month = parts
        .get(1)
        .map(|v| v.trim())
        .filter(|v| v.len() == 2 && v.bytes().all(|b| b.is_ascii_digit()) && *v != "00");
    let day = month.and_then(|_| {
        parts
            .get(2)
            .map(|v| v.trim())
            .filter(|v| v.len() == 2 && v.bytes().all(|b| b.is_ascii_digit()) && *v != "00")
    });
    Some(match (month, day) {
        (Some(m), Some(d)) => format!("{year}-{m}-{d}"),
        (Some(m), None) => format!("{year}-{m}"),
        _ => year.to_owned(),
    })
}

/// Map a Discogs `role` string (e.g. `"Producer"`, `"Mixed By"`, `"Lead Guitar"`)
/// into the provider-neutral `CreditRole` and optional detail string.
pub fn map_discogs_role(role: &str) -> (CreditRole, Option<String>) {
    let trimmed = role.trim();
    let lower = trimmed.to_ascii_lowercase();
    let mapped = if lower.contains("master") {
        CreditRole::Mastering
    } else if lower.contains("remix") {
        CreditRole::Remixer
    } else if lower.contains("mix") {
        CreditRole::Mixer
    } else if lower.contains("co-produc")
        || lower.contains("executive-produc")
        || lower.contains("executive produc")
        || lower.contains("produc")
    {
        CreditRole::Producer
    } else if lower.contains("lyrics") || lower.contains("lyricist") || lower.contains("words by") {
        CreditRole::Lyricist
    } else if lower.contains("compos") || lower.contains("music by") {
        CreditRole::Composer
    } else if lower.contains("written") || lower.contains("songwriter") || lower.contains("writer")
    {
        CreditRole::Writer
    } else if lower.contains("arrang") || lower.contains("orchestrat") {
        CreditRole::Arranger
    } else if lower.contains("record")
        || lower.contains("engineer")
        || lower.contains("technician")
        || lower.contains("program")
    {
        CreditRole::Engineer
    } else if lower.contains("conduct")
        || lower.contains("vocal")
        || lower.contains("voice")
        || lower.contains("singer")
        || lower.contains("chorus")
        || lower.contains("choir")
        || lower.contains("guitar")
        || lower.contains("bass")
        || lower.contains("drum")
        || lower.contains("percussion")
        || lower.contains("keyboard")
        || lower.contains("piano")
        || lower.contains("organ")
        || lower.contains("synth")
        || lower.contains("violin")
        || lower.contains("viola")
        || lower.contains("cello")
        || lower.contains("string")
        || lower.contains("sax")
        || lower.contains("trumpet")
        || lower.contains("horn")
        || lower.contains("flute")
        || lower.contains("clarinet")
        || lower.contains("harmonica")
        || lower.contains("harp")
        || lower.contains("accordion")
        || lower.contains("perform")
        || lower.contains("soloist")
        || lower.contains("featuring")
    {
        CreditRole::Performer
    } else {
        CreditRole::Other
    };
    let detail = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    };
    (mapped, detail)
}

/// Resolve a Discogs `extraartists[].tracks` specification (such as `"A1 to A3, B2"` or `"1-3, 5"`)
/// into 0-based indices into `track_positions`. Unknown tokens are skipped rather than guessed.
pub fn parse_discogs_track_positions(spec: &str, track_positions: &[String]) -> Vec<usize> {
    if spec.trim().is_empty() || track_positions.is_empty() {
        return Vec::new();
    }
    let find_pos = |token: &str| -> Option<usize> {
        let needle = token.trim();
        if needle.is_empty() {
            return None;
        }
        track_positions
            .iter()
            .position(|pos| pos.trim().eq_ignore_ascii_case(needle))
    };
    let mut indices = BTreeSet::new();
    for segment in spec.split([',', ';']) {
        let part = segment.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(idx) = find_pos(part) {
            indices.insert(idx);
            continue;
        }
        // Range with " to " (case-insensitive)
        if let Some((start, end)) = split_range_to(part)
            && let (Some(a), Some(b)) = (find_pos(start), find_pos(end))
            && a <= b
        {
            for i in a..=b {
                indices.insert(i);
            }
            continue;
        }
        // Range with "-" (only if the whole token wasn't itself a track position like "CD1-1")
        if let Some((start, end)) = part.split_once('-')
            && let (Some(a), Some(b)) = (find_pos(start), find_pos(end))
            && a <= b
        {
            for i in a..=b {
                indices.insert(i);
            }
        }
    }
    indices.into_iter().collect()
}

fn split_range_to(part: &str) -> Option<(&str, &str)> {
    let lower = part.to_ascii_lowercase();
    let idx = lower.find(" to ")?;
    Some((&part[..idx], &part[idx + 4..]))
}

/// Convert a validated `DiscogsReleaseObservation` into a supplemental
/// `MetadataCandidateObservation` (never primary: `complete_identity: false`,
/// `strength: MatchStrength::Name`, `provider_priority: DISCOGS_PROVIDER_PRIORITY`).
pub fn discogs_metadata_candidate(
    digest: &Digest,
    acquired_at_millis: i64,
    release: &DiscogsReleaseObservation,
) -> Result<MetadataCandidateObservation> {
    release.validate()?;
    let short_digest = digest.hex.get(..12).unwrap_or(&digest.hex);
    let stamp = u64::try_from(acquired_at_millis.max(0)).unwrap_or(0);
    let identity = MetadataCandidateIdentity {
        provider: ModuleId(DISCOGS_PROVIDER_ID.into()),
        provider_record_id: release.release_id.clone(),
        provider_record_version: Some(format!(
            "v{DISCOGS_SNAPSHOT_SCHEMA_VERSION}:{stamp:016}:{short_digest}"
        )),
    };
    Ok(MetadataCandidateObservation {
        identity,
        title: MetadataText {
            value: release.title.clone(),
            language: None,
        },
        subtitle: release.artist_credit.as_ref().map(|artist| MetadataText {
            value: artist.clone(),
            language: None,
        }),
        artwork: None,
        complete_identity: false,
        strength: MatchStrength::Name,
        provider_priority: DISCOGS_PROVIDER_PRIORITY,
        observation: RawJson::from_value(
            serde_json::to_value(release).map_err(|e| Error::Invalid(e.to_string()))?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discogs_release_ids_and_urls() {
        assert_eq!(
            parse_discogs_release_id("123456").as_deref(),
            Some("123456")
        );
        assert_eq!(
            parse_discogs_release_id("https://www.discogs.com/release/123456-Artist-Album")
                .as_deref(),
            Some("123456")
        );
        assert_eq!(
            parse_discogs_release_id("https://discogs.com/Artist-Album/release/987654?ev=item")
                .as_deref(),
            Some("987654")
        );
        assert_eq!(
            parse_discogs_release_id("https://api.discogs.com/releases/42").as_deref(),
            Some("42")
        );
        assert_eq!(
            parse_discogs_release_id("https://www.discogs.com/master/12345"),
            None
        );
        assert_eq!(
            parse_discogs_release_id("https://example.com/release/12345"),
            None
        );
        assert_eq!(parse_discogs_release_id("0"), None);
        assert_eq!(parse_discogs_release_id("abc"), None);
    }

    #[test]
    fn strips_discogs_disambiguation_safely() {
        assert_eq!(strip_discogs_disambiguation("John Smith (2)"), "John Smith");
        assert_eq!(
            strip_discogs_disambiguation("Aphex Twin (14)"),
            "Aphex Twin"
        );
        assert_eq!(strip_discogs_disambiguation("Band (UK)"), "Band (UK)");
        assert_eq!(strip_discogs_disambiguation("Live (1999)"), "Live (1999)");
        assert_eq!(strip_discogs_disambiguation("Sunn O)))"), "Sunn O)))");
    }

    #[test]
    fn normalizes_discogs_dates() {
        assert_eq!(
            normalize_discogs_date("1997-00-00").as_deref(),
            Some("1997")
        );
        assert_eq!(
            normalize_discogs_date("1997-05-00").as_deref(),
            Some("1997-05")
        );
        assert_eq!(
            normalize_discogs_date("1997-05-12").as_deref(),
            Some("1997-05-12")
        );
        assert_eq!(normalize_discogs_date("0000"), None);
        assert_eq!(normalize_discogs_date(""), None);
    }

    #[test]
    fn parses_discogs_track_ranges_without_guessing() {
        let positions: Vec<String> = ["A1", "A2", "A3", "B1", "B2"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_discogs_track_positions("A1 to A3, B2", &positions),
            vec![0, 1, 2, 4]
        );
        assert_eq!(
            parse_discogs_track_positions("A2-B1, Z9", &positions),
            vec![1, 2, 3]
        );
        let cd_positions: Vec<String> = ["CD1-1", "CD1-2", "CD2-1"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            parse_discogs_track_positions("CD1-1, CD2-1", &cd_positions),
            vec![0, 2]
        );
    }

    #[test]
    fn maps_discogs_roles_to_credit_roles() {
        assert_eq!(map_discogs_role("Producer").0, CreditRole::Producer);
        assert_eq!(map_discogs_role("Co-producer").0, CreditRole::Producer);
        assert_eq!(map_discogs_role("Written-By").0, CreditRole::Writer);
        assert_eq!(map_discogs_role("Composed By").0, CreditRole::Composer);
        assert_eq!(map_discogs_role("Lyrics By").0, CreditRole::Lyricist);
        assert_eq!(map_discogs_role("Mixed By").0, CreditRole::Mixer);
        assert_eq!(map_discogs_role("Mastered By").0, CreditRole::Mastering);
        assert_eq!(map_discogs_role("Remix").0, CreditRole::Remixer);
        assert_eq!(map_discogs_role("Recorded By").0, CreditRole::Engineer);
        assert_eq!(map_discogs_role("Artwork").0, CreditRole::Other);
        assert_eq!(map_discogs_role("Lead Guitar").0, CreditRole::Performer);
    }
}
