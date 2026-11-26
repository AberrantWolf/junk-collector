use super::*;
use collector_app::{
    DvdAccess, DvdPlaybackCatalog, DvdStreamTracks, SaveDvdSelection, VideoSource,
};
use collector_providers::{DvdEncode, probe_dvd, stream_dvd};
use std::sync::atomic::{AtomicBool, Ordering};

fn allowed(state: &AppState) -> collector_core::Result<()> {
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable(
            "This connection does not allow video playback.".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    title: u16,
    first: u16,
    last: u16,
    angle: u8,
    revision: Revision,
    audio: Option<u16>,
    subtitle: Option<u16>,
    offset_ms: Option<u32>,
    /// Remaining preview duration, 1–18,000 milliseconds. Omit for Watch.
    preview_ms: Option<u16>,
}

impl Selection {
    fn range(self, catalog: &DvdPlaybackCatalog) -> collector_core::Result<DvdRange> {
        if catalog.revision != self.revision {
            return Err(Error::Conflict);
        }
        if self
            .preview_ms
            .is_some_and(|value| !(1..=18_000).contains(&value))
        {
            return Err(Error::Invalid(
                "Preview duration must be at most 18 seconds.".into(),
            ));
        }
        let range = DvdRange {
            title: self.title,
            first: self.first,
            last: self.last,
            angle: self.angle,
        };
        catalog.validate_range(range, self.offset_ms.unwrap_or(0))?;
        Ok(range)
    }

    fn encoder(
        self,
        range: DvdRange,
        tracks: &DvdStreamTracks,
    ) -> collector_core::Result<DvdEncode> {
        tracks.validate(self.audio, self.subtitle)?;
        Ok(DvdEncode {
            range,
            audio: self
                .audio
                .or_else(|| tracks.audio.first().map(|track| track.id)),
            subtitle: self.subtitle,
            offset_ms: self.offset_ms.unwrap_or(0),
            preview_ms: self.preview_ms,
        })
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct AccessQuery {
    revision: Revision,
}

type CapturePath = (CaptureId, RepresentationId);

fn source((capture, representation): CapturePath) -> VideoSource {
    VideoSource {
        capture,
        representation,
    }
}

fn verify_access(
    state: &AppState,
    actor: &Principal,
    source: VideoSource,
    revision: Revision,
) -> collector_core::Result<DvdAccess> {
    allowed(state)?;
    let access = state.service.dvd_access(actor, source)?;
    if access.revision != revision {
        return Err(Error::Conflict);
    }
    Ok(access)
}

#[utoipa::path(get, path="/api/v1/captures/{id}/video/{representation}/titles", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path)), responses((status=200,description="Declared DVD titles and saved selections",body=DvdPlaybackCatalog),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn dvd_catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ids): Path<CapturePath>,
) -> ApiResult<Json<DvdPlaybackCatalog>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.dvd_playback_catalog(&actor, source(ids))).await?,
    ))
}

#[utoipa::path(head, path="/api/v1/captures/{id}/video/{representation}/access", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),AccessQuery), responses((status=204,description="Video access confirmed"),(status=401,description="Sign in required"),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=409,description="The capture revision changed"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn dvd_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ids): Path<CapturePath>,
    Query(query): Query<AccessQuery>,
) -> ApiResult<StatusCode> {
    let actor = principal(&state, &headers).await?;
    blocking(move || verify_access(&state, &actor, source(ids), query.revision)).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn check_cancelled(cancelled: &AtomicBool) -> std::io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "DVD request closed",
        ));
    }
    Ok(())
}

async fn probe(
    state: &AppState,
    actor: Principal,
    headers: &HeaderMap,
    source: VideoSource,
    selection: Selection,
) -> ApiResult<(
    DvdRange,
    DvdStreamTracks,
    Box<dyn collector_app::DvdMediaView>,
    live_media::Lease,
)> {
    let lease = state
        .dvd_slots
        .acquire(live_media::client_key(headers)?, 3, 2)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = CancelOnDrop(cancelled.clone());
    let state = state.clone();
    blocking(move || -> collector_core::Result<_> {
        let access = verify_access(&state, &actor, source, selection.revision)?;
        let catalog = state.service.dvd_playback_catalog(&actor, source)?;
        let range = selection.range(&catalog)?;
        let view = state.service.dvd_media_view(&access)?;
        let tracks = probe_dvd(&state.dvd_ffprobe, view.path(), range, &mut || {
            check_cancelled(&cancelled)
        })?;
        verify_access(&state, &actor, source, selection.revision)?;
        Ok((range, tracks, view, lease))
    })
    .await
}

