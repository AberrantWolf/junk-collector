use crate::routes::*;
use crate::*;

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AssetQuery {
    #[serde(default)]
    thumbnail: bool,
}
#[utoipa::path(get, path = "/api/v1/items/{id}/assets/{asset}", params(("id" = ItemId, Path), ("asset" = AssetId, Path), ("thumbnail" = Option<bool>, Query)), responses((status = 200, content_type = "application/octet-stream"), (status = 403), (status = 404)))]
pub(crate) async fn item_asset(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, asset)): Path<(ItemId, AssetId)>,
    Query(query): Query<AssetQuery>,
) -> ApiResult<Response> {
    let resource =
        blocking(move || state.service.asset(&actor, id, asset, query.thumbnail)).await?;
    file_response(resource, headers).await
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), responses((status = 200, body = PresentedAsset), (status = 403), (status = 404)))]
pub(crate) async fn asset_metadata(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Json<PresentedAsset>> {
    Ok(Json(
        blocking(move || state.service.asset_presented(&actor, collection, asset)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}/original", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 403), (status = 404), (status = 416)))]
pub(crate) async fn asset_original(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Response> {
    let resource = blocking(move || {
        state
            .service
            .asset_resource(&actor, collection, asset, false, None)
    })
    .await?;
    file_response(resource, headers).await
}

#[utoipa::path(get,path="/api/v1/collections/{collection}/assets/{asset}/text-preview",params(("collection"=CollectionId,Path),("asset"=AssetId,Path)),responses((status=200,body=collector_app::DocumentTextPreview),(status=400),(status=403),(status=404)))]
pub(crate) async fn asset_text_preview(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Json<collector_app::DocumentTextPreview>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .document_text_preview(&actor, collection, asset)
        })
        .await?,
    ))
}

#[derive(Default, Deserialize)]
pub(crate) struct ThumbnailQuery {
    revision: Option<Revision>,
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}/thumbnail", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path), ("revision" = Option<Revision>, Query)), responses((status = 200, content_type = "image/png"), (status = 206, content_type = "image/png"), (status = 304), (status = 403), (status = 404), (status = 409), (status = 416)))]
pub(crate) async fn asset_thumbnail(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Query(query): Query<ThumbnailQuery>,
) -> ApiResult<Response> {
    let resource = blocking(move || {
        state
            .service
            .asset_resource(&actor, collection, asset, true, query.revision)
    })
    .await?;
    file_response(resource, headers).await
}

#[derive(Clone, Copy, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssetSubjectKind {
    Work,
    Edition,
    Item,
    Specimen,
    Component,
    Capture,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct CreateAssetQuery {
    #[param(inline)]
    subject_kind: AssetSubjectKind,
    subject_id: String,
    #[param(inline)]
    kind: AssetKind,
    #[param(inline)]
    visibility: Visibility,
    alt_text: Option<String>,
}

impl CreateAssetQuery {
    fn subject(&self) -> Result<AssetSubject> {
        let invalid = || Error::Invalid("asset subject ID is invalid".into());
        Ok(match self.subject_kind {
            AssetSubjectKind::Work => AssetSubject::Work {
                work_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
            AssetSubjectKind::Edition => AssetSubject::Edition {
                edition_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
            AssetSubjectKind::Item => AssetSubject::Item {
                item_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
            AssetSubjectKind::Specimen => AssetSubject::Specimen {
                specimen_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
            AssetSubjectKind::Component => AssetSubject::Component {
                component_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
            AssetSubjectKind::Capture => AssetSubject::Capture {
                capture_id: self.subject_id.parse().map_err(|_| invalid())?,
            },
        })
    }
}

#[utoipa::path(post, path = "/api/v1/collections/{collection}/assets", params(("collection" = CollectionId, Path), CreateAssetQuery, ("Idempotency-Key" = String, Header)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = PresentedAsset), (status = 403), (status = 404), (status = 409), (status = 413), (status = 422), (status = 503)))]
pub(crate) async fn create_asset(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Query(query): Query<CreateAssetQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<PresentedAsset>> {
    let context = command_context(&headers)?;
    let subject = query.subject()?;
    Ok(Json(
        blocking(move || {
            state.service.create_asset(
                &actor,
                CreateAssetCommand {
                    collection_id: collection,
                    subject,
                    kind: query.kind,
                    visibility: query.visibility,
                    alt_text: query.alt_text.unwrap_or_default(),
                },
                &body,
                &context,
            )
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateAssetEnvelope {
    expected_revision: Revision,
    command: UpdateAssetCommand,
}

#[utoipa::path(put, path = "/api/v1/collections/{collection}/assets/{asset}/metadata", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path), ("Idempotency-Key" = String, Header)), request_body = UpdateAssetEnvelope, responses((status = 200, body = PresentedAsset), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn update_asset(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Json(input): Json<UpdateAssetEnvelope>,
) -> ApiResult<Json<PresentedAsset>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let current = state.service.asset_presented(&actor, collection, asset)?;
            if current.visibility.is_none() {
                return Err(Error::Forbidden);
            }
            state.service.update_asset(
                &actor,
                asset,
                input.expected_revision,
                input.command,
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collections/{collection}/assets/{asset}/archive", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 200, body = PresentedAsset), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn tombstone_asset(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedAsset>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let current = state.service.asset_presented(&actor, collection, asset)?;
            if current.visibility.is_none() {
                return Err(Error::Forbidden);
            }
            state
                .service
                .tombstone_asset(&actor, asset, query.expected_revision, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AssetPurgeCommand {
    /// The attachment's version the person saw.
    expected_revision: Revision,
}

/// Delete one attachment for good, with its stored files. Answers what was
/// freed; asking again after it is done gives the same answer.
#[utoipa::path(post, path = "/api/v1/collections/{collection}/assets/{asset}/purge", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), request_body = AssetPurgeCommand, responses((status = 200, body = collector_app::AssetPurgeResult), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn purge_asset(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Json(input): Json<AssetPurgeCommand>,
) -> ApiResult<Json<collector_app::AssetPurgeResult>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .purge_asset(&actor, collection, asset, input.expected_revision)
        })
        .await?,
    ))
}

/// An entry's photos, scans and documents hidden with the older archive
/// action, still taking space. Curators only.
#[utoipa::path(get, path = "/api/v1/items/{id}/hidden-attachments", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<collector_app::HiddenAttachment>), (status = 403), (status = 404)))]
pub(crate) async fn hidden_attachments(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::HiddenAttachment>>> {
    Ok(Json(
        blocking(move || state.service.hidden_attachments(&actor, id)).await?,
    ))
}

/// An entry's covers hidden with the older archive action, still taking
/// space. Curators only.
#[utoipa::path(get, path = "/api/v1/items/{id}/hidden-covers", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<collector_app::HiddenAttachment>), (status = 403), (status = 404)))]
pub(crate) async fn hidden_covers(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::HiddenAttachment>>> {
    Ok(Json(
        blocking(move || state.service.hidden_covers(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/representations/{representation}/{index}", params(("id" = ItemId, Path), ("representation" = RepresentationId, Path), ("index" = usize, Path)), responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 403), (status = 404), (status = 416)))]
pub(crate) async fn media(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, representation, index)): Path<(ItemId, RepresentationId, usize)>,
) -> ApiResult<Response> {
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable("Remote playback is disabled".into()).into());
    }
    let resource = blocking(move || {
        state
            .service
            .representation(&actor, id, representation, index)
    })
    .await?;
    file_response(resource, headers).await
}

pub(crate) struct LeasedExportReader {
    reader: Box<dyn collector_app::MediaReader>,
    _slot: tokio::sync::OwnedSemaphorePermit,
}
impl std::io::Read for LeasedExportReader {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.reader.read(bytes)
    }
}
impl std::io::Seek for LeasedExportReader {
    fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
        self.reader.seek(position)
    }
}
pub(crate) struct CancelOnDrop(pub(crate) std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
#[utoipa::path(get,path="/api/v1/items/{id}/music-exports/{source}/{track}",params(("id"=ItemId,Path),("source"=RepresentationId,Path),("track"=u16,Path)),responses((status=200,content_type="audio/flac"),(status=403),(status=404),(status=409),(status=503)))]
pub(crate) async fn music_flac_export(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((item, source, position)): Path<(ItemId, RepresentationId, u16)>,
) -> ApiResult<Response> {
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable("Download requires a local connection".into()).into());
    }
    let slot = state
        .music_export_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Too many FLAC downloads; try again shortly".into()))?;
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _cancel = CancelOnDrop(flag.clone());
    let resource = blocking(move || {
        let mut resource =
            state
                .service
                .export_music_flac(&actor, item, source, position, &mut || {
                    if flag.load(std::sync::atomic::Ordering::SeqCst) {
                        Err(Error::JobCancelled)
                    } else {
                        Ok(())
                    }
                })?;
        resource.reader = Box::new(LeasedExportReader {
            reader: resource.reader,
            _slot: slot,
        });
        Ok(resource)
    })
    .await?;
    let filename = resource
        .download_name
        .as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    let mut response = file_response(resource, headers).await?;
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{filename}"))
            .map_err(|_| Error::Invalid("Invalid export filename".into()))?,
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-tracks", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<MusicTrackAvailability>), (status = 403), (status = 404)))]
pub(crate) async fn music_track_availability(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<MusicTrackAvailability>>> {
    Ok(Json(
        blocking(move || state.service.music_track_availability(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-disc-coverage", params(("id" = ItemId, Path)), responses((status = 200, body = MusicAlbumCoverage), (status = 403), (status = 404)))]
pub(crate) async fn music_album_coverage(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<MusicAlbumCoverage>> {
    Ok(Json(
        blocking(move || state.service.music_album_coverage(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{item}/captures/{capture}/music-tracks/{track}/prepare", params(("item" = ItemId, Path), ("capture" = CaptureId, Path), ("track" = u16, Path), ("Idempotency-Key" = String, Header)), request_body = PrepareMusicTrack, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409), (status = 503)))]
pub(crate) async fn prepare_music_track(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((item, capture, track)): Path<(ItemId, CaptureId, u16)>,
    Json(command): Json<PrepareMusicTrack>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .prepare_configured_music_track(&actor, item, capture, command, track, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id": job_id})),
    )
        .into_response())
}

#[utoipa::path(get, path = "/api/v1/items/{item}/music-preparation-plan", params(("item" = ItemId, Path), ("opus_bitrate_kbps" = Option<u16>, Query)), responses((status = 200, body = MusicAlbumPreparationPlan), (status = 403), (status = 404)))]
pub(crate) async fn music_album_preparation_plan(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(item): Path<ItemId>,
    Query(profile): Query<PreparationProfileQuery>,
) -> ApiResult<Json<MusicAlbumPreparationPlan>> {
    let profile = collector_core::ConversionProfile::from_opus_bitrate(profile.opus_bitrate_kbps)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .music_album_preparation_plan(&actor, item, &profile)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{item}/music-preparation-batches", params(("item" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = PrepareMusicAlbum, responses((status = 202, body = MusicPreparationBatchView), (status = 400), (status = 403), (status = 404), (status = 409), (status = 503)))]
pub(crate) async fn prepare_music_album(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Json(command): Json<PrepareMusicAlbum>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let batch = blocking(move || {
        state
            .service
            .prepare_music_album(&actor, item, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(batch)).into_response())
}

#[utoipa::path(get, path = "/api/v1/items/{item}/music-preparation-batches", params(("item" = ItemId, Path)), responses((status = 200, body = Vec<MusicPreparationBatchView>), (status = 403), (status = 404)))]
pub(crate) async fn music_preparation_batches(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(item): Path<ItemId>,
) -> ApiResult<Json<Vec<MusicPreparationBatchView>>> {
    Ok(Json(
        blocking(move || state.service.music_preparation_batches(&actor, item)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/music-preparation-batches/{batch}", params(("batch" = JobId, Path)), responses((status = 200, body = MusicPreparationBatchView), (status = 403), (status = 404)))]
pub(crate) async fn music_preparation_batch(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    Ok(Json(
        blocking(move || state.service.music_preparation_batch(&actor, batch)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/music-preparation-batches/{batch}/cancel", params(("batch" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = MusicPreparationBatchView), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn cancel_music_preparation_batch(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .cancel_music_preparation_batch(&actor, batch, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/music-preparation-batches/{batch}/retry", params(("batch" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = MusicPreparationBatchView), (status = 403), (status = 404), (status = 409), (status = 503)))]
pub(crate) async fn retry_music_preparation_batch(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .retry_music_preparation_batch(&actor, batch, &context)
        })
        .await?,
    ))
}
pub fn parse_range(value: &str, length: u64) -> Option<(u64, u64)> {
    if length == 0 {
        return None;
    }
    let value = value.strip_prefix("bytes=")?;
    if value.contains(',') {
        return None;
    }
    let (start, end) = value.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((length.saturating_sub(suffix), length - 1));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        length - 1
    } else {
        end.parse::<u64>().ok()?.min(length - 1)
    };
    if start >= length || start > end {
        None
    } else {
        Some((start, end))
    }
}

#[derive(Debug)]
pub(crate) enum DatBodyError {
    TooLarge,
    Unreadable,
}
impl IntoResponse for DatBodyError {
    fn into_response(self) -> Response {
        match self {
            Self::Unreadable => ApiError(Error::Invalid("DAT upload was interrupted".into())).into_response(),
            Self::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE,Json(serde_json::json!({"error":{"code":"upload_too_large","message":"DAT files must be 64 MiB or smaller."}}))).into_response(),
        }
    }
}
pub(crate) async fn dat_body(
    body: Body,
    maximum: usize,
) -> std::result::Result<Vec<u8>, DatBodyError> {
    use futures_util::StreamExt;
    let mut stream = body.into_data_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| DatBodyError::Unreadable)?;
        if chunk.len() > maximum.saturating_sub(bytes.len()) {
            return Err(DatBodyError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) fn bearer_authentication(
    native: collector_core::Result<AuthenticatedPrincipal>,
    browser: impl FnOnce() -> collector_core::Result<AuthenticatedPrincipal>,
) -> collector_core::Result<AuthenticatedPrincipal> {
    match native {
        Ok(principal) => Ok(principal),
        Err(Error::Unauthenticated | Error::CredentialRevoked) => browser(),
        Err(error) => Err(error),
    }
}

pub(crate) async fn file_response(
    resource: MediaResource,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let length = resource.length;
    let etag = format!("\"{}\"", resource.digest.hex);
    let media_type = resource.media_type;
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "private, no-cache")
            .body(Body::empty())
            .map_err(|e| Error::Storage(e.to_string()).into());
    }
    let mut reader = resource.reader;
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .filter(|_| {
            headers
                .get(header::IF_RANGE)
                .is_none_or(|v| v.to_str().ok() == Some(&etag))
        });
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, &media_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::ETAG, &etag);
    let count = if let Some(range) = range {
        let Some((start, end)) = parse_range(range, length) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{length}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ETAG, etag)
                .header(header::CONTENT_LENGTH, 0)
                .body(Body::empty())
                .map_err(|error| Error::Storage(error.to_string()).into());
        };
        reader = blocking(move || {
            reader
                .seek(SeekFrom::Start(start))
                .map_err(|error| Error::Storage(error.to_string()))?;
            Ok(reader)
        })
        .await?;
        builder = builder.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{length}"),
        );
        end - start + 1
    } else {
        length
    };
    let stream =
        futures_util::stream::try_unfold((reader, count), |(mut reader, remaining)| async move {
            if remaining == 0 {
                return Ok::<_, std::io::Error>(None);
            }
            tokio::task::spawn_blocking(move || {
                let mut bytes = vec![0; remaining.min(1024 * 1024) as usize];
                let read = reader.read(&mut bytes)?;
                if read == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "media ended before its recorded length",
                    ));
                }
                bytes.truncate(read);
                Ok(Some((
                    axum::body::Bytes::from(bytes),
                    (reader, remaining - read as u64),
                )))
            })
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?
        });
    builder
        .header(header::CONTENT_LENGTH, count)
        .body(Body::from_stream(stream))
        .map_err(|e| Error::Storage(e.to_string()).into())
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CoverQuery {
    expected_revision: u64,
    #[serde(default)]
    alt_text: String,
}
#[utoipa::path(post, path = "/api/v1/items/{id}/cover", params(("id" = ItemId, Path), ("expected_revision" = u64, Query), ("alt_text" = Option<String>, Query), ("Idempotency-Key" = String, Header)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = Item), (status = 409), (status = 413)))]
pub(crate) async fn cover(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Query(query): Query<CoverQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Item>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.publish_cover(
                &actor,
                id,
                Revision(query.expected_revision),
                &body,
                query.alt_text,
                &context,
            )
        })
        .await?,
    ))
}
