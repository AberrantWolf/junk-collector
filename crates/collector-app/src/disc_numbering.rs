//! Disc numbers for albums made of several imports (folders imported
//! separately and then grouped). The rules live in
//! `collector_modules::music::number_album_discs`; this applies them to an
//! entry's saved choices, and tells Review when a person has to decide.
use crate::*;
use collector_modules::disc_audio::TrackMetadataOverride;
use collector_modules::music::{DiscImport, DiscNumbering, MusicMetadataOverrides};
use std::collections::{BTreeMap, BTreeSet};

/// One import of an album, as disc numbering sees it.
#[derive(Clone, Debug)]
pub struct DiscSource {
    pub id: RepresentationId,
    pub import_id: Option<ImportId>,
    /// The import folder's name, when known.
    pub name: Option<String>,
    /// Where the person saw it in the list of folders, when known.
    pub order: Option<u32>,
    /// Each analysed track: its position and the disc number its tag or
    /// subfolder records, if any.
    pub tracks: Vec<(u16, Option<u16>)>,
}

/// One import of an album that needs a disc number, for the "Number the
/// discs" form: what is known and what is suggested.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct DiscChoice {
    pub source_representation_id: RepresentationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_id: Option<ImportId>,
    /// The import folder's name, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub tracks: u32,
    /// The disc number it has now, if it has one nobody contradicts.
    pub disc_position: Option<u16>,
    /// A number the folder name or listing order suggests, to prefill.
    pub suggested_disc_position: Option<u16>,
}

/// Read an entry's saved music choices strictly. An entry with choices this
/// server cannot read is refused rather than rewritten, so nothing it saved
/// is lost.
pub(crate) fn read_music_overrides(data: Option<&ModuleData>) -> Result<MusicMetadataOverrides> {
    match data {
        None => Ok(MusicMetadataOverrides::default()),
        Some(value) => value.payload.parse::<MusicMetadataOverrides>().map_err(|_| {
            Error::Unavailable(
                "This album's saved track choices can't be read by this version, so its discs can't be numbered here."
                    .into(),
            )
        }),
    }
}

fn chosen(source: &DiscSource, overrides: &MusicMetadataOverrides) -> Option<u16> {
    overrides.track_overrides.iter().find_map(|edit| {
        (edit.source_representation_id == source.id
            && source
                .tracks
                .iter()
                .any(|(position, _)| *position == edit.track_position))
        .then_some(edit.disc_position)
        .flatten()
    })
}

fn imports(sources: &[DiscSource], overrides: &MusicMetadataOverrides) -> Vec<DiscImport> {
    sources
        .iter()
        .map(|source| DiscImport {
            name: source.name.clone(),
            order: source.order,
            chosen: chosen(source, overrides),
            recorded: source.tracks.iter().map(|(_, disc)| *disc).collect(),
        })
        .collect()
}

/// How the album's imports get their disc numbers now.
pub(crate) fn plan(
    sources: &[DiscSource],
    overrides: &MusicMetadataOverrides,
    use_order: bool,
) -> DiscNumbering {
    collector_modules::music::number_album_discs(&imports(sources, overrides), use_order)
}

/// Whether the album can't play as a whole for want of disc numbers: some
/// import has no number of its own that no other import contradicts.
pub fn discs_unnumbered(sources: &[DiscSource], overrides: &MusicMetadataOverrides) -> bool {
    let plan = plan(sources, overrides, false);
    !plan.assign.is_empty() || !plan.open.is_empty()
}

/// The imports a person must number, with what is known and suggested.
pub fn disc_choices(sources: &[DiscSource], overrides: &MusicMetadataOverrides) -> Vec<DiscChoice> {
    let plan = plan(sources, overrides, false);
    sources
        .iter()
        .enumerate()
        .map(|(index, source)| DiscChoice {
            source_representation_id: source.id,
            import_id: source.import_id,
            folder: source.name.clone(),
            tracks: source.tracks.len() as u32,
            disc_position: plan
                .settled
                .get(&index)
                .filter(|discs| discs.len() == 1)
                .and_then(|discs| discs.first().copied()),
            suggested_disc_position: plan
                .assign
                .get(&index)
                .copied()
                .or_else(|| plan.open.get(&index).copied().flatten()),
        })
        .collect()
}

