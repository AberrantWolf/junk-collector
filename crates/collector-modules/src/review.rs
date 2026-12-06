//! What each review reason means to a person: its level, a plain sentence and
//! the ways out that can actually work.
//!
//! Reasons and ways out are stable string codes. Shared code produces only the
//! shared reasons below; a collection type supplies its own reasons, and the
//! words for every reason it uses, through [`ReviewCatalog`] on its module, so
//! adding a type adds a module and edits no shared table.
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// A stable reason code, such as `"no_match"`. Serialised as the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewReason(&'static str);

impl ReviewReason {
    pub const fn new(code: &'static str) -> Self {
        Self(code)
    }
    /// The stable code, as it appears in JSON and in accepted reviews.
    pub fn key(self) -> &'static str {
        self.0
    }
    /// The known reason with this code, from the shared set or any built-in
    /// collection type.
    pub fn parse(code: &str) -> Option<Self> {
        SHARED_REASONS
            .iter()
            .copied()
            .chain(
                catalogs()
                    .iter()
                    .flat_map(|(_, catalog)| catalog.reasons().iter().copied()),
            )
            .find(|reason| reason.0 == code)
    }
}

impl Serialize for ReviewReason {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for ReviewReason {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::parse(&code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown review reason {code}")))
    }
}

impl utoipa::PartialSchema for ReviewReason {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        let mut codes = SHARED_REASONS
            .iter()
            .copied()
            .chain(
                catalogs()
                    .iter()
                    .flat_map(|(_, catalog)| catalog.reasons().iter().copied()),
            )
            .map(|reason| reason.0)
            .collect::<Vec<_>>();
        codes.sort_unstable();
        codes.dedup();
        utoipa::openapi::schema::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::String)
            .enum_values(Some(codes))
            .description(Some(
                "A stable reason code. Each collection type uses the shared codes it lists and its own.",
            ))
            .into()
    }
}
impl utoipa::ToSchema for ReviewReason {}

/// A stable code for one way out of a reason. The label says it in words;
/// the code tells a client which request performs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewAction(&'static str);

impl ReviewAction {
    pub const fn new(code: &'static str) -> Self {
        Self(code)
    }
    pub fn key(self) -> &'static str {
        self.0
    }
}

impl Serialize for ReviewAction {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for ReviewAction {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        SHARED_ACTIONS
            .iter()
            .copied()
            .chain(
                catalogs()
                    .iter()
                    .flat_map(|(_, catalog)| catalog.actions().iter().copied()),
            )
            .find(|action| action.0 == code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown review action {code}")))
    }
}

impl utoipa::PartialSchema for ReviewAction {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        let mut codes = SHARED_ACTIONS
            .iter()
            .copied()
            .chain(
                catalogs()
                    .iter()
                    .flat_map(|(_, catalog)| catalog.actions().iter().copied()),
            )
            .map(|action| action.0)
            .collect::<Vec<_>>();
        codes.sort_unstable();
        codes.dedup();
        utoipa::openapi::schema::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::String)
            .enum_values(Some(codes))
            .into()
    }
}
impl utoipa::ToSchema for ReviewAction {}

/// Reasons shared code produces. A type shows one only if it lists it.
pub mod reasons {
    use super::ReviewReason as R;
    pub const MISSING_NAME: R = R::new("missing_name");
    pub const MISSING_ARTWORK: R = R::new("missing_artwork");
    /// Several matches fit equally well (the code predates other types).
    pub const SEVERAL_MATCHES: R = R::new("album_ambiguity");
    /// The chosen match is missing details (the code predates other types).
    pub const INCOMPLETE_MATCH: R = R::new("incomplete_provider_information");
    pub const NO_MATCH: R = R::new("no_match");
    pub const LOOKUP_FAILED: R = R::new("lookup_failed");
    pub const MANUAL_CONFLICT: R = R::new("manual_conflict");
    pub const GROUPING_PROPOSAL: R = R::new("grouping_proposal");
    pub const PARTIAL_SAVED_FORMAT: R = R::new("partial_saved_format");
    pub const IMPORT_FAILED: R = R::new("import_failed");
    pub const IMPORT_WAITING: R = R::new("import_waiting");
    pub const UPLOAD_INTERRUPTED: R = R::new("upload_interrupted");
    pub const WORK_FAILED: R = R::new("work_failed");
    pub const INTEGRITY_MISMATCH: R = R::new("integrity_mismatch");
    pub const DISCS_NEED_NUMBERS: R = R::new("discs_need_numbers");
    pub const ALBUM_PLAYBACK: R = R::new("album_playback");
    /// CD imports of an album not yet placed on discs of its release.
    pub const CDS_NEED_PLACING: R = R::new("cds_need_placing");
    /// An import of the album whose tracks haven't been read.
    pub const TRACKS_NOT_READ: R = R::new("tracks_not_read");
}

