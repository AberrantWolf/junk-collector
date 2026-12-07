//! Every warning-like state the server reports, in one of two classes:
//! something a person must decide (a review reason with words and ways out),
//! or a neutral fact that needs nobody and must not look like a warning.
//! The reason producers and the tests read this table; its matches are
//! exhaustive, so a new status can't be added without classifying it.
use crate::*;
use collector_api_types::AlbumPlaybackIssue;
use collector_modules::music::AudioVerificationStatus;
use collector_modules::review::reasons as R;

/// A status the server reports about an entry or one of its imports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// One step of an import.
    ImportStep(IngestStepState),
    /// Where an import is.
    ImportPhase(ImportPhase),
    /// A browser upload nothing has arrived for in ten minutes.
    UploadInterrupted,
    /// The newest run of some work on the entry (`superseded` is false), or
    /// an older run a later one replaced.
    Job { state: JobState, superseded: bool },
    /// Whether the entry's library summary is built.
    Summary(LibrarySummaryState),
    /// Whether the entry's type is installed and its data understood.
    Content(ContentAvailabilityStatus),
    /// Why an album can't play as a whole.
    Playback(AlbumPlaybackIssue),
    /// What an AccurateRip check found.
    AudioCheck(AudioVerificationStatus),
    /// How a CD import fits the chosen release.
    DiscMatch(MusicDiscMatchState),
    /// What the newest integrity check of an import found.
    Integrity(EvidenceOutcome),
    /// How sure the entry's identity is.
    Identity(IdentityState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A person must decide: this reason, with its words and ways out.
    NeedsPerson(ReviewReason),
    /// A neutral fact, shown plainly, never as a warning.
    Fact(&'static str),
}

impl Class {
    pub fn reason(self) -> Option<ReviewReason> {
        match self {
            Self::NeedsPerson(reason) => Some(reason),
            Self::Fact(_) => None,
        }
    }
}

pub fn classify(state: State) -> Class {
    use Class::*;
    match state {
        State::ImportStep(step) => match step {
            IngestStepState::Failed => NeedsPerson(R::IMPORT_FAILED),
            // A step says this when an AccurateRip check finished without
            // confirming the disc, or files are still missing. The entry's
            // own reasons carry what needs a person (a rip that differs, an
            // interrupted upload); "not in the database" needs nobody.
            IngestStepState::NeedsInput => Fact("Finished; the entry shows what was found."),
            IngestStepState::Pending => Fact("Waiting to start."),
            IngestStepState::Active => Fact("Working."),
            IngestStepState::Succeeded => Fact("Done."),
            IngestStepState::Skipped => Fact("Not needed."),
            IngestStepState::Cancelled => Fact("Cancelled."),
        },
        State::ImportPhase(phase) => match phase {
            ImportPhase::AwaitingReview => NeedsPerson(R::IMPORT_WAITING),
            ImportPhase::Staging => Fact("Receiving files."),
            ImportPhase::Analyzing => Fact("Reading the files."),
            ImportPhase::Publishing => Fact("Saving the files."),
            ImportPhase::Published => Fact("The files are saved."),
            ImportPhase::Cancelled => Fact("Cancelled."),
        },
        State::UploadInterrupted => NeedsPerson(R::UPLOAD_INTERRUPTED),
        State::Job { state, superseded } => match (state, superseded) {
            (JobState::Failed, false) => NeedsPerson(R::WORK_FAILED),
            (JobState::Failed, true) => Fact("An earlier attempt failed; a later one replaced it."),
            (JobState::Queued, _) => Fact("Waiting to start."),
            (JobState::Running | JobState::CancelRequested, _) => Fact("Working."),
            (JobState::Completed, _) => Fact("Done."),
            (JobState::Cancelled, _) => Fact("Cancelled."),
        },
        State::Summary(summary) => match summary {
            LibrarySummaryState::Ready => Fact("Up to date."),
            LibrarySummaryState::Pending => Fact("Updating."),
            LibrarySummaryState::Retrying => Fact("Updating; the server tries again by itself."),
        },
        State::Content(status) => match status {
            ContentAvailabilityStatus::Available => Fact("Editable."),
            // Only a server administrator can change these; the entry itself
            // is fine and readable.
            ContentAvailabilityStatus::LegacyUnassigned => {
                Fact("Read-only until an administrator sets this collection's type.")
            }
            ContentAvailabilityStatus::OwnerUnavailable => {
                Fact("Read-only: this collection type isn't installed on this server.")
            }
            ContentAvailabilityStatus::ItemSchemaUnsupported => {
                Fact("Read-only: saved by a newer version of the server.")
            }
        },
        State::Playback(issue) => match issue {
            AlbumPlaybackIssue::DiscsUnnumbered => NeedsPerson(R::DISCS_NEED_NUMBERS),
            AlbumPlaybackIssue::CdDiscsUnplaced => NeedsPerson(R::CDS_NEED_PLACING),
            AlbumPlaybackIssue::TracksNotRead => NeedsPerson(R::TRACKS_NOT_READ),
            AlbumPlaybackIssue::AlternativeImports => NeedsPerson(R::ALBUM_PLAYBACK),
            // A curator plays every recorded original as it is, so this only
            // happens for a listener the files aren't shared with, or for an
            // entry its type can't read (a Content fact). No real input makes
            // it happen for the people who use Review.
            AlbumPlaybackIssue::TracksUnplayable => {
                Fact("Some tracks can't play for this listener: their files aren't shared.")
            }
        },
        State::AudioCheck(status) => match status {
            AudioVerificationStatus::Mismatched => {
                NeedsPerson(collector_modules::music::AUDIO_CHECK_MISMATCH)
            }
            AudioVerificationStatus::Verified => Fact("Matches other people's copies."),
            AudioVerificationStatus::NoData => Fact("Not in the AccurateRip database."),
            AudioVerificationStatus::IncompleteSearch
            | AudioVerificationStatus::AmbiguousOffsets => {
                Fact("AccurateRip couldn't tell either way.")
            }
            AudioVerificationStatus::Unavailable => Fact("AccurateRip couldn't be reached."),
            AudioVerificationStatus::Unsupported => Fact("This kind of rip can't be checked."),
        },
        State::DiscMatch(state) => match state {
            MusicDiscMatchState::TrackLayoutMismatch
            | MusicDiscMatchState::AmbiguousDiscId
            | MusicDiscMatchState::AssignmentConflictsWithDiscId
            | MusicDiscMatchState::NeedsAssignment => {
                NeedsPerson(collector_modules::music::DISC_MATCH_ISSUE)
            }
            MusicDiscMatchState::DiscIdNotListed => {
                Fact("This disc's ID isn't listed for the release yet.")
            }
            MusicDiscMatchState::NoRelease => Fact("No release chosen."),
            MusicDiscMatchState::NoLayout => Fact("The release lists no discs."),
            MusicDiscMatchState::DiscIdMatched => Fact("Matched by disc ID."),
            MusicDiscMatchState::CuratorAssigned => Fact("Placed by you."),
            MusicDiscMatchState::SingleMedium => Fact("A one-disc release."),
        },
        State::Integrity(outcome) => match outcome {
            EvidenceOutcome::Failed => NeedsPerson(R::INTEGRITY_MISMATCH),
            EvidenceOutcome::Passed => Fact("The files match what was imported."),
            EvidenceOutcome::Inconclusive => Fact("The check couldn't tell either way."),
            EvidenceOutcome::Unsupported => Fact("These files can't be checked."),
        },
        // The label says how the entry was identified. Whether that needs a
        // person is the naming policy's call (no name, no match, several
        // matches, waiting for a catalog), worked out from the candidates:
        // an unidentified entry with a typed name needs nobody, and an
        // automatic catalog match is fine as it is.
        State::Identity(identity) => match identity {
            IdentityState::Unidentified => Fact("Not matched to a catalog."),
            IdentityState::Tentative => Fact("Matched automatically."),
            IdentityState::Selected => Fact("Chosen by you."),
            IdentityState::Confirmed => Fact("Confirmed."),
        },
    }
}

/// Where a class-A state becomes a reason. Every class-A state has one; the
/// test below checks it, and the fixtures named there trigger it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    /// Worked out when the entry is saved (`project_health`), from catalog
    /// rows: identity, extra formats, disc numbers, AccurateRip results.
    Projection,
    /// Read from the import rows of the entry when it is listed.
    ImportRows,
    /// Read from the newest job rows of the entry when it is listed.
    JobRows,
    /// Read from the integrity evidence of the entry when it is listed.
    EvidenceRows,
    /// Worked out after the entry's tracks are read (album playback, how CD
    /// imports fit the release), saved for the entry's current version.
    TrackReading,
    /// Not a reason.
    None,
}

