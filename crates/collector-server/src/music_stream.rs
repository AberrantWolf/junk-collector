//! Normal authenticated HTTP audio streaming backed by the conversion cache.
//! Never falls through a private audio policy.
use super::*;
use axum::http::Method;
use collector_app::{
    MusicStreamPlan, MusicStreamRequest, MusicStreamSource, PrepareTracksRequest,
    PrepareTracksResponse, StreamAccess, StreamCodec, StreamCoordinate, StreamInput,
};
use collector_providers::{
    LiveEncoder,
    audio_cache::{
        AcquireOutcome, CacheSourceOpener, ConversionPriority, OffsetWaitOutcome, PcmSource,
        PinnedCacheEntry, PrefetchJob, ProgressiveReader, acquire_converted,
    },
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[derive(Default)]
pub(crate) struct LiveSlots(Mutex<std::collections::HashMap<String, usize>>);
struct Lease(Arc<LiveSlots>, String);
impl LiveSlots {
    fn acquire(self: &Arc<Self>, client: String) -> collector_core::Result<Lease> {
        let mut slots = self
            .0
            .lock()
            .map_err(|_| Error::Unavailable("Live audio admission unavailable".into()))?;
        // One normal playback request plus brief overlap on track switch/seek.
        if slots.values().sum::<usize>() >= 8 || slots.get(&client).copied().unwrap_or(0) >= 2 {
            return Err(Error::RateLimited(1));
        }
        *slots.entry(client.clone()).or_default() += 1;
        Ok(Lease(self.clone(), client))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut slots) = self.0.0.lock()
            && let Some(count) = slots.get_mut(&self.1)
        {
            *count -= 1;
            if *count == 0 {
                slots.remove(&self.1);
            }
        }
    }
}

// Length-delimited CD WAV reads still traverse the original package.
struct AdmittedDiscReader {
    reader: Box<dyn collector_app::MediaReader>,
    _lease: Lease,
}

impl Read for AdmittedDiscReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.reader.read(bytes)
    }
}

impl Seek for AdmittedDiscReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.reader.seek(position)
    }
}

/// File reader holding a `PinnedCacheEntry` for the full lifetime of an HTTP
/// response and periodically re-verifying ongoing session/role/policy access on
/// slow or throttled streams (executes inside `file_response`'s `spawn_blocking`).
/// For unindexed ephemeral conversions (oversized or over pinned budget), also
/// retains the `LiveSlots` admission lease until the response drops so stalled
/// clients cannot accumulate unbounded temporary files outside `max_bytes`.
struct PinnedCacheMediaReader {
    file: File,
    _pinned: Arc<PinnedCacheEntry>,
    _lease: Option<Lease>,
    state: AppState,
    headers: HeaderMap,
    user: UserId,
    access: StreamAccess,
    last_check: Instant,
}

impl Read for PinnedCacheMediaReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.last_check.elapsed() >= Duration::from_secs(5) {
            recheck_access_blocking(&self.state, &self.headers, self.user, self.access)
                .map_err(|err| io::Error::other(err.to_string()))?;
            self.last_check = Instant::now();
        }
        self.file.read(buf)
    }
}

impl Seek for PinnedCacheMediaReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum PlaybackMode {
    Original,
    HighBandwidth,
    LowBandwidth,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(crate) struct StreamQuery {
    /// Select a playback mode. Defaults to High Bandwidth.
    #[param(inline)]
    mode: Option<PlaybackMode>,
    /// Low Bandwidth Opus target in kbps, 6–256. Defaults to 128.
    #[param(minimum = 6, maximum = 256)]
    bitrate: Option<u16>,
    /// Track number when playing a source-bound track.
    track: Option<u16>,
    /// File index when playing a directly queued original file.
    file: Option<usize>,
    /// Start position in milliseconds for a live stream (used when cache is off).
    start_ms: Option<u32>,
}

/// Parsed single-range HTTP `Range` request header for in-progress files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParsedRange {
    /// `bytes=start-` (open-ended from `start`).
    From(u64),
    /// `bytes=start-end` (inclusive).
    Bounded(u64, u64),
    /// `bytes=-suffix` (last `suffix` bytes).
    Suffix(u64),
}