pub const SHARED_REASONS: &[ReviewReason] = &[
    reasons::MISSING_NAME,
    reasons::MISSING_ARTWORK,
    reasons::SEVERAL_MATCHES,
    reasons::INCOMPLETE_MATCH,
    reasons::NO_MATCH,
    reasons::LOOKUP_FAILED,
    reasons::MANUAL_CONFLICT,
    reasons::GROUPING_PROPOSAL,
    reasons::PARTIAL_SAVED_FORMAT,
    reasons::IMPORT_FAILED,
    reasons::IMPORT_WAITING,
    reasons::UPLOAD_INTERRUPTED,
    reasons::WORK_FAILED,
    reasons::INTEGRITY_MISMATCH,
    reasons::DISCS_NEED_NUMBERS,
    reasons::ALBUM_PLAYBACK,
    reasons::CDS_NEED_PLACING,
    reasons::TRACKS_NOT_READ,
];

/// Ways out shared code knows how to perform.
pub mod actions {
    use super::ReviewAction as A;
    /// Pick one of the recorded matches.
    pub const CHOOSE_MATCH: A = A::new("choose_match");
    /// Search for a match by name.
    pub const SEARCH: A = A::new("search");
    /// Type a name by hand.
    pub const NAME_IT: A = A::new("name_it");
    /// Use the chosen match's name instead of the typed one.
    pub const USE_MATCH_NAME: A = A::new("use_match_name");
    /// Upload or pick a cover.
    pub const ADD_COVER: A = A::new("add_cover");
    /// Accept the reason as it is for the entry's current state.
    pub const ACCEPT_AS_IS: A = A::new("accept_as_is");
    /// Keep the entry with its files and nothing to play.
    pub const KEEP_FILES_ONLY: A = A::new("keep_files_only");
    /// Retry the failed work named by `job_id` or `import_id`.
    pub const RETRY: A = A::new("retry");
    /// Dismiss the failed metadata lookup named by `job_id`.
    pub const DISMISS_LOOKUP: A = A::new("dismiss_lookup");
    /// Delete the entry and its files for good.
    pub const DELETE: A = A::new("delete");
    /// Discard one stopped import of the entry, keeping the rest.
    pub const DISCARD_IMPORT: A = A::new("discard_import");
    /// Choose the same files again to finish an interrupted upload.
    pub const RESUME_UPLOAD: A = A::new("resume_upload");
    /// Record that the proposed entries are separate.
    pub const KEEP_SEPARATE: A = A::new("keep_separate");
    /// Group the proposed entries into one album.
    pub const GROUP_ALBUM: A = A::new("group_album");
    /// Give each import of the album its disc number (a form: see `discs`).
    pub const NUMBER_DISCS: A = A::new("number_discs");
    /// Choose which files play, and in what order.
    pub const EDIT_TRACKS: A = A::new("edit_tracks");
    /// Run the check again.
    pub const CHECK_AGAIN: A = A::new("check_again");
    /// Check the saved files against their recorded hashes again (the
    /// entry's integrity verification).
    pub const VERIFY_FILES: A = A::new("verify_files");
    /// Open the entry's extra formats.
    pub const EXTRA_FORMATS: A = A::new("extra_formats");
    /// Show the import named by `import_id`.
    pub const OPEN_IMPORT: A = A::new("open_import");
}

pub const SHARED_ACTIONS: &[ReviewAction] = &[
    actions::CHOOSE_MATCH,
    actions::SEARCH,
    actions::NAME_IT,
    actions::USE_MATCH_NAME,
    actions::ADD_COVER,
    actions::ACCEPT_AS_IS,
    actions::KEEP_FILES_ONLY,
    actions::RETRY,
    actions::DISMISS_LOOKUP,
    actions::DELETE,
    actions::DISCARD_IMPORT,
    actions::RESUME_UPLOAD,
    actions::KEEP_SEPARATE,
    actions::GROUP_ALBUM,
    actions::NUMBER_DISCS,
    actions::EDIT_TRACKS,
    actions::CHECK_AGAIN,
    actions::VERIFY_FILES,
    actions::EXTRA_FORMATS,
    actions::OPEN_IMPORT,
];