pub fn producer(state: &State) -> Producer {
    match classify(state.clone()) {
        Class::Fact(_) => Producer::None,
        Class::NeedsPerson(_) => match state {
            State::ImportStep(_) | State::ImportPhase(_) | State::UploadInterrupted => {
                Producer::ImportRows
            }
            State::Job { .. } => Producer::JobRows,
            State::Integrity(_) => Producer::EvidenceRows,
            State::AudioCheck(_) => Producer::Projection,
            State::Playback(_) | State::DiscMatch(_) => Producer::TrackReading,
            State::Summary(_) | State::Content(_) | State::Identity(_) => Producer::None,
        },
    }
}

/// The test that drives each state that needs a person through the real
/// path and checks its reason, level, ways out, that the Review row and the
/// entry agree, and that the way out clears it. All are in
/// `collector-store/tests/archive/`; the table's test checks they exist.
pub fn fixture(state: &State) -> Option<&'static str> {
    use AlbumPlaybackIssue as P;
    use MusicDiscMatchState as D;
    Some(match state {
        State::ImportStep(IngestStepState::Failed) => {
            "guided_optional_provider_failure_preserves_master_and_manual_title_authority"
        }
        State::ImportPhase(ImportPhase::AwaitingReview) => {
            "a_waiting_import_is_a_reason_with_and_without_its_entry"
        }
        State::UploadInterrupted => "an_interrupted_upload_is_a_reason_until_the_files_arrive",
        State::Job {
            state: JobState::Failed,
            superseded: false,
        } => "warning_states_follow_the_classification_table",
        State::Integrity(EvidenceOutcome::Failed) => {
            "integrity_mismatch_is_a_blocked_reason_until_a_check_passes"
        }
        State::AudioCheck(AudioVerificationStatus::Mismatched) => {
            "an_accuraterip_mismatch_is_a_reason_until_accepted"
        }
        State::Playback(P::DiscsUnnumbered) => "ambiguous_disc_folders_ask_for_numbers_with_a_form",
        State::Playback(P::CdDiscsUnplaced) => {
            "cds_not_placed_on_discs_of_the_release_are_a_reason"
        }
        State::Playback(P::AlternativeImports) => {
            "same_codec_alternates_require_selection_without_retargeting_tracks"
        }
        State::Playback(P::TracksNotRead) => "tracks_saved_without_reading_are_a_reason_until_read",
        State::DiscMatch(D::TrackLayoutMismatch) => {
            "a_disc_that_does_not_fit_the_release_is_a_reason"
        }
        State::DiscMatch(D::AmbiguousDiscId) => "a_disc_id_listed_on_two_discs_is_a_reason",
        State::DiscMatch(D::AssignmentConflictsWithDiscId) => {
            "a_disc_placed_against_its_disc_id_is_a_reason"
        }
        State::DiscMatch(D::NeedsAssignment) => {
            "a_disc_placed_on_a_disc_the_release_lost_is_a_reason"
        }
        _ => return None,
    })
}

