use crate::routes::*;
use crate::*;

#[utoipa::path(get, path = "/api/v1/review/counts", params(collector_app::ReviewCountsQuery), responses((status = 200, body = collector_app::ReviewCounts), (status = 401), (status = 403), (status = 422)))]
pub(crate) async fn review_counts(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<collector_app::ReviewCountsQuery>,
) -> ApiResult<Json<collector_app::ReviewCounts>> {
    Ok(Json(
        blocking(move || state.service.review_counts(&actor, query)).await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct ReviewReasonsQuery {
    collection_id: Option<CollectionId>,
}

/// The reasons a Review filter may offer, grouped by collection type: one
/// collection's own type, or every type the person curates.
#[utoipa::path(get, path = "/api/v1/review/reasons", params(("collection_id" = Option<CollectionId>, Query)), responses((status = 200, body = Vec<collector_app::ReviewReasonGroup>), (status = 401), (status = 403)))]
pub(crate) async fn review_reasons(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<ReviewReasonsQuery>,
) -> ApiResult<Json<Vec<collector_app::ReviewReasonGroup>>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .review_reason_options(&actor, query.collection_id)
        })
        .await?,
    ))
}

/// Entries whose imports finished recently and need nothing, newest first.
#[utoipa::path(get, path = "/api/v1/review/done", params(collector_app::ReviewDoneQuery), responses((status = 200, body = Page<collector_app::ReviewDoneEntry>), (status = 401), (status = 403), (status = 422)))]
pub(crate) async fn review_done(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<collector_app::ReviewDoneQuery>,
) -> ApiResult<Json<Page<collector_app::ReviewDoneEntry>>> {
    Ok(Json(
        blocking(move || state.service.review_done(&actor, query)).await?,
    ))
}