fn write(overrides: &mut MusicMetadataOverrides, source: &DiscSource, disc: u16) -> bool {
    let mut changed = false;
    for (position, _) in &source.tracks {
        match overrides.track_overrides.iter_mut().find(|edit| {
            edit.source_representation_id == source.id && edit.track_position == *position
        }) {
            Some(edit) if edit.disc_position == Some(disc) => {}
            Some(edit) => {
                edit.disc_position = Some(disc);
                changed = true;
            }
            None => {
                overrides.track_overrides.push(TrackMetadataOverride {
                    album_selected: None,
                    source_representation_id: source.id,
                    track_position: *position,
                    title: None,
                    disc_position: Some(disc),
                    display_position: None,
                });
                changed = true;
            }
        }
    }
    changed
}

/// Number what the rules can number without guessing; `use_order` allows
/// the order the person saw the folders in. Returns whether anything changed.
pub(crate) fn number_automatically(
    overrides: &mut MusicMetadataOverrides,
    sources: &[DiscSource],
    use_order: bool,
) -> bool {
    let plan = plan(sources, overrides, use_order);
    let mut changed = false;
    for (index, disc) in plan.assign {
        changed |= write(overrides, &sources[index], disc);
    }
    changed
}

/// Write the numbers a person chose. Every named import must belong to the
/// album, and afterwards no two imports may share a disc, counting the
/// imports not named in this request.
pub(crate) fn number_explicitly(
    overrides: &mut MusicMetadataOverrides,
    sources: &[DiscSource],
    explicit: &[DiscNumber],
) -> Result<bool> {
    let mut seen = BTreeSet::new();
    let mut chosen_now = BTreeMap::new();
    for choice in explicit {
        let index = sources
            .iter()
            .position(|source| source.id == choice.source_representation_id)
            .ok_or_else(|| {
                Error::Invalid("That import is not one this album numbers by disc.".into())
            })?;
        if choice.disc_position == 0 || !seen.insert(index) {
            return Err(Error::Invalid(
                "Give each import one disc number, starting at 1.".into(),
            ));
        }
        chosen_now.insert(index, choice.disc_position);
    }
    // Imports not named here keep their numbers, chosen or from tags.
    let before = plan(sources, overrides, false);
    for (index, disc) in &chosen_now {
        if let Some((other, _)) = before.settled.iter().find(|(other, discs)| {
            !chosen_now.contains_key(other) && discs.contains(disc) && *other != index
        }) {
            return Err(Error::Invalid(format!(
                "Disc {disc} is already “{}”. Give each import its own disc.",
                sources[*other]
                    .name
                    .clone()
                    .unwrap_or_else(|| "another import".into())
            )));
        }
    }
    let mut next = overrides.clone();
    let mut changed = false;
    for (index, disc) in &chosen_now {
        changed |= write(&mut next, &sources[*index], *disc);
    }
    let after = plan(sources, &next, false);
    let mut owners = BTreeMap::<u16, usize>::new();
    for (index, discs) in &after.settled {
        for disc in discs {
            if let Some(other) = owners.insert(*disc, *index) {
                let name = |index: usize| {
                    sources[index]
                        .name
                        .clone()
                        .unwrap_or_else(|| "another import".into())
                };
                return Err(Error::Invalid(format!(
                    "Disc {disc} is given to both “{}” and “{}”. Give each import its own disc.",
                    name(other),
                    name(*index)
                )));
            }
        }
    }
    // A chosen number that loses to another import's tags is a clash too.
    for (index, disc) in &chosen_now {
        if !after
            .settled
            .get(index)
            .is_some_and(|discs| discs.contains(disc))
        {
            return Err(Error::Invalid(format!(
                "Disc {disc} is already another import's. Give each import its own disc."
            )));
        }
    }
    *overrides = next;
    Ok(changed)
}