fn parse_in_progress_range(value: &str) -> Option<ParsedRange> {
    let value = value.trim().strip_prefix("bytes=")?;
    if value.contains(',') {
        return None;
    }
    let (start, end) = value.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix > 0).then_some(ParsedRange::Suffix(suffix));
    }
    let start = start.parse::<u64>().ok()?;
    if end.is_empty() {
        Some(ParsedRange::From(start))
    } else {
        let end = end.parse::<u64>().ok()?;
        (start <= end).then_some(ParsedRange::Bounded(start, end))
    }
}

/// Must only be called on blocking threads (queries SQLite read pool when public).
fn allowed_blocking(state: &AppState) -> collector_core::Result<()> {
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable(
            "Playback is not available on this connection".into(),
        ));
    }
    Ok(())
}

fn recheck_access_blocking(
    state: &AppState,
    headers: &HeaderMap,
    user: UserId,
    access: StreamAccess,
) -> collector_core::Result<()> {
    let current = crate::authenticate_request(&state.service, headers)?.principal;
    if current.user_id != user {
        return Err(Error::Unauthenticated);
    }
    allowed_blocking(state)?;
    state.service.recheck_stream(&current, access)?;
    Ok(())
}

async fn recheck_access_detail(
    state: AppState,
    headers: HeaderMap,
    user: UserId,
    access: StreamAccess,
) -> ApiResult<()> {
    blocking(move || recheck_access_blocking(&state, &headers, user, access)).await
}

async fn wait_with_access_recheck<T, Fut>(
    state: &AppState,
    headers: &HeaderMap,
    user: UserId,
    access: StreamAccess,
    timeout: Duration,
    fut: Fut,
) -> ApiResult<T>
where
    Fut: std::future::Future<Output = collector_core::Result<T>>,
{
    let recheck = async {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            recheck_access_detail(state.clone(), headers.clone(), user, access).await?;
        }
    };
    tokio::select! {
        res = tokio::time::timeout(timeout, fut) => {
            res.map_err(|_| ApiError::from(Error::Unavailable("Waiting for audio conversion timed out".into())))?
                .map_err(ApiError::from)
        }
        res = recheck => res,
    }
}

pub(crate) fn into_cache_source_opener(source: MusicStreamSource) -> CacheSourceOpener {
    match source {
        MusicStreamSource::Pcm(mut open) => CacheSourceOpener::Pcm(Box::new(move |cp| {
            let window = open(cp)?;
            Ok(PcmSource {
                reader: window.reader,
                start_frame: window.start_frame,
                frame_count: window.frame_count,
            })
        })),
        MusicStreamSource::PcmWithVerify(mut open, verify) => CacheSourceOpener::PcmWithVerify(
            Box::new(move |cp| {
                let window = open(cp)?;
                Ok(PcmSource {
                    reader: window.reader,
                    start_frame: window.start_frame,
                    frame_count: window.frame_count,
                })
            }),
            verify,
        ),
        MusicStreamSource::File(open) => CacheSourceOpener::File(open),
    }
}

/// Strong per-file validator derived from the immutable per-generation storage
/// filename (`{uuid}.bin`), so regenerating a non-deterministic Opus stream
/// after eviction never reuses an old strong ETag.
fn pinned_entry_digest(pinned: &PinnedCacheEntry) -> Digest {
    let identity = pinned
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(pinned.key.as_str());
    Digest::sha256(format!("audio-cache-file-v1:{identity}").as_bytes())
}

