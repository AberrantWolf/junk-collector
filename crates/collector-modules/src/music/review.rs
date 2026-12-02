//! Review reasons for music collections, in the words an album owner uses,
//! and the rules for numbering the discs of an album made of several imports.
use crate::review::{
    ReasonFacts, ReasonText, ReviewCatalog, ReviewLevel::*, ReviewReason, actions::*, reasons,
    sentence_end, shared, text, way,
};
use std::collections::{BTreeMap, BTreeSet};

/// The files hold nothing that sounds like audio.
pub const NO_AUDIO: ReviewReason = ReviewReason::new("no_audio");
/// The files are audio in a format the server can't play yet.
pub const UNSUPPORTED_AUDIO: ReviewReason = ReviewReason::new("unsupported_audio");
/// A CD image without the .cue or .toc that says where its tracks are.
pub const CD_IMAGE_WITHOUT_SHEET: ReviewReason = ReviewReason::new("cd_image_without_sheet");
/// A redumper CD rip contains unrecovered SCSI or C2 audio read errors.
pub const RIP_READ_ERRORS: ReviewReason = ReviewReason::new("rip_read_errors");
/// A CD import's disc ID or track layout doesn't fit the chosen release.
pub const DISC_MATCH_ISSUE: ReviewReason = ReviewReason::new("disc_match_issue");
/// A multi-disc release is missing one or more of its discs.
pub const MISSING_DISCS: ReviewReason = ReviewReason::new("missing_discs");
/// AccurateRip found that a rip differs from other people's copies, or
/// could not confirm it.
pub const AUDIO_CHECK_MISMATCH: ReviewReason = ReviewReason::new("audio_check_mismatch");

const REASONS: &[ReviewReason] = &[
    reasons::INTEGRITY_MISMATCH,
    RIP_READ_ERRORS,
    reasons::DISCS_NEED_NUMBERS,
    reasons::ALBUM_PLAYBACK,
    reasons::CDS_NEED_PLACING,
    reasons::TRACKS_NOT_READ,
    NO_AUDIO,
    UNSUPPORTED_AUDIO,
    CD_IMAGE_WITHOUT_SHEET,
    reasons::IMPORT_FAILED,
    reasons::IMPORT_WAITING,
    reasons::UPLOAD_INTERRUPTED,
    reasons::MISSING_NAME,
    reasons::SEVERAL_MATCHES,
    reasons::NO_MATCH,
    reasons::LOOKUP_FAILED,
    reasons::MANUAL_CONFLICT,
    reasons::GROUPING_PROPOSAL,
    DISC_MATCH_ISSUE,
    MISSING_DISCS,
    AUDIO_CHECK_MISMATCH,
    reasons::PARTIAL_SAVED_FORMAT,
    reasons::WORK_FAILED,
    reasons::MISSING_ARTWORK,
    reasons::INCOMPLETE_MATCH,
];

/// The music collection type's review words.
pub struct MusicReview;

