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
    let resource = blocking(move || {
        if !state.direct_media
            && !state
                .service
                .audio_connection_policy(state.remote_media_allowed)?
                .remote_media_allowed
        {
            return Err(Error::Unavailable("Remote playback is disabled".into()));
        }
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
struct PinnedExportReader {
    file: std::fs::File,
    _pinned: std::sync::Arc<collector_providers::audio_cache::PinnedCacheEntry>,
}

impl std::io::Read for PinnedExportReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl std::io::Seek for PinnedExportReader {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

#[derive(Clone)]
struct ExportCancel {
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    notify: std::sync::Arc<tokio::sync::Notify>,
}

impl ExportCancel {
    fn new() -> Self {
        Self {
            flag: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            notify: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn cancel(&self) {
        self.flag.store(true, std::sync::atomic::Ordering::Release);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::Acquire)
    }

    fn checkpoint(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::JobCancelled)
        } else {
            Ok(())
        }
    }

    async fn cancelled(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

struct ExportCancelOnDrop(ExportCancel);
impl Drop for ExportCancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn check_export_policy_and_auth(
    state: &AppState,
    headers: &HeaderMap,
    user: UserId,
) -> Result<Principal> {
    let current = crate::authenticate_request(&state.service, headers)?.principal;
    if current.user_id != user {
        return Err(Error::Unauthenticated);
    }
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable(
            "Download requires a local connection".into(),
        ));
    }
    Ok(current)
}

fn plan_needed_ffmpeg_codecs(
    state: &AppState,
    actor: &Principal,
    targets: &[(
        ItemId,
        RepresentationId,
        collector_app::StreamCoordinate,
        collector_app::CacheCodec,
    )],
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<(bool, bool)> {
    if targets.is_empty() {
        return Ok((false, false));
    }
    let cache_enabled = state.audio_cache.store().max_bytes()? > 0;
    let mut needs_flac = false;
    let mut needs_opus = false;
    for &(item_id, source, coordinate, codec) in targets {
        checkpoint()?;
        let stream_codec = match codec {
            collector_app::CacheCodec::Flac => collector_app::StreamCodec::Flac,
            collector_app::CacheCodec::Opus { bitrate_kbps } => {
                collector_app::StreamCodec::Opus(bitrate_kbps)
            }
        };
        let (plan, _) = state.service.music_stream_plan(
            actor,
            item_id,
            source,
            coordinate,
            stream_codec,
            checkpoint,
        )?;
        if let collector_app::MusicStreamPlan::Convert { key, .. } = plan
            && (!cache_enabled || !state.audio_cache.store().contains(&key)?)
        {
            match codec {
                collector_app::CacheCodec::Flac => needs_flac = true,
                collector_app::CacheCodec::Opus { .. } => needs_opus = true,
            }
            if needs_flac && needs_opus {
                break;
            }
        }
    }
    Ok((needs_flac, needs_opus))
}

fn ensure_ffmpeg_encoders(
    ffmpeg: &std::path::Path,
    needs_flac: bool,
    needs_opus: bool,
) -> Result<()> {
    if !needs_flac && !needs_opus {
        return Ok(());
    }
    let output = std::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|_| {
            Error::Unavailable(
                "FFmpeg is unavailable for audio export conversion. Configure encoders.ffmpeg and restart."
                    .into(),
            )
        })?;
    if !output.status.success() {
        return Err(Error::Unavailable(
            "FFmpeg is unavailable for audio export conversion. Configure encoders.ffmpeg and restart."
                .into(),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let has_encoder = |name: &str| {
        stdout.lines().any(|line| {
            let mut parts = line.split_whitespace();
            let Some(flags) = parts.next() else {
                return false;
            };
            flags.len() == 6 && flags.starts_with('A') && parts.next() == Some(name)
        })
    };
    if needs_flac && !has_encoder("flac") {
        return Err(Error::Unavailable(
            "Configured FFmpeg lacks the flac encoder required for lossless audio export.".into(),
        ));
    }
    if needs_opus && !has_encoder("libopus") {
        return Err(Error::Unavailable(
            "Configured FFmpeg lacks the libopus encoder required for Opus audio export.".into(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn resolve_cached_audio_for_export(
    state: &AppState,
    headers: &HeaderMap,
    actor: &Principal,
    handle: &tokio::runtime::Handle,
    item_id: ItemId,
    source: RepresentationId,
    coordinate: collector_app::StreamCoordinate,
    codec: collector_app::CacheCodec,
    cancel: Option<&ExportCancel>,
    zip_tx: Option<
        &tokio::sync::mpsc::Sender<std::result::Result<axum::body::Bytes, std::io::Error>>,
    >,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<Box<dyn collector_app::MediaReader>> {
    checkpoint()?;
    let current = check_export_policy_and_auth(state, headers, actor.user_id)?;
    let stream_codec = match codec {
        collector_app::CacheCodec::Flac => collector_app::StreamCodec::Flac,
        collector_app::CacheCodec::Opus { bitrate_kbps } => {
            collector_app::StreamCodec::Opus(bitrate_kbps)
        }
    };
    let check_cancelled = || -> Result<()> {
        if cancel.is_some_and(ExportCancel::is_cancelled) || zip_tx.is_some_and(|tx| tx.is_closed())
        {
            Err(Error::JobCancelled)
        } else {
            Ok(())
        }
    };
    let (plan, access) = state.service.music_stream_plan(
        &current,
        item_id,
        source,
        coordinate,
        stream_codec,
        &check_cancelled,
    )?;
    state.service.recheck_stream(&current, access)?;
    match plan {
        collector_app::MusicStreamPlan::Direct(media) => Ok(media.reader),
        collector_app::MusicStreamPlan::Convert {
            key,
            codec: cache_codec,
            source: stream_source,
        } => {
            let opener = crate::music_stream::into_cache_source_opener(stream_source);
            let pinned = handle.block_on(async {
                let outcome = collector_providers::audio_cache::acquire_converted(
                    &state.audio_cache,
                    state.live_audio_ffmpeg.clone(),
                    key,
                    cache_codec,
                    collector_providers::audio_cache::ConversionPriority::Foreground,
                    opener,
                )
                .await?;
                match outcome {
                    collector_providers::audio_cache::AcquireOutcome::Ready(pinned) => Ok(pinned),
                    collector_providers::audio_cache::AcquireOutcome::InProgress(mut reader) => {
                        let wait = tokio::time::timeout(
                            std::time::Duration::from_secs(300),
                            reader.wait_until_ready(),
                        );
                        let res = if let Some(cancel) = cancel {
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => return Err(Error::JobCancelled),
                                res = wait => res,
                            }
                        } else if let Some(tx) = zip_tx {
                            tokio::select! {
                                biased;
                                _ = tx.closed() => return Err(Error::JobCancelled),
                                res = wait => res,
                            }
                        } else {
                            wait.await
                        };
                        res.map_err(|_| {
                            Error::Unavailable("Audio conversion timed out during download".into())
                        })?
                    }
                }
            })?;
            checkpoint()?;
            // Re-verify session, remote-media policy, and track access after
            // waiting on conversion so revoked access never discloses the track.
            let current_after = check_export_policy_and_auth(state, headers, actor.user_id)?;
            state.service.recheck_stream(&current_after, access)?;
            let file = pinned.open_read()?;
            Ok(Box::new(PinnedExportReader {
                file,
                _pinned: pinned,
            }))
        }
    }
}

#[utoipa::path(get,path="/api/v1/items/{id}/music-exports/{source}/{track}",params(("id"=ItemId,Path),("source"=RepresentationId,Path),("track"=u16,Path)),responses((status=200,content_type="audio/flac"),(status=403),(status=404),(status=409),(status=503)))]
pub(crate) async fn music_flac_export(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((item, source, position)): Path<(ItemId, RepresentationId, u16)>,
) -> ApiResult<Response> {
    let slot = state
        .music_export_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Too many FLAC downloads; try again shortly".into()))?;
    let cancel = ExportCancel::new();
    let _cancel = ExportCancelOnDrop(cancel.clone());
    let handle = tokio::runtime::Handle::current();
    let external_fg = state.audio_cache.track_external_foreground();
    let headers_for_export = headers.clone();
    let resource = blocking(move || {
        let _external_fg = external_fg;
        let current = check_export_policy_and_auth(&state, &headers_for_export, actor.user_id)?;
        let mut resource = state.service.export_music_flac(
            &current,
            item,
            source,
            position,
            &mut |item_id, src, coord, codec, cp| {
                resolve_cached_audio_for_export(
                    &state,
                    &headers_for_export,
                    &current,
                    &handle,
                    item_id,
                    src,
                    coord,
                    codec,
                    Some(&cancel),
                    None,
                    cp,
                )
            },
            &mut || cancel.checkpoint(),
        )?;
        resource.reader = Box::new(LeasedExportReader {
            reader: resource.reader,
            _slot: slot,
        });
        Ok(resource)
    })
    .await?;
    let filename = encode_content_disposition_filename(&resource.download_name);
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

struct ChannelZipWriter {
    tx: tokio::sync::mpsc::Sender<std::result::Result<axum::body::Bytes, std::io::Error>>,
    handle: tokio::runtime::Handle,
    buf: Vec<u8>,
}

const ALBUM_ZIP_SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

impl ChannelZipWriter {
    fn new(
        tx: tokio::sync::mpsc::Sender<std::result::Result<axum::body::Bytes, std::io::Error>>,
        handle: tokio::runtime::Handle,
    ) -> Self {
        Self {
            tx,
            handle,
            buf: Vec::with_capacity(64 * 1024),
        }
    }

    fn send_bytes(&self, bytes: axum::body::Bytes) -> std::io::Result<()> {
        match self.handle.block_on(tokio::time::timeout(
            ALBUM_ZIP_SEND_TIMEOUT,
            self.tx.send(Ok(bytes)),
        )) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "client disconnected",
            )),
            Err(_) => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "album download stalled",
            )),
        }
    }

    fn flush_chunk(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(64 * 1024));
        self.send_bytes(axum::body::Bytes::from(chunk))
    }
}

impl std::io::Write for ChannelZipWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.buf.len() + bytes.len() >= 64 * 1024 {
            self.flush_chunk()?;
            if bytes.len() >= 64 * 1024 {
                self.send_bytes(axum::body::Bytes::copy_from_slice(bytes))?;
                return Ok(bytes.len());
            }
        }
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_chunk()
    }
}

fn encode_content_disposition_filename(name: &str) -> String {
    name.as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[derive(Deserialize)]
pub(crate) struct AlbumZipQuery {
    pub(crate) opus_bitrate_kbps: Option<u16>,
}

#[utoipa::path(get,path="/api/v1/items/{id}/music-exports/album.zip",params(("id"=ItemId,Path),("opus_bitrate_kbps"=Option<u16>,Query)),responses((status=200,content_type="application/zip"),(status=400),(status=403),(status=404),(status=409),(status=503)))]
pub(crate) async fn music_album_zip_export(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Query(profile_query): Query<AlbumZipQuery>,
) -> ApiResult<Response> {
    let format =
        collector_app::AlbumExportFormat::from_opus_bitrate(profile_query.opus_bitrate_kbps)?;
    let slot = state
        .music_export_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Too many album downloads; try again shortly".into()))?;
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _cancel = CancelOnDrop(flag.clone());
    let (plan, slot) = blocking({
        let state_plan = state.clone();
        let headers_plan = headers.clone();
        let actor = actor.clone();
        let flag = flag.clone();
        move || {
            let current = check_export_policy_and_auth(&state_plan, &headers_plan, actor.user_id)?;
            let check = || {
                if flag.load(std::sync::atomic::Ordering::SeqCst) {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            };
            let plan =
                state_plan
                    .service
                    .prepare_music_album_zip(&current, item, format, &mut || check())?;
            let targets = plan.conversion_targets();
            let (needs_flac, needs_opus) =
                plan_needed_ffmpeg_codecs(&state_plan, &current, &targets, &check)?;
            ensure_ffmpeg_encoders(&state_plan.live_audio_ffmpeg, needs_flac, needs_opus)?;
            Ok((plan, slot))
        }
    })
    .await?;

    let filename = encode_content_disposition_filename(&plan.download_name);
    let (tx, rx) =
        tokio::sync::mpsc::channel::<std::result::Result<axum::body::Bytes, std::io::Error>>(8);
    let terminal_error = std::sync::Arc::new(std::sync::Mutex::new(None::<std::io::Error>));
    let terminal_error_writer = terminal_error.clone();
    let state_stream = state.clone();
    let handle = tokio::runtime::Handle::current();
    let external_fg = state.audio_cache.track_external_foreground();
    tokio::task::spawn_blocking(move || {
        let writer = ChannelZipWriter::new(tx.clone(), handle.clone());
        let result = state_stream.service.stream_music_album_zip(
            &actor,
            plan,
            writer,
            &mut |item_id, src, coord, codec, cp| {
                resolve_cached_audio_for_export(
                    &state_stream,
                    &headers,
                    &actor,
                    &handle,
                    item_id,
                    src,
                    coord,
                    codec,
                    None,
                    Some(&tx),
                    cp,
                )
            },
            &mut || {
                if tx.is_closed() {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            },
        );
        drop(external_fg);
        drop(slot);
        drop(state_stream);
        if let Err(error) = result {
            if !matches!(error, Error::JobCancelled) && !tx.is_closed() {
                tracing::warn!(%item, %error, "album ZIP stream failed mid-download");
            }
            if let Ok(mut slot) = terminal_error_writer.lock() {
                *slot = Some(std::io::Error::other(error.to_string()));
            }
        }
        drop(tx);
    });

    let stream = futures_util::stream::unfold(
        (rx, terminal_error),
        |(mut rx, terminal_error)| async move {
            match rx.recv().await {
                Some(item) => Some((item, (rx, terminal_error))),
                None => terminal_error
                    .lock()
                    .ok()
                    .and_then(|mut err| err.take())
                    .map(|err| (Err(err), (rx, terminal_error))),
            }
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{filename}"))
                .map_err(|_| Error::Invalid("Invalid export filename".into()))?,
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from_stream(stream))
        .map_err(|e| Error::Storage(e.to_string()).into())
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-tracks", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<MusicTrackAvailability>), (status = 403), (status = 404)))]
pub(crate) async fn music_track_availability(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<MusicTrackAvailability>>> {
    let rows = blocking(move || {
        let downloads_allowed = state.direct_media
            || state
                .service
                .audio_connection_policy(state.remote_media_allowed)?
                .remote_media_allowed;
        let mut rows = state.service.music_track_availability(&actor, id)?;
        if !downloads_allowed {
            for row in &mut rows {
                row.can_export_flac = false;
            }
        }
        Ok(rows)
    })
    .await?;
    Ok(Json(rows))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-disc-coverage", params(("id" = ItemId, Path)), responses((status = 200, body = MusicAlbumCoverage), (status = 403), (status = 404)))]
pub(crate) async fn music_album_coverage(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<MusicAlbumCoverage>> {
    let coverage = blocking(move || {
        let downloads_allowed = state.direct_media
            || state
                .service
                .audio_connection_policy(state.remote_media_allowed)?
                .remote_media_allowed;
        let mut coverage = state.service.music_album_coverage(&actor, id)?;
        if !downloads_allowed {
            coverage.album_zip_available = false;
            coverage.album_zip_all_lossless = false;
            coverage.album_opus_available = false;
        }
        Ok(coverage)
    })
    .await?;
    Ok(Json(coverage))
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/music-exports", params(("collection" = CollectionId, Path)), responses((status = 200, body = collector_app::MusicCollectionExportCatalog), (status = 400), (status = 403), (status = 404)))]
pub(crate) async fn music_collection_exports(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
) -> ApiResult<Json<collector_app::MusicCollectionExportCatalog>> {
    let catalog = blocking(move || {
        let downloads_allowed = state.direct_media
            || state
                .service
                .audio_connection_policy(state.remote_media_allowed)?
                .remote_media_allowed;
        let mut catalog = state.service.collection_music_exports(&actor, collection)?;
        catalog.downloads_allowed = downloads_allowed;
        Ok(catalog)
    })
    .await?;
    Ok(Json(catalog))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CollectionZipForm {
    /// Optional comma-separated ItemIds to include; omit or leave empty for all ready albums.
    #[serde(default)]
    item_ids: String,
    /// Optional Opus bitrate (kbps) to prefer where prepared.
    #[serde(default)]
    opus_bitrate_kbps: String,
}

#[utoipa::path(post, path = "/api/v1/collections/{collection}/music-exports/albums.zip", params(("collection" = CollectionId, Path)), request_body(content = CollectionZipForm, content_type = "application/x-www-form-urlencoded"), responses((status = 200, content_type = "application/zip"), (status = 400), (status = 403), (status = 404), (status = 503)))]
pub(crate) async fn music_collection_zip_export(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    axum::extract::Form(form): axum::extract::Form<CollectionZipForm>,
) -> ApiResult<Response> {
    let item_ids: Vec<ItemId> = form
        .item_ids
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<ItemId>()
                .map_err(|_| Error::Invalid("Invalid item ID in album selection".into()))
        })
        .collect::<Result<Vec<_>>>()?;
    let opus_bitrate_kbps = if form.opus_bitrate_kbps.trim().is_empty() {
        None
    } else {
        Some(
            form.opus_bitrate_kbps
                .trim()
                .parse::<u16>()
                .map_err(|_| Error::Invalid("Invalid Opus bitrate".into()))?,
        )
    };
    let slot = state
        .music_export_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Too many album downloads; try again shortly".into()))?;
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _cancel = CancelOnDrop(flag.clone());
    let (plan, slot) = blocking({
        let state_plan = state.clone();
        let headers_plan = headers.clone();
        let actor = actor.clone();
        let flag = flag.clone();
        move || {
            let current = check_export_policy_and_auth(&state_plan, &headers_plan, actor.user_id)?;
            let check = || {
                if flag.load(std::sync::atomic::Ordering::SeqCst) {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            };
            let plan = state_plan.service.prepare_music_collection_zip(
                &current,
                collection,
                &item_ids,
                opus_bitrate_kbps,
                &mut || check(),
            )?;
            let targets = plan.conversion_targets();
            let (needs_flac, needs_opus) =
                plan_needed_ffmpeg_codecs(&state_plan, &current, &targets, &check)?;
            ensure_ffmpeg_encoders(&state_plan.live_audio_ffmpeg, needs_flac, needs_opus)?;
            Ok((plan, slot))
        }
    })
    .await?;

    let filename = encode_content_disposition_filename(&plan.download_name);
    let (tx, rx) =
        tokio::sync::mpsc::channel::<std::result::Result<axum::body::Bytes, std::io::Error>>(8);
    let terminal_error = std::sync::Arc::new(std::sync::Mutex::new(None::<std::io::Error>));
    let terminal_error_writer = terminal_error.clone();
    let state_stream = state.clone();
    let handle = tokio::runtime::Handle::current();
    let external_fg = state.audio_cache.track_external_foreground();
    tokio::task::spawn_blocking(move || {
        let writer = ChannelZipWriter::new(tx.clone(), handle.clone());
        let result = state_stream.service.stream_music_collection_zip(
            &actor,
            plan,
            writer,
            &mut |item_id, src, coord, codec, cp| {
                resolve_cached_audio_for_export(
                    &state_stream,
                    &headers,
                    &actor,
                    &handle,
                    item_id,
                    src,
                    coord,
                    codec,
                    None,
                    Some(&tx),
                    cp,
                )
            },
            &mut || {
                if tx.is_closed() {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            },
        );
        drop(external_fg);
        drop(slot);
        drop(state_stream);
        if let Err(error) = result {
            if !matches!(error, Error::JobCancelled) && !tx.is_closed() {
                tracing::warn!(%collection, %error, "collection ZIP stream failed mid-download");
            }
            if let Ok(mut slot) = terminal_error_writer.lock() {
                *slot = Some(std::io::Error::other(error.to_string()));
            }
        }
        drop(tx);
    });

    let stream = futures_util::stream::unfold(
        (rx, terminal_error),
        |(mut rx, terminal_error)| async move {
            match rx.recv().await {
                Some(item) => Some((item, (rx, terminal_error))),
                None => terminal_error
                    .lock()
                    .ok()
                    .and_then(|mut err| err.take())
                    .map(|err| (Err(err), (rx, terminal_error))),
            }
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{filename}"))
                .map_err(|_| Error::Invalid("Invalid export filename".into()))?,
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from_stream(stream))
        .map_err(|e| Error::Storage(e.to_string()).into())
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