/// Plain words for how a CD import fits the release, for the reason's
/// sentence.
fn disc_match_cause(state: &MusicDiscMatchState) -> &'static str {
    match state {
        MusicDiscMatchState::TrackLayoutMismatch => {
            "This disc's tracks don't match the chosen release's track list."
        }
        MusicDiscMatchState::AmbiguousDiscId => {
            "This disc's ID matches more than one disc of the release."
        }
        MusicDiscMatchState::AssignmentConflictsWithDiscId => {
            "The disc you chose differs from the one its disc ID names."
        }
        MusicDiscMatchState::NeedsAssignment => "Choose which disc of the release this is.",
        _ => "This disc doesn't fit the chosen release.",
    }
}

/// Reasons worked out once an entry's tracks are read, and what the strip
/// says about album playback that none of them covers.
#[derive(Debug, Default)]
pub(crate) struct TrackReadingReasons {
    pub reasons: Vec<(ReviewReason, StoredReasonFacts)>,
    pub blocked: bool,
    /// The album's own sentence when it can't play as a whole and no reason
    /// says so: its tracks can't be played, or were never read and no
    /// import is left to read them. None when a reason here or the stopped
    /// import's own reason says it.
    pub playback_note: Option<String>,
}

/// Where the reason for an album that can't play as a whole comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackCover {
    /// A track-reading reason of this entry says it.
    Reason,
    /// The import that stopped says it, with the ways out that can help.
    StoppedImport,
    /// Nothing does: the entry's own sentence has to.
    Nothing,
}

/// Which reason says why the album can't play as a whole. `reason` is the
/// issue's reason, if it is classified as one and the entry's type uses it.
/// `import` is, for tracks never read, whether their import stopped (None
/// when there is no import to read them).
pub(crate) fn playback_cover(
    issue: AlbumPlaybackIssue,
    reason: Option<ReviewReason>,
    import: Option<bool>,
) -> PlaybackCover {
    match (issue, reason, import) {
        (_, None, _) => PlaybackCover::Nothing,
        (AlbumPlaybackIssue::TracksNotRead, Some(_), Some(true)) => PlaybackCover::StoppedImport,
        (AlbumPlaybackIssue::TracksNotRead, Some(_), None) => PlaybackCover::Nothing,
        (_, Some(_), _) => PlaybackCover::Reason,
    }
}

/// The reason that says why an album can't play as a whole, if the issue
/// has one.
pub(crate) fn playback_reason(issue: AlbumPlaybackIssue) -> Option<ReviewReason> {
    classify(State::Playback(issue)).reason()
}