/// How urgent a review reason is. Review shows Blocked and Decision under
/// Needs you, Polish behind the nice-to-haves switch, and Setup as one
/// grouped notice.
#[derive(
    Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLevel {
    Blocked,
    Decision,
    Polish,
    Setup,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct ReviewWayOut {
    pub action: ReviewAction,
    pub label: String,
}

/// What a reason says for one collection type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonText {
    pub level: ReviewLevel,
    /// A few words for chips and filters.
    pub label: String,
    /// A sentence a person can act on.
    pub sentence: String,
    pub ways_out: Vec<ReviewWayOut>,
}

/// Facts a sentence or its ways out may use. Every field is optional; a
/// sentence without a fact reads correctly without it.
#[derive(Clone, Debug, Default)]
pub struct ReasonFacts<'a> {
    /// The import's folder name, for import reasons.
    pub import_name: Option<&'a str>,
    /// A short count of files by kind ("1 text file").
    pub files: Option<&'a str>,
    /// Systems a game waits for a catalog of.
    pub systems: Option<&'a str>,
    /// What stopped, in plain words ("Reading the files").
    pub work: Option<&'a str>,
    /// Why it stopped, in plain words (never raw error text).
    pub cause: Option<&'a str>,
    /// Whether retrying can change the outcome.
    pub retryable: bool,
    /// Whether the import's files are saved: `None` when not known yet.
    pub files_saved: Option<bool>,
    /// Whether the import is the entry's only one, so deleting the entry
    /// loses nothing else.
    pub only_import: bool,
}

/// What a collection type says about review: which reasons it uses, the
/// words for each, and which of its own ways out exist.
pub trait ReviewCatalog: Send + Sync {
    /// The reasons this type uses, shared and its own, in the order Review
    /// offers them.
    fn reasons(&self) -> &'static [ReviewReason];
    /// The type's own ways out (shared ones need not be listed).
    fn actions(&self) -> &'static [ReviewAction] {
        &[]
    }
    /// What a reason says in this type, or `None` for a reason it does not
    /// use. Shared reasons fall back to [`shared`] with the type's noun.
    fn describe(&self, reason: ReviewReason, facts: &ReasonFacts<'_>) -> Option<ReasonText>;
    /// When an entry's original files hold nothing this type can play or
    /// check: the reason and a short count of what the files are.
    fn missing_playable(&self, _names: &[&str]) -> Option<(ReviewReason, String)> {
        None
    }
    /// The plain name of a kind of background work this type runs.
    fn work_name(&self, _kind: &str) -> Option<&'static str> {
        None
    }
}

fn catalogs() -> &'static [(String, &'static dyn ReviewCatalog)] {
    static CATALOGS: OnceLock<Vec<(String, &'static dyn ReviewCatalog)>> = OnceLock::new();
    CATALOGS.get_or_init(|| {
        crate::Registry::builtins()
            .review_catalogs()
            .into_iter()
            .map(|(id, catalog)| (id.0, catalog))
            .collect()
    })
}

/// The review catalog of a built-in collection type.
pub fn catalog(module: &str) -> Option<&'static dyn ReviewCatalog> {
    catalogs()
        .iter()
        .find(|(id, _)| id == module)
        .map(|(_, catalog)| *catalog)
}

/// Reasons any type without its own catalog uses.
const FALLBACK_REASONS: &[ReviewReason] = &[
    reasons::IMPORT_FAILED,
    reasons::IMPORT_WAITING,
    reasons::UPLOAD_INTERRUPTED,
    reasons::INTEGRITY_MISMATCH,
    reasons::MISSING_NAME,
    reasons::MANUAL_CONFLICT,
    reasons::NO_MATCH,
    reasons::LOOKUP_FAILED,
    reasons::WORK_FAILED,
];

pub(crate) fn way(action: ReviewAction, label: &str) -> ReviewWayOut {
    ReviewWayOut {
        action,
        label: label.into(),
    }
}

pub(crate) fn text(
    level: ReviewLevel,
    label: &str,
    sentence: impl Into<String>,
    ways_out: Vec<ReviewWayOut>,
) -> ReasonText {
    ReasonText {
        level,
        label: label.into(),
        sentence: sentence.into(),
        ways_out,
    }
}

pub(crate) fn sentence_end(value: &str) -> String {
    let value = value.trim();
    if value.ends_with(['.', '!', '?']) {
        value.into()
    } else {
        format!("{value}.")
    }
}

