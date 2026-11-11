//! Durable intake policy. Manifest and result pages are bounded; accepted originals
//! use the same guided import effects as an individual package.
use crate::*;
use std::collections::BTreeSet;

/// A sibling disc can append preservation evidence without changing the reviewed
/// album inventory. Only references proven to belong to this intake may advance
/// its publication fence; manual inventory/metadata changes still conflict.
pub fn grouped_publication_revision_is_evidence_only(
    previous: &Item,
    current: &Item,
    previous_evidence: &std::collections::BTreeMap<EvidenceId, String>,
    current_evidence: &std::collections::BTreeMap<EvidenceId, String>,
    sibling_evidence: &BTreeSet<EvidenceId>,
) -> Result<bool> {
    if previous.id != current.id
        || previous.collection_id != current.collection_id
        || previous.revision >= current.revision
        || current.deleted
        || current_evidence.len() <= previous_evidence.len()
        || previous_evidence
            .iter()
            .any(|(id, digest)| current_evidence.get(id) != Some(digest))
        || current_evidence
            .keys()
            .any(|id| !previous_evidence.contains_key(id) && !sibling_evidence.contains(id))
    {
        return Ok(false);
    }
    let mut current = current.clone();
    let mut previous = previous.clone();
    // Captures and Assets have independent revision fences. The caller supplies
    // archive Item records, without those hydrated compatibility projections.
    current.captures.clear();
    current.assets.clear();
    previous.captures.clear();
    previous.assets.clear();
    current.revision = previous.revision;
    current.updated_at = previous.updated_at;
    Ok(
        serde_json::to_value(previous).map_err(|error| Error::Storage(error.to_string()))?
            == serde_json::to_value(current).map_err(|error| Error::Storage(error.to_string()))?,
    )
}

pub const INTAKE_PACKAGE_LIMIT: u32 = 10_000;
pub const INTAKE_FILE_LIMIT: u32 = 100_000;