/// What became of one batch import: added, needs you and still working.
#[utoipa::path(get, path = "/api/v1/intakes/{id}/review-summary", params(("id" = JobId, Path)), responses((status = 200, body = collector_app::IntakeReviewSummary), (status = 401), (status = 403), (status = 404)))]
pub(crate) async fn intake_review_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeReviewSummary>> {
    Ok(Json(
        blocking(move || state.service.intake_review_summary(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/library-care/metadata", params(("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("reason" = Option<collector_app::MetadataReviewReason>, Query), ("level" = Option<String>, Query, description = "polish or setup"), ("needs_attention" = Option<bool>, Query), ("metadata_status" = Option<collector_app::MetadataFreshnessFilter>, Query), ("setup_system" = Option<String>, Query, description = "a review counts setup_systems key"), ("intake_id" = Option<JobId>, Query, description = "only entries one batch import went into"), ("include_polish" = Option<bool>, Query, description = "with needs_attention, also entries with only nice-to-haves"), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<collector_app::MetadataCareEntry>), (status = 401), (status = 403)))]
pub(crate) async fn metadata_care(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<MetadataCareQuery>,
) -> ApiResult<Json<Page<collector_app::MetadataCareEntry>>> {
    Ok(Json(
        blocking(move || state.service.metadata_care(&actor, query)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/maintenance/metadata-summary", params(("collection" = CollectionId, Path)), responses((status = 200, body = collector_app::MetadataCoverageSummary), (status = 401), (status = 403)))]
pub(crate) async fn collection_metadata_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
) -> ApiResult<Json<collector_app::MetadataCoverageSummary>> {
    Ok(Json(
        blocking(move || state.service.metadata_coverage_summary(&actor, collection)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/items/{id}/digital-album-matches",params(("id"=ItemId,Path),("known_result"=Option<String>,Query)),responses((status=200,body=collector_app::DigitalMatchingStatus),(status=403)))]
pub(crate) async fn digital_album_matches(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<collector_app::DigitalMatchingStatus>> {
    Ok(Json(
        blocking(move || {
            state.service.digital_album_matches(
                &actor,
                id,
                query.get("known_result").map(String::as_str),
            )
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/items/{id}/digital-album-matches",params(("id"=ItemId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::FindDigitalAlbums,responses((status=202,body=JobAccepted),(status=403),(status=409)))]
pub(crate) async fn find_digital_albums(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::FindDigitalAlbums>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .find_digital_albums(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

pub(crate) const ACOUSTID_SUBMISSION_BODY_LIMIT: usize = 48 * 1024;

#[utoipa::path(post,path="/api/v1/items/{id}/acoustid-submissions",params(("id"=ItemId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::SubmitAcoustIdFingerprints,responses((status=200,body=collector_app::AcoustIdSubmissionOutcome),(status=400),(status=403),(status=409),(status=413),(status=429)))]
pub(crate) async fn submit_acoustid_fingerprints(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::SubmitAcoustIdFingerprints>,
) -> ApiResult<Json<collector_app::AcoustIdSubmissionOutcome>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .submit_acoustid_fingerprints(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata/resolutions", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<MetadataResolutionView>), (status = 401), (status = 403)))]
pub(crate) async fn metadata_resolutions(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<MetadataResolutionView>>> {
    Ok(Json(
        blocking(move || state.service.metadata_resolutions(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/resolutions", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ResolveMetadataCommand, responses((status = 202, body = JobAccepted), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn resolve_metadata(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<ResolveMetadataCommand>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .resolve_metadata(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

#[utoipa::path(get,path="/api/v1/items/{id}/metadata/summary",params(("id"=ItemId,Path)),responses((status=200,body=collector_app::MetadataReadRevision),(status=403),(status=404)))]
pub(crate) async fn metadata_summary(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<collector_app::MetadataReadRevision>> {
    Ok(Json(
        blocking(move || state.service.metadata_read_revision(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata", params(("id" = ItemId, Path)), responses((status = 200, body = MetadataReviewView), (status = 403), (status = 404)))]
pub(crate) async fn metadata_review(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<MetadataReviewView>> {
    Ok(Json(
        blocking(move || state.service.metadata_review(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata/musicbrainz-editions", params(("id" = ItemId, Path)), responses((status = 200, body = collector_app::MusicBrainzEditionsPage), (status = 403), (status = 404), (status = 503)))]
pub(crate) async fn musicbrainz_editions(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<collector_app::MusicBrainzEditionsPage>> {
    Ok(Json(
        blocking(move || state.service.musicbrainz_editions(&actor, id)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{id}/metadata", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = UpdateMetadataAuthorityCommand, responses((status = 200, body = MetadataReviewView), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn update_metadata_authority(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<UpdateMetadataAuthorityCommand>,
) -> ApiResult<Json<MetadataReviewView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_metadata_authority(&actor, id, command, &context)?;
            state.service.metadata_review(&actor, id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/acquisitions", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = AcquireMetadataCommand, responses((status = 202, body = JobAccepted), (status = 403), (status = 404), (status = 409), (status = 422), (status = 503)))]
pub(crate) async fn acquire_metadata(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<AcquireMetadataCommand>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .acquire_metadata(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/acquisitions/complete", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::CompleteMetadataAcquisitionCommand, responses((status = 200, body = collector_app::CompletedMetadataAcquisition), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn complete_metadata_acquisition(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::CompleteMetadataAcquisitionCommand>,
) -> ApiResult<Json<collector_app::CompletedMetadataAcquisition>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .complete_metadata_acquisition(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/refresh", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ApplyMetadataSnapshotCommand, responses((status = 200, body = MetadataReviewView), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn apply_metadata_snapshot(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<ApplyMetadataSnapshotCommand>,
) -> ApiResult<Json<MetadataReviewView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .apply_metadata_snapshot(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct MetadataArtworkQuery {
    snapshot_id: SnapshotId,
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata/artwork", params(("id" = ItemId, Path), ("snapshot_id" = SnapshotId, Query)), responses((status = 200, body = Vec<MetadataArtworkOption>), (status = 403), (status = 404), (status = 422)))]
pub(crate) async fn metadata_artwork_options(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
    Query(query): Query<MetadataArtworkQuery>,
) -> ApiResult<Json<Vec<MetadataArtworkOption>>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .metadata_artwork_options(&actor, id, query.snapshot_id)
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata/artwork/{snapshot_id}/{image_id}/thumbnail", params(("id" = ItemId, Path), ("snapshot_id" = SnapshotId, Path), ("image_id" = String, Path)), responses((status = 200, content_type = "image/jpeg"), (status = 403), (status = 404), (status = 503)))]
pub(crate) async fn metadata_artwork_preview(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((id, snapshot_id, image_id)): Path<(ItemId, SnapshotId, String)>,
) -> ApiResult<Response> {
    struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _cancel = CancelOnDrop(cancelled.clone());
    let permit = state
        .artwork_preview_slots
        .acquire_owned()
        .await
        .map_err(|_| Error::Unavailable("Cover previews stopped".into()))?;
    let preview = blocking(move || {
        // Keep the permit until the blocking read actually exits, even when the
        // HTTP future disconnects. Never release concurrency bounds prematurely.
        let _permit = permit;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        state
            .service
            .metadata_artwork_preview(&actor, id, snapshot_id, &image_id, &|| {
                Ok(cancelled.load(std::sync::atomic::Ordering::Relaxed)
                    || std::time::Instant::now() >= deadline)
            })
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, preview.media_type),
            (header::CACHE_CONTROL, "private, no-store".into()),
        ],
        preview.bytes,
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/artwork", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = PublishProviderArtworkCommand, responses((status = 200, body = PresentedAsset), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn publish_metadata_artwork(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<PublishProviderArtworkCommand>,
) -> ApiResult<Json<PresentedAsset>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let asset = state
                .service
                .publish_provider_artwork(&actor, id, command, &context)?;
            state
                .service
                .asset_presented(&actor, asset.collection_id, asset.asset.id)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveItemCommandEnvelope {
    command: SaveItemCommand,
    expected_revision: Revision,
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveItemEditCommandEnvelope {
    edit: SaveItemEditCommand,
    expected_revision: Revision,
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wave1SaveItemEnvelope {
    item: Item,
    expected_revision: Revision,
}
#[derive(utoipa::ToSchema)]
#[serde(untagged)]
pub(crate) enum SaveItemEnvelope {
    Command(SaveItemCommandEnvelope),
    Edit(SaveItemEditCommandEnvelope),
    Wave1(Box<Wave1SaveItemEnvelope>),
}
impl<'de> serde::Deserialize<'de> for SaveItemEnvelope {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
        let shape: serde_json::Value =
            serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
        let object = shape
            .as_object()
            .ok_or_else(|| serde::de::Error::custom("item save must be an object"))?;
        match (
            object.contains_key("command"),
            object.contains_key("edit"),
            object.contains_key("item"),
        ) {
            (true, false, false) => serde_json::from_str(raw.get())
                .map(SaveItemEnvelope::Command)
                .map_err(serde::de::Error::custom),
            (false, true, false) => serde_json::from_str(raw.get())
                .map(SaveItemEnvelope::Edit)
                .map_err(serde::de::Error::custom),
            (false, false, true) => serde_json::from_str(raw.get())
                .map(SaveItemEnvelope::Wave1)
                .map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom(
                "item save must contain exactly one of command, edit or item",
            )),
        }
    }
}
#[utoipa::path(put, path = "/api/v1/items/{id}", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = SaveItemEnvelope, responses((status = 200, body = PresentedItem), (status = 409), (status = 422)))]
pub(crate) async fn save_item(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<SaveItemEnvelope>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = match input {
                SaveItemEnvelope::Command(input) => state.service.save_item(
                    &actor,
                    id,
                    input.command,
                    input.expected_revision,
                    &context,
                )?,
                SaveItemEnvelope::Edit(input) => state.service.save_item_edit(
                    &actor,
                    id,
                    input.edit,
                    input.expected_revision,
                    &context,
                )?,
                SaveItemEnvelope::Wave1(input) => {
                    let command = state.service.adapt_wave1_item_save(
                        &actor,
                        id,
                        input.item,
                        input.expected_revision,
                    )?;
                    state.service.save_item(
                        &actor,
                        id,
                        command,
                        input.expected_revision,
                        &context,
                    )?
                }
            };
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ItemLifecycleCommand {
    expected_revision: Revision,
}

#[utoipa::path(post, path = "/api/v1/items/{id}/remove", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ItemLifecycleCommand, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn remove_item(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .set_item_removed(&actor, id, input.expected_revision, true, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/purge", params(("id" = ItemId, Path)), request_body = ItemLifecycleCommand, responses((status = 200, body = collector_app::ItemPurgeResult), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn purge_item(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<collector_app::ItemPurgeResult>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .purge_item(&actor, id, input.expected_revision)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/files/purge", params(("id" = ItemId, Path)), request_body = collector_app::PurgeItemFiles, responses((status = 200, body = collector_app::ItemPurgeResult), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn purge_item_files(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
    Json(input): Json<collector_app::PurgeItemFiles>,
) -> ApiResult<Json<collector_app::ItemPurgeResult>> {
    Ok(Json(
        blocking(move || state.service.purge_item_files(&actor, id, input)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/restore", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ItemLifecycleCommand, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn restore_item(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .set_item_removed(&actor, id, input.expected_revision, false, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpecimenChange {
    expected_revision: Revision,
    details: SpecimenDetails,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComponentChange {
    expected_revision: Revision,
    details: ComponentDetails,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartLoan {
    expected_revision: Revision,
    command: StartLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReturnLoan {
    expected_revision: Revision,
    command: ReturnLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CorrectLoan {
    expected_revision: Revision,
    command: CorrectLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DisposeSpecimen {
    expected_revision: Revision,
    command: DisposeSpecimenCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UndoDisposal {
    expected_revision: Revision,
    #[serde(default)]
    command: UndoDisposalCommand,
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = SpecimenChange, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn create_specimen(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<SpecimenChange>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.create_specimen(
                &actor,
                id,
                input.expected_revision,
                input.details,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{id}/specimens/{specimen_id}", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("Idempotency-Key" = String, Header)), request_body = SpecimenChange, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn update_specimen(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<SpecimenChange>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.update_specimen(
                &actor,
                id,
                specimen_id,
                input.expected_revision,
                input.details,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

/// Deletes a copy's record for good: its parts, loans and purchase details.
/// Refused while it is lent, or while imported files or attachments belong
/// to it.
#[utoipa::path(delete, path = "/api/v1/items/{id}/specimens/{specimen_id}", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 200, body = PresentedItem), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn delete_specimen(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.delete_specimen(
                &actor,
                (id, specimen_id),
                query.expected_revision,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/components", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("Idempotency-Key" = String, Header)), request_body = ComponentChange, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn create_component(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<ComponentChange>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.create_component(
                &actor,
                id,
                specimen_id,
                input.expected_revision,
                input.details,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{id}/specimens/{specimen_id}/components/{component_id}", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("component_id" = ComponentId, Path), ("Idempotency-Key" = String, Header)), request_body = ComponentChange, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn update_component(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id, component_id)): Path<(ItemId, SpecimenId, ComponentId)>,
    Json(input): Json<ComponentChange>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.update_component(
                &actor,
                (id, specimen_id, component_id),
                input.expected_revision,
                input.details,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/items/{id}/specimens/{specimen_id}/components/{component_id}", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("component_id" = ComponentId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn remove_component(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id, component_id)): Path<(ItemId, SpecimenId, ComponentId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.remove_component(
                &actor,
                id,
                specimen_id,
                component_id,
                query.expected_revision,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/loans", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("Idempotency-Key" = String, Header)), request_body = StartLoan, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn start_loan(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<StartLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.start_loan(
                &actor,
                id,
                specimen_id,
                input.expected_revision,
                input.command,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/loans/{loan_id}/return", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("loan_id" = LoanId, Path), ("Idempotency-Key" = String, Header)), request_body = ReturnLoan, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn return_loan(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id, loan_id)): Path<(ItemId, SpecimenId, LoanId)>,
    Json(input): Json<ReturnLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.return_loan(
                &actor,
                (id, specimen_id, loan_id),
                input.expected_revision,
                input.command,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/loans/{loan_id}/correct", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("loan_id" = LoanId, Path), ("Idempotency-Key" = String, Header)), request_body = CorrectLoan, responses((status = 200, body = PresentedItem), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn correct_loan(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id, loan_id)): Path<(ItemId, SpecimenId, LoanId)>,
    Json(input): Json<CorrectLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.correct_loan(
                &actor,
                (id, specimen_id, loan_id),
                input.expected_revision,
                input.command,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/dispose", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("Idempotency-Key" = String, Header)), request_body = DisposeSpecimen, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn dispose_specimen(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<DisposeSpecimen>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.dispose_specimen(
                &actor,
                id,
                specimen_id,
                input.expected_revision,
                input.command,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}
/// Undoes a record that a copy is gone, so it is held again as it was.
#[utoipa::path(post, path = "/api/v1/items/{id}/specimens/{specimen_id}/dispose/undo", params(("id" = ItemId, Path), ("specimen_id" = SpecimenId, Path), ("Idempotency-Key" = String, Header)), request_body = UndoDisposal, responses((status = 200, body = PresentedItem), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn undo_disposal(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<UndoDisposal>,
) -> ApiResult<Json<PresentedItem>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let saved = state.service.undo_disposal(
                &actor,
                (id, specimen_id),
                input.expected_revision,
                input.command,
                &context,
            )?;
            state.service.item_presented(&actor, saved.id)
        })
        .await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/items/{id}/evidence", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<PresentedEvidence>), (status = 403), (status = 404)))]
pub(crate) async fn evidence(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<PresentedEvidence>>> {
    Ok(Json(
        blocking(move || state.service.evidence(&actor, id)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/items/{id}/activity", params(("id" = ItemId, Path)), responses((status = 200, body = serde_json::Value), (status = 403)))]
pub(crate) async fn activity(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(
        blocking(move || state.service.activity(&actor, id)).await?,
    ))
}
#[utoipa::path(put, path = "/api/v1/items/{id}/activity", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = serde_json::Value, responses((status = 204), (status = 403), (status = 409)))]
pub(crate) async fn save_activity(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(value): Json<serde_json::Value>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.save_activity(&actor, id, value, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}