/// Words for the shared reasons, with the type's noun ("album", "game").
pub fn shared(reason: ReviewReason, singular: &str, facts: &ReasonFacts<'_>) -> Option<ReasonText> {
    use ReviewLevel::*;
    use actions::*;
    let name = facts.import_name.unwrap_or("this folder");
    let saved = match facts.files_saved {
        Some(true) => " The files are saved.",
        Some(false) => " The files were not saved.",
        None => "",
    };
    Some(match reason {
        reasons::MISSING_NAME => text(
            Decision,
            "No name yet",
            // A name taken from a folder is shown but is no one's choice.
            format!("This {singular} has no name from a catalog or from you yet."),
            vec![way(SEARCH, "Look up a name"), way(NAME_IT, "Type a name")],
        ),
        reasons::MISSING_ARTWORK => text(
            Polish,
            "No cover",
            format!("This {singular} has no cover yet."),
            vec![
                way(ADD_COVER, "Add a cover"),
                way(ACCEPT_AS_IS, "None exists"),
            ],
        ),
        reasons::SEVERAL_MATCHES => text(
            Decision,
            "Several possible matches",
            format!("Several matches fit this {singular} equally well."),
            vec![
                way(CHOOSE_MATCH, "Choose"),
                way(ACCEPT_AS_IS, "Accept as is"),
            ],
        ),
        reasons::INCOMPLETE_MATCH => text(
            Polish,
            "Incomplete match",
            "The chosen match is missing some details.",
            vec![
                way(CHOOSE_MATCH, "Choose another match"),
                way(ACCEPT_AS_IS, "Accept as is"),
            ],
        ),
        reasons::NO_MATCH => text(
            Decision,
            "No match found",
            "No match was found.",
            vec![
                way(NAME_IT, "Type a name"),
                way(ACCEPT_AS_IS, "Accept as is"),
            ],
        ),
        reasons::MANUAL_CONFLICT => text(
            Decision,
            "Your name differs from the match",
            "The name you typed differs from the chosen match.",
            vec![
                way(USE_MATCH_NAME, "Use the match's name"),
                way(ACCEPT_AS_IS, "Keep my name"),
            ],
        ),
        reasons::LOOKUP_FAILED => text(
            Decision,
            "Lookup failed",
            match facts.cause {
                Some(cause) => format!("Looking up metadata failed: {}", sentence_end(cause)),
                None => "Looking up metadata failed.".into(),
            },
            if facts.retryable {
                vec![
                    way(RETRY, "Look up again"),
                    way(DISMISS_LOOKUP, "Dismiss lookup"),
                ]
            } else {
                vec![way(DISMISS_LOOKUP, "Dismiss lookup")]
            },
        ),
        reasons::IMPORT_FAILED => {
            let what = match (facts.work, facts.cause) {
                (Some(work), Some(cause)) => format!(
                    "The import of “{name}” stopped while {}: {}",
                    work.to_lowercase(),
                    sentence_end(cause)
                ),
                (Some(work), None) => {
                    format!(
                        "The import of “{name}” stopped while {}.",
                        work.to_lowercase()
                    )
                }
                (None, Some(cause)) => {
                    format!("The import of “{name}” stopped: {}", sentence_end(cause))
                }
                (None, None) => format!("The import of “{name}” stopped."),
            };
            let mut ways = Vec::new();
            if facts.retryable {
                ways.push(way(RETRY, "Retry"));
            }
            ways.push(way(OPEN_IMPORT, "Show the import"));
            if facts.only_import {
                ways.push(way(DELETE, "Delete"));
            } else {
                ways.push(way(DISCARD_IMPORT, "Discard this import"));
            }
            text(Decision, "Import stopped", format!("{what}{saved}"), ways)
        }
        reasons::IMPORT_WAITING => text(
            Decision,
            "Import waiting for a choice",
            format!("The import of “{name}” is waiting for a choice."),
            vec![way(OPEN_IMPORT, "Show the import")],
        ),
        reasons::UPLOAD_INTERRUPTED => text(
            Decision,
            "Upload interrupted",
            format!(
                "The upload of “{name}” stopped before all files arrived. Choose the same files again to finish it."
            ),
            vec![
                way(RESUME_UPLOAD, "Resume upload"),
                way(DISCARD_IMPORT, "Discard"),
            ],
        ),
        reasons::WORK_FAILED => text(
            Decision,
            "Something failed",
            match (facts.work, facts.cause) {
                (Some(work), Some(cause)) => format!("{work} failed: {}", sentence_end(cause)),
                (Some(work), None) => format!("{work} failed."),
                _ => format!("Some work on this {singular} failed."),
            },
            if facts.retryable {
                vec![way(RETRY, "Retry")]
            } else {
                vec![way(ACCEPT_AS_IS, "Accept as is")]
            },
        ),
        reasons::INTEGRITY_MISMATCH => text(
            Blocked,
            "Files changed on disk",
            "A saved file no longer matches what was imported, so it may be damaged.",
            vec![
                way(VERIFY_FILES, "Check again"),
                way(OPEN_IMPORT, "Show the files"),
            ],
        ),
        reasons::GROUPING_PROPOSAL => text(
            Decision,
            "Possibly the same as another entry",
            format!("This may be the same {singular} as another entry, or part of it."),
            vec![
                way(GROUP_ALBUM, "Group into one"),
                way(KEEP_SEPARATE, "These are separate"),
            ],
        ),
        reasons::PARTIAL_SAVED_FORMAT => text(
            Decision,
            "An extra format is only partly made",
            "An extra format covers only some tracks. The rest play from the original files.",
            vec![
                way(EXTRA_FORMATS, "Open extra formats"),
                way(ACCEPT_AS_IS, "Keep what was made"),
            ],
        ),
        reasons::DISCS_NEED_NUMBERS => text(
            Blocked,
            "Discs need numbers",
            // Missing and repeated numbers alike: Library shows the same
            // words, so they carry no count.
            format!(
                "This {singular} can't play as a whole yet: each of its imports needs a disc number."
            ),
            vec![way(NUMBER_DISCS, "Number the discs")],
        ),
        reasons::ALBUM_PLAYBACK => text(
            Blocked,
            "Can't play as a whole",
            match facts.cause {
                Some(cause) => format!(
                    "This {singular} can't play as a whole yet: {}",
                    sentence_end(cause)
                ),
                None => format!("This {singular} can't play as a whole yet."),
            },
            vec![way(EDIT_TRACKS, "Choose what plays")],
        ),
        reasons::CDS_NEED_PLACING => text(
            Blocked,
            "CDs not placed on discs",
            format!(
                "This {singular} can't play as a whole yet: choose which disc of the release each CD is."
            ),
            vec![
                way(CHOOSE_MATCH, "Choose the release"),
                way(EDIT_TRACKS, "Choose the discs"),
            ],
        ),
        reasons::TRACKS_NOT_READ => text(
            Blocked,
            "Tracks not read",
            // Library shows the same words, and doesn't know the import.
            format!(
                "This {singular} can't play as a whole yet: the tracks of one import haven't been read."
            ),
            if facts.retryable {
                vec![
                    way(RETRY, "Read the tracks"),
                    way(OPEN_IMPORT, "Show the import"),
                ]
            } else {
                vec![way(OPEN_IMPORT, "Show the import")]
            },
        ),
        _ => return None,
    })
}

