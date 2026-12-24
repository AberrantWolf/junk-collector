use super::*;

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
    /// The entry's files hold nothing the type can play; a short count of
    /// what they are.
    pub missing_audio: Option<(ReviewReason, &'a str)>,
    /// How many imports of the album need a disc number, when any do.
    pub unnumbered_discs: Option<usize>,
    /// Reasons from recorded checks of the files (an AccurateRip mismatch).
    pub checks: &'a [ReviewReason],
    /// Whether a music entry's saved originals came from a disc image or files.
    pub music_source: Option<crate::ImportedMusicSource>,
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
    let (ranked, uncertain) = automatic_metadata_candidate_for_source(
        input.current_candidates,
        input.language,
        input.music_source,
    );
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
    // Keep the legacy boolean slot so reviews accepted before saved extra
    // formats were removed retain identical state digests (for both `false`
    // and historical `true` partial-format states).
    let digest_for = |legacy_partial: bool| -> Result<String> {
        let mut digested = serde_json::to_vec(&(
            "review-state-v2",
            &evidence,
            &input.display.candidate,
            input.last_lookup_no_match,
            &identification,
            legacy_partial,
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
        Ok(hex::encode(&Sha256::digest(&digested)[..16]))
    };
    let state = digest_for(false)?;
    let legacy_partial_state = digest_for(true)?;
    // A collection type only ever shows the reasons it uses.
    let used = collector_modules::review::reasons_for(input.module);
    reasons.retain(|reason| used.contains(reason));
    let mut accepted = Vec::new();
    reasons.retain(|reason| {
        let taken = collector_modules::review::acceptable(input.module, *reason)
            && input.authority.accepted_reviews.iter().any(|entry| {
                entry.reason == reason.key()
                    && (entry.state == state || entry.state == legacy_partial_state)
            });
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