#[utoipa::path(get, path="/api/v1/captures/{id}/video/{representation}/tracks", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),Selection), responses((status=200,description="Decoder track choices for the selected DVD range",body=DvdStreamTracks),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=409,description="The capture revision changed"),(status=429,description="The DVD decoder is busy"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn dvd_tracks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ids): Path<CapturePath>,
    Query(selection): Query<Selection>,
) -> ApiResult<Json<DvdStreamTracks>> {
    let actor = principal(&state, &headers).await?;
    let (_, tracks, _, _) = probe(&state, actor, &headers, source(ids), selection).await?;
    Ok(Json(tracks))
}

#[utoipa::path(get, path="/api/v1/captures/{id}/video/{representation}/stream", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),Selection), responses((status=200,description="Fragmented MP4 stream for the selected range",content_type="video/mp4"),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=409,description="The capture revision changed"),(status=429,description="The DVD decoder is busy"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn dvd_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ids): Path<CapturePath>,
    Query(selection): Query<Selection>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let user = actor.user_id;
    let source = source(ids);
    let (range, tracks, view, lease) = probe(&state, actor, &headers, source, selection).await?;
    let choice = selection.encoder(range, &tracks)?;
    let audio = choice.audio.is_some();
    let encoder = stream_dvd(&state.dvd_ffmpeg, view.path(), choice)?;
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-accel-buffering", "no")
        .header("x-collector-video-audio", if audio { "yes" } else { "no" });
    live_media::response(
        encoder,
        (lease, view),
        builder,
        "The DVD could not start. Try another chapter, track or copy.",
        move || {
            let actor = crate::authenticate_request(&state.service, &headers)?.principal;
            if actor.user_id != user {
                return Err(Error::Unauthenticated.into());
            }
            verify_access(&state, &actor, source, selection.revision)?;
            Ok(())
        },
    )
    .await
}

#[utoipa::path(get, path="/api/v1/captures/{id}/video/{representation}/files/{index}", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),("index"=usize,Path)), responses((status=200,description="Authorized video bytes",content(("video/mp4"),("video/webm"))),(status=206,description="Requested video byte range"),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=416,description="Unsatisfiable byte range"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn saved_video(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((capture, representation, index)): Path<(CaptureId, RepresentationId, usize)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    allowed(&state)?;
    let resource = blocking(move || {
        state.service.saved_video(
            &actor,
            VideoSource {
                capture,
                representation,
            },
            index,
        )
    })
    .await?;
    file_response(resource, headers).await
}

#[utoipa::path(post, path="/api/v1/captures/{id}/video/{representation}/selections", params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),("Idempotency-Key"=String,Header)), request_body=SaveDvdSelection, responses((status=204,description="Selection saved"),(status=403,description="Playback or curation permission denied"),(status=404,description="Capture or representation unavailable"),(status=409,description="The capture revision changed"),(status=429,description="The DVD decoder is busy"),(status=503,description="Playback or decoder unavailable")))]
pub(crate) async fn save_dvd_selection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(ids): Path<CapturePath>,
    Json(command): Json<SaveDvdSelection>,
) -> ApiResult<StatusCode> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    allowed(&state)?;
    let lease = state
        .dvd_slots
        .acquire(live_media::client_key(&headers)?, 3, 2)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = CancelOnDrop(cancelled.clone());
    blocking(move || {
        let _lease = lease;
        state.service.save_dvd_selection(
            &actor,
            source(ids),
            command,
            &context,
            |access, range| {
                let view = state.service.dvd_media_view(access)?;
                probe_dvd(&state.dvd_ffprobe, view.path(), range, &mut || {
                    check_cancelled(&cancelled)
                })
            },
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
