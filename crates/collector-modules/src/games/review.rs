//! Review reasons for game collections, in the words a game owner uses.
use crate::review::{
    ReasonFacts, ReasonText, ReviewAction, ReviewCatalog, ReviewLevel::*, ReviewReason, actions::*,
    reasons, shared, text, way,
};

/// Several catalog entries match these files completely.
pub const CATALOG_AMBIGUITY: ReviewReason = ReviewReason::new("catalog_ambiguity");
/// Only a partial or CRC-only catalog match; never applied automatically.
pub const WEAK_CATALOG_MATCH: ReviewReason = ReviewReason::new("weak_catalog_match");
/// The format is recognised but not supported (or not recognised at all).
pub const UNSUPPORTED_FORMAT: ReviewReason = ReviewReason::new("unsupported_format");
/// Several CUE sheets: a main file must be chosen before analysis.
pub const NEEDS_MAIN_FILE: ReviewReason = ReviewReason::new("needs_main_file");
/// No game catalog is loaded for this system yet.
pub const NO_CATALOG: ReviewReason = ReviewReason::new("no_catalog");

/// Choose the main file of a disc image.
pub const CHOOSE_MAIN_FILE: ReviewAction = ReviewAction::new("choose_main_file");
/// Open the collection's game catalog settings.
pub const GAME_CATALOGS: ReviewAction = ReviewAction::new("game_catalogs");

const REASONS: &[ReviewReason] = &[
    reasons::INTEGRITY_MISMATCH,
    NEEDS_MAIN_FILE,
    reasons::IMPORT_FAILED,
    reasons::IMPORT_WAITING,
    reasons::UPLOAD_INTERRUPTED,
    reasons::MISSING_NAME,
    CATALOG_AMBIGUITY,
    reasons::SEVERAL_MATCHES,
    WEAK_CATALOG_MATCH,
    reasons::INCOMPLETE_MATCH,
    reasons::NO_MATCH,
    UNSUPPORTED_FORMAT,
    reasons::LOOKUP_FAILED,
    reasons::MANUAL_CONFLICT,
    reasons::WORK_FAILED,
    NO_CATALOG,
];

/// The game collection type's review words.
pub struct GameReview;

impl ReviewCatalog for GameReview {
    fn reasons(&self) -> &'static [ReviewReason] {
        REASONS
    }

    fn actions(&self) -> &'static [ReviewAction] {
        &[CHOOSE_MAIN_FILE, GAME_CATALOGS]
    }

    fn describe(&self, reason: ReviewReason, facts: &ReasonFacts<'_>) -> Option<ReasonText> {
        Some(match reason {
            CATALOG_AMBIGUITY => text(
                Decision,
                "Several catalog entries match",
                "Several catalog entries match these files completely.",
                vec![
                    way(CHOOSE_MATCH, "Choose"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            // A tentative match from ranking several catalog names.
            reasons::SEVERAL_MATCHES => text(
                Decision,
                "Several possible games",
                "Several games could be this one; none was chosen.",
                vec![
                    way(CHOOSE_MATCH, "Choose"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            WEAK_CATALOG_MATCH => text(
                Decision,
                "Only a partial catalog match",
                "Only part of these files matched a catalog entry, so it was not applied.",
                vec![
                    way(CHOOSE_MATCH, "Use this match"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            reasons::INCOMPLETE_MATCH => text(
                Decision,
                "Tentative match",
                "The chosen game is a tentative match.",
                vec![
                    way(CHOOSE_MATCH, "Choose another"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            reasons::NO_MATCH => text(
                Decision,
                "No catalog match",
                "No catalog entry matched these files.",
                vec![
                    way(NAME_IT, "Type a name"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            UNSUPPORTED_FORMAT => text(
                Decision,
                "Format not supported",
                "These files can't be checked against a catalog. The files are saved.",
                vec![
                    way(NAME_IT, "Type a name"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            NEEDS_MAIN_FILE => text(
                Blocked,
                "Choose the main file",
                "Several files could be the main one. Choose it so the files can be checked.",
                vec![way(CHOOSE_MAIN_FILE, "Choose the main file")],
            ),
            NO_CATALOG => text(
                Setup,
                "Waiting for a game catalog",
                match facts.systems {
                    Some(systems) => format!("Waiting for a game catalog for {systems}."),
                    None => {
                        "Waiting for a game catalog. The system could not be told from the files."
                            .into()
                    }
                },
                vec![way(GAME_CATALOGS, "Game catalogs")],
            ),
            other => return shared(other, "game", facts),
        })
    }

    fn work_name(&self, kind: &str) -> Option<&'static str> {
        Some(match kind {
            "game_identification" => "Checking against game catalogs",
            _ => return None,
        })
    }
}

/// Review reasons from the latest game identification of the entry's files.
///
/// The identification's overall status describes the catalog result: it is
/// Recognized only when exactly one complete catalog identity matched, and
/// Ambiguous either when several did or when the package has several CUE
/// sheets. So the reason depends first on whether any bytes were hashed.
pub fn identification_reasons(
    identification: &super::GameIdentification,
    user_picked: bool,
) -> Vec<ReviewReason> {
    use super::{CatalogMatchResult, GameDetectionStatus, GameProcessingResult};
    let hashed = identification.analyses.iter().any(|analysis| {
        matches!(
            analysis,
            GameProcessingResult::Hashes { .. } | GameProcessingResult::TrackHashes { .. }
        )
    });
    if !hashed {
        // Nothing was hashed: either a file's format stopped the check, or no
        // single main file (or CUE sheet) could be chosen automatically.
        let format_stopped = identification.inspections.iter().any(|inspection| {
            // Only these stop the check; an unrecognized extra file (a
            // readme, a save) leaves the package waiting for a main file.
            matches!(
                inspection.status,
                GameDetectionStatus::Malformed | GameDetectionStatus::Unsupported
            )
        });
        return if format_stopped && !matches!(identification.status, GameDetectionStatus::Ambiguous)
        {
            vec![UNSUPPORTED_FORMAT]
        } else {
            vec![NEEDS_MAIN_FILE]
        };
    }
    // Only a catalog for the files' own system can say they match nothing:
    // a Game Boy catalog says nothing about an NES file.
    let covering = identification
        .catalogs
        .iter()
        .filter(|catalog| {
            match (
                &identification.detected_system,
                super::standard_system(&catalog.system),
            ) {
                (Some(detected), Some(system)) => &system.id == detected,
                _ => true,
            }
        })
        .collect::<Vec<_>>();
    if covering.is_empty() {
        return vec![NO_CATALOG];
    }
    if user_picked {
        return vec![];
    }
    let partial = covering
        .iter()
        .any(|c| matches!(c.catalog, CatalogMatchResult::PartialIdentification { .. }))
        || identification
            .limitations
            .iter()
            .any(|l| l.starts_with("CRC32-only"));
    match identification.status {
        GameDetectionStatus::Recognized if partial => vec![WEAK_CATALOG_MATCH],
        GameDetectionStatus::Recognized => vec![],
        GameDetectionStatus::Ambiguous => vec![CATALOG_AMBIGUITY],
        _ if partial => vec![WEAK_CATALOG_MATCH],
        _ => vec![reasons::NO_MATCH],
    }
}
