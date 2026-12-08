//! Application-owned library maintenance. Durable execution lives in private state;
//! metadata decisions remain portable authority records.
use crate::*;

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MetadataPreferences {
    pub revision: Revision,
    pub language: LanguageTag,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMetadataPreferences {
    pub expected_revision: Revision,
    pub language: LanguageTag,
}

pub trait LibraryCarePort: Send + Sync {
    fn metadata_item_scope(&self, item: ItemId) -> Result<CollectionId>;
    fn metadata_read_clock(&self, item: ItemId) -> Result<String>;
    fn library_item_scope(&self, item: ItemId) -> Result<CollectionId>;
    fn library_track_count(
        &self,
        item: ItemId,
        namespace: &str,
        language: &str,
        role: Role,
    ) -> Result<Option<(String, u64)>>;
    fn library_track_cache(
        &self,
        item: ItemId,
        namespace: &str,
        language: &str,
        role: Role,
    ) -> Result<Option<(String, Vec<collector_api_types::MusicTrackAvailability>)>>;
    fn cache_library_tracks(
        &self,
        namespace: &str,
        language: &str,
        role: Role,
        generation: &str,
        entry: &LibraryEntry,
        tracks: &[collector_api_types::MusicTrackAvailability],
    ) -> Result<()>;
    fn library_revision(&self) -> Result<String>;
    fn library_read_revisions(&self) -> Result<(String, String)>;
    fn library_count(
        &self,
        user: UserId,
        query: BrowseQuery,
        namespace: &str,
        language: &str,
    ) -> Result<u64>;

    fn next_library_entry_build(&self, namespace: &str) -> Result<Option<LibraryEntryBuild>>;
    fn defer_library_entry_build(&self, namespace: &str, build: &LibraryEntryBuild) -> Result<()>;
    fn library_entry_sources(
        &self,
        user: UserId,
        query: BrowseQuery,
        namespace: &str,
        language: &str,
        ids: Option<&[ItemId]>,
        // Whether to work out what needs the reader (`LibraryEntrySource::needs_you`).
        needs_you: bool,
    ) -> Result<Page<LibraryEntrySource>>;
    fn cache_library_entry(
        &self,
        namespace: &str,
        language: &str,
        role: Role,
        generation: &str,
        entry: &LibraryEntry,
    ) -> Result<bool>;
    fn digital_matching_jobs(&self, user: UserId, item: ItemId) -> Result<Vec<JobRecord>>;
    fn cd_check_jobs(&self, user: UserId, item: ItemId) -> Result<Vec<JobRecord>>;
    fn cd_settings(&self, collection: CollectionId) -> Result<CdLibrarySettings>;
    fn save_cd_settings(
        &self,
        collection: CollectionId,
        command: &UpdateCdLibrarySettings,
    ) -> Result<CdLibrarySettings>;
    fn metadata_resolution_jobs(
        &self,
        user: UserId,
        item: ItemId,
    ) -> Result<Vec<crate::MetadataResolutionRecord>>;
    fn metadata_care_entries(
        &self,
        user: UserId,
        query: &MetadataCareQuery,
        namespace: &str,
        language: &str,
    ) -> Result<Page<MetadataCareRow>>;
    fn metadata_care_items(&self, user: UserId, query: &MetadataCareQuery) -> Result<Page<Item>>;
    fn metadata_coverage_summary(
        &self,
        user: UserId,
        collection_id: CollectionId,
    ) -> Result<MetadataCoverageSummary>;
    /// Whether a saved format covers fewer tracks than the album plays.
    fn partial_saved_format(&self, item: ItemId) -> Result<bool>;
    /// Reasons of one entry worked out when read (a failed lookup or import,
    /// an import waiting for a choice, other failed work, a grouping
    /// proposal, blocked album playback): the same rules the Review list
    /// uses, so an entry's own review agrees with its row.
    fn live_review_reasons(
        &self,
        user: UserId,
        item: ItemId,
        module: &str,
    ) -> Result<Vec<(crate::MetadataReviewReason, crate::ReviewReasonFacts)>>;
    /// Whether an import of this entry the user started is still working.
    /// While it is, the reasons worked out after reading tracks are not
    /// known yet, and the entry's review leaves them out.
    fn entry_import_working(&self, user: UserId, item: ItemId) -> Result<bool>;
    /// Save the reasons worked out after reading an entry's tracks for the
    /// entry's version `generation`; a newer version ignores them.
    fn save_derived_review_reasons(
        &self,
        item: ItemId,
        generation: &str,
        reasons: &[(crate::MetadataReviewReason, crate::StoredReasonFacts)],
        blocked: bool,
    ) -> Result<()>;
    /// Whether any two of these entries were marked as separate.
    fn any_separated(&self, items: &[ItemId]) -> Result<bool>;
    /// Entries whose imports finished recently and that need nothing, newest
    /// first. One row per entry, however many imports went into it.
    fn review_done(&self, user: UserId, query: &ReviewDoneQuery) -> Result<Page<ReviewDoneEntry>>;
    /// Entry and import ids of one batch import, by where they stand now.
    fn intake_review_groups(&self, user: UserId, intake: JobId) -> Result<IntakeReviewGroups>;
    /// Albums with saved (non-original) formats, with totals per format.
    fn saved_format_albums(
        &self,
        user: UserId,
        query: &crate::SavedFormatsQuery,
    ) -> Result<crate::SavedFormatsPage>;
    /// Entry counts per review level across collections the user curates,
    /// under the same filters the Review lists use.
    fn review_counts(&self, user: UserId, query: &ReviewCountsQuery) -> Result<ReviewCounts>;
    fn album_group_proposals(
        &self,
        user: UserId,
        item: ItemId,
        after: Option<ItemId>,
        limit: u16,
    ) -> Result<Page<Item>>;
    fn preparation_care_rows(
        &self,
        user: UserId,
        query: &MetadataCareQuery,
        profile: &ConversionProfile,
        namespace: &str,
        language: &str,
    ) -> Result<PreparationCarePage>;
    fn preparation_batch_selection(
        &self,
        user: UserId,
        selection: &crate::LibrarySelection,
        profile: &ConversionProfile,
        namespace: &str,
        language: &str,
    ) -> Result<Vec<crate::PreparationBatchEntry>>;
    fn metadata_preferences(&self, user: UserId) -> Result<MetadataPreferences>;
    fn save_metadata_preferences(
        &self,
        user: UserId,
        command: &UpdateMetadataPreferences,
    ) -> Result<MetadataPreferences>;
}

impl CollectionService {
    pub fn metadata_preferences(&self, actor: &Principal) -> Result<MetadataPreferences> {
        self.care.metadata_preferences(actor.user_id)
    }
    pub fn update_metadata_preferences(
        &self,
        actor: &Principal,
        command: UpdateMetadataPreferences,
        context: &CommandContext,
    ) -> Result<MetadataPreferences> {
        LanguageTag::new(command.language.as_str())?;
        self.execute_command(
            actor,
            context,
            "metadata.preferences",
            &command,
            |effects| effects.save_metadata_preferences(actor.user_id, &command),
        )
    }
    pub(crate) fn metadata_language(&self, user: UserId) -> Result<String> {
        Ok(self
            .care
            .metadata_preferences(user)?
            .language
            .as_str()
            .to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataFreshnessFilter {
    All,
    MatchedMusicBrainz,
    MissingDetails,
    Unmatched,
    HasDiscogsLinkNotFetched,
    HasDiscogsCredits,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MetadataCoverageSummary {
    pub total: u32,
    pub matched_musicbrainz: u32,
    pub missing_details: u32,
    pub unmatched: u32,
    #[serde(default)]
    pub discogs_link_pending: u32,
    #[serde(default)]
    pub discogs_fetched: u32,
    #[serde(default)]
    pub discogs_configured: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MetadataCareQuery {
    pub collection_id: Option<CollectionId>,
    #[serde(default)]
    pub search: String,
    pub reason: Option<MetadataReviewReason>,
    /// Only Polish or Setup reasons; other levels use `needs_attention`.
    #[serde(default)]
    pub level: Option<crate::ReviewLevel>,
    #[serde(default = "needs_attention_default")]
    pub needs_attention: bool,
    /// Optional metadata coverage/freshness filter (used by Maintenance).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_status: Option<MetadataFreshnessFilter>,
    /// Only entries waiting for this game catalog (a `SetupSystemCount` key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_system: Option<String>,
    /// Only entries that one batch import went into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intake_id: Option<JobId>,
    /// With `needs_attention`, also list entries whose only reasons are
    /// nice-to-haves (Polish).
    #[serde(default)]
    pub include_polish: bool,
    /// Only entries of collections of this type, so a reason shared by
    /// several types can be filtered for one of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<ModuleId>,
    /// Only this entry, so a caller can ask whether one entry is in the
    /// list under these filters (Review's queue does, when an entry is no
    /// longer at its place).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<ItemId>,
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}
fn needs_attention_default() -> bool {
    true
}
impl CollectionService {
    pub fn metadata_care(
        &self,
        actor: &Principal,
        query: MetadataCareQuery,
    ) -> Result<Page<MetadataCareEntry>> {
        if let Some(collection) = query.collection_id {
            self.authorize(actor, collection, Action::Curate)?;
        }
        let page = self.care.metadata_care_entries(
            actor.user_id,
            &query,
            &self.library_namespace()?,
            &self.metadata_language(actor.user_id)?,
        )?;
        let mut items = Vec::new();
        let mut roles = std::collections::BTreeMap::new();
        for source in page.items {
            let role = match roles.get(&source.entry.collection_id) {
                Some(role) => *role,
                None => {
                    let role = self.authorize(actor, source.entry.collection_id, Action::Curate)?;
                    roles.insert(source.entry.collection_id, role);
                    role
                }
            };
            if role != source.role {
                return Err(Error::Conflict);
            }
            items.push(source.entry);
        }
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }

    pub fn metadata_coverage_summary(
        &self,
        actor: &Principal,
        collection_id: CollectionId,
    ) -> Result<MetadataCoverageSummary> {
        self.authorize(actor, collection_id, Action::Curate)?;
        let mut summary = self
            .care
            .metadata_coverage_summary(actor.user_id, collection_id)?;
        summary.discogs_configured = self
            .streaming_providers
            .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
            && self
                .catalog_parsers
                .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID);
        Ok(summary)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PreparationReadiness {
    pub discs: u16,
    pub tracks: u32,
    pub ready: u32,
    pub preparing: u32,
    pub needs_attention: bool,
    #[serde(default)]
    pub incomplete_coverage: bool,
}

impl PreparationReadiness {
    pub(crate) fn from_plan(plan: &MusicAlbumPreparationPlan, incomplete_coverage: bool) -> Self {
        let mut summary = Self {
            discs: plan.discs.len().try_into().unwrap_or(u16::MAX),
            tracks: 0,
            ready: 0,
            preparing: 0,
            needs_attention: incomplete_coverage || plan.discs.is_empty(),
            incomplete_coverage,
        };
        for disc in &plan.discs {
            // Alternatives represent the same disc. Prefer a complete source,
            // then the most ready source, without adding duplicate track counts.
            if let Some(source) = disc.sources.iter().max_by_key(|source| {
                (
                    source.track_count == source.already_available,
                    source.already_available,
                    source.preparing,
                    source.track_count,
                )
            }) {
                summary.tracks += u32::from(source.track_count);
                summary.ready += u32::from(source.already_available);
                summary.preparing += u32::from(source.preparing);
                summary.needs_attention |= source.track_count != source.already_available;
            }
        }
        summary
    }
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PreparationCareEntry {
    pub item: LibraryEntry,
    pub revision: Revision,
    pub readiness: Option<PreparationReadiness>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct PreparationCarePage {
    pub items: Vec<PreparationCareEntry>,
    pub next_cursor: Option<String>,
    pub catalog_revision: String,
    pub summary_state: LibrarySummaryState,
}

impl CollectionService {
    pub fn preparation_revision(&self) -> Result<String> {
        self.care.library_revision()
    }

    pub fn preparation_care(
        &self,
        actor: &Principal,
        query: MetadataCareQuery,
        profile: &ConversionProfile,
    ) -> Result<PreparationCarePage> {
        if let Some(collection) = query.collection_id {
            self.authorize(actor, collection, Action::Curate)?;
        }
        profile.validate()?;
        self.care.preparation_care_rows(
            actor.user_id,
            &query,
            profile,
            &self.library_namespace()?,
            &self.metadata_language(actor.user_id)?,
        )
    }
}

impl CollectionService {
    pub fn album_group_proposals(
        &self,
        actor: &Principal,
        item: ItemId,
        after: Option<ItemId>,
        limit: u16,
    ) -> Result<Page<PresentedItem>> {
        let entry = self.reader.item(item)?;
        self.authorize(actor, entry.collection_id, Action::Curate)?;
        let page = self
            .care
            .album_group_proposals(actor.user_id, item, after, limit)?;
        let mut items = Vec::new();
        for item in page.items {
            items.push(self.item_presented(actor, item.id)?);
        }
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }
}

/// Counts for the Review tabs and the sidebar badge. Read from catalog and
/// private rows; no payload is opened.
#[derive(Clone, Debug, Default, Serialize, utoipa::ToSchema)]
pub struct ReviewCounts {
    /// Rows under Needs you: entries with a Blocked or Decision reason plus
    /// imports that stopped before they became an entry.
    pub needs_you: u64,
    /// The entries among `needs_you`.
    pub needs_you_entries: u64,
    /// The imports without an entry among `needs_you`.
    pub needs_you_imports: u64,
    /// Rows under Needs you with nice-to-haves switched on
    /// (`needs_you + nice_to_haves`).
    pub needs_you_with_polish: u64,
    /// Entries the "Also show nice-to-haves" switch adds: a Polish reason
    /// and nothing more urgent.
    pub nice_to_haves: u64,
    /// Entries waiting on setup, such as a game catalog for their system.
    pub setup: u64,
    /// Imports still being saved, identified or converted.
    pub working: u64,
    /// Entries under Done recently.
    pub done_recently: u64,
    /// Entries waiting for a game catalog, grouped by the download they need.
    pub setup_systems: Vec<SetupSystemCount>,
}

/// The filters Review's lists share, so each count is read under the same
/// filters as the rows it counts. Search and reason narrow both the entries
/// and the imports that never became an entry (by folder name and by the
/// import's own reason); a catalog wait is about entries only, so it leaves
/// those imports out.
#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ReviewCountsQuery {
    pub collection_id: Option<CollectionId>,
    /// Only entries and imports of one batch import.
    pub intake_id: Option<JobId>,
    /// Words in the entry's name (or an entry-less import's folder name), as
    /// the Needs you list matches them.
    #[serde(default)]
    pub search: String,
    pub reason: Option<MetadataReviewReason>,
    /// Only entries waiting for this game catalog (a `SetupSystemCount` key).
    pub setup_system: Option<String>,
    /// Only entries and imports of collections of this type.
    pub module: Option<ModuleId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, utoipa::ToSchema, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ReviewDoneQuery {
    pub collection_id: Option<CollectionId>,
    /// Only entries one batch import went into.
    pub intake_id: Option<JobId>,
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}

/// The reasons one collection type offers to Review's reason filter.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct ReviewReasonGroup {
    pub module: ModuleId,
    /// The type's name, such as Music, to head the group.
    pub label: String,
    pub reasons: Vec<crate::ReviewReasonOption>,
}

/// One entry under Done recently. A grouped two-disc album is one row.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct ReviewDoneEntry {
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub module: ModuleId,
    pub title: String,
    pub subtitle: String,
    pub artwork: Option<LibraryArtwork>,
    /// How many finished imports went into it.
    pub imports: u32,
    pub finished_at: DateTime<Utc>,
}

/// Ids of one batch import's results, by where they stand now. Each list
/// holds at most 200 ids; the counts are exact.
#[derive(Clone, Debug, Default, Serialize, utoipa::ToSchema)]
pub struct IntakeReviewGroups {
    /// Entries that finished and need nothing.
    pub added: Vec<ItemId>,
    pub added_count: u64,
    /// Entries with a Blocked or Decision reason.
    pub needs_you: Vec<ItemId>,
    pub needs_you_count: u64,
    /// Imports that stopped before they became an entry.
    pub needs_you_imports: Vec<ImportId>,
    pub needs_you_imports_count: u64,
    /// Imports still working.
    pub working: Vec<ImportId>,
    pub working_count: u64,
}

/// What became of one batch import, for "Import finished: 6 added, 1 needs
/// you". The lists name the ids of each group; the `intake_id` filter on the
/// Review list and counts shows the same groups in full.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct IntakeReviewSummary {
    pub intake_id: JobId,
    pub collection_id: CollectionId,
    /// True once nothing of the batch is still working.
    pub finished: bool,
    /// Folders the batch was asked to import.
    pub folders: u32,
    /// Folders that could not start (for example, their destination changed).
    pub not_started: u32,
    #[serde(flatten)]
    pub groups: IntakeReviewGroups,
}

/// Entries that wait for the same game catalog download.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct SetupSystemCount {
    /// Filter value for `setup_system` in Review lists.
    pub key: String,
    /// Catalog names that would settle it; several when the bytes alone don't
    /// name one system, empty when no system could be told at all.
    pub systems: Vec<String>,
    pub entries: u64,
}

impl CollectionService {
    pub fn review_counts(
        &self,
        actor: &Principal,
        query: ReviewCountsQuery,
    ) -> Result<ReviewCounts> {
        if let Some(collection) = query.collection_id {
            self.authorize(actor, collection, Action::Curate)?;
        }
        if let Some(intake) = query.intake_id {
            self.intake(actor, intake)?;
        }
        self.care.review_counts(actor.user_id, &query)
    }

    /// The reasons Review may filter by, grouped by collection type: for one
    /// collection only its own type's reasons, so a games collection never
    /// offers album reasons; across collections one group for each type the
    /// person curates, by type name.
    pub fn review_reason_options(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
    ) -> Result<Vec<ReviewReasonGroup>> {
        let modules = match collection {
            Some(collection) => {
                self.authorize(actor, collection, Action::Curate)?;
                match self.reader.collection(collection)?.binding {
                    CollectionBinding::Assigned { module } => vec![module],
                    CollectionBinding::LegacyUnassigned => vec![],
                }
            }
            None => {
                let mut modules = std::collections::BTreeSet::new();
                for collection in self.reader.collections(actor.user_id)? {
                    if let CollectionBinding::Assigned { module } = collection.binding
                        && self
                            .reader
                            .role(actor.user_id, collection.id)?
                            .allows(Action::Curate)
                    {
                        modules.insert(module);
                    }
                }
                modules.into_iter().collect()
            }
        };
        let descriptors = self.modules.descriptors();
        let mut groups = modules
            .into_iter()
            .map(|module| ReviewReasonGroup {
                label: descriptors
                    .iter()
                    .find(|value| value.id == module)
                    .map(|value| value.collection_type_label.clone())
                    .unwrap_or_else(|| module.0.clone()),
                reasons: crate::review_reason_options(&module.0),
                module,
            })
            .filter(|group| !group.reasons.is_empty())
            .collect::<Vec<_>>();
        groups.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(groups)
    }

    /// Entries whose imports finished recently and need nothing.
    pub fn review_done(
        &self,
        actor: &Principal,
        query: ReviewDoneQuery,
    ) -> Result<Page<ReviewDoneEntry>> {
        if let Some(collection) = query.collection_id {
            self.authorize(actor, collection, Action::Curate)?;
        }
        if let Some(intake) = query.intake_id {
            self.intake(actor, intake)?;
        }
        if !(1..=200).contains(&query.limit.unwrap_or(50)) {
            return Err(Error::Invalid("Use a page of 1–200 entries.".into()));
        }
        self.care.review_done(actor.user_id, &query)
    }

    /// What became of one batch import.
    pub fn intake_review_summary(
        &self,
        actor: &Principal,
        intake: JobId,
    ) -> Result<IntakeReviewSummary> {
        let session = self.intake(actor, intake)?;
        let groups = self.care.intake_review_groups(actor.user_id, intake)?;
        Ok(IntakeReviewSummary {
            intake_id: intake,
            collection_id: session.collection_id,
            // Every folder was either started or turned away, and none of
            // the started ones is still working.
            finished: groups.working_count == 0
                && !matches!(session.state, crate::IntakeState::Draft)
                && session.admitted + session.rejected >= session.package_count,
            folders: session.package_count,
            not_started: session.rejected,
            groups,
        })
    }
}

/// Only fields consumed by Metadata rows; full graphs stay behind detail reads.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataCareEntry {
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub title: String,
    pub subtitle: String,
    pub module: ModuleId,
    pub artwork: Option<LibraryArtwork>,
    pub summary_state: LibrarySummaryState,
    pub metadata_provisional: bool,
    pub metadata_tentative: bool,
    pub matching: Option<MetadataMatchingStatus>,
    /// Open review reasons with their words and ways out, most urgent first,
    /// so a row can say what is wrong and act without a detail read.
    pub reasons: Vec<crate::ReviewReasonView>,
    #[serde(default)]
    pub musicbrainz_matched: bool,
    #[serde(default)]
    pub musicbrainz_details_fetched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub musicbrainz_updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub has_discogs_link: bool,
    #[serde(default)]
    pub has_discogs_credits: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MetadataMatchingStatus {
    pub phase: String,
    pub id: JobId,
    pub state: JobState,
}
pub struct MetadataCareRow {
    pub entry: MetadataCareEntry,
    pub role: Role,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct MetadataReadRevision {
    pub revision: String,
}
impl CollectionService {
    pub fn metadata_read_revision(
        &self,
        actor: &Principal,
        item: ItemId,
    ) -> Result<MetadataReadRevision> {
        let collection = self.care.metadata_item_scope(item)?;
        let role = self.authorize(actor, collection, Action::Curate)?;
        let revision = Digest::sha256(
            &serde_json::to_vec(&(
                item,
                role,
                self.metadata_language(actor.user_id)?,
                self.care.metadata_read_clock(item)?,
                self.library_namespace()?,
                self.streaming_providers.keys().collect::<Vec<_>>(),
            ))
            .map_err(|e| Error::Storage(e.to_string()))?,
        )
        .hex;
        Ok(MetadataReadRevision { revision })
    }
}