impl ReviewCatalog for MusicReview {
    fn reasons(&self) -> &'static [ReviewReason] {
        REASONS
    }

    fn describe(&self, reason: ReviewReason, facts: &ReasonFacts<'_>) -> Option<ReasonText> {
        let files = |sentence: &str| match facts.files {
            Some(files) => format!("{sentence} ({files}). The files are saved."),
            None => format!("{sentence}. The files are saved."),
        };
        let keep = || {
            vec![
                way(KEEP_FILES_ONLY, "Keep as files only"),
                way(DELETE, "Delete"),
            ]
        };
        Some(match reason {
            reasons::SEVERAL_MATCHES => text(
                Decision,
                "Several possible releases",
                "Several releases match these tracks.",
                vec![
                    way(CHOOSE_MATCH, "Choose"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            reasons::INCOMPLETE_MATCH => text(
                Polish,
                "Incomplete online info",
                "The chosen release is missing some details online.",
                vec![
                    way(CHOOSE_MATCH, "Choose another release"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            reasons::NO_MATCH => text(
                Decision,
                "No match found",
                "No release matched these tracks.",
                vec![
                    way(SEARCH, "Search"),
                    way(NAME_IT, "Type a name"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            NO_AUDIO => text(
                Decision,
                "No audio",
                files("No audio found in this folder"),
                keep(),
            ),
            UNSUPPORTED_AUDIO => text(
                Decision,
                "Audio that can't play yet",
                files("These audio files can't be played yet"),
                keep(),
            ),
            CD_IMAGE_WITHOUT_SHEET => text(
                Decision,
                "CD image without its track sheet",
                files(
                    "This CD image has no .cue or .toc file saying where its tracks are, so it can't be read",
                ),
                keep(),
            ),
            RIP_READ_ERRORS => text(
                Blocked,
                "CD rip has unrecovered read errors",
                match facts.cause {
                    Some(cause) => sentence_end(cause),
                    None => {
                        "This CD dump has unrecovered SCSI or C2 read errors. Clean the disc and re-rip or refine."
                            .into()
                    }
                },
                vec![way(DELETE, "Delete"), way(ACCEPT_AS_IS, "Accept as is")],
            ),
            DISC_MATCH_ISSUE => text(
                Decision,
                "Disc doesn't fit the release",
                match facts.cause {
                    Some(cause) => sentence_end(cause),
                    None => "A disc doesn't fit the chosen release.".into(),
                },
                vec![
                    way(CHOOSE_MATCH, "Choose the release"),
                    way(EDIT_TRACKS, "Choose the disc"),
                ],
            ),
            MISSING_DISCS => text(
                Decision,
                "Not all discs included",
                match facts.cause {
                    Some(cause) => sentence_end(cause),
                    None => "Not all discs of the chosen release are included yet.".into(),
                },
                vec![way(ACCEPT_AS_IS, "Accept as is")],
            ),
            AUDIO_CHECK_MISMATCH => text(
                Decision,
                "Rip differs from other copies",
                match facts.cause {
                    Some(cause) => sentence_end(cause),
                    None => {
                        "AccurateRip found that this rip differs from other people's copies.".into()
                    }
                },
                vec![
                    way(CHECK_AGAIN, "Check again"),
                    way(ACCEPT_AS_IS, "Accept as is"),
                ],
            ),
            other => return shared(other, "album", facts),
        })
    }

    fn missing_playable(&self, names: &[&str]) -> Option<(ReviewReason, String)> {
        missing_audio(names)
    }

    fn work_name(&self, kind: &str) -> Option<&'static str> {
        Some(match kind {
            "accuraterip_check" => "The AccurateRip check",
            "music_preparation" | "music_preparation_batch" | "album_preparation" => {
                "Making an extra format"
            }
            "digital_album_matching" => "Finding matching releases",
            "metadata_resolution" => "Looking up the name and cover",
            _ => return None,
        })
    }
}

/// What the check step says about a folder with nothing to play, before it
/// is imported: the same fact Review states afterwards.
pub fn import_note(reason: ReviewReason, files: &str) -> String {
    let fact = match reason {
        UNSUPPORTED_AUDIO => "These audio files can't be played yet",
        CD_IMAGE_WITHOUT_SHEET => {
            "This CD image has no .cue or .toc file saying where its tracks are, so it can't be read"
        }
        _ => "No audio found in this folder",
    };
    format!("{fact} ({files}). The files can still be saved.")
}

/// Audio formats the server can read and play.
fn playable_audio(lower: &str) -> bool {
    [".flac", ".mp3", ".wav"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Files that are clearly audio, playable or not. Separate from
/// `files::is_audio_name`, which names what the server can analyse.
pub fn looks_like_audio(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.')?.1;
    Some(match extension {
        "flac" => "FLAC",
        "mp3" => "MP3",
        "wav" => "WAV",
        "m4a" => "M4A",
        "aac" => "AAC",
        "alac" => "ALAC",
        "ogg" | "oga" => "OGG",
        "opus" => "Opus",
        "aif" | "aiff" | "aifc" => "AIFF",
        "ape" => "APE",
        "wv" => "WavPack",
        "wma" => "WMA",
        "dsf" | "dff" => "DSD",
        "mka" => "MKA",
        "mpc" => "Musepack",
        "tta" => "TTA",
        _ => return None,
    })
}

/// Whether a set of file names holds anything a music collection can play
/// or analyse. `Some` carries the reason and a short count of what the
/// files are; `None` means there is something to play, or no files.
pub fn missing_audio(names: &[&str]) -> Option<(ReviewReason, String)> {
    if names.is_empty() {
        return None;
    }
    let lower = names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect::<Vec<_>>();
    if lower.iter().any(|name| playable_audio(name)) {
        return None;
    }
    let images = lower
        .iter()
        .filter(|name| {
            [".bin", ".img", ".scram"]
                .iter()
                .any(|ext| name.ends_with(ext))
        })
        .count();
    // A track sheet tells where the tracks of an image or audio file are; a
    // sheet with neither has nothing to play.
    let sheet = lower
        .iter()
        .any(|name| name.ends_with(".cue") || name.ends_with(".toc"));
    if sheet && (images > 0 || names.iter().any(|name| looks_like_audio(name).is_some())) {
        return None;
    }
    if images > 0 {
        return Some((
            CD_IMAGE_WITHOUT_SHEET,
            crate::review::describe_counts(lower.iter().filter_map(|name| {
                [".bin", ".img", ".scram"]
                    .iter()
                    .find(|ext| name.ends_with(*ext))
                    .map(|ext| {
                        let kind = ext[1..].to_ascii_uppercase();
                        (format!("{kind} file"), format!("{kind} files"))
                    })
            })),
        ));
    }
    let audio = names
        .iter()
        .filter_map(|name| looks_like_audio(name))
        .collect::<Vec<_>>();
    if !audio.is_empty() {
        let kinds = audio
            .iter()
            .map(|kind| (format!("{kind} file"), format!("{kind} files")))
            .collect::<Vec<_>>();
        return Some((UNSUPPORTED_AUDIO, crate::review::describe_counts(kinds)));
    }
    Some((NO_AUDIO, crate::review::describe_files(names)))
}

/// One import of an album, as disc numbering sees it.
#[derive(Clone, Debug, Default)]
pub struct DiscImport {
    /// The import folder's name, when known.
    pub name: Option<String>,
    /// Where the person saw it in the list of folders, when known.
    pub order: Option<u32>,
    /// A disc number a person chose for it (track edits), if any.
    pub chosen: Option<u16>,
    /// Disc numbers its own tags or subfolders give, one per track; `None`
    /// for a track that gives none.
    pub recorded: Vec<Option<u16>>,
}

/// How each import of an album gets its disc number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscNumbering {
    /// Imports that already number their own discs: chosen by a person, or
    /// tags and subfolders that no other import contradicts.
    pub settled: BTreeMap<usize, BTreeSet<u16>>,
    /// Numbers to write, from folder names or the order the person saw.
    pub assign: BTreeMap<usize, u16>,
    /// Imports no rule can number without guessing, with the number their
    /// folder name suggests when it has one.
    pub open: BTreeMap<usize, Option<u16>>,
}

/// Number the discs of an album made of several imports. A person's choice
/// wins; then each import's own tags or subfolders, unless another import
/// claims the same disc; then folder names ("Disc 2", "CD2") when they are
/// distinct; then, when `use_order` and no folder name says anything, the
/// order the person saw. Anything else stays open for a person.
pub fn number_album_discs(imports: &[DiscImport], use_order: bool) -> DiscNumbering {
    let mut result = DiscNumbering::default();
    if imports.len() < 2 {
        return result;
    }
    let mut claims: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    let mut tagged: BTreeMap<usize, BTreeSet<u16>> = BTreeMap::new();
    for (index, import) in imports.iter().enumerate() {
        if let Some(disc) = import.chosen {
            result.settled.insert(index, BTreeSet::from([disc]));
            claims.entry(disc).or_default().push(index);
        } else if !import.recorded.is_empty() && import.recorded.iter().all(Option::is_some) {
            let discs = import
                .recorded
                .iter()
                .flatten()
                .copied()
                .collect::<BTreeSet<_>>();
            for disc in &discs {
                claims.entry(*disc).or_default().push(index);
            }
            tagged.insert(index, discs);
        }
    }
    // Tags another import contradicts don't count.
    for (index, discs) in tagged {
        if discs
            .iter()
            .all(|disc| claims.get(disc).is_some_and(|owners| owners.len() == 1))
        {
            result.settled.insert(index, discs);
        }
    }
    let mut used = result
        .settled
        .values()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    let open = (0..imports.len())
        .filter(|index| !result.settled.contains_key(index))
        .collect::<Vec<_>>();
    let named = open
        .iter()
        .map(|index| {
            imports[*index]
                .name
                .as_deref()
                .and_then(super::album_suggestions::package_disc_number)
        })
        .collect::<Vec<_>>();
    let mut repeated = BTreeMap::<u16, usize>::new();
    for number in named.iter().flatten() {
        *repeated.entry(*number).or_default() += 1;
    }
    if use_order && named.iter().all(Option::is_none) {
        let mut ordered = open.clone();
        ordered.sort_by_key(|index| (imports[*index].order.unwrap_or(u32::MAX), *index));
        let mut next = 1;
        for index in ordered {
            while used.contains(&next) {
                next += 1;
            }
            result.assign.insert(index, next);
            used.insert(next);
        }
        return result;
    }
    for (index, number) in open.iter().zip(named) {
        match number {
            Some(number) if repeated[&number] == 1 && !used.contains(&number) => {
                result.assign.insert(*index, number);
            }
            other => {
                // A number two folders both claim suggests nothing.
                result
                    .open
                    .insert(*index, other.filter(|number| repeated[number] == 1));
            }
        }
    }
    // A suggestion is only offered when nothing else claims it.
    let assigned = result.assign.values().copied().collect::<BTreeSet<_>>();
    for suggestion in result.open.values_mut() {
        if suggestion.is_some_and(|number| used.contains(&number) || assigned.contains(&number)) {
            *suggestion = None;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(name: &str, order: u32, recorded: &[Option<u16>]) -> DiscImport {
        DiscImport {
            name: Some(name.into()),
            order: Some(order),
            chosen: None,
            recorded: recorded.to_vec(),
        }
    }

    #[test]
    fn discs_are_numbered_from_tags_then_names_then_order() {
        let by_name = number_album_discs(
            &[
                import("Night Songs (Disc 2)", 0, &[None]),
                import("Night Songs (Disc 1)", 1, &[None]),
            ],
            true,
        );
        assert_eq!(by_name.assign, BTreeMap::from([(0, 2), (1, 1)]));
        let by_order = number_album_discs(
            &[
                import("Night Songs A", 0, &[None]),
                import("Night Songs B", 1, &[None]),
            ],
            true,
        );
        assert_eq!(by_order.assign, BTreeMap::from([(0, 1), (1, 2)]));
        let tags = number_album_discs(
            &[import("A", 0, &[Some(2)]), import("B", 1, &[Some(1)])],
            true,
        );
        assert!(tags.assign.is_empty() && tags.open.is_empty());
        assert_eq!(tags.settled.len(), 2);
    }

    #[test]
    fn colliding_tags_fall_back_to_distinct_folder_names() {
        let numbering = number_album_discs(
            &[
                import("Night Songs (Disc 1)", 0, &[Some(1), Some(1)]),
                import("Night Songs (Disc 2)", 1, &[Some(1)]),
            ],
            true,
        );
        assert_eq!(numbering.assign, BTreeMap::from([(0, 1), (1, 2)]));
        assert!(numbering.open.is_empty());
    }

    #[test]
    fn repeated_or_partial_names_are_left_for_a_person_with_what_is_known() {
        let twice = number_album_discs(
            &[
                import("Album CD1", 0, &[None]),
                import("Album (CD1)", 1, &[None]),
            ],
            true,
        );
        assert_eq!(twice.open, BTreeMap::from([(0, None), (1, None)]));
        let partial = number_album_discs(
            &[
                import("Album CD1", 0, &[None]),
                import("Album CD2", 1, &[None]),
                import("Album bonus", 2, &[None]),
            ],
            true,
        );
        assert_eq!(partial.assign, BTreeMap::from([(0, 1), (1, 2)]));
        assert_eq!(partial.open, BTreeMap::from([(2, None)]));
        // Without a shown order, nameless imports are not guessed.
        let unordered =
            number_album_discs(&[import("A", 0, &[None]), import("B", 1, &[None])], false);
        assert_eq!(unordered.open.len(), 2);
    }

    #[test]
    fn audio_the_server_cannot_play_is_named_truthfully() {
        assert_eq!(
            missing_audio(&["readme.txt"]),
            Some((NO_AUDIO, "1 text file".into()))
        );
        assert_eq!(
            missing_audio(&["01.m4a", "02.m4a", "cover.jpg"]),
            Some((UNSUPPORTED_AUDIO, "2 M4A files".into()))
        );
        assert_eq!(
            missing_audio(&["disc.bin"]),
            Some((CD_IMAGE_WITHOUT_SHEET, "1 BIN file".into()))
        );
        assert_eq!(missing_audio(&["01.flac", "cover.jpg"]), None);
        assert_eq!(missing_audio(&["disc.cue", "disc.bin"]), None);
        // A sheet alone has nothing to play.
        assert_eq!(
            missing_audio(&["disc.cue", "notes.txt"]).map(|(reason, _)| reason),
            Some(NO_AUDIO)
        );
        assert_eq!(missing_audio(&["notes.pdf", "01.mp3"]), None);
    }
}
