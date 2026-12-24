//! Frozen library selections and rolling admission for library care.
use crate::*;
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BulkLibraryKind {
    Metadata,
    AccurateRip,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "selection", rename_all = "snake_case", deny_unknown_fields)]
pub enum LibrarySelection {
    Explicit {
        items: Vec<ItemId>,
    },
    AllMatching {
        query: MetadataCareQuery,
        exclusions: Vec<ItemId>,
    },
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetadataBatchMode {
    #[default]
    Lookup,
    RefreshAdopted,
    DiscogsCredits,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewBulkLibrary {
    pub kind: BulkLibraryKind,
    #[serde(default)]
    pub metadata_mode: MetadataBatchMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acquire_artwork: Option<bool>,
    pub selection: LibrarySelection,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BulkLibraryState {
    Preview,
    Accepted,
    Completed,
    Cancelling,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BulkMemberState {
    Ready,
    Excluded,
    Queued,
    Running,
    Succeeded,
    Failed,
    Review,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BulkLibrarySummary {
    pub id: JobId,
    pub kind: BulkLibraryKind,
    #[serde(default)]
    pub metadata_mode: MetadataBatchMode,
    pub state: BulkLibraryState,
    pub selected: u32,
    pub tracks: u32,
    pub already_ready: u32,
    pub excluded: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub pending: u32,
    pub source_bytes: ByteLength,
    /// The collections its entries belong to. Lists show a batch only while
    /// the person can still curate one of them. Older batches get it from
    /// their entries when the server starts.
    #[serde(default)]
    pub collection_ids: Vec<CollectionId>,
    pub can_start: bool,
    pub can_cancel: bool,
    pub can_retry: bool,
    pub admission_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
/// A batch's counts over some of its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkLibraryCounts {
    pub selected: u32,
    pub excluded: u32,
    pub pending: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub tracks: u32,
    pub already_ready: u32,
    pub source_bytes: ByteLength,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BulkLibraryMemberView {
    pub position: u32,
    pub item_id: ItemId,
    pub collection_id: CollectionId,
    pub title: String,
    pub artwork_asset_id: Option<AssetId>,
    pub state: BulkMemberState,
    pub reason: Option<String>,
    pub job_id: Option<JobId>,
    pub tracks: u16,
    pub already_ready: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrozenBulkLibraryMember {
    pub view: BulkLibraryMemberView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
    pub input: Option<FrozenJobInput>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivateBulkLibrary {
    pub user_id: UserId,
    pub summary: BulkLibrarySummary,
}
#[derive(Clone, Copy, Debug)]
pub enum BulkMemberFilter {
    All,
    Selected,
    Admission,
    Unsettled,
}
pub trait BulkLibraryPort: Send + Sync {
    fn freeze_bulk_library(
        &self,
        record: PrivateBulkLibrary,
        members: Vec<FrozenBulkLibraryMember>,
    ) -> Result<BulkLibrarySummary>;
    fn bulk_library(&self, user: UserId, id: JobId) -> Result<PrivateBulkLibrary>;
    /// The person's batches with an entry in one of `collections`.
    fn bulk_library_page(
        &self,
        user: UserId,
        collections: &[CollectionId],
        after: Option<JobId>,
        limit: u16,
    ) -> Result<Page<BulkLibrarySummary>>;
    /// The person's batches that are still running, newest first, with an
    /// entry in one of `collections`.
    fn active_bulk_libraries(
        &self,
        user: UserId,
        collections: &[CollectionId],
        limit: u16,
    ) -> Result<Vec<BulkLibrarySummary>>;
    fn bulk_library_members(
        &self,
        user: UserId,
        id: JobId,
        after: Option<u32>,
        limit: u16,
        filter: BulkMemberFilter,
        visible: Option<&[CollectionId]>,
    ) -> Result<Page<FrozenBulkLibraryMember>>;
    /// The counts of a batch's entries in `collections` only.
    fn bulk_library_counts(
        &self,
        user: UserId,
        id: JobId,
        collections: &[CollectionId],
    ) -> Result<BulkLibraryCounts>;
    fn accept_bulk_library(&self, user: UserId, id: JobId) -> Result<BulkLibrarySummary>;
    fn admit_bulk_library_member(
        &self,
        claim: &JobClaim,
        position: u32,
        item: &Item,
        spec: JobSpec,
    ) -> Result<JobId>;
    fn bulk_library_capacity(&self, user: UserId, kind: BulkLibraryKind) -> Result<u32>;
    fn yield_bulk_library(&self, claim: &JobClaim) -> Result<()>;
    fn change_bulk_library(
        &self,
        user: UserId,
        id: JobId,
        cancel: bool,
    ) -> Result<BulkLibrarySummary>;
    fn settle_bulk_library_member(
        &self,
        user: UserId,
        id: JobId,
        position: u32,
        state: BulkMemberState,
        reason: Option<String>,
        claim_token: Option<&str>,
    ) -> Result<()>;
    fn unfinished_bulk_library(
        &self,
        after: Option<JobId>,
        limit: u16,
    ) -> Result<Vec<PrivateBulkLibrary>>;
    fn reconcile_bulk_library(&self, user: UserId, id: JobId) -> Result<BulkLibrarySummary>;
    fn pause_bulk_library(
        &self,
        user: UserId,
        id: JobId,
        reason: &str,
    ) -> Result<BulkLibrarySummary>;
}
impl CollectionService {
    pub fn preview_bulk_library(
        &self,
        actor: &Principal,
        command: PreviewBulkLibrary,
        context: &CommandContext,
    ) -> Result<BulkLibrarySummary> {
        self.execute_command(actor, context, "library.bulk.preview", &command, |effects| {
            let id = deterministic_job_id(actor.user_id, "library.bulk.preview", context.key());
            let mut items = Vec::new();
            match &command.selection {
                LibrarySelection::Explicit { items: ids } => {
                    if ids.is_empty() || ids.len() > 10_000 {return Err(Error::Invalid("Select 1–10,000 entries.".into()));}
                    let mut seen = BTreeSet::new();
                    for id in ids {
                        if !seen.insert(*id) {return Err(Error::Invalid("Duplicate selected entry.".into()));}
                        let item = self.reader.item(*id)?;
                        self.authorize(actor, item.collection_id, Action::Curate)?;
                        items.push((item.id,item.revision));
                    }
                }
                LibrarySelection::AllMatching { query, exclusions } => {
                    if query.cursor.is_some() || exclusions.len()>10_000 {return Err(Error::Invalid("Select all matching results from the start of a filter, with at most 10,000 exclusions.".into()));}
                    let exclusions=exclusions.iter().copied().collect::<BTreeSet<_>>();
                    let mut query=query.clone();query.limit=Some(200);
                    loop {
                        let page = self.care.metadata_care_items(actor.user_id, &query)?;
                        items.extend(page.items.into_iter().filter(|i| !exclusions.contains(&i.id)).map(|i| (i.id, i.revision)));
                        let next = page.next_cursor;
                        if items.len()>10_000 {return Err(Error::Invalid("This selection exceeds 10,000 entries. Narrow the collection or search, then do the rest separately.".into()));}
                        let Some(cursor)=next else {break;};query.cursor=Some(cursor);
                    }
                }
            }
            if items.is_empty(){return Err(Error::Invalid("No entries match this selection.".into()));}
            if command.kind == BulkLibraryKind::Metadata
                && command.metadata_mode == MetadataBatchMode::DiscogsCredits
                && (!self
                    .streaming_providers
                    .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID)
                    || !self
                        .catalog_parsers
                        .contains_key(collector_modules::music::DISCOGS_PROVIDER_ID))
            {
                return Err(Error::Unavailable(
                    "Discogs requires an API token. Set providers.discogs_token in the server configuration and restart the server."
                        .into(),
                ));
            }
            let now=self.authentication.now();
            let mut summary=BulkLibrarySummary{id,kind:command.kind,metadata_mode:command.metadata_mode,state:BulkLibraryState::Preview,selected:items.len() as u32,tracks:0,already_ready:0,excluded:0,succeeded:0,failed:0,pending:0,source_bytes:ByteLength(0),collection_ids:Vec::new(),can_start:false,can_cancel:false,can_retry:false,admission_error:None,created_at:now,updated_at:now};
            let mut members=Vec::new();let mut manifest_bytes=0usize;
            for (position,(selected_id,selected_revision)) in items.into_iter().enumerate() {
                let item=self.reader.item(selected_id)?;
                if item.revision!=selected_revision{return Err(Error::Conflict);}
                let child=deterministic_job_id(actor.user_id,"library.bulk.member",&format!("{id}:{position}"));
                let frozen=self.freeze_bulk_member(actor,&item,&command,child);
                let (input,reason)=match frozen {Ok(input)=>(Some(input),None),Err(error @ (Error::Storage(_) | Error::CatalogBusy | Error::ArchiveCheckOverdue))=>return Err(error),Err(error)=>(None,Some(error.to_string()))};
                if input.is_none(){summary.excluded+=1;}else{summary.pending+=1;}
                if input.is_some(){for file in item.captures.iter().flat_map(|c|&c.representations).filter(|r|r.role==RepresentationRole::PreservationMaster).flat_map(|r|&r.files){summary.source_bytes.0=summary.source_bytes.0.saturating_add(file.bytes.0);}}
                let presented=self.item_presented(actor,item.id)?;
                let member=FrozenBulkLibraryMember {view:BulkLibraryMemberView{position:position as u32,item_id:item.id,collection_id:item.collection_id,title:presented.title,artwork_asset_id:presented.primary_artwork,state:if input.is_some(){BulkMemberState::Ready}else{BulkMemberState::Excluded},reason,job_id:None,tracks:0,already_ready:0},item:Some(item),input};
                manifest_bytes=manifest_bytes.saturating_add(serde_json::to_vec(&member).map_err(|e|Error::Invalid(e.to_string()))?.len());
                if manifest_bytes>256*1024*1024{return Err(Error::Invalid("This selection is too large. Choose fewer at a time.".into()));}
                members.push(member);
            }
            summary.can_start=summary.pending>0;
            summary.collection_ids=members.iter().map(|member| member.view.collection_id).collect::<BTreeSet<_>>().into_iter().collect();
            effects.freeze_bulk_library(PrivateBulkLibrary{user_id:actor.user_id,summary},members)
        })
    }
    fn freeze_bulk_member(
        &self,
        actor: &Principal,
        item: &Item,
        command: &PreviewBulkLibrary,
        child: JobId,
    ) -> Result<FrozenJobInput> {
        self.content_write_eligibility(actor, item.collection_id)?;
        if item.deleted {
            return Err(Error::Conflict);
        }
        match command.kind {
            BulkLibraryKind::AccurateRip => Ok(FrozenJobInput::AccurateRip(
                self.freeze_accuraterip_check(actor.user_id, item, child, None, true)?,
            )),
            BulkLibraryKind::Metadata => {
                if item.domain.module.0 == "org.junk.games" {
                    if !matches!(command.metadata_mode, MetadataBatchMode::Lookup) {
                        return Err(Error::Invalid(
                            "This metadata refresh mode is only supported for music collections"
                                .into(),
                        ));
                    }
                    return self.freeze_existing_dat_metadata(actor.user_id, item, child);
                }
                let review = self.metadata_review(actor, item.id)?;
                let (lookup, acquire_artwork) = match command.metadata_mode {
                    MetadataBatchMode::RefreshAdopted => {
                        let adopted = review
                            .display
                            .candidate
                            .as_ref()
                            .filter(|_| {
                                review.display.resolution != MetadataResolutionKind::Tentative
                            })
                            .filter(|id| {
                                id.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                            })
                            .ok_or_else(|| {
                                Error::Unavailable(
                                    "This album is not matched on MusicBrainz yet.".into(),
                                )
                            })?;
                        (
                            AcquireMetadataCommand::MusicBrainzRelease {
                                release_id: adopted.provider_record_id.clone(),
                                refresh: true,
                                adopt: false,
                            },
                            command.acquire_artwork.unwrap_or(false),
                        )
                    }
                    MetadataBatchMode::DiscogsCredits => {
                        let ctx = self.adopted_music_context(item, Some(&review.display))?;
                        let release_id = ctx.discogs_id.ok_or_else(|| {
                            Error::Unavailable(
                                "No Discogs release is linked for this album yet.".into(),
                            )
                        })?;
                        (
                            AcquireMetadataCommand::DiscogsRelease {
                                release_id,
                                refresh: true,
                                explicit_link: false,
                            },
                            false,
                        )
                    }
                    MetadataBatchMode::Lookup => {
                        let has_fit_problem = review.review_reasons.iter().any(|reason| {
                            matches!(
                                reason.level,
                                crate::ReviewLevel::Blocked | crate::ReviewLevel::Decision
                            )
                        });
                        let lookup = if review.display.resolution
                            != MetadataResolutionKind::Tentative
                            && !has_fit_problem
                            && let Some(adopted) = review.display.candidate.as_ref().filter(|id| {
                                id.provider.0 == collector_modules::music::MUSICBRAINZ_PROVIDER_ID
                            }) {
                            AcquireMetadataCommand::MusicBrainzRelease {
                                release_id: adopted.provider_record_id.clone(),
                                refresh: true,
                                adopt: false,
                            }
                        } else {
                            let choice = review
                                .lookup_choices
                                .iter()
                                .find(|v| {
                                    v.kind == MetadataLookupKind::DiscId
                                        && v.id.starts_with("layout:")
                                })
                                .or_else(|| {
                                    review
                                        .lookup_choices
                                        .iter()
                                        .find(|v| v.kind == MetadataLookupKind::ReleaseId)
                                })
                                .or_else(|| {
                                    review
                                        .lookup_choices
                                        .iter()
                                        .find(|v| v.kind == MetadataLookupKind::Search)
                                })
                                .ok_or_else(|| {
                                    Error::Unavailable(
                                        "No name lookup is available for this entry.".into(),
                                    )
                                })?;
                            match choice.kind {
                                MetadataLookupKind::DiscId => {
                                    AcquireMetadataCommand::MusicBrainzDisc {
                                        disc_id: choice.value.clone(),
                                        refresh: true,
                                    }
                                }
                                MetadataLookupKind::ReleaseId => {
                                    AcquireMetadataCommand::MusicBrainzRelease {
                                        release_id: choice.value.clone(),
                                        refresh: true,
                                        adopt: false,
                                    }
                                }
                                MetadataLookupKind::Search => {
                                    AcquireMetadataCommand::MusicBrainzSearch {
                                        query: choice.value.clone(),
                                        refresh: true,
                                    }
                                }
                            }
                        };
                        (lookup, command.acquire_artwork.unwrap_or(true))
                    }
                };
                Ok(FrozenJobInput::MetadataResolution(Box::new(
                    self.freeze_metadata_resolution(
                        actor.user_id,
                        item,
                        ResolveMetadataCommand {
                            lookup,
                            acquire_artwork,
                        },
                        SnapshotId(child.0),
                    )?,
                )))
            }
        }
    }
    pub fn bulk_library(&self, actor: &Principal, id: JobId) -> Result<BulkLibrarySummary> {
        let curated = self.batch_collections(actor, None)?;
        let record = self.bulk_port.bulk_library(actor.user_id, id)?;
        self.visible_batch(actor, &curated, record.summary)
    }
    /// A batch as the person may see it now. They see it only while they
    /// curate one of its collections, and otherwise get the same "not found"
    /// as for a batch that doesn't exist. When they curate only some of
    /// them, its collections and counts cover only the entries in those, so
    /// nothing about the others shows.
    fn visible_batch(
        &self,
        actor: &Principal,
        curated: &[CollectionId],
        mut summary: BulkLibrarySummary,
    ) -> Result<BulkLibrarySummary> {
        let visible = summary
            .collection_ids
            .iter()
            .filter(|collection| curated.contains(collection))
            .copied()
            .collect::<Vec<_>>();
        if visible.is_empty() {
            return Err(Error::NotFound);
        }
        if visible.len() < summary.collection_ids.len() {
            let counts = self
                .bulk_port
                .bulk_library_counts(actor.user_id, summary.id, &visible)?;
            summary.selected = counts.selected;
            summary.excluded = counts.excluded;
            summary.pending = counts.pending;
            summary.succeeded = counts.succeeded;
            summary.failed = counts.failed;
            summary.tracks = counts.tracks;
            summary.already_ready = counts.already_ready;
            summary.source_bytes = counts.source_bytes;
            summary.collection_ids = visible;
        }
        Ok(summary)
    }
    fn visible_batches(
        &self,
        actor: &Principal,
        batches: Vec<BulkLibrarySummary>,
    ) -> Result<Vec<BulkLibrarySummary>> {
        let curated = self.batch_collections(actor, None)?;
        batches
            .into_iter()
            .map(|summary| self.visible_batch(actor, &curated, summary))
            .collect()
    }
    pub fn bulk_library_page(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
        after: Option<JobId>,
        limit: u16,
    ) -> Result<Page<BulkLibrarySummary>> {
        let collections = self.batch_collections(actor, collection)?;
        let page = self
            .bulk_port
            .bulk_library_page(actor.user_id, &collections, after, limit)?;
        Ok(Page {
            items: self.visible_batches(actor, page.items)?,
            next_cursor: page.next_cursor,
        })
    }
    /// Batches still running for this person, newest first, for the
    /// running-work line. Finished batches are never counted.
    pub fn active_bulk_libraries(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
        limit: u16,
    ) -> Result<Vec<BulkLibrarySummary>> {
        let collections = self.batch_collections(actor, collection)?;
        let batches = self
            .bulk_port
            .active_bulk_libraries(actor.user_id, &collections, limit)?;
        self.visible_batches(actor, batches)
    }
    /// The collections whose batches a list may show: the one asked for, or
    /// every collection the person can curate now. Someone who lost access
    /// to a collection no longer sees batches that only touched it.
    fn batch_collections(
        &self,
        actor: &Principal,
        collection: Option<CollectionId>,
    ) -> Result<Vec<CollectionId>> {
        if let Some(collection) = collection {
            self.authorize(actor, collection, Action::Curate)?;
            return Ok(vec![collection]);
        }
        let mut curated = Vec::new();
        for collection in self.reader.collections(actor.user_id)? {
            if self.authorize(actor, collection.id, Action::Curate).is_ok() {
                curated.push(collection.id);
            }
        }
        Ok(curated)
    }
    pub fn bulk_library_members(
        &self,
        actor: &Principal,
        id: JobId,
        after: Option<u32>,
        limit: u16,
    ) -> Result<Page<BulkLibraryMemberView>> {
        let curated = self.batch_collections(actor, None)?;
        let summary = self.visible_batch(
            actor,
            &curated,
            self.bulk_port.bulk_library(actor.user_id, id)?.summary,
        )?;
        let filter = if summary.kind == BulkLibraryKind::AccurateRip {
            BulkMemberFilter::Selected
        } else {
            BulkMemberFilter::All
        };
        // Only entries of collections the person curates now.
        let page = self.bulk_port.bulk_library_members(
            actor.user_id,
            id,
            after,
            limit,
            filter,
            Some(&summary.collection_ids),
        )?;
        Ok(Page {
            items: page.items.into_iter().map(|member| member.view).collect(),
            next_cursor: page.next_cursor,
        })
    }
    pub fn start_bulk_library(
        &self,
        actor: &Principal,
        id: JobId,
        context: &CommandContext,
    ) -> Result<BulkLibrarySummary> {
        let curated = self.batch_collections(actor, None)?;
        self.visible_batch(
            actor,
            &curated,
            self.bulk_port.bulk_library(actor.user_id, id)?.summary,
        )?;
        let summary =
            self.execute_command(actor, context, "library.bulk.start", &id, |effects| {
                effects.accept_bulk_library(actor.user_id, id)
            })?;
        self.visible_batch(actor, &curated, summary)
    }
    pub fn change_bulk_library(
        &self,
        actor: &Principal,
        id: JobId,
        cancel: bool,
        context: &CommandContext,
    ) -> Result<BulkLibrarySummary> {
        let curated = self.batch_collections(actor, None)?;
        self.visible_batch(
            actor,
            &curated,
            self.bulk_port.bulk_library(actor.user_id, id)?.summary,
        )?;
        let summary = self.execute_command(
            actor,
            context,
            if cancel {
                "library.bulk.cancel"
            } else {
                "library.bulk.retry"
            },
            &id,
            |effects| effects.change_bulk_library(actor.user_id, id, cancel),
        )?;
        self.visible_batch(actor, &curated, summary)
    }
    pub(crate) fn run_bulk_library(&self, claim: &JobClaim) -> Result<serde_json::Value> {
        let record = self.bulk_port.bulk_library(claim.user_id, claim.id)?;
        let capacity = self
            .bulk_port
            .bulk_library_capacity(claim.user_id, record.summary.kind)?;
        if capacity == 0 {
            return Ok(serde_json::json!({"yielded":true}));
        }
        let page = self.bulk_port.bulk_library_members(
            claim.user_id,
            claim.id,
            None,
            capacity.min(16) as u16,
            BulkMemberFilter::Admission,
            None,
        )?;
        for member in page.items {
            if self
                .jobs
                .cancellation_requested(claim.id, &claim.claim_token)?
            {
                return Err(Error::JobCancelled);
            }
            let outcome = (|| -> Result<()> {
                let item = self.reader.item(member.view.item_id)?;
                if item.deleted || item.collection_id != member.view.collection_id {
                    return Err(Error::Conflict);
                }
                self.content_write_eligibility_for_user(claim.user_id, item.collection_id)?;
                let frozen_item = member.item.as_ref().ok_or(Error::Conflict)?;
                if !bulk_member_item_matches(&item, frozen_item)? {
                    return Err(Error::Conflict);
                }
                let input = member.input.ok_or(Error::Conflict)?;
                let (id, kind, units) = match &input {
                    FrozenJobInput::AccurateRip(v) => (v.job_id, "accuraterip_check", 0),
                    FrozenJobInput::MetadataResolution(v) => (
                        JobId(v.acquisition.snapshot_id.0),
                        "metadata_resolution",
                        36 * 1024 * 1024,
                    ),
                    FrozenJobInput::ExistingMetadata(v) => {
                        (v.job_id, "metadata_existing", 8 * 1024 * 1024)
                    }
                    _ => return Err(Error::Conflict),
                };
                self.bulk_port.admit_bulk_library_member(
                    claim,
                    member.view.position,
                    &item,
                    JobSpec {
                        id,
                        user_id: claim.user_id,
                        collection_id: Some(item.collection_id),
                        item_id: Some(item.id),
                        kind: kind.into(),
                        phase: "queued".into(),
                        total_units: units,
                        request: serde_json::json!({"item_id":item.id,"bulk_parent":claim.id}),
                        frozen_input: Some(input),
                    },
                )?;
                Ok(())
            })();
            if let Err(error) = outcome {
                if matches!(
                    error,
                    Error::JobCancelled
                        | Error::Storage(_)
                        | Error::CatalogBusy
                        | Error::ArchiveCheckOverdue
                ) {
                    return Err(error);
                }
                if matches!(error, Error::CommandInProgress)
                    || matches!(error, Error::Unavailable(_))
                        && self
                            .bulk_port
                            .bulk_library_capacity(claim.user_id, record.summary.kind)?
                            == 0
                {
                    break;
                }
                self.bulk_port.settle_bulk_library_member(
                    claim.user_id,
                    claim.id,
                    member.view.position,
                    BulkMemberState::Review,
                    Some(error.to_string()),
                    Some(&claim.claim_token),
                )?;
            }
        }
        if !self
            .bulk_port
            .bulk_library_members(
                claim.user_id,
                claim.id,
                None,
                1,
                BulkMemberFilter::Admission,
                None,
            )?
            .items
            .is_empty()
        {
            Ok(serde_json::json!({"yielded":true}))
        } else {
            Ok(serde_json::json!({"batch_id":claim.id}))
        }
    }
    pub fn resume_bulk_library(&self) -> Result<()> {
        let mut after = None;
        loop {
            let page = self.bulk_port.unfinished_bulk_library(after, 100)?;
            if page.is_empty() {
                break;
            }
            for record in page {
                after = Some(record.summary.id);
                let outcome = (|| -> Result<()> {
                    let mut cursor = None;
                    let mut auth_pause_reason: Option<String> = None;
                    loop {
                        let page = self.bulk_port.bulk_library_members(
                            record.user_id,
                            record.summary.id,
                            cursor,
                            64,
                            BulkMemberFilter::Unsettled,
                            None,
                        )?;
                        for member in page.items {
                            if let Some(job) = member.view.job_id {
                                let actor = Principal {
                                    user_id: record.user_id,
                                    administrator: false,
                                    device_id: None,
                                };
                                let job = self.jobs.job_record(job, record.user_id)?;
                                let state = match job.state {
                                    JobState::Completed
                                        if record.summary.kind == BulkLibraryKind::AccurateRip =>
                                    {
                                        let confirmed = job
                                            .result
                                            .as_ref()
                                            .and_then(|r| {
                                                r.get("completion").unwrap_or(r).get("confirmed")
                                            })
                                            .and_then(|r| r.as_bool())
                                            .unwrap_or(false);
                                        Some(if confirmed {
                                            (BulkMemberState::Succeeded, None)
                                        } else {
                                            (BulkMemberState::Review,Some("Audio check finished without confirming every disc. Open the album for AccurateRip results.".into()))
                                        })
                                    }
                                    JobState::Completed => {
                                        let partial = job
                                            .result
                                            .as_ref()
                                            .and_then(|r| {
                                                r.get("completion")
                                                    .unwrap_or(r)
                                                    .get("artwork_error")
                                            })
                                            .and_then(|r| r.as_str())
                                            .map(str::to_string);
                                        if partial.is_some() {
                                            Some((BulkMemberState::Failed, partial.map(|error| format!("Metadata looked up; the cover failed: {error}"))))
                                        } else {
                                            let review =
                                                self.metadata_review(&actor, member.view.item_id)?;
                                            let reasons=review.review_reasons.into_iter().filter(|r|matches!(r.code,crate::review_reasons::SEVERAL_MATCHES|crate::review_reasons::INCOMPLETE_MATCH|crate::review_reasons::NO_MATCH|crate::review_reasons::MANUAL_CONFLICT)).collect::<Vec<_>>();
                                            if reasons.is_empty() {
                                                Some((BulkMemberState::Succeeded, None))
                                            } else {
                                                Some((BulkMemberState::Review,Some("Metadata looked up; check the possible albums, missing details or differences from names you typed.".into())))
                                            }
                                        }
                                    }
                                    JobState::Failed => Some((BulkMemberState::Failed, job.error)),
                                    JobState::Cancelled => Some((BulkMemberState::Cancelled, None)),
                                    _ => None,
                                };
                                if let Some((state, reason)) = state {
                                    if state == BulkMemberState::Failed
                                        && auth_pause_reason.is_none()
                                        && let Some(ref msg) = reason
                                        && collector_core::is_provider_auth_rejected(msg)
                                    {
                                        auth_pause_reason = Some(msg.clone());
                                    }
                                    self.bulk_port.settle_bulk_library_member(
                                        record.user_id,
                                        record.summary.id,
                                        member.view.position,
                                        state,
                                        reason,
                                        None,
                                    )?;
                                    if auth_pause_reason.is_some() {
                                        break;
                                    }
                                }
                            }
                        }
                        if auth_pause_reason.is_some() {
                            break;
                        }
                        let Some(next) = page.next_cursor else {
                            break;
                        };
                        cursor = Some(
                            next.parse()
                                .map_err(|_| Error::Storage("invalid bulk cursor".into()))?,
                        );
                    }
                    if let Some(reason) = auth_pause_reason {
                        self.bulk_port.pause_bulk_library(
                            record.user_id,
                            record.summary.id,
                            &reason,
                        )?;
                    } else {
                        self.bulk_port
                            .reconcile_bulk_library(record.user_id, record.summary.id)?;
                    }
                    Ok(())
                })();
                if let Err(error) = outcome
                    && !matches!(
                        error,
                        Error::Forbidden | Error::Unauthenticated | Error::NotFound
                    )
                {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

/// Returns true when `current` matches the frozen `member_item` snapshot, or
/// differs solely because startup derivative migration removed retired
/// server-made non-master representations and incremented those captures'
/// revisions. Any other edit to item metadata, inventory, or original captures
/// still returns false (`Error::Conflict`).
fn bulk_member_item_matches(current: &Item, member_item: &Item) -> Result<bool> {
    let cur_val = serde_json::to_value(current).map_err(|e| Error::Storage(e.to_string()))?;
    let frz_val = serde_json::to_value(member_item).map_err(|e| Error::Storage(e.to_string()))?;
    if cur_val == frz_val {
        return Ok(true);
    }
    if current.captures.len() != member_item.captures.len() {
        return Ok(false);
    }
    let mut current_norm = current.clone();
    let mut frozen_norm = member_item.clone();
    for (cur_cap, frz_cap) in current_norm
        .captures
        .iter_mut()
        .zip(frozen_norm.captures.iter_mut())
    {
        if cur_cap.id != frz_cap.id || cur_cap.revision.0 <= frz_cap.revision.0 {
            continue;
        }
        let cur_ids: BTreeSet<RepresentationId> =
            cur_cap.representations.iter().map(|r| r.id).collect();
        let removed_all_derivatives = frz_cap
            .representations
            .iter()
            .filter(|r| !cur_ids.contains(&r.id))
            .all(|r| {
                r.role != RepresentationRole::PreservationMaster
                    && r.source.is_some()
                    && r.profile.is_some()
            });
        let had_removed = frz_cap
            .representations
            .iter()
            .any(|r| !cur_ids.contains(&r.id));
        if had_removed && removed_all_derivatives {
            frz_cap.representations.retain(|r| cur_ids.contains(&r.id));
            cur_cap.revision = frz_cap.revision;
        }
    }
    Ok(
        serde_json::to_value(&current_norm).map_err(|e| Error::Storage(e.to_string()))?
            == serde_json::to_value(&frozen_norm).map_err(|e| Error::Storage(e.to_string()))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item_with_derivative() -> Item {
        let now = Utc::now();
        let collection_id = CollectionId::new();
        let capture_id = CaptureId::new();
        let master_id = RepresentationId::new();
        let deriv_id = RepresentationId::new();
        Item {
            purchase_orders: vec![],
            lifecycle: ItemLifecycle::default(),
            id: ItemId::new(),
            collection_id,
            revision: Revision(1),
            title: "Album".into(),
            subtitle: "Artist".into(),
            domain: ModuleData {
                module: ModuleId("org.junk.music".into()),
                schema_version: 1,
                payload: serde_json::from_str("{}").unwrap(),
            },
            identity: IdentityState::Unidentified,
            translations: vec![],
            identifiers: vec![],
            specimens: vec![],
            wishlist: false,
            captures: vec![Capture {
                purchase: None,
                id: capture_id,
                collection_id,
                revision: Revision(1),
                association: CaptureAssociation {
                    item_id: None,
                    specimen_id: None,
                    component_id: None,
                    carrier_id: None,
                },
                created_at: now,
                representations: vec![
                    Representation {
                        id: master_id,
                        role: RepresentationRole::PreservationMaster,
                        format: "audio/cd-bin-cue".into(),
                        source: None,
                        profile: None,
                        requested_by: None,
                        files: vec![],
                    },
                    Representation {
                        id: deriv_id,
                        role: RepresentationRole::LosslessDerivative,
                        format: "audio/flac".into(),
                        source: Some(master_id),
                        profile: Some(ConversionProfile::Flac),
                        requested_by: None,
                        files: vec![],
                    },
                ],
            }],
            assets: vec![],
            metadata: MetadataState::default(),
            deleted: false,
            updated_at: now,
        }
    }

    #[test]
    fn bulk_member_item_matches_allows_retired_derivative_migration_only() {
        let frozen = sample_item_with_derivative();
        let mut migrated = frozen.clone();
        migrated.captures[0].revision = Revision(2);
        migrated.captures[0]
            .representations
            .retain(|r| r.role == RepresentationRole::PreservationMaster);
        assert!(bulk_member_item_matches(&migrated, &frozen).unwrap());

        // Real metadata edits still conflict.
        let mut edited = migrated.clone();
        edited.title = "Edited".into();
        assert!(!bulk_member_item_matches(&edited, &frozen).unwrap());

        // Removing a master representation still conflicts.
        let mut master_removed = frozen.clone();
        master_removed.captures[0].revision = Revision(2);
        master_removed.captures[0]
            .representations
            .retain(|r| r.role != RepresentationRole::PreservationMaster);
        assert!(!bulk_member_item_matches(&master_removed, &frozen).unwrap());
    }
}