async fn serve_pinned_cache_entry(
    state: AppState,
    pinned: Arc<PinnedCacheEntry>,
    lease: Option<Lease>,
    headers: HeaderMap,
    user: UserId,
    access: StreamAccess,
    check_path: HeaderValue,
) -> ApiResult<Response> {
    let retained_lease = if pinned.is_ephemeral() { lease } else { None };
    let pinned_for_open = pinned.clone();
    let file = blocking(move || pinned_for_open.open_read()).await?;
    let resource = MediaResource {
        visibility: Visibility::Shared,
        length: pinned.bytes,
        reader: Box::new(PinnedCacheMediaReader {
            file,
            _pinned: pinned.clone(),
            _lease: retained_lease,
            state,
            headers: headers.clone(),
            user,
            access,
            last_check: Instant::now(),
        }),
        media_type: pinned.media_type.clone(),
        digest: pinned_entry_digest(&pinned),
        download_name: format!("track-{}", pinned.key.as_str()),
    };
    let mut response = file_response(resource, headers).await?;
    response
        .headers_mut()
        .insert("x-collector-playback-check", check_path);
    Ok(response)
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-stream/{source}", params(("id"=ItemId,Path),("source"=RepresentationId,Path),StreamQuery), responses((status=200,content(("audio/flac"),("audio/ogg"),("audio/wav"),("audio/mpeg"))),(status=206),(status=400),(status=401),(status=403),(status=404),(status=416),(status=429),(status=503)))]
pub(crate) async fn music_stream(
    State(state): State<AppState>,
    method: Method,
    crate::RequestPrincipal(actor): crate::RequestPrincipal,
    headers: HeaderMap,
    Path((id, source)): Path<(ItemId, RepresentationId)>,
    Query(query): Query<StreamQuery>,
) -> ApiResult<Response> {
    let codec = match (
        query.mode.unwrap_or(PlaybackMode::HighBandwidth),
        query.bitrate,
    ) {
        (PlaybackMode::Original, None) => StreamCodec::Original,
        (PlaybackMode::HighBandwidth, None) => StreamCodec::Flac,
        (PlaybackMode::LowBandwidth, bitrate) => {
            StreamCodec::Opus(bitrate.unwrap_or(128)).validate()?
        }
        _ => {
            return Err(
                Error::Invalid("Bitrate is only valid for low-bandwidth playback".into()).into(),
            );
        }
    };
    let coordinate = match (query.track, query.file) {
        (Some(track), None) => StreamCoordinate::Track(track),
        (None, Some(file)) => StreamCoordinate::File(file),
        _ => return Err(Error::Invalid("Specify exactly one track or file".into()).into()),
    };
    let start_ms = query.start_ms.unwrap_or(0);
    let user = actor.user_id;
    let credential = browser_session_cookie(&headers)
        .or_else(|| {
            headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
        })
        .ok_or(Error::Unauthenticated)?;

    // Bound concurrent audio stream opens AND active conversions per client.
    // Acquire the per-client lease before the initial blocking check so even
    // policy/cache inspection cannot pile up unbounded blocking tasks.
    let lease = state
        .live_audio_slots
        .acquire(Digest::sha256(credential.as_bytes()).hex)?;
    let (cache_enabled, lease) = {
        let state_check = state.clone();
        blocking(move || {
            allowed_blocking(&state_check)?;
            Ok((state_check.audio_cache.store().max_bytes()? > 0, lease))
        })
        .await?
    };

    if cache_enabled && start_ms == 0 {
        // Move `lease` into `blocking` so a timeout/disconnect on slow storage
        // never releases the slot while the blocking task is still stuck in I/O.
        let state_plan = state.clone();
        let actor_plan = actor.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        let ((plan, access), lease) = tokio::time::timeout(
            Duration::from_secs(15),
            blocking(move || {
                let checkpoint = || {
                    if cancelled.load(Ordering::Acquire) {
                        Err(Error::JobCancelled)
                    } else {
                        Ok(())
                    }
                };
                allowed_blocking(&state_plan)?;
                let planned = state_plan.service.music_stream_plan(
                    &actor_plan,
                    id,
                    source,
                    coordinate,
                    codec,
                    &checkpoint,
                )?;
                checkpoint()?;
                allowed_blocking(&state_plan)?;
                state_plan.service.recheck_stream(&actor_plan, planned.1)?;
                Ok((planned, lease))
            }),
        )
        .await
        .map_err(|_| Error::Unavailable("Opening the audio source timed out".into()))??;
        let check_path = HeaderValue::from_str(&access.playback_check_path(query.track))
            .map_err(|e| Error::Storage(e.to_string()))?;

        match plan {
            MusicStreamPlan::Direct(mut saved) => {
                if access.is_disc() {
                    saved.reader = Box::new(AdmittedDiscReader {
                        reader: saved.reader,
                        _lease: lease,
                    });
                } else {
                    drop(lease);
                }
                let mut response = file_response(saved, headers).await?;
                response
                    .headers_mut()
                    .insert("x-collector-playback-check", check_path);
                return Ok(response);
            }
            MusicStreamPlan::Convert {
                key,
                codec: cache_codec,
                source: stream_source,
            } => {
                // HEAD never starts an encode: release lease immediately.
                if method == Method::HEAD {
                    drop(lease);
                    if let Some(pinned) = state.audio_cache.lookup_ready(key).await? {
                        return serve_pinned_cache_entry(
                            state, pinned, None, headers, user, access, check_path,
                        )
                        .await;
                    }
                    let unknown_length_empty = Body::from_stream(futures_util::stream::empty::<
                        io::Result<axum::body::Bytes>,
                    >());
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, cache_codec.media_type())
                        .header(header::ACCEPT_RANGES, "bytes")
                        .header(header::CACHE_CONTROL, "private, no-store")
                        .header("x-collector-playback-check", check_path)
                        .body(unknown_length_empty)
                        .map_err(|e| Error::Storage(e.to_string()).into());
                }

                // Keep `lease` across `acquire_converted` and in-progress
                // streaming so one client cannot monopolize foreground slots;
                // drop immediately on Ready cache hits.
                let outcome = acquire_converted(
                    &state.audio_cache,
                    state.live_audio_ffmpeg.clone(),
                    key,
                    cache_codec,
                    ConversionPriority::Foreground,
                    into_cache_source_opener(stream_source),
                )
                .await?;

                return match outcome {
                    AcquireOutcome::Ready(pinned) => {
                        serve_pinned_cache_entry(
                            state,
                            pinned,
                            Some(lease),
                            headers,
                            user,
                            access,
                            check_path,
                        )
                        .await
                    }
                    AcquireOutcome::InProgress(reader) => {
                        serve_in_progress_stream(
                            state, reader, lease, headers, user, access, check_path,
                        )
                        .await
                    }
                };
            }
        }
    }

    // Cache disabled (max_bytes == 0) or explicit `start_ms > 0`: run direct
    // bounded live conversion without writing into the persistent cache.
    let state_open = state.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = CancelOnDrop(cancelled.clone());
    let request = MusicStreamRequest {
        coordinate,
        codec,
        start_ms,
    };
    let ((input, access), lease) = tokio::time::timeout(
        Duration::from_secs(15),
        blocking(move || {
            let checkpoint = || {
                if cancelled.load(Ordering::Acquire) {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            };
            allowed_blocking(&state_open)?;
            let input =
                state_open
                    .service
                    .music_stream(&actor, id, source, request, &checkpoint)?;
            checkpoint()?;
            allowed_blocking(&state_open)?;
            state_open.service.recheck_stream(&actor, input.1)?;
            Ok((input, lease))
        }),
    )
    .await
    .map_err(|_| Error::Unavailable("Opening the audio source timed out".into()))??;
    let check_path = HeaderValue::from_str(&access.playback_check_path(query.track))
        .map_err(|e| Error::Storage(e.to_string()))?;
    if let StreamInput::Saved(mut saved) = input {
        if access.is_disc() {
            saved.reader = Box::new(AdmittedDiscReader {
                reader: saved.reader,
                _lease: lease,
            });
        } else {
            drop(lease);
        }
        let mut response = file_response(saved, headers).await?;
        response
            .headers_mut()
            .insert("x-collector-playback-check", check_path);
        return Ok(response);
    }
    let builder = Response::builder()
        .header(
            header::CONTENT_TYPE,
            codec
                .media_type()
                .ok_or_else(|| Error::Invalid("This file cannot be played".into()))?,
        )
        .header(header::ACCEPT_RANGES, "none")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-accel-buffering", "no")
        .header("x-collector-playback-check", check_path);
    if method == Method::HEAD {
        let unknown_length_empty =
            Body::from_stream(futures_util::stream::empty::<io::Result<axum::body::Bytes>>());
        return builder
            .body(unknown_length_empty)
            .map_err(|e| Error::Storage(e.to_string()).into());
    }
    let mut encoder = LiveEncoder::start(&state.live_audio_ffmpeg, input, codec, start_ms)?;
    let external_fg = state.audio_cache.track_external_foreground();
    let (send, mut receive) = mpsc::channel::<io::Result<axum::body::Bytes>>(2);
    let terminal_error = Arc::new(std::sync::Mutex::new(None::<io::Error>));
    let terminal_error_writer = terminal_error.clone();
    tokio::spawn(async move {
        let _lease = lease;
        let _external_fg = external_fg;
        let recheck = async {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if recheck_access_detail(state.clone(), headers.clone(), user, access)
                    .await
                    .is_err()
                {
                    return Err(io::Error::other("live audio access ended"));
                }
            }
        };
        let stream = async {
            loop {
                let mut buf = vec![0; 32768];
                let read =
                    tokio::time::timeout(Duration::from_secs(30), encoder.read(&mut buf)).await??;
                if read == 0 {
                    return tokio::time::timeout(Duration::from_secs(5), encoder.finish()).await?;
                }
                buf.truncate(read);
                tokio::time::timeout(Duration::from_secs(30), send.send(Ok(buf.into())))
                    .await?
                    .map_err(io::Error::other)?;
            }
        };
        let result = tokio::select! {
            _ = send.closed() => { encoder.stop().await; return; },
            result = recheck => result,
            result = stream => result,
            _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => Err(io::Error::other("live audio time limit")),
        };
        drop(_external_fg);
        drop(_lease);
        if let Err(error) = result {
            encoder.stop().await;
            tracing::warn!(%error, "live audio ended before completion");
            if let Ok(mut slot) = terminal_error_writer.lock() {
                *slot = Some(error);
            }
        }
        drop(send);
    });
    let first = match tokio::time::timeout(Duration::from_secs(15), receive.recv()).await {
        Ok(Some(Ok(bytes))) => bytes,
        _ => {
            return Err(Error::Unavailable(
                "Playback could not start; check the server log".into(),
            )
            .into());
        }
    };
    let body = futures_util::stream::unfold(
        (Some(first), receive, terminal_error),
        |(first, mut receive, terminal_error)| async move {
            match first {
                Some(bytes) => Some((Ok(bytes), (None, receive, terminal_error))),
                None => match receive.recv().await {
                    Some(result) => Some((result, (None, receive, terminal_error))),
                    None => terminal_error
                        .lock()
                        .ok()
                        .and_then(|mut err| err.take())
                        .map(|err| (Err(err), (None, receive, terminal_error))),
                },
            }
        },
    );
    builder
        .body(Body::from_stream(body))
        .map_err(|e| Error::Storage(e.to_string()).into())
}