/// What one pass of [`CollectionService::release_suggested_album_titles`]
/// did: how many titles it released, and the entries it couldn't check
/// this time.
#[derive(Debug, Default)]
pub struct SuggestedTitleRelease {
    pub released: usize,
    pub failed: Vec<(ItemId, Error)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntakeState {
    Draft,
    Accepted,
    Completed,
    Cancelling,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IntakeSession {
    pub id: JobId,
    pub collection_id: CollectionId,
    pub revision: Revision,
    pub state: IntakeState,
    pub package_count: u32,
    pub file_count: u32,
    pub expected_packages: u32,
    pub expected_files: u32,
    pub admitted: u32,
    pub rejected: u32,
    pub preserved: u32,
    pub needs_attention: u32,
    pub automatic_metadata: bool,
    /// Save originals only skips analysis, lookups and audio preparation.
    #[serde(default)]
    pub analysis: IngestAnalysisPolicy,
    pub prepare_music: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_preparation: Option<ImportAudioPreparation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opus_import: Option<OpusImportDefault>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateIntake {
    pub collection_id: CollectionId,
    pub expected_packages: u32,
    pub expected_files: u32,
    #[serde(default = "automatic_metadata_default")]
    pub automatic_metadata: bool,
    #[serde(default)]
    pub analysis: IngestAnalysisPolicy,
    #[serde(default)]
    pub prepare_music: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_preparation: Option<ImportAudioPreparation>,
    /// The collection default displayed in the submitted import review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_opus_import: Option<OpusImportDefault>,
}
fn automatic_metadata_default() -> bool {
    true
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "destination", rename_all = "snake_case")]
pub enum IntakeDestination {
    Separate,
    AlbumGroup {
        key: String,
        #[serde(default)]
        title: Option<String>,
        copy_key: String,
    },
    Existing {
        item_id: ItemId,
        expected_revision: Revision,
        copy_key: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IntakePackage {
    pub package: IngestPackageSelection,
    pub destination: IntakeDestination,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppendIntake {
    pub expected_revision: Revision,
    pub packages: Vec<IntakePackage>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartIntake {
    pub expected_revision: Revision,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IntakePackageRecord {
    pub position: u32,
    pub plan: IngestPlanPackage,
    pub plan_token: String,
    pub destination: IntakeDestination,
    pub import_id: Option<ImportId>,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct IntakeMemberView {
    pub position: u32,
    pub plan: IngestPlanPackage,
    pub destination: IntakeDestination,
    pub import_id: Option<ImportId>,
    pub import: Option<IngestSummary>,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivateIntake {
    pub user_id: UserId,
    pub binding: CollectionBinding,
    pub session: IntakeSession,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IntakeDiscovery {
    pub id: JobId,
    pub collection_id: CollectionId,
    pub package_count: u32,
    pub unassigned_count: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IntakeDiscoveryPage {
    pub discovery: IntakeDiscovery,
    pub packages: Page<IngestPlanPackage>,
    pub unassigned_files: Page<String>,
    /// Why no folder can get a FLAC copy on this server (no FLAC encoder),
    /// as on an import plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flac_unavailable: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepairIntakeDestination {
    pub expected_revision: Revision,
    pub destination: IntakeDestination,
}
pub trait BulkIntakePort: Send + Sync {
    fn reject_intake_member(&self, claim: &JobClaim, position: u32, reason: &str) -> Result<()>;
    fn repair_intake_destination(
        &self,
        user: UserId,
        id: JobId,
        position: u32,
        command: RepairIntakeDestination,
    ) -> Result<IntakeSession>;

    fn freeze_intake_discovery(
        &self,
        user: UserId,
        discovery: IntakeDiscovery,
        packages: Vec<IngestPlanPackage>,
        unassigned: Vec<String>,
    ) -> Result<IntakeDiscovery>;
    fn intake_discovery_page(
        &self,
        user: UserId,
        id: JobId,
        after: Option<u32>,
        unassigned_after: Option<u32>,
    ) -> Result<IntakeDiscoveryPage>;

    fn create_intake(&self, record: PrivateIntake) -> Result<IntakeSession>;
    fn intake(&self, user: UserId, id: JobId) -> Result<PrivateIntake>;
    fn intake_sessions(
        &self,
        user: UserId,
        collection: Option<CollectionId>,
        after: Option<JobId>,
        limit: u16,
    ) -> Result<Page<IntakeSession>>;
    fn append_intake(
        &self,
        user: UserId,
        id: JobId,
        expected: Revision,
        packages: Vec<IntakePackageRecord>,
    ) -> Result<IntakeSession>;
    fn accept_intake(&self, user: UserId, id: JobId, expected: Revision) -> Result<IntakeSession>;
    fn intake_members(
        &self,
        user: UserId,
        id: JobId,
        after: Option<u32>,
        limit: u16,
        pending: bool,
    ) -> Result<Page<IntakePackageRecord>>;
    /// Frozen packages sharing this child's reviewed destination, including
    /// members not yet admitted on later pages. Separate destinations return self.
    /// Members that were refused or whose import stopped and needs the curator.
    fn intake_problem_members(
        &self,
        user: UserId,
        id: JobId,
        after: Option<u32>,
        limit: u16,
    ) -> Result<Page<IntakePackageRecord>>;
    fn intake_destination_members(
        &self,
        user: UserId,
        id: JobId,
        import: ImportId,
        after: Option<u32>,
        limit: u16,
    ) -> Result<Page<IntakePackageRecord>>;
    fn admit_intake_members(
        &self,
        claim: &JobClaim,
        positions: &[u32],
        records: Vec<ImportRecord>,
        intents: Vec<GuidedIngestIntent>,
    ) -> Result<()>;
    fn cancel_intake(&self, user: UserId, id: JobId) -> Result<IntakeSession>;
    fn unfinished_intakes(&self, after: Option<JobId>, limit: u16) -> Result<Vec<PrivateIntake>>;
    fn reconcile_intake_state(&self, user: UserId, id: JobId) -> Result<IntakeSession>;
    fn intake_album_preservation_settled(
        &self,
        user: UserId,
        id: JobId,
        item: ItemId,
    ) -> Result<bool>;
}
impl CollectionService {
    pub fn discover_bulk_intake(
        &self,
        actor: &Principal,
        command: DiscoverIngestCommand,
        context: &CommandContext,
    ) -> Result<IntakeDiscovery> {
        self.execute_command(actor, context, "intake.discover", &command, |effects| {
            let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
            crate::guided_ingest::validate_intake_files(
                &command.files,
                INTAKE_FILE_LIMIT as usize,
            )?;
            let files = command
                .files
                .iter()
                .filter(|file| !is_intake_housekeeping(&file.name, false))
                .cloned()
                .collect::<Vec<_>>();
            let names =
                crate::guided_ingest::discovery_names(&files, command.directory.as_deref())?;
            let found = self.modules.discover_imports(&eligibility.owner, &names)?;
            if found.len() > INTAKE_PACKAGE_LIMIT as usize {
                return Err(Error::Invalid(
                    "This folder holds more than 10,000 folders to import. Choose a smaller folder.".into(),
                ));
            }
            let mut used = BTreeSet::new();
            let mut selections = Vec::new();
            for p in found {
                let files = p
                    .file_indices
                    .into_iter()
                    .map(|index| {
                        if !used.insert(index) {
                            return Err(Error::Invalid("Two folders found here share files".into()));
                        }
                        files
                            .get(index)
                            .cloned()
                            .ok_or_else(|| Error::Invalid("Invalid discovered file".into()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                selections.push(IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: p.label,
                    },
                    files,
                    anchor_file_index: None,
                });
            }
            let mut packages = Vec::new();
            for page in selections.chunks(64) {
                packages.extend(
                    self.plan_ingest(
                        actor,
                        PlanIngestCommand {
                            collection_id: command.collection_id,
                            packages: page.to_vec(),
                        },
                    )?
                    .packages,
                );
            }
            let unassigned = files
                .iter()
                .enumerate()
                .filter(|(i, _)| !used.contains(i))
                .map(|(_, f)| f.name.clone())
                .collect::<Vec<_>>();
            effects.freeze_intake_discovery(
                actor.user_id,
                IntakeDiscovery {
                    id: deterministic_job_id(actor.user_id, "intake.discover", context.key()),
                    collection_id: command.collection_id,
                    package_count: packages.len() as u32,
                    unassigned_count: unassigned.len() as u32,
                },
                packages,
                unassigned,
            )
        })
    }
    pub fn intake_discovery_page(
        &self,
        actor: &Principal,
        id: JobId,
        after: Option<u32>,
        unassigned_after: Option<u32>,
    ) -> Result<IntakeDiscoveryPage> {
        let mut page =
            self.intake_port
                .intake_discovery_page(actor.user_id, id, after, unassigned_after)?;
        self.authorize(actor, page.discovery.collection_id, Action::Curate)?;
        page.flac_unavailable = match self
            .reader
            .collection(page.discovery.collection_id)?
            .binding
        {
            CollectionBinding::Assigned { module } => self.flac_unavailable(&module),
            _ => None,
        };
        Ok(page)
    }
    pub fn create_intake(
        &self,
        actor: &Principal,
        command: CreateIntake,
        context: &CommandContext,
    ) -> Result<IntakeSession> {
        self.execute_command(actor, context, "intake.create", &command, |effects| {
            if command.expected_packages == 0
                || command.expected_packages > INTAKE_PACKAGE_LIMIT
                || command.expected_files > INTAKE_FILE_LIMIT
            {
                return Err(Error::Invalid(
                    "An import can have up to 10,000 folders and 100,000 files.".into(),
                ));
            }
            let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
            if command.prepare_music && command.audio_preparation.is_some() {
                return Err(Error::Invalid("Choose one extra format option.".into()));
            }
            let profile = command
                .audio_preparation
                .map(ImportAudioPreparation::profile)
                .transpose()?
                .flatten();
            let music = eligibility.owner.0 == "org.junk.music";
            if !music && (command.prepare_music || profile.is_some()) {
                return Err(Error::Invalid(
                    "Extra formats on import apply to music collections.".into(),
                ));
            }
            let opus_import =
                if music && !command.prepare_music && command.audio_preparation.is_none() {
                    let reviewed = match command.reviewed_opus_import {
                        Some(reviewed) => reviewed,
                        None => self.care.cd_settings(command.collection_id)?.opus_import,
                    };
                    reviewed.validate()?;
                    Some(reviewed)
                } else if command.reviewed_opus_import.is_some() {
                    return Err(Error::Invalid(
                        "Choose one extra format option for a music collection.".into(),
                    ));
                } else {
                    None
                };
            let now = self.authentication.now();
            effects.create_intake(PrivateIntake {
                user_id: actor.user_id,
                binding: eligibility.binding,
                session: IntakeSession {
                    id: deterministic_job_id(actor.user_id, "intake.create", context.key()),
                    collection_id: command.collection_id,
                    revision: Revision(1),
                    state: IntakeState::Draft,
                    package_count: 0,
                    file_count: 0,
                    expected_packages: command.expected_packages,
                    expected_files: command.expected_files,
                    admitted: 0,
                    rejected: 0,
                    preserved: 0,
                    needs_attention: 0,
                    automatic_metadata: command.automatic_metadata,
                    analysis: command.analysis,
                    prepare_music: command.prepare_music,
                    audio_preparation: command.audio_preparation,
                    opus_import,
                    created_at: now,
                    updated_at: now,
                },
            })
        })
    }
    pub fn intake(&self, actor: &Principal, id: JobId) -> Result<IntakeSession> {
        let record = self.intake_port.intake(actor.user_id, id)?;
        self.authorize(actor, record.session.collection_id, Action::Curate)?;
        Ok(record.session)
    }
    pub fn intake_sessions(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
        after: Option<JobId>,
        limit: u16,
    ) -> Result<Page<IntakeSession>> {
        if let Some(collection) = collection {
            self.authorize(actor, collection, Action::Curate)?;
        }
        self.intake_port
            .intake_sessions(actor.user_id, collection, after, limit)
    }
    pub fn append_intake_with_preflight(
        &self,
        actor: &Principal,
        id: JobId,
        command: AppendIntake,
        context: &CommandContext,
        preflight: impl FnOnce(&IngestPlan) -> Result<()>,
    ) -> Result<IntakeSession> {
        self.execute_command(
            actor,
            context,
            "intake.append",
            &(id, &command),
            |effects| {
                let intake = self.intake_port.intake(actor.user_id, id)?;
                let eligibility =
                    self.content_write_eligibility(actor, intake.session.collection_id)?;
                self.validate_frozen_binding(&eligibility, &intake.binding)?;
                if command.packages.is_empty() || command.packages.len() > 64 {
                    return Err(Error::Invalid("Add 1–64 folders at a time.".into()));
                }
                if command
                    .packages
                    .iter()
                    .map(|p| p.package.files.len())
                    .sum::<usize>()
                    > 10000
                {
                    return Err(Error::Invalid("Add at most 10,000 files at a time.".into()));
                }
                for package in &command.packages {
                    match &package.destination {
                        IntakeDestination::AlbumGroup {
                            key,
                            title,
                            copy_key,
                        } => {
                            if !self
                                .modules
                                .ingest_policy(&eligibility.owner)
                                .map_err(Error::from)?
                                .create_physical_copy
                            {
                                return Err(Error::Invalid(
                                    "These packages use an existing entry or stay unattached."
                                        .into(),
                                ));
                            }
                            validate_intake_label(key)?;
                            if let Some(title) = title {
                                validate_intake_label(title)?;
                            }
                            validate_intake_label(copy_key)?;
                        }
                        IntakeDestination::Existing {
                            item_id,
                            expected_revision,
                            copy_key,
                        } => {
                            validate_intake_label(copy_key)?;
                            let item = self.reader.item(*item_id)?;
                            if item.collection_id != intake.session.collection_id
                                || item.deleted
                                || item.revision != *expected_revision
                            {
                                return Err(Error::Conflict);
                            }
                        }
                        IntakeDestination::Separate => {}
                    }
                }
                let plan = self.plan_ingest(
                    actor,
                    PlanIngestCommand {
                        collection_id: intake.session.collection_id,
                        packages: command
                            .packages
                            .iter()
                            .map(|value| value.package.clone())
                            .collect(),
                    },
                )?;
                if plan.packages.iter().any(|package| {
                    package
                        .music_layout
                        .as_ref()
                        .is_some_and(|layout| layout.needs_attention)
                }) {
                    return Err(Error::Invalid(
                        "Check the album's playback files before importing this layout.".into(),
                    ));
                }
                preflight(&plan)?;
                let packages = plan
                    .packages
                    .into_iter()
                    .zip(&command.packages)
                    .map(|(plan, input)| {
                        Ok(IntakePackageRecord {
                            position: 0,
                            plan,
                            plan_token: plan_token_for_package(
                                intake.session.collection_id,
                                &intake.binding,
                                &input.package,
                            )?,
                            destination: input.destination.clone(),
                            import_id: None,
                            error: None,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                effects.append_intake(actor.user_id, id, command.expected_revision, packages)
            },
        )
    }
    pub fn repair_intake_destination(
        &self,
        actor: &Principal,
        id: JobId,
        position: u32,
        command: RepairIntakeDestination,
        context: &CommandContext,
    ) -> Result<IntakeSession> {
        self.execute_command(
            actor,
            context,
            "intake.destination.repair",
            &(id, position, &command),
            |effects| {
                let intake = self.intake_port.intake(actor.user_id, id)?;
                self.content_write_eligibility(actor, intake.session.collection_id)?;
                match &command.destination {
                    IntakeDestination::Separate => {}
                    IntakeDestination::AlbumGroup {
                        key,
                        title,
                        copy_key,
                    } => {
                        validate_intake_label(key)?;
                        if let Some(title) = title {
                            validate_intake_label(title)?;
                        }
                        validate_intake_label(copy_key)?;
                    }
                    IntakeDestination::Existing {
                        item_id,
                        expected_revision,
                        copy_key,
                    } => {
                        validate_intake_label(copy_key)?;
                        let item = self.reader.item(*item_id)?;
                        if item.collection_id != intake.session.collection_id
                            || item.deleted
                            || item.revision != *expected_revision
                        {
                            return Err(Error::Conflict);
                        }
                    }
                }
                effects.repair_intake_destination(actor.user_id, id, position, command.clone())
            },
        )
    }
    pub fn start_intake(
        &self,
        actor: &Principal,
        id: JobId,
        command: StartIntake,
        context: &CommandContext,
    ) -> Result<IntakeSession> {
        self.execute_command(actor, context, "intake.start", &(id, &command), |effects| {
            let intake = self.intake_port.intake(actor.user_id, id)?;
            let eligibility =
                self.content_write_eligibility(actor, intake.session.collection_id)?;
            self.validate_frozen_binding(&eligibility, &intake.binding)?;
            effects.accept_intake(actor.user_id, id, command.expected_revision)
        })
    }
    pub fn intake_members(
        &self,
        actor: &Principal,
        id: JobId,
        after: Option<u32>,
        limit: u16,
    ) -> Result<Page<IntakeMemberView>> {
        self.intake_member_views(actor, id, after, limit, false)
    }

    /// With `problems`, only the members that need the curator, so the batch
    /// view can list them first whatever page they fall on.
    pub fn intake_member_page(
        &self,
        actor: &Principal,
        id: JobId,
        after: Option<u32>,
        limit: u16,
        problems: bool,
    ) -> Result<Page<IntakeMemberView>> {
        self.intake_member_views(actor, id, after, limit, problems)
    }

    fn intake_member_views(
        &self,
        actor: &Principal,
        id: JobId,
        after: Option<u32>,
        limit: u16,
        problems: bool,
    ) -> Result<Page<IntakeMemberView>> {
        self.intake(actor, id)?;
        let page = if problems {
            self.intake_port
                .intake_problem_members(actor.user_id, id, after, limit)?
        } else {
            self.intake_port
                .intake_members(actor.user_id, id, after, limit, false)?
        };
        let items = page
            .items
            .into_iter()
            .map(|record| {
                let import = record
                    .import_id
                    .map(|id| self.ingest_detail(actor, id).map(|detail| detail.summary))
                    .transpose()?;
                Ok(IntakeMemberView {
                    position: record.position,
                    plan: record.plan,
                    destination: record.destination,
                    import_id: record.import_id,
                    import,
                    error: record.error,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }
    pub fn cancel_intake(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<IntakeSession> {
        self.intake(actor, id)?;
        self.execute_command(actor, context, "intake.cancel", &id, |effects| {
            effects.cancel_intake(actor.user_id, id)
        })
    }
    /// For each album group of a batch, the title the importer would suggest
    /// from its folders' names, keyed by that title. A group whose title is
    /// this one took the suggestion; the person did not type it. Reads
    /// private intake rows only.
    pub(crate) fn intake_suggested_titles(
        &self,
        claim: &JobClaim,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        let mut groups: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        let mut cursor = None;
        loop {
            let page =
                self.intake_port
                    .intake_members(claim.user_id, claim.id, cursor, 64, false)?;
            cursor = page.items.last().map(|member| member.position);
            for member in page.items {
                if let IntakeDestination::AlbumGroup { key, .. } = &member.destination {
                    groups
                        .entry(key.clone())
                        .or_default()
                        .push(member.plan.source.package_name.clone());
                }
            }
            if page.next_cursor.is_none() {
                break;
            }
        }
        Ok(groups
            .into_iter()
            .filter_map(|(key, names)| suggested_group_title(&names).map(|title| (title, key)))
            .collect())
    }

    /// Entries made before importer-suggested album titles stopped counting
    /// as typed ones: release the title where it provably came from the
    /// suggestion, so a later match names the album. Proof: the batch's group
    /// is exactly the folders the importer would suggest grouping, under that
    /// title, and the entry's typed title is still that title. Anything else
    /// is left; the entry's "Use the match's name" fixes it.
    ///
    /// Each entry is checked once and then marked, so a title the person
    /// types later, even the same one, is never cleared. An entry that fails
    /// is reported and looked at again next pass; it never stops the others.
    pub fn release_suggested_album_titles(&self) -> Result<SuggestedTitleRelease> {
        let mut outcome = SuggestedTitleRelease::default();
        let mut batches: std::collections::BTreeMap<JobId, Option<Vec<IntakePackageRecord>>> =
            std::collections::BTreeMap::new();
        for (user_id, intake, item_id, title) in self.provisional_imports.album_group_titles()? {
            let members = match batches.entry(intake) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    match self.album_group_members(user_id, intake) {
                        Ok(members) => entry.insert(members),
                        Err(error) => {
                            outcome.failed.push((item_id, error));
                            continue;
                        }
                    }
                }
            };
            match self.release_suggested_album_title(user_id, item_id, &title, members.as_deref()) {
                Ok(Some(released)) => {
                    if let Err(error) = self
                        .provisional_imports
                        .mark_album_group_title_checked(intake, item_id)
                    {
                        outcome.failed.push((item_id, error));
                    } else if released {
                        outcome.released += 1;
                    }
                }
                // Not published yet: look again next pass.
                Ok(None) => {}
                Err(error) => outcome.failed.push((item_id, error)),
            }
        }
        Ok(outcome)
    }

    /// The batch's album-group members, or `None` when the batch is gone.
    fn album_group_members(
        &self,
        user_id: UserId,
        intake: JobId,
    ) -> Result<Option<Vec<IntakePackageRecord>>> {
        let mut members = Vec::new();
        let mut cursor = None;
        loop {
            let page = match self
                .intake_port
                .intake_members(user_id, intake, cursor, 64, false)
            {
                Ok(page) => page,
                Err(Error::NotFound | Error::Forbidden) => return Ok(None),
                Err(error) => return Err(error),
            };
            cursor = page.items.last().map(|member| member.position);
            members.extend(page.items.into_iter().filter(|member| {
                matches!(member.destination, IntakeDestination::AlbumGroup { .. })
            }));
            if page.next_cursor.is_none() {
                return Ok(Some(members));
            }
        }
    }

    /// Check one entry. `Some(true)` when its title was released,
    /// `Some(false)` when the check is settled with nothing to release, and
    /// `None` when it can't be decided yet.
    fn release_suggested_album_title(
        &self,
        user_id: UserId,
        item_id: ItemId,
        title: &str,
        members: Option<&[IntakePackageRecord]>,
    ) -> Result<Option<bool>> {
        let names = members
            .unwrap_or_default()
            .iter()
            .filter(|member| {
                matches!(&member.destination, IntakeDestination::AlbumGroup {
                    title: Some(group), ..
                } if group == title)
            })
            .map(|member| member.plan.source.package_name.clone())
            .collect::<Vec<_>>();
        if suggested_group_title(&names).as_deref() != Some(title) {
            return Ok(Some(false));
        }
        let item = match self.reader.item(item_id) {
            Ok(item) => item,
            Err(Error::NotFound) => return Ok(Some(false)),
            Err(error) => return Err(error),
        };
        let Some(record) = self
            .processing
            .metadata_authority(item.collection_id, item.id)?
        else {
            return Ok(None);
        };
        if !record.authority.field_overrides.iter().any(|field| {
            field.field == MetadataField::Title && field.value == title && field.language.is_none()
        }) {
            return Ok(Some(false));
        }
        let actor = Principal {
            user_id,
            administrator: false,
            device_id: None,
        };
        match self.update_metadata_authority(
            &actor,
            item.id,
            UpdateMetadataAuthorityCommand {
                expected_revision: record.revision,
                change: MetadataAuthorityChange::ClearFieldOverride {
                    field: MetadataField::Title,
                },
            },
            &CommandContext::new(format!("release-suggested-title-{}", item.id))?,
        ) {
            Ok(_) => Ok(Some(true)),
            // Another change won, the person may not change it (a role too
            // low, or none at all, which answers as not found), or the
            // release already ran once (its key is taken): leave the title.
            Err(
                Error::Conflict | Error::Forbidden | Error::NotFound | Error::IdempotencyConflict,
            ) => Ok(Some(false)),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn run_bulk_intake(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        let intake = self.intake_port.intake(claim.user_id, claim.id)?;
        let eligibility =
            self.content_write_eligibility_for_user(claim.user_id, intake.session.collection_id)?;
        self.validate_frozen_binding(&eligibility, &intake.binding)?;
        let suggested_titles = self.intake_suggested_titles(claim)?;
        loop {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                return Err(Error::JobCancelled);
            }
            let page = self
                .intake_port
                .intake_members(claim.user_id, claim.id, None, 32, true)?;
            if page.items.is_empty() {
                break;
            }
            let mut records = Vec::new();
            let mut intents = Vec::new();
            let mut positions = Vec::new();
            for member in page.items {
                let mut package = member.plan.clone();
                package.position = 0;
                let destination = match &member.destination {
                    IntakeDestination::Existing {
                        item_id,
                        expected_revision,
                        ..
                    } => Some(IngestDestination {
                        item_id: *item_id,
                        expected_revision: *expected_revision,
                    }),
                    _ => None,
                };
                let command = StartIngestCommand {
                    purchase: None,
                    clean_reimport: None,
                    plan: IngestPlan {
                        collection_id: intake.session.collection_id,
                        token: member.plan_token,
                        packages: vec![package],
                        opus_import: None,
                        flac_unavailable: None,
                    },
                    analysis: intake.session.analysis,
                    enrichment: if intake.session.automatic_metadata
                        && intake.session.analysis == IngestAnalysisPolicy::Automatic
                    {
                        IngestEnrichmentPolicy::Automatic
                    } else {
                        IngestEnrichmentPolicy::None
                    },
                    prepare_music: intake.session.prepare_music
                        && intake.session.analysis == IngestAnalysisPolicy::Automatic
                        && member.plan.preparation_available,
                    audio_preparation: if intake.session.analysis
                        == IngestAnalysisPolicy::PreserveOnly
                    {
                        Some(ImportAudioPreparation::None)
                    } else if intake.session.prepare_music && member.plan.preparation_available {
                        None
                    } else {
                        Some(match intake.session.audio_preparation {
                            Some(ImportAudioPreparation::Flac)
                                if !member.plan.preparation_available =>
                            {
                                ImportAudioPreparation::None
                            }
                            Some(choice) => choice,
                            None => intake
                                .session
                                .opus_import
                                .unwrap_or_default()
                                .for_package(&member.plan),
                        })
                    },
                    destination,
                };
                let (mut child_records, mut child_intents) = match self.build_guided_import_records(
                    claim.user_id,
                    &command,
                    &format!("{}:{}", claim.id, member.position),
                ) {
                    Ok(records) => records,
                    Err(error @ (Error::Conflict | Error::Invalid(_) | Error::Unavailable(_))) => {
                        self.intake_port.reject_intake_member(
                            claim,
                            member.position,
                            &error.to_string(),
                        )?;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let record = child_records.first_mut().ok_or(Error::Conflict)?;
                let intent = child_intents.first_mut().ok_or(Error::Conflict)?;
                let (copy_key, title) = match &member.destination {
                    IntakeDestination::AlbumGroup {
                        key,
                        title,
                        copy_key,
                    } => {
                        intent.target_item_id = ItemId(deterministic_inventory_uuid(
                            claim.user_id,
                            "intake.album",
                            &format!("{}:{key}", claim.id),
                        ));
                        (copy_key.clone(), title.clone())
                    }
                    IntakeDestination::Existing { copy_key, .. } => (copy_key.clone(), None),
                    IntakeDestination::Separate => (member.position.to_string(), None),
                };
                // A title the importer derived from the folder names (its own
                // "discs of one album" suggestion) is not one the person typed.
                let manual_title = title.clone().filter(|title| {
                    suggested_titles.get(title.as_str()).is_none_or(|key| {
                        match &member.destination {
                            IntakeDestination::AlbumGroup { key: group, .. } => group != key,
                            _ => true,
                        }
                    })
                });
                if let Some(title) = title {
                    intent.default_title = title;
                }
                let physical = self
                    .modules
                    .ingest_policy(&eligibility.owner)
                    .map_err(Error::from)?
                    .create_physical_copy;
                // A separate entry gets one copy; grouped or attached folders
                // use the copy name the person gave. Collections whose module
                // keeps no physical copies (Video) get none.
                let copy_label = if !physical {
                    String::new()
                } else {
                    match &member.destination {
                        IntakeDestination::Separate => "Imported copy".to_string(),
                        _ => copy_key.clone(),
                    }
                };
                intent.bulk_context = Some(GuidedBulkContext {
                    intake_id: claim.id,
                    manual_title,
                    copy_id: physical.then(|| {
                        SpecimenId(deterministic_inventory_uuid(
                            claim.user_id,
                            "intake.copy",
                            &format!("{}:{}:{copy_key}", claim.id, intent.target_item_id),
                        ))
                    }),
                    copy_label,
                    album_order: matches!(member.destination, IntakeDestination::AlbumGroup { .. })
                        .then_some(member.position),
                    // This code never saves a suggestion as typed, so there
                    // is nothing for the one-time release to look at.
                    title_release_checked: true,
                });
                if intent.created_item {
                    record.view.association.item_id = None;
                }
                positions.push(member.position);
                records.extend(child_records);
                intents.extend(child_intents);
            }
            if !records.is_empty() {
                match self.intake_port.admit_intake_members(
                    claim,
                    &positions,
                    records.clone(),
                    intents.clone(),
                ) {
                    Ok(()) => {}
                    Err(Error::Conflict) => {
                        for ((position, record), intent) in
                            positions.into_iter().zip(records).zip(intents)
                        {
                            match self.intake_port.admit_intake_members(
                                claim,
                                &[position],
                                vec![record],
                                vec![intent],
                            ) {
                                Ok(()) => {}
                                Err(Error::Conflict) => self.intake_port.reject_intake_member(
                                    claim,
                                    position,
                                    "The destination changed after review. Review it again.",
                                )?,
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            let current = self.intake_port.intake(claim.user_id, claim.id)?.session;
            self.jobs.heartbeat_job(
                claim.id,
                &claim.claim_token,
                "admitting",
                u64::from(current.admitted + current.rejected),
                30,
            )?;
        }
        Ok(serde_json::json!({"intake_id":claim.id}))
    }
    pub fn resume_bulk_intakes(&self) -> Result<()> {
        let mut after = None;
        loop {
            let records = self.intake_port.unfinished_intakes(after, 128)?;
            if records.is_empty() {
                break;
            }
            after = records.last().map(|record| record.session.id);
            for record in records {
                match self.intake_port.intake(record.user_id, record.session.id) {
                    Ok(_) => {}
                    Err(Error::Forbidden | Error::NotFound | Error::Unauthenticated) => continue,
                    Err(error) => return Err(error),
                }
                if matches!(record.session.state, IntakeState::Cancelling) {
                    let mut cursor = None;
                    loop {
                        let page = self.intake_port.intake_members(
                            record.user_id,
                            record.session.id,
                            cursor,
                            64,
                            false,
                        )?;
                        cursor = page.items.last().map(|member| member.position);
                        for member in page.items {
                            if let Some(id) = member.import_id {
                                let import = self.provisional_imports.import_record(id)?;
                                if !matches!(
                                    import.view.phase,
                                    ImportPhase::Cancelled | ImportPhase::Published
                                ) {
                                    self.provisional_imports
                                        .cancel_guided_import(id, import.view.revision)?;
                                }
                            }
                        }
                        if page.next_cursor.is_none() {
                            break;
                        }
                    }
                }
                self.intake_port
                    .reconcile_intake_state(record.user_id, record.session.id)?;
            }
        }
        Ok(())
    }
}
/// Package names to check for discs of one album before an import starts.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestAlbumGroups {
    pub collection_id: CollectionId,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct AlbumGroupSuggestions {
    pub groups: Vec<collector_modules::music::AlbumGroupSuggestion>,
}

impl CollectionService {
    /// Suggest album groups from package names alone, before anything is
    /// uploaded. Only music collections group discs into albums.
    pub fn suggest_album_groups(
        &self,
        actor: &Principal,
        command: SuggestAlbumGroups,
    ) -> Result<AlbumGroupSuggestions> {
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        if command.names.len() > INTAKE_PACKAGE_LIMIT as usize
            || command.names.iter().any(|name| name.len() > 4096)
        {
            return Err(Error::Invalid(
                "Suggest album groups for at most 10,000 folder names.".into(),
            ));
        }
        if eligibility.owner.0 != "org.junk.music" {
            return Ok(AlbumGroupSuggestions { groups: vec![] });
        }
        let names = command.names.iter().map(String::as_str).collect::<Vec<_>>();
        Ok(AlbumGroupSuggestions {
            groups: collector_modules::music::suggest_album_groups(&names),
        })
    }
}

/// The title the importer suggests when exactly these folders look like the
/// discs of one album, or `None`.
pub(crate) fn suggested_group_title(names: &[String]) -> Option<String> {
    let names = names.iter().map(String::as_str).collect::<Vec<_>>();
    let groups = collector_modules::music::suggest_album_groups(&names);
    match groups.as_slice() {
        [group] if group.members.len() == names.len() => Some(group.title.clone()),
        _ => None,
    }
}

fn validate_intake_label(value: &str) -> Result<()> {
    if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err(Error::Invalid("Names must be 1–512 characters.".into()));
    }
    Ok(())
}
fn plan_token_for_package(
    collection: CollectionId,
    binding: &CollectionBinding,
    package: &IngestPackageSelection,
) -> Result<String> {
    Ok(Digest::sha256(
        &serde_json::to_vec(&(collection, binding, package))
            .map_err(|error| Error::Invalid(error.to_string()))?,
    )
    .hex)
}