impl CollectionService {
    /// The reasons worked out after an entry's tracks are read: album
    /// playback and how its CD imports fit the release. The library builder
    /// saves them for the entry's version in the same step it builds the
    /// summary; the entry's own review works them out when it is read.
    /// Reads recorded results only, never the files.
    pub(crate) fn track_reading_reasons(
        &self,
        actor: &Principal,
        item: ItemId,
        playback: Option<&collector_api_types::AlbumPlaybackReadiness>,
    ) -> Result<TrackReadingReasons> {
        let item = self.reader.item(item)?;
        let module = item.domain.module.0.clone();
        let used = review_reasons_for(&module);
        let mut found = Vec::new();
        let mut playback_note = None;
        if let Some(collector_api_types::AlbumPlaybackReadiness::NeedsAttention {
            reason,
            issue,
            sentence,
        }) = playback
        {
            let code = classify(State::Playback(*issue))
                .reason()
                .filter(|code| used.contains(code));
            let unread = if code.is_some() && *issue == AlbumPlaybackIssue::TracksNotRead {
                self.unread_import(actor, &item)?
            } else {
                None
            };
            match playback_cover(*issue, code, unread.map(|(_, _, stopped)| stopped)) {
                PlaybackCover::Reason => {
                    let mut facts = StoredReasonFacts {
                        cause: Some(reason.clone()),
                        ..Default::default()
                    };
                    if let Some((import, retryable, _)) = unread {
                        facts.import_id = Some(import);
                        facts.retryable = retryable;
                    }
                    found.push((code.expect("a covering reason"), facts));
                }
                PlaybackCover::StoppedImport => {}
                PlaybackCover::Nothing => playback_note = Some(sentence.clone()),
            }
        }
        // An entry with no imported files has no CD imports to fit.
        if used.contains(&collector_modules::music::RIP_READ_ERRORS)
            && !item.deleted
            && crate::entry_has_originals(&item)
        {
            'rip_errors: for capture in item
                .captures
                .iter()
                .filter(|capture| capture.association.item_id == Some(item.id))
            {
                for source in capture.representations.iter().filter(|representation| {
                    representation.role == collector_core::RepresentationRole::PreservationMaster
                }) {
                    if let Some(collector_modules::music::CdProcessingResult::Layout {
                        limitations,
                        ..
                    }) = self.recorded_music_layout(item.collection_id, source.id)?
                        && let Some(cause) =
                            collector_modules::music::redumper_rip_error_limitation(&limitations)
                    {
                        found.push((
                            collector_modules::music::RIP_READ_ERRORS,
                            StoredReasonFacts {
                                cause: Some(cause.to_string()),
                                ..Default::default()
                            },
                        ));
                        break 'rip_errors;
                    }
                }
            }
        }
        if (used.contains(&collector_modules::music::DISC_MATCH_ISSUE)
            || used.contains(&collector_modules::music::MISSING_DISCS))
            && !item.deleted
            && crate::entry_has_originals(&item)
        {
            let coverage = self.music_album_coverage(actor, item.id)?;
            if used.contains(&collector_modules::music::DISC_MATCH_ISSUE) {
                for source in &coverage.sources {
                    if let Some(code) = classify(State::DiscMatch(source.match_state)).reason() {
                        found.push((
                            code,
                            StoredReasonFacts {
                                cause: Some(disc_match_cause(&source.match_state).into()),
                                ..Default::default()
                            },
                        ));
                        break;
                    }
                }
            }
            if used.contains(&collector_modules::music::MISSING_DISCS)
                && coverage.media.len() > 1
                && !coverage.sources.is_empty()
                && !coverage.sources.iter().any(|source| {
                    source.medium_position.is_none() && source.recorded_disc_id.is_some()
                })
            {
                let mut covered: std::collections::BTreeSet<u16> = coverage
                    .sources
                    .iter()
                    .filter_map(|source| source.medium_position)
                    .collect();
                if !covered.is_empty() {
                    // CD media expect a disc TOC; non-CD media (e.g. DVD,
                    // Blu-ray, digital bonus discs) accept digital files.
                    let digital_acceptable: std::collections::BTreeSet<u16> =
                        if let Some(release) = self.effective_music_release(&item)? {
                            let detailed = self
                                .music_release_submission_observation(&item, &release)
                                .unwrap_or(release);
                            detailed
                                .media
                                .iter()
                                .filter(|medium| {
                                    medium.format.as_deref().is_none_or(|format| {
                                        !collector_modules::music::is_musicbrainz_cd_format(format)
                                    })
                                })
                                .map(|medium| medium.position)
                                .collect()
                        } else {
                            std::collections::BTreeSet::new()
                        };
                    let digital_sources: Vec<_> = coverage
                        .sources
                        .iter()
                        .filter(|source| {
                            source.medium_position.is_none() && source.recorded_disc_id.is_none()
                        })
                        .collect();
                    if !digital_sources.is_empty() && !digital_acceptable.is_empty() {
                        let track_overrides = self.listening_track_overrides(&item)?;
                        for source in digital_sources {
                            if let Some(pos) = source.assigned_medium_position
                                && digital_acceptable.contains(&pos)
                            {
                                covered.insert(pos);
                            }
                            if let Some(manifest) = self.recorded_file_tracks(
                                item.collection_id,
                                source.source_representation_id,
                            )? {
                                let rep_files =
                                    item.captures
                                        .iter()
                                        .find(|capture| capture.id == source.capture_id)
                                        .and_then(|capture| {
                                            capture.representations.iter().find(|rep| {
                                                rep.id == source.source_representation_id
                                            })
                                        })
                                        .map(|rep| rep.files.as_slice())
                                        .unwrap_or(&[]);
                                for track in &manifest.tracks {
                                    let manual_disc = track_overrides
                                        .iter()
                                        .find(|edit| {
                                            edit.source_representation_id
                                                == source.source_representation_id
                                                && edit.track_position == track.position
                                        })
                                        .and_then(|edit| edit.disc_position);
                                    let disc = manual_disc.or_else(|| {
                                        let name = rep_files
                                            .get(track.file_index)
                                            .map_or("", |file| file.name.as_str());
                                        crate::file_music::recorded_file_disc(
                                            name,
                                            track.audio.tag("disc_number"),
                                        )
                                    });
                                    if let Some(pos) = disc
                                        && digital_acceptable.contains(&pos)
                                    {
                                        covered.insert(pos);
                                    }
                                }
                            }
                        }
                    }
                    let missing: Vec<u16> = coverage
                        .media
                        .iter()
                        .map(|medium| medium.position)
                        .filter(|pos| !covered.contains(pos))
                        .collect();
                    if !missing.is_empty() {
                        let list = missing
                            .iter()
                            .map(|pos| pos.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let cause = if missing.len() == 1 {
                            format!(
                                "Missing Disc {list} of this {}-disc release.",
                                coverage.media.len()
                            )
                        } else {
                            format!(
                                "Missing Discs {list} of this {}-disc release.",
                                coverage.media.len()
                            )
                        };
                        found.push((
                            collector_modules::music::MISSING_DISCS,
                            StoredReasonFacts {
                                cause: Some(cause),
                                ..Default::default()
                            },
                        ));
                    }
                }
            }
        }
        found.retain(|(reason, _)| used.contains(reason));
        let blocked = found
            .iter()
            .any(|(reason, _)| review_reason_level(&module, *reason) == ReviewLevel::Blocked);
        Ok(TrackReadingReasons {
            reasons: found,
            blocked,
            playback_note,
        })
    }
}

impl CollectionService {
    /// The first import of the entry whose tracks were never read: its id,
    /// whether reading can be retried, and whether it failed.
    fn unread_import(
        &self,
        actor: &Principal,
        item: &Item,
    ) -> Result<Option<(ImportId, bool, bool)>> {
        for capture in item
            .captures
            .iter()
            .filter(|capture| capture.association.item_id == Some(item.id))
        {
            for source in capture.representations.iter().filter(|representation| {
                representation.role == collector_core::RepresentationRole::PreservationMaster
            }) {
                if self
                    .recorded_file_tracks(item.collection_id, source.id)?
                    .is_some()
                    || self
                        .recorded_music_layout(item.collection_id, source.id)?
                        .is_some()
                    || self
                        .recorded_game_audio(item.collection_id, source.id)?
                        .is_some()
                {
                    continue;
                }
                let origins = self
                    .provisional_imports
                    .import_names_for_captures(&[capture.id])?;
                let Some((import, _, _)) = origins.get(&capture.id).cloned() else {
                    continue;
                };
                let detail = match self.ingest_detail(actor, import) {
                    Ok(detail) => detail,
                    Err(Error::NotFound | Error::Forbidden) => continue,
                    Err(error) => return Err(error),
                };
                let retryable = detail
                    .steps
                    .iter()
                    .any(|step| step.step == "identification" && step.retryable);
                return Ok(Some((
                    import,
                    retryable,
                    detail.summary.outcome == IngestStepState::Failed,
                )));
            }
        }
        Ok(None)
    }
}

/// AccurateRip results recorded for an entry's CD imports, as reasons. The
/// result arriving re-saves the entry, so this runs in the same step.
pub fn audio_check_reasons(
    statuses: impl IntoIterator<Item = AudioVerificationStatus>,
) -> Vec<ReviewReason> {
    let mut found = Vec::new();
    for status in statuses {
        if let Some(code) = classify(State::AudioCheck(status)).reason()
            && !found.contains(&code)
        {
            found.push(code);
        }
    }
    found
}

/// The sentence a blocked album shows everywhere (Library, entry, Review),
/// from the reason its issue is classified as.
pub fn playback_sentence(module: &str, issue: AlbumPlaybackIssue, cause: &str) -> String {
    classify(State::Playback(issue))
        .reason()
        .and_then(|code| {
            review_reason_view(
                module,
                code,
                &ReviewReasonFacts {
                    cause: Some(cause.into()),
                    ..Default::default()
                },
            )
        })
        .map_or_else(|| cause.to_string(), |view| view.sentence)
}

/// The ways out of the Review reason that covers a playback issue, best
/// first for this entry. Empty when the collection type has no such reason.
/// CDs not placed on discs of a release that is already chosen are placed
/// in Edit tracks, so that comes first; with no release chosen, choosing one
/// does.
pub fn playback_ways_out(
    module: &str,
    issue: AlbumPlaybackIssue,
    release_chosen: bool,
) -> Vec<ReviewWayOut> {
    let mut ways = classify(State::Playback(issue))
        .reason()
        .and_then(|code| review_reason_view(module, code, &ReviewReasonFacts::default()))
        .map_or_else(Vec::new, |view| view.ways_out);
    if issue == AlbumPlaybackIssue::CdDiscsUnplaced && release_chosen {
        ways.sort_by_key(|way| way.action != collector_modules::review::actions::EDIT_TRACKS);
    }
    ways
}

impl CollectionService {
    /// The reasons of an import that never became an entry, from the table:
    /// stopped, an interrupted upload, or waiting for a choice. An import
    /// whose entry exists carries none here; its entry carries them.
    /// `choice_made` is true when the choice is saved or the import is still
    /// working and makes it itself.
    pub(crate) fn lone_import_reasons(
        &self,
        summary: &IngestSummary,
        cancelled: bool,
        choice_made: bool,
    ) -> Result<Vec<ReviewReasonView>> {
        if cancelled || summary.phase == ImportPhase::Cancelled {
            return Ok(vec![]);
        }
        if let Some(item) = summary.target_item_id {
            match self.reader.item(item) {
                Ok(item) if !item.deleted => return Ok(vec![]),
                Ok(_) | Err(Error::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        let module = match self.reader.collection(summary.collection_id)?.binding {
            CollectionBinding::Assigned { module } => module.0,
            CollectionBinding::LegacyUnassigned => String::new(),
        };
        // Failure first, as on every screen and in the store's reason order.
        let state = if summary.outcome == IngestStepState::Failed {
            Some(State::ImportStep(IngestStepState::Failed))
        } else if summary.permissions.can_resume_upload && summary.upload_stopped {
            Some(State::UploadInterrupted)
        } else if summary.phase == ImportPhase::AwaitingReview && !choice_made {
            Some(State::ImportPhase(ImportPhase::AwaitingReview))
        } else {
            None
        };
        let Some(reason) = state.and_then(|state| classify(state).reason()) else {
            return Ok(vec![]);
        };
        let facts = ReviewReasonFacts {
            import_id: Some(summary.import_id),
            import_name: Some(summary.package_name.clone()),
            files_saved: summary.capture_revision.is_some().then_some(true),
            // There is no entry to delete; the import itself is discarded.
            only_import: false,
            ..Default::default()
        };
        Ok(review_reason_view(&module, reason, &facts)
            .into_iter()
            .collect())
    }

    /// Reasons from the newest AccurateRip result of each of the entry's
    /// imports: the same reads the saved reasons use.
    pub(crate) fn recorded_audio_check_reasons(&self, item: &Item) -> Result<Vec<ReviewReason>> {
        let mut statuses = Vec::new();
        for representation in item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
        {
            if let Some((
                _,
                collector_modules::music::CdProcessingResult::AudioVerification { verification },
            )) = self.latest_music_result(
                item.collection_id,
                representation.id,
                AUDIO_CHECK_OPERATION,
            )? {
                statuses.push(verification.status);
            }
        }
        Ok(audio_check_reasons(statuses))
    }
}

/// The operation whose results `recorded_audio_check_reasons` reads.
pub const AUDIO_CHECK_OPERATION: &str =
    collector_modules::music::ACCURATERIP_VERIFICATION_OPERATION;

/// Reasons from the newest AccurateRip result of each CD import.
pub fn recorded_audio_check_reasons(records: &[PortableProcessingRecord]) -> Vec<ReviewReason> {
    audio_check_reasons(records.iter().filter_map(|record| {
        match record
            .observation
            .typed_result
            .payload
            .parse::<collector_modules::music::CdProcessingResult>()
        {
            Ok(collector_modules::music::CdProcessingResult::AudioVerification {
                verification,
            }) => Some(verification.status),
            _ => None,
        }
    }))
}

/// The reasons saved once an entry's tracks are read (see `Producer`), so
/// filters look for them in that saved set.
pub fn derived_reasons() -> Vec<ReviewReason> {
    let mut found = Vec::new();
    for state in all_states() {
        if producer(&state) == Producer::TrackReading
            && let Some(reason) = classify(state).reason()
            && !found.contains(&reason)
        {
            found.push(reason);
        }
    }
    found
}

/// Every state, for tests and documentation. Each list is checked against
/// the exhaustive matches above by the test below.
pub fn all_states() -> Vec<State> {
    let mut states = vec![State::UploadInterrupted];
    states.extend(
        [
            IngestStepState::Pending,
            IngestStepState::Active,
            IngestStepState::NeedsInput,
            IngestStepState::Succeeded,
            IngestStepState::Failed,
            IngestStepState::Skipped,
            IngestStepState::Cancelled,
        ]
        .map(State::ImportStep),
    );
    states.extend(
        [
            ImportPhase::Staging,
            ImportPhase::Analyzing,
            ImportPhase::AwaitingReview,
            ImportPhase::Publishing,
            ImportPhase::Published,
            ImportPhase::Cancelled,
        ]
        .map(State::ImportPhase),
    );
    for state in [
        JobState::Queued,
        JobState::Running,
        JobState::CancelRequested,
        JobState::Completed,
        JobState::Failed,
        JobState::Cancelled,
    ] {
        for superseded in [false, true] {
            states.push(State::Job {
                state: state.clone(),
                superseded,
            });
        }
    }
    states.extend(
        [
            LibrarySummaryState::Ready,
            LibrarySummaryState::Pending,
            LibrarySummaryState::Retrying,
        ]
        .map(State::Summary),
    );
    states.extend(
        [
            ContentAvailabilityStatus::Available,
            ContentAvailabilityStatus::LegacyUnassigned,
            ContentAvailabilityStatus::OwnerUnavailable,
            ContentAvailabilityStatus::ItemSchemaUnsupported,
        ]
        .map(State::Content),
    );
    states.extend(
        [
            AlbumPlaybackIssue::DiscsUnnumbered,
            AlbumPlaybackIssue::CdDiscsUnplaced,
            AlbumPlaybackIssue::AlternativeImports,
            AlbumPlaybackIssue::TracksNotRead,
            AlbumPlaybackIssue::TracksUnplayable,
        ]
        .map(State::Playback),
    );
    states.extend(
        [
            AudioVerificationStatus::Verified,
            AudioVerificationStatus::IncompleteSearch,
            AudioVerificationStatus::Mismatched,
            AudioVerificationStatus::NoData,
            AudioVerificationStatus::AmbiguousOffsets,
            AudioVerificationStatus::Unavailable,
            AudioVerificationStatus::Unsupported,
        ]
        .map(State::AudioCheck),
    );
    states.extend(
        [
            MusicDiscMatchState::NoRelease,
            MusicDiscMatchState::NoLayout,
            MusicDiscMatchState::DiscIdMatched,
            MusicDiscMatchState::CuratorAssigned,
            MusicDiscMatchState::SingleMedium,
            MusicDiscMatchState::NeedsAssignment,
            MusicDiscMatchState::DiscIdNotListed,
            MusicDiscMatchState::AmbiguousDiscId,
            MusicDiscMatchState::AssignmentConflictsWithDiscId,
            MusicDiscMatchState::TrackLayoutMismatch,
        ]
        .map(State::DiscMatch),
    );
    states.extend(
        [
            EvidenceOutcome::Passed,
            EvidenceOutcome::Failed,
            EvidenceOutcome::Inconclusive,
            EvidenceOutcome::Unsupported,
        ]
        .map(State::Integrity),
    );
    states.extend(
        [
            IdentityState::Unidentified,
            IdentityState::Tentative,
            IdentityState::Selected,
            IdentityState::Confirmed,
        ]
        .map(State::Identity),
    );
    states
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_path_tests() -> String {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../collector-store/tests/archive");
        let mut combined = String::new();
        for entry in std::fs::read_dir(&dir).expect("read collector-store/tests/archive") {
            let path = entry.expect("dir entry").path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                combined.push('\n');
                combined.push_str(&std::fs::read_to_string(&path).expect("read archive test"));
            }
        }
        combined
    }

    /// Lists every variant once: adding a variant breaks this match until it
    /// is listed in `all_states`.
    fn listed(state: &State) -> usize {
        match state {
            State::UploadInterrupted => 1,
            State::ImportStep(_) => 7,
            State::ImportPhase(_) => 6,
            State::Job { .. } => 12,
            State::Summary(_) => 3,
            State::Content(_) => 4,
            State::Playback(_) => 5,
            State::AudioCheck(_) => 7,
            State::DiscMatch(_) => 10,
            State::Integrity(_) => 4,
            State::Identity(_) => 4,
        }
    }

    /// An album that can't play as a whole is said exactly once: by its own
    /// reason, by the stopped import's reason, or else by its own sentence.
    #[test]
    fn album_playback_is_said_by_exactly_one_thing() {
        use AlbumPlaybackIssue as I;
        let reason = |issue| classify(State::Playback(issue)).reason();
        let not_read = reason(I::TracksNotRead);
        assert!(not_read.is_some());
        // Tracks never read, their import still able to read them.
        assert_eq!(
            playback_cover(I::TracksNotRead, not_read, Some(false)),
            PlaybackCover::Reason
        );
        // That import stopped: its own reason carries the ways out.
        assert_eq!(
            playback_cover(I::TracksNotRead, not_read, Some(true)),
            PlaybackCover::StoppedImport
        );
        // No import is left to read them.
        assert_eq!(
            playback_cover(I::TracksNotRead, not_read, None),
            PlaybackCover::Nothing
        );
        // Unplayable tracks are a fact, with no reason of their own.
        assert_eq!(reason(I::TracksUnplayable), None);
        assert_eq!(
            playback_cover(I::TracksUnplayable, None, None),
            PlaybackCover::Nothing
        );
        // A choice between imports has its reason.
        assert_eq!(
            playback_cover(I::AlternativeImports, reason(I::AlternativeImports), None),
            PlaybackCover::Reason
        );
    }

    /// A refused Play offers the ways out of the reason that covers it. Once a
    /// release is chosen, tracks not placed on discs lead with Edit tracks,
    /// while the problem strip still shows every way out.
    #[test]
    fn refused_album_playback_offers_its_reasons_ways_out() {
        use AlbumPlaybackIssue as I;
        use collector_modules::review::actions;
        let first = |issue, release_chosen| {
            playback_ways_out("org.junk.music", issue, release_chosen)
                .first()
                .map(|way| way.action)
        };
        for chosen in [false, true] {
            assert_eq!(
                first(I::DiscsUnnumbered, chosen),
                Some(actions::NUMBER_DISCS)
            );
            assert_eq!(
                first(I::AlternativeImports, chosen),
                Some(actions::EDIT_TRACKS)
            );
        }
        // CDs not placed: choose the release first, or, once one is chosen,
        // place them in Edit tracks.
        assert_eq!(
            first(I::CdDiscsUnplaced, false),
            Some(actions::CHOOSE_MATCH)
        );
        assert_eq!(first(I::CdDiscsUnplaced, true), Some(actions::EDIT_TRACKS));
        // No reason covers unplayable tracks, so there is nothing to offer.
        assert!(playback_ways_out("org.junk.music", I::TracksUnplayable, true).is_empty());
        // Every way out it offers is one the reason itself lists.
        for issue in [
            I::DiscsUnnumbered,
            I::CdDiscsUnplaced,
            I::AlternativeImports,
            I::TracksNotRead,
        ] {
            let code = classify(State::Playback(issue)).reason().unwrap();
            let view =
                review_reason_view("org.junk.music", code, &ReviewReasonFacts::default()).unwrap();
            let mut offered = playback_ways_out("org.junk.music", issue, true);
            let mut listed = view.ways_out;
            offered.sort_by_key(|way| way.action);
            listed.sort_by_key(|way| way.action);
            assert_eq!(offered, listed);
        }
    }

    #[test]
    fn every_state_is_classified_and_every_reason_has_words_and_a_way_out() {
        let full_path_tests = full_path_tests();
        let states = all_states();
        for state in &states {
            let family = states
                .iter()
                .filter(|other| std::mem::discriminant(*other) == std::mem::discriminant(state))
                .count();
            assert_eq!(
                family,
                listed(state),
                "{state:?} family is not fully listed"
            );
            if let Class::NeedsPerson(reason) = classify(state.clone()) {
                assert_ne!(
                    producer(state),
                    Producer::None,
                    "{state:?} needs a person but nothing produces it"
                );
                // Each state names its own full-path test, and that test
                // exists.
                let name = fixture(state)
                    .unwrap_or_else(|| panic!("{state:?} needs a person but no test triggers it"));
                assert!(
                    full_path_tests.contains(&format!("\nfn {name}()")),
                    "{state:?} names {name}, which isn't a test in collector-store/tests/archive/"
                );
                // The reason exists for at least one type, with a sentence
                // and a way out there.
                let modules = ["org.junk.music", "org.junk.games", "org.example.other"];
                let worded = modules.iter().filter_map(|module| {
                    collector_modules::review::describe(
                        module,
                        reason,
                        &collector_modules::review::ReasonFacts::default(),
                    )
                });
                let mut any = false;
                for text in worded {
                    any = true;
                    assert!(!text.sentence.is_empty(), "{state:?}");
                    assert!(!text.ways_out.is_empty(), "{state:?} has no way out");
                }
                assert!(any, "{state:?} -> {reason:?} is worded by no type");
            }
        }
    }

    #[test]
    fn superseded_failures_and_neutral_checks_are_facts() {
        for state in [
            State::Job {
                state: JobState::Failed,
                superseded: true,
            },
            State::AudioCheck(AudioVerificationStatus::NoData),
            State::AudioCheck(AudioVerificationStatus::IncompleteSearch),
            State::Summary(LibrarySummaryState::Retrying),
        ] {
            assert!(
                matches!(classify(state.clone()), Class::Fact(_)),
                "{state:?}"
            );
        }
    }
}