/// The reasons a collection type uses, in the order Review offers them.
pub fn reasons_for(module: &str) -> &'static [ReviewReason] {
    catalog(module).map_or(FALLBACK_REASONS, |catalog| catalog.reasons())
}

/// What a reason says in a collection of this type, or `None` when the type
/// does not use it.
pub fn describe(module: &str, reason: ReviewReason, facts: &ReasonFacts<'_>) -> Option<ReasonText> {
    if !reasons_for(module).contains(&reason) {
        return None;
    }
    match catalog(module) {
        Some(catalog) => catalog.describe(reason, facts),
        None => shared(reason, "entry", facts),
    }
}

/// The level of a reason in a collection of this type. A reason the type
/// does not use counts as a decision, so it is never hidden.
pub fn level(module: &str, reason: ReviewReason) -> ReviewLevel {
    describe(module, reason, &ReasonFacts::default())
        .map_or(ReviewLevel::Decision, |text| text.level)
}

/// Whether a reason can be accepted as it is: true when one of its ways out
/// accepts it (plainly, or by keeping the files only).
pub fn acceptable(module: &str, reason: ReviewReason) -> bool {
    let facts = ReasonFacts {
        retryable: true,
        only_import: true,
        ..Default::default()
    };
    describe(module, reason, &facts).is_some_and(|text| {
        text.ways_out
            .iter()
            .any(|way| matches!(way.action, actions::ACCEPT_AS_IS | actions::KEEP_FILES_ONLY))
    })
}