/// The album's analysed digital imports, in import order, from what the
/// archive and private import rows record. Pure: callers supply the reads.
pub fn disc_sources(
    item: &Item,
    manifests: &BTreeMap<RepresentationId, collector_modules::music::files::FileTrackManifest>,
    imports: &crate::ImportOrigins,
) -> Vec<DiscSource> {
    let mut captures = item.captures.iter().collect::<Vec<_>>();
    captures.sort_by_key(|capture| (capture.created_at, capture.id));
    let mut sources = Vec::new();
    for capture in captures {
        for representation in capture
            .representations
            .iter()
            .filter(|representation| representation.source.is_none())
        {
            let Some(manifest) = manifests.get(&representation.id) else {
                continue;
            };
            let import = imports.get(&capture.id);
            sources.push(DiscSource {
                id: representation.id,
                import_id: import.map(|value| value.0),
                name: import.map(|value| value.1.clone()),
                order: import.and_then(|value| value.2),
                tracks: manifest
                    .tracks
                    .iter()
                    .map(|track| {
                        let name = representation
                            .files
                            .get(track.file_index)
                            .map_or("", |file| file.name.as_str());
                        (
                            track.position,
                            crate::file_music::recorded_file_disc(
                                name,
                                track.audio.tag("disc_number"),
                            ),
                        )
                    })
                    .collect(),
            });
        }
    }
    sources
}

impl CollectionService {
    /// The album's analysed digital imports with their folder names and
    /// listing order. Reads recorded analysis and private import rows only.
    pub(crate) fn music_disc_sources(&self, item: &Item) -> Result<Vec<DiscSource>> {
        let imports = self
            .provisional_imports
            .import_names_for_captures(&item.captures.iter().map(|c| c.id).collect::<Vec<_>>())?;
        let mut manifests = BTreeMap::new();
        for representation in item
            .captures
            .iter()
            .flat_map(|capture| &capture.representations)
            .filter(|representation| representation.source.is_none())
        {
            if let Some(manifest) =
                self.recorded_file_tracks(item.collection_id, representation.id)?
            {
                manifests.insert(representation.id, manifest);
            }
        }
        Ok(disc_sources(item, &manifests, &imports))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: u128, name: &str, discs: &[Option<u16>]) -> DiscSource {
        DiscSource {
            id: RepresentationId(uuid::Uuid::from_u128(id)),
            import_id: None,
            name: Some(name.into()),
            order: Some(id as u32),
            tracks: discs
                .iter()
                .enumerate()
                .map(|(index, disc)| (index as u16 + 1, *disc))
                .collect(),
        }
    }

    #[test]
    fn two_untagged_folders_get_numbers_from_their_names() {
        let sources = [
            source(1, "Night Songs (Disc 2)", &[None, None]),
            source(2, "Night Songs (Disc 1)", &[None]),
        ];
        let mut overrides = MusicMetadataOverrides::default();
        assert!(discs_unnumbered(&sources, &overrides));
        assert!(number_automatically(&mut overrides, &sources, false));
        assert!(!discs_unnumbered(&sources, &overrides));
        let disc = |id: u128| {
            overrides
                .track_overrides
                .iter()
                .filter(|edit| edit.source_representation_id.0 == uuid::Uuid::from_u128(id))
                .map(|edit| edit.disc_position)
                .collect::<Vec<_>>()
        };
        assert_eq!(disc(1), vec![Some(2), Some(2)]);
        assert_eq!(disc(2), vec![Some(1)]);
    }

    #[test]
    fn duplicate_numbers_are_refused_across_requests_and_tags() {
        let sources = [
            source(1, "A", &[None]),
            source(2, "B", &[None]),
            source(3, "C", &[Some(3)]),
        ];
        let mut overrides = MusicMetadataOverrides::default();
        let one = |id: u128, disc| DiscNumber {
            source_representation_id: RepresentationId(uuid::Uuid::from_u128(id)),
            disc_position: disc,
        };
        assert!(number_explicitly(&mut overrides, &sources, &[one(1, 1)]).unwrap());
        // B can't take A's disc in a later request.
        assert!(number_explicitly(&mut overrides, &sources, &[one(2, 1)]).is_err());
        // Nor C's disc, which its tags give.
        assert!(number_explicitly(&mut overrides, &sources, &[one(2, 3)]).is_err());
        assert!(number_explicitly(&mut overrides, &sources, &[one(2, 2)]).unwrap());
        assert!(!discs_unnumbered(&sources, &overrides));
    }

    #[test]
    fn unreadable_saved_choices_are_refused_not_replaced() {
        let saved = ModuleData {
            module: ModuleId("org.junk.music".into()),
            schema_version: 1,
            payload: RawJson::from_value(serde_json::json!({"a_newer_field": true})),
        };
        assert!(read_music_overrides(Some(&saved)).is_err());
        assert!(read_music_overrides(None).is_ok());
    }
}