async fn serve_in_progress_stream(
    state: AppState,
    mut reader: ProgressiveReader,
    lease: Lease,
    headers: HeaderMap,
    user: UserId,
    access: StreamAccess,
    check_path: HeaderValue,
) -> ApiResult<Response> {
    let media_type = reader.media_type().to_owned();
    // An in-progress conversion has no finalized ETag yet, so any `If-Range`
    // validator cannot match — ignore `Range` and serve full 200 OK (RFC 9110 §13.1.5).
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .filter(|_| !headers.contains_key(header::IF_RANGE));

    if let Some(raw_range) = range_header {
        match parse_in_progress_range(raw_range) {
            // `Range: bytes=0-` streams progressively immediately as 200 OK (RFC 9110 §14.2).
            Some(ParsedRange::From(0)) => {}
            // Bounded range (e.g. Safari `bytes=0-1` probe or partial read):
            // wait until `end` is written (or finalized), then respond with 206.
            Some(ParsedRange::Bounded(start, end)) => {
                let outcome = wait_with_access_recheck(
                    &state,
                    &headers,
                    user,
                    access,
                    Duration::from_secs(60),
                    reader.wait_for_offset(end),
                )
                .await?;
                match outcome {
                    OffsetWaitOutcome::Available {
                        final_len: Some(_), ..
                    }
                    | OffsetWaitOutcome::PastEnd { .. } => {
                        let pinned = reader.wait_until_ready().await?;
                        return serve_pinned_cache_entry(
                            state,
                            pinned,
                            Some(lease),
                            headers,
                            user,
                            access,
                            check_path,
                        )
                        .await;
                    }
                    OffsetWaitOutcome::Available {
                        final_len: None, ..
                    } => {
                        let total = end - start + 1;
                        reader.seek_to(start);
                        return stream_bounded_in_progress(
                            state, reader, lease, headers, user, access, media_type, start, end,
                            total, check_path,
                        )
                        .await;
                    }
                }
            }
            // Open-ended seek (`bytes=start-`, start > 0), suffix range (`bytes=-N`),
            // or malformed/multi-range: wait for finalization and delegate to
            // `serve_pinned_cache_entry` for exact `206` / `416` with ETag.
            Some(ParsedRange::From(_) | ParsedRange::Suffix(_)) | None => {
                let pinned = wait_with_access_recheck(
                    &state,
                    &headers,
                    user,
                    access,
                    Duration::from_secs(120),
                    reader.wait_until_ready(),
                )
                .await?;
                return serve_pinned_cache_entry(
                    state,
                    pinned,
                    Some(lease),
                    headers,
                    user,
                    access,
                    check_path,
                )
                .await;
            }
        }
    }

    // Progressive 200 OK stream from byte 0 as bytes are written to `.part`.
    let (send, mut receive) = mpsc::channel::<io::Result<axum::body::Bytes>>(2);
    let terminal_error = Arc::new(std::sync::Mutex::new(None::<io::Error>));
    let terminal_error_writer = terminal_error.clone();
    tokio::spawn(async move {
        let _lease = lease;
        let recheck = async {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if recheck_access_detail(state.clone(), headers.clone(), user, access)
                    .await
                    .is_err()
                {
                    return Err(io::Error::other("live audio access ended"));
                }
            }
        };
        let stream = async {
            loop {
                let chunk = tokio::time::timeout(Duration::from_secs(30), reader.read_chunk(32768))
                    .await
                    .map_err(|_| io::Error::other("conversion read timed out"))??;
                if chunk.is_empty() {
                    return Ok(());
                }
                tokio::time::timeout(Duration::from_secs(30), send.send(Ok(chunk.into())))
                    .await
                    .map_err(|_| io::Error::other("stream send timed out"))?
                    .map_err(io::Error::other)?;
            }
        };
        let result = tokio::select! {
            _ = send.closed() => return,
            result = recheck => result,
            result = stream => result,
            _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => Err(io::Error::other("live audio time limit")),
        };
        drop(_lease);
        if let Err(error) = result {
            tracing::warn!(%error, "cached progressive audio ended before completion");
            if let Ok(mut slot) = terminal_error_writer.lock() {
                *slot = Some(error);
            }
        }
        drop(send);
    });

    let first = match tokio::time::timeout(Duration::from_secs(15), receive.recv()).await {
        Ok(Some(Ok(bytes))) => bytes,
        _ => {
            return Err(Error::Unavailable(
                "Playback could not start; check the server log".into(),
            )
            .into());
        }
    };
    let body = futures_util::stream::unfold(
        (Some(first), receive, terminal_error),
        |(first, mut receive, terminal_error)| async move {
            match first {
                Some(bytes) => Some((Ok(bytes), (None, receive, terminal_error))),
                None => match receive.recv().await {
                    Some(result) => Some((result, (None, receive, terminal_error))),
                    None => terminal_error
                        .lock()
                        .ok()
                        .and_then(|mut err| err.take())
                        .map(|err| (Err(err), (None, receive, terminal_error))),
                },
            }
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, media_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-accel-buffering", "no")
        .header("x-collector-playback-check", check_path)
        .body(Body::from_stream(body))
        .map_err(|e| Error::Storage(e.to_string()).into())
}

#[allow(clippy::too_many_arguments)]
async fn stream_bounded_in_progress(
    state: AppState,
    mut reader: ProgressiveReader,
    lease: Lease,
    headers: HeaderMap,
    user: UserId,
    access: StreamAccess,
    media_type: String,
    start: u64,
    end: u64,
    total: u64,
    check_path: HeaderValue,
) -> ApiResult<Response> {
    let (send, receive) = mpsc::channel::<io::Result<axum::body::Bytes>>(2);
    let terminal_error = Arc::new(std::sync::Mutex::new(None::<io::Error>));
    let terminal_error_writer = terminal_error.clone();
    tokio::spawn(async move {
        let _lease = lease;
        let recheck = async {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if recheck_access_detail(state.clone(), headers.clone(), user, access)
                    .await
                    .is_err()
                {
                    return Err(io::Error::other("live audio access ended"));
                }
            }
        };
        let stream = async {
            let mut remaining = total;
            while remaining > 0 {
                let wanted = remaining.min(32768) as usize;
                let chunk =
                    tokio::time::timeout(Duration::from_secs(30), reader.read_chunk(wanted))
                        .await
                        .map_err(|_| io::Error::other("conversion read timed out"))??;
                if chunk.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "conversion ended before requested range",
                    ));
                }
                remaining -= chunk.len() as u64;
                tokio::time::timeout(Duration::from_secs(30), send.send(Ok(chunk.into())))
                    .await
                    .map_err(|_| io::Error::other("stream send timed out"))?
                    .map_err(io::Error::other)?;
            }
            Ok(())
        };
        let result = tokio::select! {
            _ = send.closed() => return,
            result = recheck => result,
            result = stream => result,
        };
        drop(_lease);
        if let Err(error) = result
            && let Ok(mut slot) = terminal_error_writer.lock()
        {
            *slot = Some(error);
        }
        drop(send);
    });

    let body = futures_util::stream::unfold(
        (receive, terminal_error),
        |(mut receive, terminal_error)| async move {
            match receive.recv().await {
                Some(result) => Some((result, (receive, terminal_error))),
                None => terminal_error
                    .lock()
                    .ok()
                    .and_then(|mut err| err.take())
                    .map(|err| (Err(err), (receive, terminal_error))),
            }
        },
    );
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, media_type)
        .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/*"))
        .header(header::CONTENT_LENGTH, total)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-collector-playback-check", check_path)
        .body(Body::from_stream(body))
        .map_err(|e| Error::Storage(e.to_string()).into())
}

#[utoipa::path(
    post,
    path = "/api/v1/music/prepare",
    request_body = PrepareTracksRequest,
    responses(
        (status = 202, body = PrepareTracksResponse),
        (status = 400),
        (status = 401),
        (status = 403),
        (status = 503),
    )
)]
pub(crate) async fn prepare_music_tracks(
    State(state): State<AppState>,
    crate::RequestPrincipal(actor): crate::RequestPrincipal,
    Json(request): Json<PrepareTracksRequest>,
) -> ApiResult<Response> {
    let codec = request.resolve_codec()?;
    for target in &request.tracks {
        if target.track.is_some() == target.file.is_some() {
            return Err(Error::Invalid(
                "Each track target must specify exactly one track or file".into(),
            )
            .into());
        }
    }

    // Bound concurrent prepare-planning requests separately from live playback
    // slots, with drop-cancellation and a 15s timeout so public callers cannot
    // saturate the blocking pool.
    let permit = state
        .audio_prepare_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::RateLimited(1))?;
    let state_plan = state.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = CancelOnDrop(cancelled.clone());
    let planned = tokio::time::timeout(
        Duration::from_secs(15),
        blocking(move || {
            let _permit = permit;
            let checkpoint = || {
                if cancelled.load(Ordering::Acquire) {
                    Err(Error::JobCancelled)
                } else {
                    Ok(())
                }
            };
            checkpoint()?;
            allowed_blocking(&state_plan)?;
            let settings = state_plan
                .service
                .audio_cache_policy(state_plan.audio_cache_defaults)?;
            let store_enabled = state_plan.audio_cache.store().max_bytes()? > 0;
            let limit = if store_enabled {
                usize::from(settings.policy().effective_tracks_ahead())
            } else {
                0
            };
            if limit == 0 || request.tracks.is_empty() {
                return Ok((Vec::new(), 0usize));
            }

            let mut to_enqueue = Vec::new();
            let mut skipped = 0usize;
            let mut seen_keys = std::collections::HashSet::new();

            // Inspect at most the first `limit` targets in order (stateless, O(tracks_ahead)).
            for target in request.tracks.into_iter().take(limit) {
                checkpoint()?;
                let coordinate = match (target.track, target.file) {
                    (Some(track), None) => StreamCoordinate::Track(track),
                    (None, Some(file)) => StreamCoordinate::File(file),
                    _ => unreachable!("validated above"),
                };
                match state_plan.service.music_stream_plan(
                    &actor,
                    target.item_id,
                    target.source_id,
                    coordinate,
                    codec,
                    &checkpoint,
                ) {
                    Ok((
                        MusicStreamPlan::Convert {
                            key,
                            codec: cache_codec,
                            source,
                        },
                        _,
                    )) => {
                        if !seen_keys.insert(key.clone())
                            || state_plan.audio_cache.is_in_flight(&key)
                            || state_plan.audio_prefetch.is_queued(&key)
                            || state_plan.audio_cache.store().contains(&key)?
                        {
                            skipped += 1;
                            continue;
                        }
                        // Re-check remote-media policy inside the lazy opener so
                        // disabling remote playback stops queued public prefetches.
                        let state_policy = state_plan.clone();
                        let guarded_source = match into_cache_source_opener(source) {
                            CacheSourceOpener::Pcm(mut open) => {
                                CacheSourceOpener::Pcm(Box::new(move |cp| {
                                    allowed_blocking(&state_policy)?;
                                    open(cp)
                                }))
                            }
                            CacheSourceOpener::PcmWithVerify(mut open, verify) => {
                                CacheSourceOpener::PcmWithVerify(
                                    Box::new(move |cp| {
                                        allowed_blocking(&state_policy)?;
                                        open(cp)
                                    }),
                                    verify,
                                )
                            }
                            CacheSourceOpener::File(open) => {
                                CacheSourceOpener::File(Box::new(move |cp| {
                                    allowed_blocking(&state_policy)?;
                                    open(cp)
                                }))
                            }
                        };
                        to_enqueue.push(PrefetchJob {
                            key,
                            codec: cache_codec,
                            ffmpeg_program: state_plan.live_audio_ffmpeg.clone(),
                            source: guarded_source,
                        });
                    }
                    // Native originals, existing saved copies, or unauthorized/missing
                    // tracks are skipped cleanly without leaking item existence.
                    Ok((MusicStreamPlan::Direct(_), _))
                    | Err(
                        Error::NotFound
                        | Error::Forbidden
                        | Error::Invalid(_)
                        | Error::Unavailable(_),
                    ) => {
                        skipped += 1;
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok((to_enqueue, skipped))
        }),
    )
    .await
    .map_err(|_| Error::Unavailable("Preparing tracks timed out".into()))??;

    let (jobs, mut skipped) = planned;
    let mut accepted = 0usize;
    for job in jobs {
        if state.audio_prefetch.enqueue(job) {
            accepted += 1;
        } else {
            skipped += 1;
        }
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(PrepareTracksResponse { accepted, skipped }),
    )
        .into_response())
}