/// When an entry's original files hold nothing a collection of this type can
/// play or check: the reason and a short count of what the files are.
pub fn missing_playable(module: &str, names: &[&str]) -> Option<(ReviewReason, String)> {
    catalog(module).and_then(|catalog| catalog.missing_playable(names))
}

/// The plain name of a kind of background work, from the type that runs it.
pub fn work_name(module: &str, kind: &str) -> Option<&'static str> {
    catalog(module).and_then(|catalog| catalog.work_name(kind))
}

/// A short count of files by kind, such as "1 text file" or "2 images and
/// 1 other file". Names only; nothing is read.
pub fn describe_files(names: &[&str]) -> String {
    describe_counts(names.iter().map(|name| {
        let (one, many) = file_kind(name);
        (one.to_string(), many.to_string())
    }))
}

fn file_kind(name: &str) -> (&'static str, &'static str) {
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "txt" | "nfo" | "md" | "log" | "sfv" | "md5" | "accurip" | "m3u" | "m3u8" | "cue" => {
            ("text file", "text files")
        }
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" => ("image", "images"),
        "pdf" => ("PDF", "PDFs"),
        _ => ("file", "files"),
    }
}

/// "2 M4A files and 1 OGG file" from (singular, plural) kinds, in first-seen
/// order.
pub fn describe_counts(kinds: impl IntoIterator<Item = (String, String)>) -> String {
    let mut counts: Vec<((String, String), usize)> = Vec::new();
    for kind in kinds {
        match counts.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => counts.push((kind, 1)),
        }
    }
    let several = counts.len() > 1;
    let mut parts = counts
        .into_iter()
        .map(|((one, many), count)| {
            let word = if count == 1 { one } else { many };
            let word = word.as_str();
            // "1 other file" once something more specific came first.
            if several && (word == "file" || word == "files") {
                format!("{count} other {word}")
            } else {
                format!("{count} {word}")
            }
        })
        .collect::<Vec<_>>();
    match parts.len() {
        0 => "no files".into(),
        1 => parts.remove(0),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("{} and {last}", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_never_offer_album_reasons() {
        for reason in [
            reasons::GROUPING_PROPOSAL,
            reasons::DISCS_NEED_NUMBERS,
            reasons::ALBUM_PLAYBACK,
            reasons::MISSING_ARTWORK,
        ] {
            assert!(describe("org.junk.games", reason, &ReasonFacts::default()).is_none());
            assert!(describe("org.junk.music", reason, &ReasonFacts::default()).is_some());
        }
    }

    #[test]
    fn every_listed_reason_has_words_and_a_way_out_and_retry_only_when_it_can_help() {
        for (module, _) in catalogs()
            .iter()
            .map(|(id, catalog)| (id.as_str(), catalog))
            .chain([("org.example.other", &catalogs()[0].1)])
        {
            for reason in reasons_for(module) {
                let fixed = describe(module, *reason, &ReasonFacts::default())
                    .unwrap_or_else(|| panic!("{module} lists {reason:?} without words"));
                assert!(!fixed.label.is_empty() && fixed.sentence.ends_with('.'));
                assert!(
                    !fixed.ways_out.is_empty(),
                    "{module} {reason:?} has no way out"
                );
                assert!(
                    fixed
                        .ways_out
                        .iter()
                        .all(|way| way.action != actions::RETRY),
                    "{module} {reason:?} offers Retry for a failure that can't change"
                );
                assert_eq!(ReviewReason::parse(reason.key()), Some(*reason));
            }
        }
    }

    #[test]
    fn a_stopped_import_offers_delete_only_when_it_is_the_entrys_only_import() {
        let ways = |only_import| {
            describe(
                "org.junk.music",
                reasons::IMPORT_FAILED,
                &ReasonFacts {
                    only_import,
                    ..Default::default()
                },
            )
            .unwrap()
            .ways_out
            .into_iter()
            .map(|way| way.action)
            .collect::<Vec<_>>()
        };
        assert!(ways(true).contains(&actions::DELETE));
        assert!(!ways(false).contains(&actions::DELETE));
        assert!(ways(false).contains(&actions::DISCARD_IMPORT));
    }

    #[test]
    fn file_counts_read_plainly() {
        assert_eq!(describe_files(&["readme.txt"]), "1 text file");
        assert_eq!(
            describe_files(&["a.jpg", "b.png", "c.bin"]),
            "2 images and 1 other file"
        );
        assert_eq!(describe_files(&["a.bin", "b.dat"]), "2 files");
    }
}
