//! Rebuildable music credit projection policy and viewer-safe credit browsing.
//! Never opens media payloads; role grouping and person keys live here, not in
//! the storage adapter.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

pub use collector_api_types::{
    MusicCreditEntriesQuery, MusicCreditEntry, MusicCreditPeopleQuery, MusicCreditPerson,
    MusicCreditTrackHit,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicCreditRow {
    pub collection_id: CollectionId,
    pub item_id: ItemId,
    pub disc: u16,
    pub track: u16,
    pub role: String,
    pub role_label: String,
    pub person_key: String,
    pub display_name: String,
    pub display_name_key: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicCreditMatchRow {
    pub item_id: ItemId,
    pub disc: u16,
    pub track: u16,
    pub role: String,
    pub detail: String,
    pub exact_match: bool,
}

pub fn credit_person_key(entity_id: Option<&str>, name: &str) -> String {
    if let Some(id) = entity_id.map(str::trim).filter(|s| !s.is_empty()) {
        id.to_owned()
    } else {
        format!("name:{}", normalized_music_search(name))
    }
}

pub fn label_person_key(label_id: Option<&str>, name: &str) -> String {
    if let Some(id) = label_id.map(str::trim).filter(|s| !s.is_empty()) {
        format!("musicbrainz-label:{id}")
    } else {
        format!("label:{}", normalized_music_search(name))
    }
}

pub fn artist_person_key(artist_ids: &[String], name: &str) -> String {
    if artist_ids.len() == 1 && !artist_ids[0].trim().is_empty() {
        format!("musicbrainz:{}", artist_ids[0].trim())
    } else {
        format!("artist:{}", normalized_music_search(name))
    }
}

fn adopted_musicbrainz(
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
) -> Option<collector_modules::music::MusicBrainzReleaseObservation> {
    let display = display.filter(|v| v.resolution != MetadataResolutionKind::Tentative)?;
    let candidate = candidates
        .iter()
        .find(|v| Some(&v.identity) == display.candidate.as_ref())?;
    if candidate.identity.provider.0 != collector_modules::music::MUSICBRAINZ_PROVIDER_ID {
        return None;
    }
    candidate
        .observation
        .parse::<collector_modules::music::MusicBrainzReleaseObservation>()
        .ok()
}

pub fn discogs_detached_from_domain_overrides(raw: Option<&ModuleData>) -> bool {
    raw.and_then(|v| v.payload.parse::<serde_json::Value>().ok())
        .and_then(|v| v.get("discogs_detached").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

pub fn discogs_release_id_from_domain_overrides(raw: Option<&ModuleData>) -> Option<String> {
    if discogs_detached_from_domain_overrides(raw) {
        return None;
    }
    raw.and_then(|v| v.payload.parse::<serde_json::Value>().ok())
        .and_then(|v| {
            v.get("discogs_release_id")
                .and_then(|id| id.as_str())
                .and_then(collector_modules::music::parse_discogs_release_id)
        })
}

pub fn discogs_release_id_from_musicbrainz(
    release: &collector_modules::music::MusicBrainzReleaseObservation,
) -> Option<String> {
    release.external_urls.iter().find_map(|link| {
        if link.kind.eq_ignore_ascii_case("discogs") || link.url.contains("discogs.com") {
            collector_modules::music::parse_discogs_release_id(&link.url)
        } else {
            None
        }
    })
}

/// Single source of truth for which MusicBrainz and supplemental Discogs releases
/// an album actively uses. Shared by Overview, Tracks, Credits, Search, Maintenance,
/// and Edition preview so every surface agrees.
#[derive(Clone, Debug, Default)]
pub struct AdoptedMusicContext {
    pub musicbrainz: Option<collector_modules::music::MusicBrainzReleaseObservation>,
    pub discogs_id: Option<String>,
    pub discogs_detached: bool,
    pub discogs: Option<collector_modules::music::DiscogsReleaseObservation>,
}

pub fn resolve_adopted_music_context(
    domain_overrides: Option<&ModuleData>,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
) -> AdoptedMusicContext {
    let musicbrainz = adopted_musicbrainz(display, candidates);
    let discogs_detached = discogs_detached_from_domain_overrides(domain_overrides);
    if discogs_detached {
        return AdoptedMusicContext {
            musicbrainz,
            discogs_id: None,
            discogs_detached: true,
            discogs: None,
        };
    }
    let explicit_discogs_id = discogs_release_id_from_domain_overrides(domain_overrides);
    let (discogs_id, discogs) = active_discogs_release(
        explicit_discogs_id.as_deref(),
        musicbrainz.as_ref(),
        candidates,
    );
    AdoptedMusicContext {
        musicbrainz,
        discogs_id,
        discogs_detached: false,
        discogs,
    }
}

/// Resolve the active supplemental Discogs release ID (explicit `domain_overrides` link
/// takes precedence over an auto-discovered MusicBrainz Discogs URL) and its fetched
/// `DiscogsReleaseObservation` candidate if present.
pub fn active_discogs_release(
    explicit_discogs_id: Option<&str>,
    mb: Option<&collector_modules::music::MusicBrainzReleaseObservation>,
    candidates: &[MetadataCandidateObservation],
) -> (
    Option<String>,
    Option<collector_modules::music::DiscogsReleaseObservation>,
) {
    let linked_id = explicit_discogs_id
        .and_then(collector_modules::music::parse_discogs_release_id)
        .or_else(|| mb.and_then(discogs_release_id_from_musicbrainz));
    let fetched = linked_id.as_deref().and_then(|id| {
        candidates
            .iter()
            .rev()
            .find(|c| {
                c.identity.provider.0 == collector_modules::music::DISCOGS_PROVIDER_ID
                    && c.identity.provider_record_id == id
            })
            .and_then(|c| {
                c.observation
                    .parse::<collector_modules::music::DiscogsReleaseObservation>()
                    .ok()
            })
    });
    (linked_id, fetched)
}

/// Derive the rebuildable credit rows for one music item.
/// Returns rows for album-level credits (`disc=0, track=0`), track-level credits,
/// labels (`role="label"`), and album artist (`role="artist"`).
pub fn music_credits_projection(
    item: &Item,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
    artist_override: Option<&str>,
) -> Vec<MusicCreditRow> {
    music_credits_projection_with_discogs(item, display, candidates, artist_override, None)
}

pub fn music_credits_projection_with_discogs(
    item: &Item,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
    artist_override: Option<&str>,
    domain_overrides: Option<&ModuleData>,
) -> Vec<MusicCreditRow> {
    if item.deleted || item.domain.module.0 != "org.junk.music" || item.domain.schema_version != 1 {
        return Vec::new();
    }
    let manual = item
        .domain
        .payload
        .parse::<collector_modules::music::MusicItemData>()
        .ok();
    let release = adopted_musicbrainz(display, candidates);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::<(u16, u16, String, String)>::new();
    let mut push = |disc: u16,
                    track: u16,
                    role: String,
                    role_label: String,
                    person_key: String,
                    display_name: String,
                    detail: String| {
        let trimmed = display_name.trim();
        if trimmed.is_empty() || person_key.is_empty() {
            return;
        }
        if !seen.insert((disc, track, role.clone(), person_key.clone())) {
            return;
        }
        rows.push(MusicCreditRow {
            collection_id: item.collection_id,
            item_id: item.id,
            disc,
            track,
            role,
            role_label,
            person_key,
            display_name: trimmed.to_owned(),
            display_name_key: normalized_music_search(trimmed),
            detail,
        });
    };

    // Album artist (override > manual > provider/subtitle)
    let (_, album_artist) = music_search_labels(item, display, artist_override);
    if !album_artist.trim().is_empty() {
        let artist_ids = if artist_override.is_none()
            && manual.as_ref().and_then(|d| d.artist.as_deref()).is_none()
        {
            release
                .as_ref()
                .map(|r| r.artist_ids.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        };
        push(
            0,
            0,
            "artist".into(),
            "Artist".into(),
            artist_person_key(artist_ids, &album_artist),
            album_artist,
            String::new(),
        );
    }

    // Labels (manual label wins over provider labels)
    let manual_label = manual
        .as_ref()
        .and_then(|d| d.label.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(label) = manual_label {
        push(
            0,
            0,
            "label".into(),
            "Label".into(),
            label_person_key(None, label),
            label.to_owned(),
            String::new(),
        );
    } else if let Some(release) = &release {
        for label in &release.labels {
            if !label.name.trim().is_empty() {
                push(
                    0,
                    0,
                    "label".into(),
                    "Label".into(),
                    label_person_key(label.label_id.as_deref(), &label.name),
                    label.name.clone(),
                    label.catalog_number.clone().unwrap_or_default(),
                );
            }
        }
    }

    // Release-level and track-level credits from adopted MusicBrainz release
    if let Some(release) = &release {
        for credit in &release.credits {
            let role = serde_json::to_value(credit.role)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "other".into());
            push(
                0,
                0,
                role,
                credit.role.label().into(),
                credit_person_key(credit.entity_id.as_deref(), &credit.name),
                credit.name.clone(),
                credit.detail.clone().unwrap_or_default(),
            );
        }
        for medium in &release.media {
            for track in &medium.tracks {
                for credit in &track.credits {
                    let role = serde_json::to_value(credit.role)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "other".into());
                    push(
                        medium.position,
                        track.position,
                        role,
                        credit.role.label().into(),
                        credit_person_key(credit.entity_id.as_deref(), &credit.name),
                        credit.name.clone(),
                        credit.detail.clone().unwrap_or_default(),
                    );
                }
            }
        }
    }

    // Supplemental Discogs credits and labels (strict track-count equality for per-track credits).
    // Deduplicate against already-projected MusicBrainz rows by normalized name so MusicBrainz's
    // canonical entity/label keys win and Library Credits never lists the same person/label twice.
    drop(push);
    let ctx = resolve_adopted_music_context(domain_overrides, display, candidates);
    if let Some(discogs) = ctx.discogs {
        let mut seen_label_names: BTreeSet<String> = rows
            .iter()
            .filter(|r| r.role == "label")
            .map(|r| r.display_name_key.clone())
            .collect();
        let mut seen_credit_names: BTreeSet<(u16, u16, String, String)> = rows
            .iter()
            .filter(|r| r.role != "label" && r.role != "artist")
            .map(|r| (r.disc, r.track, r.role.clone(), r.display_name_key.clone()))
            .collect();
        let mut push_discogs = |disc: u16,
                                track: u16,
                                role: String,
                                role_label: String,
                                person_key: String,
                                display_name: String,
                                detail: String| {
            let trimmed = display_name.trim();
            if trimmed.is_empty() {
                return;
            }
            let display_name_key = normalized_music_search(trimmed);
            rows.push(MusicCreditRow {
                collection_id: item.collection_id,
                item_id: item.id,
                disc,
                track,
                role,
                role_label,
                person_key,
                display_name: trimmed.to_owned(),
                display_name_key,
                detail: detail.trim().to_owned(),
            });
        };
        if manual_label.is_none() {
            for label in &discogs.labels {
                let norm = normalized_music_search(&label.name);
                if !label.name.trim().is_empty() && seen_label_names.insert(norm) {
                    push_discogs(
                        0,
                        0,
                        "label".into(),
                        "Label".into(),
                        label_person_key(label.label_id.as_deref(), &label.name),
                        label.name.clone(),
                        label.catalog_number.clone().unwrap_or_default(),
                    );
                }
            }
        }
        for credit in &discogs.credits {
            let role = serde_json::to_value(credit.role)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "other".into());
            let norm = normalized_music_search(&credit.name);
            if seen_credit_names.insert((0, 0, role.clone(), norm)) {
                push_discogs(
                    0,
                    0,
                    role,
                    credit.role.label().into(),
                    credit_person_key(credit.entity_id.as_deref(), &credit.name),
                    credit.name.clone(),
                    credit.detail.clone().unwrap_or_default(),
                );
            }
        }
        if let Some(mb_release) = &release {
            let mb_slots: Vec<(u16, u16)> = mb_release
                .media
                .iter()
                .flat_map(|m| m.tracks.iter().map(move |t| (m.position, t.position)))
                .collect();
            if !mb_slots.is_empty() && mb_slots.len() == discogs.tracks.len() {
                for ((disc, track_pos), dtrack) in mb_slots.into_iter().zip(&discogs.tracks) {
                    for credit in &dtrack.credits {
                        let role = serde_json::to_value(credit.role)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_else(|| "other".into());
                        let norm = normalized_music_search(&credit.name);
                        if seen_credit_names.insert((disc, track_pos, role.clone(), norm)) {
                            push_discogs(
                                disc,
                                track_pos,
                                role,
                                credit.role.label().into(),
                                credit_person_key(credit.entity_id.as_deref(), &credit.name),
                                credit.name.clone(),
                                credit.detail.clone().unwrap_or_default(),
                            );
                        }
                    }
                }
            }
        }
    }
    rows
}

/// Extra searchable text for the FTS `search` index: credit names, labels and
/// catalog numbers so Library search matches producers, composers and labels.
pub fn music_search_extra_text(
    item: &Item,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
) -> String {
    music_search_extra_text_with_discogs(item, display, candidates, None)
}

pub fn music_search_extra_text_with_discogs(
    item: &Item,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
    domain_overrides: Option<&ModuleData>,
) -> String {
    if item.deleted || item.domain.module.0 != "org.junk.music" || item.domain.schema_version != 1 {
        return String::new();
    }
    let mut terms = BTreeSet::<String>::new();
    let manual_label = item
        .domain
        .payload
        .parse::<collector_modules::music::MusicItemData>()
        .ok()
        .and_then(|data| data.label.filter(|s| !s.trim().is_empty()));
    if let Some(label) = &manual_label {
        terms.insert(label.clone());
    }
    let mb = adopted_musicbrainz(display, candidates);
    if let Some(release) = &mb {
        if manual_label.is_none() {
            for label in &release.labels {
                if !label.name.trim().is_empty() {
                    terms.insert(label.name.clone());
                }
                if let Some(cat) = &label.catalog_number
                    && !cat.trim().is_empty()
                {
                    terms.insert(cat.clone());
                }
            }
        }
        for credit in &release.credits {
            terms.insert(credit.name.clone());
        }
        for medium in &release.media {
            for track in &medium.tracks {
                if let Some(artist) = &track.artist_credit
                    && !artist.trim().is_empty()
                {
                    terms.insert(artist.clone());
                }
                for credit in &track.credits {
                    terms.insert(credit.name.clone());
                }
            }
        }
    }
    let ctx = resolve_adopted_music_context(domain_overrides, display, candidates);
    if let Some(discogs) = ctx.discogs {
        if manual_label.is_none() {
            for label in &discogs.labels {
                if !label.name.trim().is_empty() {
                    terms.insert(label.name.clone());
                }
                if let Some(cat) = &label.catalog_number
                    && !cat.trim().is_empty()
                {
                    terms.insert(cat.clone());
                }
            }
        }
        for credit in &discogs.credits {
            terms.insert(credit.name.clone());
        }
        if let Some(mb_release) = &mb {
            let mb_track_count: usize = mb_release.media.iter().map(|m| m.tracks.len()).sum();
            if mb_track_count > 0 && mb_track_count == discogs.tracks.len() {
                for track in &discogs.tracks {
                    for credit in &track.credits {
                        terms.insert(credit.name.clone());
                    }
                }
            }
        }
    }
    terms.into_iter().collect::<Vec<_>>().join(" ")
}

impl CollectionService {
    pub(crate) fn adopted_music_context(
        &self,
        item: &Item,
        display: Option<&ResolvedMetadataDisplay>,
    ) -> Result<AdoptedMusicContext> {
        let candidates = self
            .processing
            .metadata_candidates(item.collection_id, item.id)?;
        let authority = self
            .processing
            .metadata_authority(item.collection_id, item.id)?;
        let effective_display = display.or_else(|| {
            authority
                .as_ref()
                .and_then(|record| record.display.as_ref())
        });
        Ok(resolve_adopted_music_context(
            authority
                .as_ref()
                .and_then(|record| record.authority.domain_overrides.as_ref()),
            effective_display,
            &candidates,
        ))
    }

    pub fn music_credit_people(
        &self,
        actor: &Principal,
        collection: CollectionId,
        query: MusicCreditPeopleQuery,
    ) -> Result<Page<MusicCreditPerson>> {
        self.authorize(actor, collection, Action::Browse)?;
        self.reader
            .music_credit_people(collection, actor.user_id, query)
    }

    pub fn music_credit_entries(
        &self,
        actor: &Principal,
        collection: CollectionId,
        query: MusicCreditEntriesQuery,
    ) -> Result<Page<MusicCreditEntry>> {
        self.authorize(actor, collection, Action::Browse)?;
        if query.person_key.trim().is_empty() || query.person_key.len() > 256 {
            return Err(Error::Invalid("invalid credit person key".into()));
        }
        let page = self
            .reader
            .music_credit_entries(collection, actor.user_id, &query)?;
        let mut by_item = Vec::<(ItemId, Vec<MusicCreditMatchRow>)>::new();
        for row in page.items {
            if let Some((_, list)) = by_item.iter_mut().find(|(id, _)| *id == row.item_id) {
                list.push(row);
            } else {
                by_item.push((row.item_id, vec![row]));
            }
        }
        let mut entries = Vec::with_capacity(by_item.len());
        for (item_id, rows) in by_item {
            let item = self.reader.item(item_id)?;
            if item.collection_id != collection || item.deleted {
                continue;
            }
            let effective = self.effective_metadata_for_user(&item, actor.user_id)?;
            let availability = self.music_track_availability_recorded(actor.user_id, &item)?;
            let release = self.adopted_musicbrainz_release(&item, &effective)?;
            let mut avail_per_disc = BTreeMap::<u16, BTreeSet<u16>>::new();
            for avail in availability.iter().filter(|a| a.primary_playback()) {
                avail_per_disc
                    .entry(avail.disc_position.unwrap_or(1))
                    .or_default()
                    .insert(avail.display_position.unwrap_or(avail.track_position));
            }
            let name_match_only = !rows.iter().any(|r| r.exact_match);
            let mut album_credit = false;
            let mut album_detail = None;
            let mut track_hits = BTreeMap::<(u16, u16), MusicCreditTrackHit>::new();
            for row in rows {
                if row.disc == 0 && row.track == 0 {
                    album_credit = true;
                    if album_detail.is_none() && !row.detail.is_empty() {
                        album_detail = Some(row.detail);
                    }
                    continue;
                }
                let mb_medium = release
                    .as_ref()
                    .and_then(|rel| rel.media.iter().find(|m| m.position == row.disc));
                let mb_title = mb_medium
                    .and_then(|m| m.tracks.iter().find(|t| t.position == row.track))
                    .map(|t| t.title.clone());
                let disc_counts_match = mb_medium.is_some_and(|m| {
                    avail_per_disc
                        .get(&row.disc)
                        .is_some_and(|set| set.len() == m.tracks.len())
                });
                let sources: Vec<_> = availability
                    .iter()
                    .filter(|avail| {
                        avail.primary_playback()
                            && avail.disc_position.unwrap_or(1) == row.disc
                            && avail.display_position.unwrap_or(avail.track_position) == row.track
                            && (disc_counts_match
                                || mb_title.as_deref().is_some_and(|t| {
                                    t.trim().eq_ignore_ascii_case(avail.title.trim())
                                }))
                    })
                    .cloned()
                    .collect();
                // On entries with attached audio, skip unmapped discs from multi-disc
                // releases so single-disc entries don't list the other disc's tracks.
                if !availability.is_empty()
                    && sources.is_empty()
                    && !avail_per_disc.contains_key(&row.disc)
                {
                    continue;
                }
                let title = sources
                    .first()
                    .map(|s| s.title.clone())
                    .or(mb_title)
                    .unwrap_or_else(|| format!("Track {:02}", row.track));
                track_hits
                    .entry((row.disc, row.track))
                    .or_insert_with(|| MusicCreditTrackHit {
                        disc_position: row.disc,
                        track_position: row.track,
                        title,
                        detail: (!row.detail.is_empty()).then_some(row.detail),
                        sources,
                    });
            }
            if !album_credit && track_hits.is_empty() {
                continue;
            }
            entries.push(MusicCreditEntry {
                item_id,
                collection_id: collection,
                album_title: effective.title.value,
                album_artist: effective
                    .subtitle
                    .map(|v| v.value)
                    .unwrap_or_else(|| item.subtitle.clone()),
                artwork: effective.artwork,
                album_credit,
                album_detail,
                name_match_only,
                tracks: track_hits.into_values().collect(),
            });
        }
        Ok(Page {
            items: entries,
            next_cursor: page.next_cursor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector_modules::music::*;

    #[test]
    fn projects_album_and_track_credits_labels_and_extra_search_terms() {
        let mut item = Item {
            purchase_orders: vec![],
            lifecycle: Default::default(),
            id: ItemId::new(),
            collection_id: CollectionId::new(),
            revision: Revision(1),
            title: "Low".into(),
            subtitle: "David Bowie".into(),
            identity_link: ItemIdentityLink::None,
            domain: ModuleData {
                module: ModuleId("org.junk.music".into()),
                schema_version: 1,
                payload: RawJson::from_value(serde_json::json!({
                    "artist": "David Bowie",
                    "label": null,
                    "release_year": null,
                    "tracks": []
                })),
            },
            identity: IdentityState::Unidentified,
            translations: vec![],
            identifiers: vec![],
            specimens: vec![],
            wishlist: false,
            captures: vec![],
            assets: vec![],
            metadata: MetadataState::default(),
            deleted: false,
            updated_at: chrono::Utc::now(),
        };
        let release = MusicBrainzReleaseObservation {
            release_id: "00000000-0000-4000-8000-000000000001".into(),
            title: "Low".into(),
            artist_credit: Some("David Bowie".into()),
            artist_ids: vec!["00000000-0000-4000-8000-000000000010".into()],
            details_fetched: true,
            labels: vec![MusicReleaseLabel {
                name: "Parlophone".into(),
                catalog_number: Some("DBXL 2".into()),
                label_id: Some("00000000-0000-4000-8000-000000000030".into()),
            }],
            credits: vec![MusicCredit {
                role: CreditRole::Producer,
                name: "Tony Visconti".into(),
                sort_name: None,
                entity_id: Some("musicbrainz:00000000-0000-4000-8000-000000000040".into()),
                detail: Some("co".into()),
            }],
            media: vec![MusicBrainzMediumObservation {
                position: 1,
                format: Some("CD".into()),
                disc_ids: vec![],
                tracks: vec![MusicBrainzTrackObservation {
                    position: 1,
                    title: "Warszawa".into(),
                    credits: vec![MusicCredit {
                        role: CreditRole::Composer,
                        name: "Brian Eno".into(),
                        sort_name: None,
                        entity_id: Some("musicbrainz:00000000-0000-4000-8000-000000000080".into()),
                        detail: None,
                    }],
                    ..Default::default()
                }],
            }],
            ..Default::default()
        };
        let identity = MetadataCandidateIdentity {
            provider: ModuleId(MUSICBRAINZ_PROVIDER_ID.into()),
            provider_record_id: release.release_id.clone(),
            provider_record_version: Some("v5".into()),
        };
        let candidate = MetadataCandidateObservation {
            identity: identity.clone(),
            title: MetadataText {
                value: "Low".into(),
                language: None,
            },
            subtitle: Some(MetadataText {
                value: "David Bowie".into(),
                language: None,
            }),
            artwork: None,
            complete_identity: true,
            strength: MatchStrength::Identifier,
            provider_priority: 20,
            observation: RawJson::from_value(serde_json::to_value(&release).unwrap()),
        };
        let display = ResolvedMetadataDisplay {
            resolution: MetadataResolutionKind::Selected,
            candidate: Some(identity),
            title: ResolvedMetadataText {
                value: "Low".into(),
                language: None,
                source: MetadataValueSource::Provisional,
            },
            subtitle: None,
            artwork: None,
            domain_fields: BTreeMap::new(),
        };

        let rows = music_credits_projection(
            &item,
            Some(&display),
            std::slice::from_ref(&candidate),
            None,
        );
        assert!(rows.iter().any(|r| r.role == "producer"
            && r.display_name == "Tony Visconti"
            && r.disc == 0
            && r.track == 0));
        assert!(rows.iter().any(|r| r.role == "composer"
            && r.display_name == "Brian Eno"
            && r.disc == 1
            && r.track == 1));
        assert!(
            rows.iter()
                .any(|r| r.role == "label" && r.display_name == "Parlophone")
        );

        let extra =
            music_search_extra_text(&item, Some(&display), std::slice::from_ref(&candidate));
        assert!(extra.contains("Tony Visconti"));
        assert!(extra.contains("Brian Eno"));
        assert!(extra.contains("Parlophone"));
        assert!(extra.contains("DBXL 2"));

        // Manual label overrides MusicBrainz label in the credit projection.
        item.domain.payload = RawJson::from_value(serde_json::json!({
            "artist": "David Bowie",
            "label": "Custom Press",
            "release_year": null,
            "tracks": []
        }));
        let overridden = music_credits_projection(&item, Some(&display), &[candidate], None);
        assert!(
            overridden
                .iter()
                .any(|r| r.role == "label" && r.display_name == "Custom Press")
        );
        assert!(
            !overridden
                .iter()
                .any(|r| r.role == "label" && r.display_name == "Parlophone")
        );
    }
}
