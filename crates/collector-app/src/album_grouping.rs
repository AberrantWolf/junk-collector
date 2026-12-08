//! Confirmed inventory grouping policy. Preview freezes every affected record;
//! the adapter publishes the resulting revisions as one archive commit.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupEntry {
    pub item_id: ItemId,
    pub expected_revision: Revision,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AlbumGroupChoices {
    pub title_from: Option<ItemId>,
    pub subtitle_from: Option<ItemId>,
    pub identity_from: Option<ItemId>,
    pub domain_from: Option<ItemId>,
    pub artwork_from: Option<ItemId>,
    #[serde(default)]
    pub assemblies: Vec<PhysicalSetAssembly>,
    #[serde(default)]
    pub disc_positions: Vec<GroupDiscPosition>,
    #[serde(default)]
    pub disc_assignments: Vec<GroupDiscAssignment>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PhysicalSetAssembly {
    pub destination: SpecimenId,
    pub sources: Vec<SpecimenId>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDiscPosition {
    pub component_id: ComponentId,
    pub position: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDiscAssignment {
    pub source_representation_id: RepresentationId,
    pub medium_position: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewAlbumGroup {
    pub destination: ItemId,
    pub entries: Vec<GroupEntry>,
    #[serde(default)]
    pub choices: AlbumGroupChoices,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmAlbumGroup {
    pub preview: PreviewAlbumGroup,
    pub token: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupConflictKind {
    ManualTitle,
    ManualSubtitle,
    IdentityLink,
    DomainInformation,
    Artwork,
    PhysicalInventory,
    ActiveLoan,
    Possession,
    ChangedRecord,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GroupConflict {
    pub kind: GroupConflictKind,
    pub message: String,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct AlbumGroupPreview {
    pub token: String,
    pub destination: ItemId,
    pub entries: Vec<Item>,
    pub conflicts: Vec<GroupConflict>,
    pub can_confirm: bool,
    pub physical_copies: u32,
    pub proposed_disc_positions: Vec<GroupDiscPosition>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AlbumGroupResult {
    #[serde(default)]
    pub automatic: bool,
    pub group_id: TransactionId,
    pub destination: ItemId,
    pub sources: Vec<ItemId>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SplitItemCaptures {
    pub expected_revision: Revision,
    pub capture_ids: Vec<CaptureId>,
    /// When false (default), the split-off entry starts fresh without the
    /// parent's chosen release so it can be matched on its own. When true, the
    /// split-off entry inherits the parent's release and metadata as a copy of
    /// the same edition.
    #[serde(default)]
    pub preserve_release: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SplitItemCapturesResult {
    pub source_item_id: ItemId,
    pub new_item_id: ItemId,
    pub moved_captures: Vec<CaptureId>,
}
#[derive(Clone, Debug)]
pub struct SplitItemCapturesPublication {
    pub transaction_id: TransactionId,
    pub result: SplitItemCapturesResult,
    pub source_before: Item,
    pub source_after: Item,
    pub source_metadata_before: Option<MetadataAuthorityRecord>,
    pub source_metadata_after: Option<MetadataAuthorityRecord>,
    pub new_item: Item,
    pub new_metadata: Option<MetadataAuthorityRecord>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupedItemRevision {
    pub before: Item,
    pub after: Item,
    pub metadata_before: Option<MetadataAuthorityRecord>,
    pub metadata_after: Option<MetadataAuthorityRecord>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AlbumGroupPublication {
    pub result: AlbumGroupResult,
    pub entries: Vec<GroupedItemRevision>,
    /// Read-set guards used before commit only, not retained as duplicate history.
    #[serde(skip)]
    pub membership_guards: Vec<(ItemId, Digest, Digest)>,
    #[serde(skip)]
    pub membership_groups: Vec<String>,
}
pub trait AlbumGroupingPort: Send + Sync {
    fn automatic_album_group_candidates(
        &self,
        after: Option<ItemId>,
        limit: u16,
    ) -> Result<Vec<AutomaticAlbumGroupCandidate>>;
    fn automatic_album_group_idle(&self, items: &[ItemId]) -> Result<bool>;
    fn publish_album_group(
        &self,
        user: UserId,
        publication: AlbumGroupPublication,
    ) -> Result<AlbumGroupResult>;
    fn publish_split_item_captures(
        &self,
        user: UserId,
        publication: SplitItemCapturesPublication,
    ) -> Result<SplitItemCapturesResult>;
}

fn identical<T: Serialize>(left: &T, right: &T) -> Result<bool> {
    Ok(
        serde_json::to_vec(left).map_err(|error| Error::Invalid(error.to_string()))?
            == serde_json::to_vec(right).map_err(|error| Error::Invalid(error.to_string()))?,
    )
}

impl CollectionService {
    pub(crate) fn album_group_records(
        &self,
        actor: &Principal,
        command: &PreviewAlbumGroup,
    ) -> Result<Vec<(Item, Option<MetadataAuthorityRecord>)>> {
        if !(2..=1024).contains(&command.entries.len())
            || command.choices.assemblies.len() > 1024
            || command.choices.disc_positions.len() > 1024
            || command.choices.disc_assignments.len() > 1024
        {
            return Err(Error::Invalid(
                "Choose 2–1,024 entries for one album group.".into(),
            ));
        }
        let mut ids = BTreeSet::new();
        let mut collection = None;
        let mut module = None;
        let mut records = Vec::new();
        for entry in &command.entries {
            if !ids.insert(entry.item_id) {
                return Err(Error::Invalid(
                    "An entry appears more than once in the group.".into(),
                ));
            }
            let item = self.reader.item(entry.item_id)?;
            self.authorize(actor, item.collection_id, Action::Curate)?;
            let eligibility = self.content_write_eligibility(actor, item.collection_id)?;
            self.validate_owned_domain(&eligibility, &item.domain)?;
            if item.deleted
                || item
                    .lifecycle
                    .reimport
                    .as_ref()
                    .is_some_and(|value| !value.completed)
                || item.revision != entry.expected_revision
            {
                return Err(Error::Conflict);
            }
            if collection.is_some_and(|id| id != item.collection_id)
                || module
                    .as_ref()
                    .is_some_and(|owner| owner != &item.domain.module)
            {
                return Err(Error::Invalid(
                    "Album grouping requires entries of one type in the same collection.".into(),
                ));
            }
            collection = Some(item.collection_id);
            module = Some(item.domain.module.clone());
            let metadata = self
                .processing
                .metadata_authority(item.collection_id, item.id)?;
            records.push((item, metadata));
        }
        if !ids.contains(&command.destination) {
            return Err(Error::Invalid(
                "The destination must be one of the reviewed entries.".into(),
            ));
        }
        for choice in [
            command.choices.title_from,
            command.choices.subtitle_from,
            command.choices.identity_from,
            command.choices.domain_from,
            command.choices.artwork_from,
        ]
        .into_iter()
        .flatten()
        {
            if !ids.contains(&choice) {
                return Err(Error::Invalid(
                    "A field choice names an entry outside this group.".into(),
                ));
            }
        }
        Ok(records)
    }
    pub(crate) fn automatic_group_positions(
        &self,
        actor: &Principal,
        records: &[(Item, Option<MetadataAuthorityRecord>)],
        command: &PreviewAlbumGroup,
    ) -> Result<Vec<GroupDiscPosition>> {
        let mut positions = BTreeMap::new();
        for (item, _) in records {
            if item.domain.module.0 != "org.junk.music" {
                continue;
            }
            let coverage = self.music_album_coverage(actor, item.id)?;
            for source in coverage
                .sources
                .into_iter()
                .filter(|s| s.match_state == crate::MusicDiscMatchState::DiscIdMatched)
            {
                let Some(position) = source.medium_position else {
                    continue;
                };
                let Some(component) = item
                    .captures
                    .iter()
                    .find(|c| c.id == source.capture_id)
                    .and_then(|c| c.association.component_id)
                else {
                    continue;
                };
                if positions
                    .insert(component, position)
                    .is_some_and(|old| old != position)
                {
                    return Err(Error::Invalid(
                        "Copies of this disc disagree on its position in the album.".into(),
                    ));
                }
            }
        }
        for choice in &command.choices.disc_positions {
            positions.remove(&choice.component_id);
        }
        Ok(positions
            .into_iter()
            .map(|(component_id, position)| GroupDiscPosition {
                component_id,
                position,
            })
            .collect())
    }
    fn capture_disc_positions(
        &self,
        actor: &Principal,
        records: &[(Item, Option<MetadataAuthorityRecord>)],
        command: &PreviewAlbumGroup,
    ) -> Result<BTreeMap<CaptureId, u16>> {
        let override_by_rep: BTreeMap<RepresentationId, u16> = command
            .choices
            .disc_assignments
            .iter()
            .map(|a| (a.source_representation_id, a.medium_position))
            .collect();
        let mut positions = BTreeMap::new();
        for (item, _) in records {
            if item.domain.module.0 != "org.junk.music" {
                continue;
            }
            let coverage = self.music_album_coverage(actor, item.id)?;
            for source in coverage.sources {
                let pos = override_by_rep
                    .get(&source.source_representation_id)
                    .copied()
                    .or(source.assigned_medium_position)
                    .or(source.medium_position);
                if let Some(pos) = pos {
                    positions.insert(source.capture_id, pos);
                }
            }
            for capture in &item.captures {
                for rep in &capture.representations {
                    if let Some(&pos) = override_by_rep.get(&rep.id) {
                        positions.insert(capture.id, pos);
                    }
                }
            }
        }
        Ok(positions)
    }
    pub fn preview_album_group(
        &self,
        actor: &Principal,
        command: PreviewAlbumGroup,
    ) -> Result<AlbumGroupPreview> {
        let records = self.album_group_records(actor, &command)?;
        let proposed_disc_positions = self.automatic_group_positions(actor, &records, &command)?;
        let capture_positions = self.capture_disc_positions(actor, &records, &command)?;
        let mut effective = command.clone();
        effective
            .choices
            .disc_positions
            .extend(proposed_disc_positions.clone());
        let (publication, conflicts) = self.compose_album_group(
            &records,
            &effective,
            TransactionId::new(),
            &capture_positions,
        )?;
        let physical_copies = publication
            .entries
            .iter()
            .find(|entry| entry.after.id == command.destination)
            .map(|entry| entry.after.specimens.len() as u32)
            .unwrap_or_else(|| {
                records
                    .iter()
                    .map(|(item, _)| item.specimens.len() as u32)
                    .sum()
            });
        let token = Digest::sha256(
            &serde_json::to_vec(&(
                &command,
                &records,
                &proposed_disc_positions,
                &capture_positions,
            ))
            .map_err(|error| Error::Invalid(error.to_string()))?,
        )
        .hex;
        Ok(AlbumGroupPreview {
            token,
            destination: command.destination,
            physical_copies,
            entries: records.into_iter().map(|(item, _)| item).collect(),
            proposed_disc_positions,
            can_confirm: conflicts.is_empty(),
            conflicts,
        })
    }
    pub fn confirm_album_group(
        &self,
        actor: &Principal,
        command: ConfirmAlbumGroup,
        context: &CommandContext,
    ) -> Result<AlbumGroupResult> {
        self.execute_command(actor, context, "album.group.confirm", &command, |effects| {
            let records = self.album_group_records(actor, &command.preview)?;
            let proposed_disc_positions =
                self.automatic_group_positions(actor, &records, &command.preview)?;
            let capture_positions =
                self.capture_disc_positions(actor, &records, &command.preview)?;
            let token = Digest::sha256(
                &serde_json::to_vec(&(
                    &command.preview,
                    &records,
                    &proposed_disc_positions,
                    &capture_positions,
                ))
                .map_err(|error| Error::Invalid(error.to_string()))?,
            )
            .hex;
            if command.token != token {
                return Err(Error::Conflict);
            }
            let group = TransactionId(deterministic_inventory_uuid(
                actor.user_id,
                "album.group",
                context.key(),
            ));
            let (publication, conflicts) = self.compose_album_group(
                &records,
                &{
                    let mut effective = command.preview.clone();
                    effective
                        .choices
                        .disc_positions
                        .extend(proposed_disc_positions);
                    effective
                },
                group,
                &capture_positions,
            )?;
            if !conflicts.is_empty() {
                return Err(Error::Invalid(
                    "Resolve every grouping conflict before confirming.".into(),
                ));
            }
            effects.publish_album_group(actor.user_id, publication)
        })
    }
    pub(crate) fn compose_album_group(
        &self,
        records: &[(Item, Option<MetadataAuthorityRecord>)],
        command: &PreviewAlbumGroup,
        group: TransactionId,
        capture_positions: &BTreeMap<CaptureId, u16>,
    ) -> Result<(AlbumGroupPublication, Vec<GroupConflict>)> {
        let destination = records
            .iter()
            .find(|(item, _)| item.id == command.destination)
            .ok_or(Error::NotFound)?;
        let mut result = destination.0.clone();
        let mut conflicts = Vec::new();
        let conflict = |kind, message: &str| GroupConflict {
            kind,
            message: message.into(),
        };
        let chosen = |choice: Option<ItemId>| {
            records
                .iter()
                .find(|(item, _)| item.id == choice.unwrap_or(command.destination))
                .ok_or(Error::NotFound)
        };
        if command.choices.title_from.is_none()
            && records.iter().any(|(item, _)| item.title != result.title)
        {
            conflicts.push(conflict(
                GroupConflictKind::ManualTitle,
                "Choose the title to keep; the entries have different inventory titles.",
            ));
        }
        if command.choices.subtitle_from.is_none()
            && records
                .iter()
                .any(|(item, _)| item.subtitle != result.subtitle)
        {
            conflicts.push(conflict(
                GroupConflictKind::ManualSubtitle,
                "Choose the artist or edition text to keep.",
            ));
        }
        for (item, _) in records {
            if command.choices.domain_from.is_none() && !identical(&item.domain, &result.domain)? {
                conflicts.push(conflict(
                    GroupConflictKind::DomainInformation,
                    "Choose which album details to keep.",
                ));
                break;
            }
        }
        for (field, choice, kind) in [
            (
                MetadataField::Title,
                command.choices.title_from,
                GroupConflictKind::ManualTitle,
            ),
            (
                MetadataField::Subtitle,
                command.choices.subtitle_from,
                GroupConflictKind::ManualSubtitle,
            ),
        ] {
            let values = records
                .iter()
                .map(|(item, record)| {
                    let authority = record
                        .as_ref()
                        .map(|r| metadata_authority_for_inventory(item, r))
                        .transpose()?;
                    Ok(authority
                        .and_then(|a| a.field_overrides.into_iter().find(|v| v.field == field))
                        .map(|v| v.value))
                })
                .collect::<Result<BTreeSet<_>>>()?;
            if choice.is_none() && values.len() > 1 {
                conflicts.push(conflict(kind,"Choose which typed name or detail to keep; the entries have different saved values."));
            }
        }
        let mut album_ids = BTreeSet::new();
        for (source, record) in records {
            if let Some(record) = record {
                let candidates = self
                    .processing
                    .metadata_candidates(source.collection_id, source.id)?;
                if let Some(id) = crate::accepted_album_group_key(source, record, &candidates)? {
                    album_ids.insert(id);
                }
            }
        }
        if album_ids.len() > 1 && command.choices.identity_from.is_none() {
            conflicts.push(conflict(GroupConflictKind::IdentityLink,"These entries have different accepted album identities. Choose the album identity to keep."));
        }
        let artworks = records
            .iter()
            .filter_map(|(_, record)| {
                record
                    .as_ref()
                    .and_then(|value| value.authority.artwork_choice)
            })
            .collect::<BTreeSet<_>>();
        if artworks.len() > 1 && command.choices.artwork_from.is_none() {
            conflicts.push(conflict(
                GroupConflictKind::Artwork,
                "Choose which cover to keep; every image is kept.",
            ));
        }
        result.title = chosen(command.choices.title_from)?.0.title.clone();
        result.subtitle = chosen(command.choices.subtitle_from)?.0.subtitle.clone();
        result.domain = chosen(command.choices.domain_from)?.0.domain.clone();
        result.specimens = records
            .iter()
            .flat_map(|(item, _)| item.specimens.clone())
            .collect();
        let mut positions = BTreeMap::new();
        for mapping in &command.choices.disc_positions {
            if mapping.position == 0
                || positions
                    .insert(mapping.component_id, mapping.position)
                    .is_some()
            {
                return Err(Error::Invalid(
                    "Disc positions must be positive and each disc mapped once.".into(),
                ));
            }
        }
        for specimen in &mut result.specimens {
            for component in &mut specimen.components {
                if let Some(position) = positions.remove(&component.id) {
                    component.position = position;
                }
            }
            specimen.components.sort_by_key(|value| value.position);
        }
        if !positions.is_empty() {
            return Err(Error::Invalid(
                "A disc mapping names a component outside the group.".into(),
            ));
        }
        let mut assembled = BTreeSet::new();
        let mut specimen_map = BTreeMap::new();
        let mut capture_component_map = BTreeMap::new();
        for assembly in &command.choices.assemblies {
            let mut all = vec![assembly.destination];
            all.extend(assembly.sources.clone());
            if all.len() < 2 || all.iter().any(|id| !assembled.insert(*id)) {
                return Err(Error::Invalid(
                    "Map each physical copy to at most one complete set.".into(),
                ));
            }
            let mut members = all
                .iter()
                .map(|id| {
                    result
                        .specimens
                        .iter()
                        .find(|value| value.id == *id)
                        .cloned()
                        .ok_or(Error::Invalid(
                            "A copy mapping names a copy outside this group.".into(),
                        ))
                })
                .collect::<Result<Vec<_>>>()?;
            if members
                .iter()
                .any(|value| value.loans.iter().any(|loan| loan.returned_at.is_none()))
            {
                conflicts.push(conflict(
                    GroupConflictKind::ActiveLoan,
                    "Copies with active loans cannot be combined into one physical set.",
                ));
                continue;
            }
            if members.iter().any(|value| {
                !identical(&value.possession, &members[0].possession).unwrap_or(false)
                    || !identical(&value.ownership, &members[0].ownership).unwrap_or(false)
            }) {
                conflicts.push(conflict(
                    GroupConflictKind::Possession,
                    "Copies with contradictory possession or ownership cannot be combined.",
                ));
                continue;
            }
            let mut pending_links = Vec::new();
            let mut missing_inventory = false;
            for copy in &mut members {
                if !copy.components.is_empty() {
                    continue;
                }
                let mut copy_discs = records
                    .iter()
                    .flat_map(|(item, _)| &item.captures)
                    .filter(|capture| capture.association.specimen_id == Some(copy.id))
                    .filter_map(|capture| {
                        capture_positions
                            .get(&capture.id)
                            .map(|&position| (position, capture.id))
                    })
                    .collect::<Vec<_>>();
                copy_discs.sort();
                if copy_discs.is_empty() {
                    missing_inventory = true;
                    break;
                }
                for (position, capture_id) in copy_discs {
                    let component_id = ComponentId(deterministic_inventory_uuid(
                        UserId(copy.id.0),
                        "album.group.disc",
                        &capture_id.0.to_string(),
                    ));
                    copy.components.push(Component {
                        id: component_id,
                        label: format!("Disc {position}"),
                        kind: ComponentKind::OpticalDisc,
                        position,
                        carrier: None,
                        migration_provenance: None,
                    });
                    pending_links.push((capture_id, component_id));
                }
            }
            if missing_inventory {
                conflicts.push(conflict(
                    GroupConflictKind::PhysicalInventory,
                    "Add each copy's discs under Copies before combining them.",
                ));
                continue;
            }
            let mut merged = members[0].clone();
            merged.components = members
                .iter()
                .flat_map(|value| value.components.clone())
                .collect();
            merged.components.sort_by_key(|value| value.position);
            merged.loans = members
                .iter()
                .flat_map(|value| value.loans.clone())
                .collect();
            let mut occupied = BTreeSet::new();
            if merged
                .components
                .iter()
                .map(|value| value.position)
                .any(|position| !occupied.insert(position))
            {
                conflicts.push(conflict(
                    GroupConflictKind::PhysicalInventory,
                    "Two discs have the same position; set their positions.",
                ));
                continue;
            }
            for (capture_id, component_id) in pending_links {
                capture_component_map.insert(capture_id, component_id);
            }
            for id in &all {
                specimen_map.insert(*id, assembly.destination);
            }
            result.specimens.retain(|value| !all.contains(&value.id));
            result.specimens.push(merged);
        }
        result.captures = records
            .iter()
            .flat_map(|(item, _)| item.captures.clone())
            .map(|mut capture| {
                capture.association.item_id = Some(result.id);
                if let Some(id) = capture
                    .association
                    .specimen_id
                    .and_then(|id| specimen_map.get(&id))
                {
                    capture.association.specimen_id = Some(*id);
                }
                if let Some(component_id) = capture_component_map.get(&capture.id) {
                    capture.association.component_id = Some(*component_id);
                }
                capture
            })
            .collect();
        // Reads hydrate these identity sets in ID order. Freeze that same order
        // so guarded undo still recognizes the group after reads/reindex.
        result.captures.sort_by_key(|capture| capture.id);
        result.assets = records
            .iter()
            .flat_map(|(item, _)| item.assets.clone())
            .map(|mut asset| {
                match &mut asset.subject {
                    AssetSubject::Item { item_id } => *item_id = result.id,
                    AssetSubject::Specimen { specimen_id } => {
                        if let Some(id) = specimen_map.get(specimen_id) {
                            *specimen_id = *id
                        }
                    }
                    _ => {}
                }
                asset
            })
            .collect();
        let mut asset_ids = BTreeSet::new();
        result.assets.retain(|value| asset_ids.insert(value.id));
        result.assets.sort_by_key(|asset| asset.id);
        result.lifecycle.historical_captures = records
            .iter()
            .flat_map(|(item, _)| item.lifecycle.historical_captures.clone())
            .collect();
        result.revision = Revision(result.revision.0.checked_add(1).ok_or(Error::Conflict)?);
        result.updated_at = self.authentication.now();
        let sources = records
            .iter()
            .filter(|(item, _)| item.id != result.id)
            .map(|(item, _)| item.id)
            .collect::<Vec<_>>();
        let group_metadata = self.compose_group_metadata(records, command, &result, group)?;
        let mut entries = Vec::new();
        for (before, metadata) in records {
            let mut after = if before.id == result.id {
                result.clone()
            } else {
                let mut item = before.clone();
                item.specimens.clear();
                item.captures.clear();
                item.assets.clear();
                item.deleted = true;
                item.lifecycle.merged_into = Some(result.id);
                item.lifecycle.generation = item
                    .lifecycle
                    .generation
                    .checked_add(1)
                    .ok_or(Error::Conflict)?;
                item.revision = Revision(item.revision.0.checked_add(1).ok_or(Error::Conflict)?);
                item.updated_at = result.updated_at;
                item
            };
            after.lifecycle.merge_group = Some(group);
            if let Err(error) = after.validate() {
                conflicts.push(conflict(
                    GroupConflictKind::PhysicalInventory,
                    &error.to_string(),
                ));
            }
            entries.push(GroupedItemRevision {
                before: before.clone(),
                after,
                metadata_before: metadata.clone(),
                metadata_after: if before.id == result.id {
                    Some(group_metadata.clone())
                } else {
                    None
                },
            });
        }
        Ok((
            AlbumGroupPublication {
                result: AlbumGroupResult {
                    automatic: false,
                    group_id: group,
                    destination: result.id,
                    sources,
                },
                entries,
                membership_guards: vec![],
                membership_groups: vec![],
            },
            conflicts,
        ))
    }
    /// Keep every grouped entry's track and disc choices (they name their
    /// own imports, so they never clash) and number the album's discs where
    /// its imports don't: tags, then folder names, then the order the
    /// entries were picked in. Anything ambiguous is left for "Number the
    /// discs" rather than guessed.
    fn group_album_discs(
        &self,
        records: &[(Item, Option<MetadataAuthorityRecord>)],
        command: &PreviewAlbumGroup,
        item: &Item,
        authority: &mut MetadataAuthority,
        candidates: &[MetadataCandidateObservation],
    ) -> Result<()> {
        let parse = |data: Option<&ModuleData>| crate::disc_numbering::read_music_overrides(data);
        let mut overrides = parse(authority.domain_overrides.as_ref())?;
        let before = overrides.clone();
        for (source, record) in records {
            let Some(record) = record else { continue };
            let other = metadata_authority_for_inventory(source, record)?;
            let theirs = parse(other.domain_overrides.as_ref())?;
            for assignment in theirs.disc_assignments {
                if !overrides.disc_assignments.iter().any(|existing| {
                    existing.source_representation_id == assignment.source_representation_id
                }) {
                    overrides.disc_assignments.push(assignment);
                }
            }
            for edit in theirs.track_overrides {
                if !overrides.track_overrides.iter().any(|existing| {
                    existing.source_representation_id == edit.source_representation_id
                        && existing.track_position == edit.track_position
                }) {
                    overrides.track_overrides.push(edit);
                }
            }
        }
        if !command.choices.disc_assignments.is_empty() {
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
                .filter(|identity| {
                    identity.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                })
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
            let mut seen = BTreeSet::new();
            for assignment in &command.choices.disc_assignments {
                if assignment.medium_position == 0
                    || !seen.insert(assignment.source_representation_id)
                {
                    return Err(Error::Invalid(
                        "Disc assignments must be positive and each import mapped once.".into(),
                    ));
                }
                if !release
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
                        "disc assignment must reference a current original and release medium"
                            .into(),
                    ));
                }
                overrides.disc_assignments.retain(|existing| {
                    existing.source_representation_id != assignment.source_representation_id
                });
                overrides
                    .disc_assignments
                    .push(collector_modules::music::MusicDiscAssignment {
                        release_id: release.release_id.clone(),
                        source_representation_id: assignment.source_representation_id,
                        medium_position: assignment.medium_position,
                    });
            }
        }
        // The order the person picked the entries in.
        let mut sources = self.music_disc_sources(item)?;
        for source in &mut sources {
            source.order = command
                .entries
                .iter()
                .position(|entry| {
                    records.iter().any(|(record, _)| {
                        record.id == entry.item_id
                            && record
                                .captures
                                .iter()
                                .flat_map(|capture| &capture.representations)
                                .any(|representation| representation.id == source.id)
                    })
                })
                .map(|position| position as u32);
        }
        crate::disc_numbering::number_automatically(&mut overrides, &sources, true);
        if serde_json::to_value(&overrides).ok() != serde_json::to_value(&before).ok() {
            authority.domain_overrides = Some(ModuleData {
                module: item.domain.module.clone(),
                schema_version: item.domain.schema_version,
                payload: RawJson::from_value(
                    serde_json::to_value(&overrides)
                        .map_err(|error| Error::Invalid(error.to_string()))?,
                ),
            });
        }
        Ok(())
    }
    fn compose_group_metadata(
        &self,
        records: &[(Item, Option<MetadataAuthorityRecord>)],
        command: &PreviewAlbumGroup,
        item: &Item,
        group: TransactionId,
    ) -> Result<MetadataAuthorityRecord> {
        let chosen = |choice: Option<ItemId>| {
            records
                .iter()
                .find(|(item, _)| item.id == choice.unwrap_or(command.destination))
                .ok_or(Error::NotFound)
        };
        let destination = chosen(None)?;
        let mut authority = destination
            .1
            .as_ref()
            .map(|record| metadata_authority_for_inventory(&destination.0, record))
            .transpose()?
            .unwrap_or_default();
        for (field, choice) in [
            (MetadataField::Title, command.choices.title_from),
            (MetadataField::Subtitle, command.choices.subtitle_from),
        ] {
            let source = chosen(choice)?;
            let source_authority = source
                .1
                .as_ref()
                .map(|record| metadata_authority_for_inventory(&source.0, record))
                .transpose()?;
            let selected = source_authority
                .as_ref()
                .and_then(|record| {
                    record
                        .field_overrides
                        .iter()
                        .find(|value| value.field == field)
                })
                .cloned();
            authority
                .field_overrides
                .retain(|value| value.field != field);
            if let Some(selected) = selected {
                authority.field_overrides.push(selected);
            } else if source.1.is_none() {
                authority.field_overrides.push(MetadataFieldOverride {
                    field,
                    value: if field == MetadataField::Title {
                        source.0.title.clone()
                    } else {
                        source.0.subtitle.clone()
                    },
                    language: None,
                });
            }
        }
        let source_authority = |id| -> Result<Option<MetadataAuthority>> {
            let (item, record) = chosen(Some(id))?;
            record
                .as_ref()
                .map(|record| metadata_authority_for_inventory(item, record))
                .transpose()
        };
        if let Some(source) = command.choices.artwork_from {
            authority.artwork_choice =
                source_authority(source)?.and_then(|value| value.artwork_choice);
        }
        if let Some(source) = command.choices.domain_from {
            authority.domain_overrides =
                source_authority(source)?.and_then(|value| value.domain_overrides);
        }
        if let Some(source) = command.choices.identity_from {
            let selected = source_authority(source)?;
            authority.selected_candidate = selected
                .as_ref()
                .and_then(|value| value.selected_candidate.clone());
            authority.detached = selected.as_ref().is_some_and(|value| value.detached);
            authority.automatic_candidate = selected
                .as_ref()
                .and_then(|value| value.automatic_candidate.clone());
            authority.automatic_language = selected.and_then(|value| value.automatic_language);
        }
        let mut candidates = BTreeMap::new();
        for (source, _) in records {
            for candidate in self
                .processing
                .metadata_candidates(source.collection_id, source.id)?
            {
                if let Some(previous) =
                    candidates.insert(candidate.identity.clone(), candidate.clone())
                    && previous != candidate
                {
                    return Err(Error::Conflict);
                }
            }
        }
        if candidates.len() > 4096 {
            return Err(Error::Invalid(
                "These entries have too many saved name versions to combine at once.".into(),
            ));
        }
        let candidates = candidates.into_values().collect::<Vec<_>>();
        if collector_modules::review::reasons_for(&item.domain.module.0)
            .contains(&collector_modules::review::reasons::DISCS_NEED_NUMBERS)
        {
            self.group_album_discs(records, command, item, &mut authority, &candidates)?;
        } else if !command.choices.disc_assignments.is_empty() {
            return Err(Error::Invalid(
                "Disc assignments are only supported for music albums.".into(),
            ));
        }
        let current_candidates = Some(
            candidates
                .iter()
                .map(|value| value.identity.clone())
                .collect(),
        );
        let observations = vec![MetadataRefreshObservation {
            id: ObservationId(group.0),
            outcome: if candidates.is_empty() {
                MetadataRefreshOutcome::NoMatch
            } else {
                MetadataRefreshOutcome::Candidates
            },
            candidates: candidates.clone(),
            raw_observation: RawJson::from_value(
                serde_json::json!({"basis":"confirmed_album_group","sources":records.iter().map(|(item,record)|serde_json::json!({"item_id":item.id,"inventory_revision":item.revision,"metadata_revision":record.as_ref().map(|record|record.revision)})).collect::<Vec<_>>()}),
            ),
            observed_at: item.updated_at,
        }];
        let display = crate::metadata::resolve_metadata_display(
            item,
            &authority,
            &candidates,
            authority
                .automatic_language
                .as_ref()
                .map_or("en", LanguageTag::as_str),
        )?;
        let mut record = MetadataAuthorityRecord {
            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
            current_candidates,
            inventory: Some(item.into()),
            collection_id: item.collection_id,
            item_id: item.id,
            revision: Revision(
                destination
                    .1
                    .as_ref()
                    .map_or(0, |record| record.revision.0)
                    .checked_add(1)
                    .ok_or(Error::Conflict)?,
            ),
            authority,
            observations,
            display: Some(display),
            updated_at: item.updated_at,
        };
        // Publish the edition choice the maintenance pass would make, so it has
        // nothing to change afterwards.
        self.settle_music_metadata(item, &mut record, &candidates)?;
        record.validate()?;
        record.validate_display(&candidates)?;
        Ok(record)
    }
    pub fn split_item_captures(
        &self,
        actor: &Principal,
        item_id: ItemId,
        command: SplitItemCaptures,
        context: &CommandContext,
    ) -> Result<SplitItemCapturesResult> {
        self.execute_command(
            actor,
            context,
            "item.split_captures",
            &(item_id, &command),
            |effects| {
                let source_before = self.reader.item(item_id)?;
                self.authorize(actor, source_before.collection_id, Action::Curate)?;
                if source_before.deleted {
                    return Err(Error::NotFound);
                }
                if source_before.domain.module.0 != "org.junk.music" {
                    return Err(Error::Invalid(
                        "Splitting imports into a new entry is only supported for music albums."
                            .into(),
                    ));
                }
                let eligibility =
                    self.content_write_eligibility(actor, source_before.collection_id)?;
                self.validate_owned_domain(&eligibility, &source_before.domain)?;
                if source_before.revision != command.expected_revision {
                    return Err(Error::Conflict);
                }
                if command.capture_ids.is_empty() {
                    return Err(Error::Invalid(
                        "Choose at least one import to move to a new entry.".into(),
                    ));
                }
                let mut move_set = BTreeSet::new();
                for capture_id in &command.capture_ids {
                    if !move_set.insert(*capture_id) {
                        return Err(Error::Invalid(
                            "Each import can only be listed once.".into(),
                        ));
                    }
                    if !source_before
                        .captures
                        .iter()
                        .any(|capture| capture.id == *capture_id)
                    {
                        return Err(Error::Invalid(
                            "That import does not belong to this entry.".into(),
                        ));
                    }
                }
                if move_set.len() >= source_before.captures.len() {
                    return Err(Error::Invalid(
                        "Leave at least one import on this entry.".into(),
                    ));
                }
                let now = self.authentication.now();
                let transaction_id = TransactionId(deterministic_inventory_uuid(
                    actor.user_id,
                    "item.split_captures.tx",
                    context.key(),
                ));
                let new_item_id = ItemId(deterministic_inventory_uuid(
                    actor.user_id,
                    "item.split_captures.item",
                    context.key(),
                ));
                let mut source_after = source_before.clone();
                source_after.revision = Revision(
                    source_before
                        .revision
                        .0
                        .checked_add(1)
                        .ok_or(Error::Conflict)?,
                );
                source_after.updated_at = now;

                let mut moved_captures = Vec::new();
                let mut remaining_captures = Vec::new();
                for capture in source_before.captures.iter().cloned() {
                    if move_set.contains(&capture.id) {
                        moved_captures.push(capture);
                    } else {
                        remaining_captures.push(capture);
                    }
                }
                let moved_reps: BTreeSet<RepresentationId> = moved_captures
                    .iter()
                    .flat_map(|capture| capture.representations.iter().map(|rep| rep.id))
                    .collect();

                // Move specimens referenced exclusively by moved captures (via
                // either `specimen_id` or `component_id`) and not pinned by
                // remaining captures, loans, or assets staying on the source.
                let moved_specimens_ref: BTreeSet<SpecimenId> = moved_captures
                    .iter()
                    .filter_map(|capture| capture.association.specimen_id)
                    .collect();
                let remaining_specimens_ref: BTreeSet<SpecimenId> = remaining_captures
                    .iter()
                    .filter_map(|capture| capture.association.specimen_id)
                    .collect();
                let moved_components: BTreeSet<ComponentId> = moved_captures
                    .iter()
                    .filter_map(|capture| capture.association.component_id)
                    .collect();
                let remaining_components: BTreeSet<ComponentId> = remaining_captures
                    .iter()
                    .filter_map(|capture| capture.association.component_id)
                    .collect();
                let asset_pinned_specimens: BTreeSet<SpecimenId> = source_before
                    .assets
                    .iter()
                    .filter_map(|asset| match asset.subject {
                        AssetSubject::Specimen { specimen_id } => Some(specimen_id),
                        _ => None,
                    })
                    .collect();
                let mut moved_specimens = Vec::new();
                let mut remaining_specimens = Vec::new();
                for specimen in source_before.specimens.iter().cloned() {
                    let has_moved = moved_specimens_ref.contains(&specimen.id)
                        || specimen
                            .components
                            .iter()
                            .any(|component| moved_components.contains(&component.id));
                    let has_remaining = remaining_specimens_ref.contains(&specimen.id)
                        || specimen
                            .components
                            .iter()
                            .any(|component| remaining_components.contains(&component.id));
                    if has_moved && !has_remaining {
                        if !specimen.loans.is_empty() {
                            return Err(Error::Invalid(
                                "cannot split a capture whose physical specimen has an active or recorded loan; detach the capture or move it after settling the loan".into(),
                            ));
                        }
                        if asset_pinned_specimens.contains(&specimen.id) {
                            return Err(Error::Invalid(
                                "cannot split a capture whose physical specimen has attached photos; detach the capture or remove the specimen photos first".into(),
                            ));
                        }
                        moved_specimens.push(specimen);
                    } else {
                        remaining_specimens.push(specimen);
                    }
                }
                let moved_specimen_ids: BTreeSet<SpecimenId> =
                    moved_specimens.iter().map(|specimen| specimen.id).collect();
                let moved_specimen_components: BTreeSet<ComponentId> = moved_specimens
                    .iter()
                    .flat_map(|specimen| specimen.components.iter().map(|c| c.id))
                    .collect();
                for capture in &mut moved_captures {
                    if capture
                        .association
                        .specimen_id
                        .is_some_and(|sid| !moved_specimen_ids.contains(&sid))
                        || capture
                            .association
                            .component_id
                            .is_some_and(|cid| !moved_specimen_components.contains(&cid))
                    {
                        return Err(Error::Invalid(
                            "cannot split a capture whose physical specimen stays on the original entry; detach it or split all captures on that specimen together".into(),
                        ));
                    }
                    capture.association.item_id = Some(new_item_id);
                }
                let mut moved_assets = Vec::new();
                let mut remaining_assets = Vec::new();
                for asset in source_before.assets.iter().cloned() {
                    let belongs_to_moved = match asset.subject {
                        AssetSubject::Capture { capture_id } => move_set.contains(&capture_id),
                        AssetSubject::Specimen { specimen_id } => {
                            moved_specimen_ids.contains(&specimen_id)
                        }
                        AssetSubject::Component { component_id } => {
                            moved_specimen_components.contains(&component_id)
                        }
                        _ => false,
                    };
                    if belongs_to_moved {
                        moved_assets.push(asset);
                    } else {
                        remaining_assets.push(asset);
                    }
                }
                let moved_asset_ids: BTreeSet<AssetId> =
                    moved_assets.iter().map(|asset| asset.id).collect();
                source_after.captures = remaining_captures;
                source_after.specimens = remaining_specimens;
                source_after.assets = remaining_assets;

                let new_title = if command.preserve_release {
                    source_before.title.clone()
                } else {
                    let import_names = self.provisional_imports.import_names_for_captures(
                        &moved_captures.iter().map(|c| c.id).collect::<Vec<_>>(),
                    )?;
                    moved_captures
                        .first()
                        .and_then(|capture| import_names.get(&capture.id))
                        .map(|(_, name, _)| name.trim().to_owned())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| source_before.title.clone())
                };
                let new_item = Item {
                    id: new_item_id,
                    collection_id: source_before.collection_id,
                    revision: Revision(1),
                    title: new_title,
                    subtitle: if command.preserve_release {
                        source_before.subtitle.clone()
                    } else {
                        String::new()
                    },
                    metadata: MetadataState::default(),
                    domain: if command.preserve_release {
                        source_before.domain.clone()
                    } else {
                        ModuleData {
                            module: source_before.domain.module.clone(),
                            schema_version: source_before.domain.schema_version,
                            payload: RawJson::from_value(serde_json::json!({})),
                        }
                    },
                    identity: if command.preserve_release {
                        source_before.identity.clone()
                    } else {
                        IdentityState::Unidentified
                    },
                    translations: if command.preserve_release {
                        source_before.translations.clone()
                    } else {
                        vec![]
                    },
                    identifiers: if command.preserve_release {
                        source_before.identifiers.clone()
                    } else {
                        vec![]
                    },
                    specimens: moved_specimens,
                    captures: moved_captures,
                    assets: moved_assets,
                    purchase_orders: vec![],
                    wishlist: false,
                    lifecycle: ItemLifecycle {
                        automatic_grouping_disabled: true,
                        ..ItemLifecycle::default()
                    },
                    deleted: false,
                    updated_at: now,
                };
                source_after.validate()?;
                new_item.validate()?;

                let source_metadata_before = self
                    .processing
                    .metadata_authority(source_before.collection_id, source_before.id)?;
                let mut source_metadata_after = None;
                let mut new_metadata = None;
                if let Some(before_meta) = source_metadata_before.as_ref() {
                    let mut next_source_auth = before_meta.authority.clone();
                    if next_source_auth
                        .artwork_choice
                        .is_some_and(|asset_id| moved_asset_ids.contains(&asset_id))
                    {
                        next_source_auth.artwork_choice = None;
                    }
                    if let Some(ref mut overrides) = next_source_auth.domain_overrides
                        && overrides.module.0 == "org.junk.music"
                        && overrides.schema_version == 1
                        && let Ok(mut music_overrides) =
                            overrides
                                .payload
                                .parse::<collector_modules::music::MusicMetadataOverrides>()
                    {
                        let had_changes = music_overrides
                            .disc_assignments
                            .iter()
                            .any(|a| moved_reps.contains(&a.source_representation_id))
                            || music_overrides
                                .track_overrides
                                .iter()
                                .any(|t| moved_reps.contains(&t.source_representation_id));
                        if had_changes {
                            music_overrides
                                .disc_assignments
                                .retain(|a| !moved_reps.contains(&a.source_representation_id));
                            music_overrides
                                .track_overrides
                                .retain(|t| !moved_reps.contains(&t.source_representation_id));
                            overrides.payload = RawJson::from_value(
                                serde_json::to_value(&music_overrides)
                                    .map_err(|e| Error::Invalid(e.to_string()))?,
                            );
                        }
                    }
                    let candidates = self
                        .processing
                        .metadata_candidates(source_before.collection_id, source_before.id)?;
                    let mut record = MetadataAuthorityRecord {
                        resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                        current_candidates: before_meta.current_candidates.clone(),
                        inventory: Some((&source_after).into()),
                        collection_id: source_after.collection_id,
                        item_id: source_after.id,
                        revision: Revision(
                            before_meta
                                .revision
                                .0
                                .checked_add(1)
                                .ok_or(Error::Conflict)?,
                        ),
                        authority: next_source_auth,
                        observations: vec![],
                        display: None,
                        updated_at: now,
                    };
                    record.display = Some(resolve_record_metadata(
                        &source_after,
                        &record,
                        &candidates,
                    )?);
                    record.validate()?;
                    source_metadata_after = Some(record);

                    if command.preserve_release {
                        let mut copied_auth = before_meta.authority.clone();
                        copied_auth.artwork_choice = None;
                        if let Some(ref mut overrides) = copied_auth.domain_overrides
                            && overrides.module.0 == "org.junk.music"
                            && overrides.schema_version == 1
                            && let Ok(mut music_overrides) =
                                overrides
                                    .payload
                                    .parse::<collector_modules::music::MusicMetadataOverrides>()
                        {
                            music_overrides
                                .disc_assignments
                                .retain(|a| moved_reps.contains(&a.source_representation_id));
                            music_overrides
                                .track_overrides
                                .retain(|t| moved_reps.contains(&t.source_representation_id));
                            overrides.payload = RawJson::from_value(
                                serde_json::to_value(&music_overrides)
                                    .map_err(|e| Error::Invalid(e.to_string()))?,
                            );
                        }
                        let copied_candidates: Vec<MetadataCandidateObservation> = candidates
                            .iter()
                            .cloned()
                            .map(|mut candidate| {
                                candidate.artwork = None;
                                candidate
                            })
                            .collect();
                        let copied_observations = if copied_candidates.is_empty() {
                            vec![]
                        } else {
                            vec![MetadataRefreshObservation {
                                id: ObservationId(transaction_id.0),
                                outcome: MetadataRefreshOutcome::Candidates,
                                candidates: copied_candidates.clone(),
                                raw_observation: RawJson::from_value(
                                    serde_json::json!({ "kind": "album_split" }),
                                ),
                                observed_at: now,
                            }]
                        };
                        let mut new_record = MetadataAuthorityRecord {
                            resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                            current_candidates: before_meta.current_candidates.clone(),
                            inventory: Some((&new_item).into()),
                            collection_id: new_item.collection_id,
                            item_id: new_item.id,
                            revision: Revision(1),
                            authority: copied_auth,
                            observations: copied_observations,
                            display: None,
                            updated_at: now,
                        };
                        new_record.display = Some(resolve_record_metadata(
                            &new_item,
                            &new_record,
                            &copied_candidates,
                        )?);
                        new_record.validate()?;
                        new_record.validate_display(&copied_candidates)?;
                        new_metadata = Some(new_record);
                    } else if let Some(overrides) = before_meta.authority.domain_overrides.as_ref()
                        && overrides.module.0 == "org.junk.music"
                        && overrides.schema_version == 1
                        && let Ok(music_overrides) =
                            overrides
                                .payload
                                .parse::<collector_modules::music::MusicMetadataOverrides>()
                    {
                        let moved_track_overrides: Vec<_> = music_overrides
                            .track_overrides
                            .into_iter()
                            .filter(|t| moved_reps.contains(&t.source_representation_id))
                            .collect();
                        if !moved_track_overrides.is_empty() {
                            let fresh_overrides = collector_modules::music::MusicMetadataOverrides {
                                digital_source: None,
                                track_overrides: moved_track_overrides,
                                artist: None,
                                disc_assignments: vec![],
                                discogs_release_id: None,
                                discogs_detached: false,
                            };
                            let fresh_auth = MetadataAuthority {
                                domain_overrides: Some(ModuleData {
                                    module: overrides.module.clone(),
                                    schema_version: overrides.schema_version,
                                    payload: RawJson::from_value(
                                        serde_json::to_value(&fresh_overrides)
                                            .map_err(|e| Error::Invalid(e.to_string()))?,
                                    ),
                                }),
                                ..MetadataAuthority::default()
                            };
                            let mut new_record = MetadataAuthorityRecord {
                                resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                                current_candidates: None,
                                inventory: Some((&new_item).into()),
                                collection_id: new_item.collection_id,
                                item_id: new_item.id,
                                revision: Revision(1),
                                authority: fresh_auth,
                                observations: vec![],
                                display: None,
                                updated_at: now,
                            };
                            new_record.display = Some(resolve_record_metadata(
                                &new_item,
                                &new_record,
                                &[],
                            )?);
                            new_record.validate()?;
                            new_record.validate_display(&[])?;
                            new_metadata = Some(new_record);
                        }
                    }
                }

                let result = SplitItemCapturesResult {
                    source_item_id: source_before.id,
                    new_item_id,
                    moved_captures: command.capture_ids.clone(),
                };
                effects.publish_split_item_captures(
                    actor.user_id,
                    SplitItemCapturesPublication {
                        transaction_id,
                        result,
                        source_before,
                        source_after,
                        source_metadata_before,
                        source_metadata_after,
                        new_item,
                        new_metadata,
                    },
                )
            },
        )
    }
}
