use super::*;

pub(super) fn metadata_candidates_equivalent(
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
pub(super) fn metadata_candidate_adds_artwork(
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
// accepted version only by fields the older snapshot didn't keep (track
// lengths from schema 3, medium formats from schema 4, release details and
// credits from schema 5). That is the same release, so the choice moves to the
// richer version (artwork may be filled in at the same time). Both versions
// stay stored.
pub(super) fn metadata_candidate_adds_track_lengths(
    previous: &MetadataCandidateObservation,
    incoming: &MetadataCandidateObservation,
) -> bool {
    fn strip_fields(value: &mut serde_json::Value) -> (bool, bool, bool) {
        let mut removed_lengths = false;
        let mut removed_formats = false;
        let mut removed_v5 = false;
        if let Some(obj) = value.as_object_mut() {
            for key in [
                "details_fetched",
                "date",
                "first_release_date",
                "country",
                "barcode",
                "status",
                "release_group_primary_type",
                "release_group_secondary_types",
                "labels",
                "credits",
                "external_urls",
            ] {
                removed_v5 |= obj.remove(key).is_some();
            }
        }
        if let Some(media) = value.get_mut("media").and_then(|m| m.as_array_mut()) {
            for medium in media {
                if let Some(obj) = medium.as_object_mut() {
                    removed_formats |= obj.remove("format").is_some();
                }
                if let Some(tracks) = medium.get_mut("tracks").and_then(|t| t.as_array_mut()) {
                    for track in tracks {
                        if let Some(track) = track.as_object_mut() {
                            removed_lengths |= track.remove("length_ms").is_some();
                            for key in ["artist_credit", "recording_id", "credits"] {
                                removed_v5 |= track.remove(key).is_some();
                            }
                        }
                    }
                }
            }
        }
        (removed_lengths, removed_formats, removed_v5)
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
    let incoming_details_fetched = new
        .get("details_fetched")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (old_lengths, old_formats, old_v5) = strip_fields(&mut old);
    let (new_lengths, new_formats, new_v5) = strip_fields(&mut new);
    // Only advance forward: never drop a field group the accepted version already had,
    // and require either a newly added field group or a full v5 details refresh.
    let added_lengths = !old_lengths && new_lengths;
    let added_formats = !old_formats && new_formats;
    let added_v5 = !old_v5 && new_v5;
    let dropped_lengths = old_lengths && !new_lengths;
    let dropped_formats = old_formats && !new_formats;
    let dropped_v5 = old_v5 && !new_v5;
    if dropped_lengths
        || dropped_formats
        || dropped_v5
        || (!added_lengths && !added_formats && !added_v5 && !incoming_details_fetched)
        || old != new
    {
        return false;
    }
    let mut enriched = previous.clone();
    enriched.observation = incoming.observation.clone();
    // Refreshing a DiscId-matched release by ReleaseId changes strength from
    // DiscLayout to Identifier; preserve identity equivalence for the upgrade check.
    enriched.strength = incoming.strength;
    metadata_candidates_equivalent(&enriched, incoming)
        || metadata_candidate_adds_artwork(&enriched, incoming)
}

pub(super) fn safe_candidate_details(
    candidate: &MetadataCandidateObservation,
) -> Option<serde_json::Value> {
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

pub(super) fn validate_music_disc_assignment_change(
    item: &Item,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    previous: &[collector_modules::music::MusicDiscAssignment],
) -> Result<()> {
    let Some(overrides) = authority
        .domain_overrides
        .as_ref()
        .filter(|data| data.module.0 == "org.junk.music")
    else {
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
        authority.detached = false;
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

pub(super) fn record_current_candidates<'a>(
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

pub fn imported_music_source(item: &Item) -> Option<crate::ImportedMusicSource> {
    if item.domain.module.0 != "org.junk.music" {
        return None;
    }
    let mut has_disc = false;
    let mut has_files = false;
    for representation in item
        .captures
        .iter()
        .filter(|capture| capture.association.item_id == Some(item.id))
        .flat_map(|capture| &capture.representations)
        .filter(|representation| {
            representation.role == collector_core::RepresentationRole::PreservationMaster
        })
    {
        if representation.format.as_str() == "original-file-audio-package" {
            has_files = true;
        } else {
            has_disc = true;
        }
    }
    match (has_disc, has_files) {
        (true, false) => Some(crate::ImportedMusicSource::PhysicalDisc),
        (false, true) => Some(crate::ImportedMusicSource::DigitalFiles),
        _ => None,
    }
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
        imported_music_source(item),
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

pub(super) fn digital_source_eligible(item: &Item) -> bool {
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
    music_source: Option<crate::ImportedMusicSource>,
) -> Result<ResolvedMetadataDisplay> {
    resolve_metadata_fields_with_policy(
        inventory_title,
        inventory_subtitle,
        authority,
        candidates,
        preferred_language,
        music_source,
        crate::METADATA_RESOLUTION_POLICY,
    )
}

pub(crate) fn resolve_metadata_fields_with_policy(
    inventory_title: &str,
    inventory_subtitle: &str,
    authority: &MetadataAuthority,
    candidates: &[MetadataCandidateObservation],
    preferred_language: &str,
    music_source: Option<crate::ImportedMusicSource>,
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
        let effective_source = (resolution_policy >= 6).then_some(music_source).flatten();
        automatic_metadata_candidate_for_source(candidates, preferred_language, effective_source)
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
    let candidate = if authority.detached {
        None
    } else {
        selected.or(automatic)
    };
    let ambiguous =
        !authority.detached && selected.is_none() && accepted.is_none() && uncertain.is_some();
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
            let automatic_game = data.module.0 == "org.junk.games"
                && data.schema_version == 1
                && data
                    .payload
                    .parse::<collector_modules::games::GameMetadataOverrides>()
                    .is_ok_and(|value| {
                        value.automatic_platform
                            && value.platform.is_none()
                            && value.track_overrides.is_empty()
                    });
            let discogs_only_music = data.module.0 == "org.junk.music"
                && data.schema_version == 1
                && data
                    .payload
                    .parse::<collector_modules::music::MusicMetadataOverrides>()
                    .is_ok_and(|value| {
                        value.artist.is_none()
                            && value.digital_source.is_none()
                            && value.track_overrides.is_empty()
                            && value.disc_assignments.is_empty()
                    });
            !(automatic_game || discogs_only_music)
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

pub(super) fn apply_authority_change(
    authority: &mut MetadataAuthority,
    change: &MetadataAuthorityChange,
    candidates: &[MetadataCandidateObservation],
) -> Result<()> {
    match change {
        MetadataAuthorityChange::SelectCandidate { candidate } => {
            let Some(target_candidate) =
                candidates.iter().find(|value| &value.identity == candidate)
            else {
                return Err(Error::Invalid(
                    "selected metadata candidate has not been observed".into(),
                ));
            };
            let previous_identity = if authority.detached {
                None
            } else {
                authority
                    .selected_candidate
                    .clone()
                    .or_else(|| authority.automatic_candidate.clone())
            };
            let switching_musicbrainz = candidate.provider.0
                == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                && (authority.detached
                    || authority
                        .selected_candidate
                        .as_ref()
                        .map(|c| &c.provider_record_id)
                        != Some(&candidate.provider_record_id));
            authority.selected_candidate = Some(candidate.clone());
            if authority.automatic_candidate.as_ref().is_some_and(|auto| {
                auto.provider == candidate.provider
                    && auto.provider_record_id == candidate.provider_record_id
                    && auto.provider_record_version != candidate.provider_record_version
            }) {
                authority.automatic_candidate = Some(candidate.clone());
            }
            authority.detached = false;
            if switching_musicbrainz {
                authority.domain_overrides = collector_modules::music::clear_discogs_detached(
                    authority.domain_overrides.as_ref(),
                )
                .map_err(Error::from)?;
                if let Some(prev_id) = previous_identity.as_ref().filter(|id| {
                    id.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                        && id.provider_record_id != candidate.provider_record_id
                }) && let Some(prev_candidate) =
                    candidates.iter().find(|value| &value.identity == prev_id)
                    && let (Ok(prev_release), Ok(target_release)) = (
                        prev_candidate
                            .observation
                            .parse::<collector_modules::music::MusicBrainzReleaseObservation>(),
                        target_candidate
                            .observation
                            .parse::<collector_modules::music::MusicBrainzReleaseObservation>(),
                    )
                {
                    authority.domain_overrides =
                        collector_modules::music::carry_over_disc_assignments(
                            authority.domain_overrides.as_ref(),
                            &prev_release,
                            &target_release,
                        )
                        .map_err(Error::from)?;
                }
            }
        }
        MetadataAuthorityChange::ClearSelectedCandidate => {
            authority.selected_candidate = None;
            authority.detached = false;
        }
        MetadataAuthorityChange::DetachMatch { include_discogs } => {
            authority.selected_candidate = None;
            authority.detached = true;
            if *include_discogs {
                authority.domain_overrides = collector_modules::music::clear_discogs_release_id(
                    authority.domain_overrides.as_ref(),
                )
                .map_err(Error::from)?;
            }
        }
        MetadataAuthorityChange::ClearDiscogsLink => {
            authority.domain_overrides = collector_modules::music::clear_discogs_release_id(
                authority.domain_overrides.as_ref(),
            )
            .map_err(Error::from)?;
        }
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

pub(super) fn set_field_override(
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
pub(super) fn same_album_artwork(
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
    automatic_metadata_candidate_for_source(candidates, language, None)
}

pub(super) fn candidate_musicbrainz_release_kind(
    candidate: &MetadataCandidateObservation,
) -> Option<collector_modules::music::MusicBrainzReleaseKind> {
    if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return None;
    }
    let release = candidate
        .observation
        .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
        .ok()?;
    if release.validate().is_err() || release.release_id != candidate.identity.provider_record_id {
        return None;
    }
    release.release_kind()
}

pub(super) fn release_kind_matches_source(
    kind: Option<collector_modules::music::MusicBrainzReleaseKind>,
    source: crate::ImportedMusicSource,
) -> bool {
    matches!(
        (kind, source),
        (
            Some(collector_modules::music::MusicBrainzReleaseKind::PhysicalCd),
            crate::ImportedMusicSource::PhysicalDisc
        ) | (
            Some(collector_modules::music::MusicBrainzReleaseKind::DigitalOnly),
            crate::ImportedMusicSource::DigitalFiles
        )
    )
}

pub fn automatic_metadata_candidate_for_source<'a>(
    candidates: &'a [MetadataCandidateObservation],
    language: &str,
    music_source: Option<crate::ImportedMusicSource>,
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
    if lacks_album_identity(best) || alternatives.iter().any(|other| lacks_album_identity(other)) {
        return (None, Some(crate::review_reasons::INCOMPLETE_MATCH));
    }
    if let Some(source) = music_source
        && best.identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
    {
        let tied = eligible
            .iter()
            .copied()
            .filter(|candidate| {
                candidate.strength == best.strength
                    && candidate.provider_priority == best.provider_priority
            })
            .collect::<Vec<_>>();
        if let Some(chosen) = disambiguate_musicbrainz_by_source(&tied, language, source) {
            return (Some(chosen), None);
        }
    }
    (None, Some(crate::review_reasons::SEVERAL_MATCHES))
}

/// When tied MusicBrainz albums split cleanly between physical CD and
/// digital-only releases (no unknown/other-format album) and exactly one album
/// matches the imported source kind, select its best candidate automatically.
fn disambiguate_musicbrainz_by_source<'a>(
    tied: &[&'a MetadataCandidateObservation],
    language: &str,
    source: crate::ImportedMusicSource,
) -> Option<&'a MetadataCandidateObservation> {
    use collector_modules::music::MusicBrainzReleaseKind;
    let mut by_album: BTreeMap<String, Vec<&'a MetadataCandidateObservation>> = BTreeMap::new();
    for &candidate in tied {
        if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
            return None;
        }
        let release = candidate
            .observation
            .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
            .ok()?;
        let group = release.release_group_id?;
        by_album.entry(group).or_default().push(candidate);
    }
    let (wanted, opposite) = match source {
        crate::ImportedMusicSource::PhysicalDisc => (
            MusicBrainzReleaseKind::PhysicalCd,
            MusicBrainzReleaseKind::DigitalOnly,
        ),
        crate::ImportedMusicSource::DigitalFiles => (
            MusicBrainzReleaseKind::DigitalOnly,
            MusicBrainzReleaseKind::PhysicalCd,
        ),
    };
    let mut matching_album: Option<Vec<&'a MetadataCandidateObservation>> = None;
    let mut opposite_count = 0usize;
    for group in by_album.into_values() {
        let mut kinds = group
            .iter()
            .map(|candidate| candidate_musicbrainz_release_kind(candidate));
        let first = kinds.next()??;
        if !kinds.all(|k| k == Some(first)) {
            return None;
        }
        if first == wanted {
            if matching_album.is_some() {
                return None;
            }
            matching_album = Some(group);
        } else if first == opposite {
            opposite_count += 1;
        } else {
            return None;
        }
    }
    if opposite_count == 0 {
        return None;
    }
    matching_album?
        .into_iter()
        .max_by(|left, right| compare_candidate(left, right, language))
}

pub(super) fn compare_candidate(
    left: &MetadataCandidateObservation,
    right: &MetadataCandidateObservation,
    preferred_language: &str,
) -> Ordering {
    policy_rank(left, preferred_language)
        .cmp(&policy_rank(right, preferred_language))
        .then_with(|| right.identity.cmp(&left.identity))
}

pub(super) fn policy_rank(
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

pub(super) fn language_matches(language: &str, preferred: &str) -> bool {
    language.eq_ignore_ascii_case(preferred)
        || language
            .split('-')
            .next()
            .zip(preferred.split('-').next())
            .is_some_and(|(language, preferred)| language.eq_ignore_ascii_case(preferred))
}

pub(super) fn legacy_observation_id(item: ItemId) -> ObservationId {
    let digest = Sha256::digest(format!("junk-collector:legacy-metadata:{}", item).as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    ObservationId(uuid::Uuid::from_bytes(bytes))
}

pub(super) fn provider_observation_id(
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

pub(super) fn json_or_snapshot_reference(
    snapshot: &crate::SnapshotRecord,
    bytes: Vec<u8>,
) -> RawJson {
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
    if authority.detached {
        return Ok(Vec::new());
    }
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
    if let (Some(chosen), None) =
        automatic_metadata_candidate_for_source(&eligible, "en", imported_music_source(item))
    {
        let chosen = chosen.clone();
        return Ok(eligible
            .into_iter()
            .filter(|candidate| same_metadata_album(&chosen, candidate))
            .collect());
    }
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
