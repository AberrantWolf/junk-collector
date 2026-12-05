use super::*;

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
            music_source: None,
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
            music_source: None,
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

    #[test]
    fn v5_release_details_advance_older_v4_candidate_without_regressing() {
        let make = |strength, obs: serde_json::Value| MetadataCandidateObservation {
            identity: MetadataCandidateIdentity {
                provider: ModuleId(collector_modules::music::MUSICBRAINZ_PROVIDER_ID.into()),
                provider_record_id: "00000000-0000-4000-8000-000000000001".into(),
                provider_record_version: Some("v".into()),
            },
            title: MetadataText {
                value: "Low".into(),
                language: None,
            },
            subtitle: None,
            artwork: None,
            complete_identity: true,
            strength,
            provider_priority: 20,
            observation: RawJson::from_value(obs),
        };
        let v4 = make(
            MatchStrength::DiscLayout,
            serde_json::json!({
                "release_id": "00000000-0000-4000-8000-000000000001",
                "title": "Low",
                "artist_ids": [],
                "disc_ids": ["d1"],
                "media": [{"position": 1, "format": "CD", "disc_ids": ["d1"], "tracks": [{"position": 1, "title": "Warszawa", "length_ms": 383000}]}]
            }),
        );
        let v5 = make(
            MatchStrength::Identifier,
            serde_json::json!({
                "release_id": "00000000-0000-4000-8000-000000000001",
                "title": "Low",
                "artist_ids": [],
                "disc_ids": ["d1"],
                "details_fetched": true,
                "date": "2017-09-29",
                "labels": [{"name": "Parlophone", "catalog_number": "DBXL 2"}],
                "media": [{"position": 1, "format": "CD", "disc_ids": ["d1"], "tracks": [{"position": 1, "title": "Warszawa", "length_ms": 383000, "credits": [{"role": "composer", "name": "Brian Eno"}]}]}]
            }),
        );
        assert!(super::super::resolution::metadata_candidate_adds_track_lengths(&v4, &v5));
        // Never regress from v5 back to v4.
        assert!(!super::super::resolution::metadata_candidate_adds_track_lengths(&v5, &v4));
    }
}
