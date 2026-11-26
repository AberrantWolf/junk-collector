use collector_api_types::{
    ApproveEnrollment, CompleteEnrollment, EnrollmentCompletion, MusicSearchHit, MusicSearchQuery,
    StartEnrollment,
};
use collector_app::{
    WorkEntry, WorkHistoryCommand, WorkJobView, WorkJobsQuery, WorkQuery, WorkTarget,
};
mod email_purchases;
mod live_media;
mod music_stream;
mod video_playback;
use email_purchases::*;
use music_stream::{__path_music_stream, music_stream};
pub mod local_playback;
pub mod passkeys;
pub mod remote_media;
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use collector_app::{
    AccountUpdate, AccountView, AcquireAccurateRipCommand, AcquireMetadataCommand,
    ActivateCatalogSnapshotCommand, ApplyMetadataSnapshotCommand, AuthenticatedPrincipal,
    CatalogSnapshotStatus, CollectionService, CommandContext, ComponentDetails,
    CorrectIngestAssociationCommand, CorrectLoanCommand, CreateAssetCommand,
    CreateCollectionCommand, CreateImportCommand, DisposeSpecimenCommand, EnrollmentStart,
    EnrollmentView, GrantView, ImportCatalogSnapshotCommand, ImportSourceKind, ImportSourceSummary,
    ImportView, IngestDetail, IngestDiscardResult, IngestPlan, IngestSummary, JobView,
    MediaResource, MetadataArtworkOption, MetadataCareQuery, MetadataPreferences,
    MetadataResolutionView, MetadataReviewView, MusicAlbumCoverage, MusicAlbumPreparationPlan,
    MusicPreparationBatchView, MusicTrackAvailability, NativeDeviceView, PasskeyView,
    PlanIngestCommand, PrepareMusicAlbum, PrepareMusicTrack, PresentedAsset, PresentedCollection,
    PresentedEvidence, PresentedItem, ProcessingSummary, PublishProviderArtworkCommand,
    RecoveryCodesStatus, ResolveMetadataCommand, RetryIngestCommand, ReturnLoanCommand,
    ReviewImportCommand, SaveItemCommand, SaveItemEditCommand, SessionView, SpecimenDetails,
    StartIngestCommand, StartLoanCommand, StartProcessingCommand, UndoDisposalCommand,
    UpdateAssetCommand, UpdateMetadataAuthorityCommand, UpdateMetadataPreferences,
};
use collector_client::Pairing;
use collector_core::*;
use collector_modules::{ModuleDescriptor, Registry};
use collector_store::{Store, Upload, UploadFile};
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Seek, SeekFrom},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Instant,
};
use utoipa::openapi::OpenApi;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

#[derive(Clone, serde::Serialize, utoipa::ToSchema)]
pub struct CatalogSourceView {
    pub id: String,
    pub system: String,
    pub catalog: String,
    pub byte_domain: String,
    pub byte_domain_version: u32,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub service: CollectionService,
    pub exposure: Exposure,
    pub ingress: Ingress,
    pub pairing: Pairing,
    pub multi_user: bool,
    pub local_playback: Option<Arc<local_playback::LocalPlayback>>,
    pub remote_media_allowed: bool,
    pub remote_media: Option<Arc<remote_media::Configuration>>,
    pub direct_media: bool,
    pub backup_reminder: Option<collector_app::BackupReminderSettings>,
    pub inboxes: Arc<std::collections::BTreeMap<String, std::path::PathBuf>>,
    pub catalog_sources: Arc<Vec<CatalogSourceView>>,
    pub allowed_origins: Arc<Vec<String>>,
    pub passkeys: passkeys::Configuration,
    pub rate_limits: Arc<RateLimits>,
    /// What the configuration file sets, shown read-only to administrators.
    pub file_settings: Arc<ServerFileSettings>,
    artwork_preview_slots: Arc<tokio::sync::Semaphore>,
    catalog_upload_slots: Arc<tokio::sync::Semaphore>,
    music_export_slots: Arc<tokio::sync::Semaphore>,
    live_audio_slots: Arc<live_media::LiveSlots>,
    dvd_slots: Arc<live_media::LiveSlots>,
    pub dvd_ffmpeg: std::path::PathBuf,
    pub dvd_ffprobe: std::path::PathBuf,
    pub live_audio_ffmpeg: std::path::PathBuf,
}
impl AppState {
    pub fn new(store: Arc<Store>, pairing: Pairing) -> Self {
        Self::new_with_registry(store, pairing, Arc::new(Registry::builtins()))
    }

    pub fn new_with_registry(store: Arc<Store>, pairing: Pairing, modules: Arc<Registry>) -> Self {
        let service = CollectionService::new(store.clone(), modules)
            .with_catalog_uploads(store.clone())
            .with_backup_history(store.clone())
            .with_purchase_inbox(store.clone());
        Self {
            store,
            service,
            exposure: Exposure::default(),
            ingress: Ingress::Public,
            pairing,
            multi_user: true,
            local_playback: None,
            remote_media_allowed: true,
            remote_media: None,
            direct_media: false,
            backup_reminder: None,
            inboxes: Arc::new(std::collections::BTreeMap::new()),
            catalog_sources: Arc::new(Vec::new()),
            allowed_origins: Arc::new(vec![]),
            rate_limits: Arc::new(RateLimits::default()),
            file_settings: Arc::default(),
            artwork_preview_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            catalog_upload_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            music_export_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            live_audio_slots: Arc::default(),
            dvd_slots: Arc::default(),
            dvd_ffmpeg: "ffmpeg".into(),
            dvd_ffprobe: "ffprobe".into(),
            live_audio_ffmpeg: "ffmpeg".into(),
            passkeys: passkeys::Configuration::Disabled(passkeys::UnavailableReason::NotConfigured),
        }
    }
}

pub struct JobRuntime {
    workers: Vec<tokio::task::JoinHandle<()>>,
    /// Asks blocking background work that checks it to stop early.
    stopping: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for JobRuntime {
    fn drop(&mut self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for worker in &self.workers {
            worker.abort();
        }
    }
}

/// How often the worker looks for deleted collections' folders to remove. A
/// new deletion is picked up within this; a failing one waits out its own
/// retry delay in the store, so it never holds up another.
const CLEANUP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// The longest wait between tries at a deletion whose clean-up keeps failing.
const ENTRY_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(600);

/// When each unfinished entry deletion is next tried, and how long it waited
/// last. A newly seen one is tried at once; one that fails again waits twice
/// as long each time, up to `ENTRY_RETRY_MAX`.
#[derive(Default)]
struct EntryRetries(HashMap<collector_core::ItemId, (std::time::Instant, std::time::Duration)>);

impl EntryRetries {
    /// Keep only `saved` and return those due at `now`, in `saved` order.
    fn due(
        &mut self,
        saved: &[collector_core::ItemId],
        now: std::time::Instant,
    ) -> Vec<collector_core::ItemId> {
        self.0.retain(|id, _| saved.contains(id));
        saved
            .iter()
            .filter(|id| self.0.get(id).is_none_or(|(next, _)| *next <= now))
            .copied()
            .collect()
    }

    fn settled(&mut self, id: collector_core::ItemId) {
        self.0.remove(&id);
    }

    fn failed(&mut self, id: collector_core::ItemId, now: std::time::Instant) {
        let wait = self.0.get(&id).map_or(CLEANUP_INTERVAL, |(_, wait)| {
            (*wait * 2).min(ENTRY_RETRY_MAX)
        });
        self.0.insert(id, (now + wait, wait));
    }
}

pub fn start_job_workers(state: AppState) -> collector_core::Result<JobRuntime> {
    state.service.job_settings()?.validate()?;

    let worker_instance = ServerId::new().to_string();
    let mut workers = Vec::new();
    if state.service.mail_intake_configured() {
        let mail = state.service.clone();
        workers.push(tokio::spawn(async move {
            loop {
                let service = mail.clone();
                if !matches!(
                    tokio::task::spawn_blocking(move || service.sync_purchase_mail()).await,
                    Ok(Ok(()))
                ) {
                    tracing::warn!("Email purchase sync needs attention");
                }
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
        }));
    }

    let recovery_state = state.clone();
    workers.push(tokio::spawn(async move {
        loop {
            let state = recovery_state.clone();
            match tokio::task::spawn_blocking(move || {
                let recovery = (|| {
                    state.service.reconcile_background_jobs()?;
                    recover_guided_inbox_staging(&state)?;
                    state.service.resume_bulk_intakes()?;
                    // Never lets one entry, or this whole step, stop the
                    // resume steps after it.
                    release_suggested_album_titles(&state);
                    state.service.resume_bulk_library()?;
                    state.service.resume_guided_ingests()
                })();
                // An unrelated recovery error must not suppress grouping, nor
                // may a grouping failure prevent ordinary workflow recovery.
                let grouping = state.service.reconcile_automatic_album_groups();
                let metadata = state.service.reconcile_music_metadata();
                recovery.and(grouping).and(metadata)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(%error, "workflow recovery failed"),
                Err(error) => tracing::error!(%error, "workflow recovery panicked"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    }));
    // Removes the folders of deleted collections, a little at a time. It
    // stops between files when the runtime shuts down and resumes later.
    let cleanup = state.service.clone();
    let stopping = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cleanup_stop = stopping.clone();
    workers.push(tokio::spawn(async move {
        let mut last_error = None::<String>;
        loop {
            let service = cleanup.clone();
            let stop = cleanup_stop.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                service.finish_collection_deletions(
                    &|| stop.load(std::sync::atomic::Ordering::Relaxed),
                    false,
                )
            })
            .await;
            match outcome {
                Ok(Ok(_)) => last_error = None,
                Ok(Err(error)) => {
                    // Logged once per distinct error; the store logs each
                    // collection's own failures the same way.
                    let message = error.to_string();
                    if last_error.as_deref() != Some(message.as_str()) {
                        tracing::warn!(%error, "deleted collection cleanup failed; will retry");
                    }
                    last_error = Some(message);
                }
                Err(error) => tracing::error!(%error, "deleted collection cleanup panicked"),
            }
            tokio::time::sleep(CLEANUP_INTERVAL).await;
        }
    }));
    // Finishes entry deletions whose clean-up failed after the point of no
    // return, so they don't wait for a restart. Each settles under the
    // archive writer, as a request would, so it never races one. It stops
    // between deletions when the runtime shuts down.
    let entries = state.service.clone();
    let entry_stop = stopping.clone();
    workers.push(tokio::spawn(async move {
        let retries = Arc::new(std::sync::Mutex::new(EntryRetries::default()));
        loop {
            let service = entries.clone();
            let stop = entry_stop.clone();
            let retries = retries.clone();
            let outcome = tokio::task::spawn_blocking(move || -> collector_core::Result<()> {
                let poisoned = || collector_core::Error::Storage("retry state poisoned".into());
                let saved = service.unfinished_entry_deletions()?;
                let due = retries
                    .lock()
                    .map_err(|_| poisoned())?
                    .due(&saved, std::time::Instant::now());
                for id in due {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    let settled = service.finish_entry_deletion(id)?;
                    let mut retries = retries.lock().map_err(|_| poisoned())?;
                    if settled {
                        retries.settled(id);
                    } else {
                        retries.failed(id, std::time::Instant::now());
                    }
                }
                Ok(())
            })
            .await;
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "finishing entry deletions failed; will retry")
                }
                Err(error) => tracing::error!(%error, "finishing entry deletions panicked"),
            }
            tokio::time::sleep(CLEANUP_INTERVAL).await;
        }
    }));
    let summaries = state.service.clone();
    workers.push(tokio::spawn(async move {
        loop {
            let service = summaries.clone();
            match tokio::task::spawn_blocking(move || service.rebuild_next_library_entry()).await {
                Ok(Ok(true)) => continue,
                Ok(Ok(false)) => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
                Ok(Err(error)) => {
                    tracing::error!(%error, "library summary rebuild failed; retry deferred");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                Err(error) => {
                    tracing::error!(%error, "library summary worker panicked");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    }));
    let lanes = std::iter::once(collector_app::JobLane::Publication).chain(std::iter::repeat_n(
        collector_app::JobLane::Background,
        (8 + collector_app::PROVIDER_JOB_SLOTS) as usize,
    ));
    for (worker_index, lane) in lanes.enumerate() {
        let service = state.service.clone();
        let worker_instance = worker_instance.clone();
        workers.push(tokio::spawn(async move {
            loop {
                let service = service.clone();
                let instance = worker_instance.clone();
                match tokio::task::spawn_blocking(move || {
                    service.run_next_job_in_lane(&instance, lane)
                })
                .await
                {
                    Ok(Ok(true)) => continue,
                    Ok(Ok(false)) => {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await
                    }
                    Ok(Err(error)) => {
                        tracing::error!(worker_index,%error,"job worker failed");
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                    Err(error) => {
                        tracing::error!(worker_index,%error,"job worker panicked");
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
            }
        }));
    }
    Ok(JobRuntime { workers, stopping })
}

pub trait RateLimitClock: Send + Sync {
    fn monotonic_millis(&self) -> u64;
}

struct SystemRateLimitClock(Instant);

impl RateLimitClock for SystemRateLimitClock {
    fn monotonic_millis(&self) -> u64 {
        self.0.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
    }
}

#[derive(Default)]
struct RateLimitState {
    global: VecDeque<u64>,
    peers: HashMap<String, VecDeque<u64>>,
    accounts: HashMap<String, VecDeque<u64>>,
    enrollment_global: VecDeque<u64>,
    enrollment_polls: VecDeque<u64>,
    enrollment_poll_peers: HashMap<String, VecDeque<u64>>,
    enrollment_peers: HashMap<String, VecDeque<u64>>,
    enrollment_accounts: HashMap<String, VecDeque<u64>>,
}

pub struct RateLimits {
    clock: Arc<dyn RateLimitClock>,
    state: Mutex<RateLimitState>,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self::new(Arc::new(SystemRateLimitClock(Instant::now())))
    }
}

impl RateLimits {
    pub fn new(clock: Arc<dyn RateLimitClock>) -> Self {
        Self {
            clock,
            state: Mutex::new(RateLimitState::default()),
        }
    }

    fn check_authentication(&self, account: &str, peer: &str) -> Result<()> {
        const WINDOW_MILLIS: u64 = 60_000;
        const GLOBAL_LIMIT: usize = 100;
        const PEER_LIMIT: usize = 30;
        const ACCOUNT_LIMIT: usize = 10;
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.global, now, WINDOW_MILLIS);
        purge_buckets(&mut state.peers, now, WINDOW_MILLIS);
        let account_key = Digest::sha256(account.trim().as_bytes()).hex;
        purge_buckets(&mut state.accounts, now, WINDOW_MILLIS);
        if state.global.len() >= GLOBAL_LIMIT
            || state
                .peers
                .get(peer)
                .is_some_and(|values| values.len() >= PEER_LIMIT)
            || state
                .accounts
                .get(&account_key)
                .is_some_and(|values| values.len() >= ACCOUNT_LIMIT)
        {
            return Err(Error::RateLimited(60));
        }
        state.global.push_back(now);
        state
            .peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        state
            .accounts
            .entry(account_key)
            .or_default()
            .push_back(now);
        Ok(())
    }

    fn check_enrollment_poll(&self, peer: &str) -> Result<()> {
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.enrollment_polls, now, 60_000);
        purge_buckets(&mut state.enrollment_poll_peers, now, 60_000);
        if state.enrollment_polls.len() >= 600
            || state
                .enrollment_poll_peers
                .get(peer)
                .is_some_and(|v| v.len() >= 120)
        {
            return Err(Error::RateLimited(60));
        }
        state.enrollment_polls.push_back(now);
        state
            .enrollment_poll_peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        Ok(())
    }
    fn check_enrollment(&self, account: &str, peer: &str) -> Result<()> {
        const WINDOW_MILLIS: u64 = 60_000;
        const GLOBAL_LIMIT: usize = 50;
        const PEER_LIMIT: usize = 15;
        const ACCOUNT_LIMIT: usize = 8;
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.enrollment_global, now, WINDOW_MILLIS);
        purge_buckets(&mut state.enrollment_peers, now, WINDOW_MILLIS);
        let account_key = Digest::sha256(account.trim().as_bytes()).hex;
        purge_buckets(&mut state.enrollment_accounts, now, WINDOW_MILLIS);
        if state.enrollment_global.len() >= GLOBAL_LIMIT
            || state
                .enrollment_peers
                .get(peer)
                .is_some_and(|values| values.len() >= PEER_LIMIT)
            || state
                .enrollment_accounts
                .get(&account_key)
                .is_some_and(|values| values.len() >= ACCOUNT_LIMIT)
        {
            return Err(Error::RateLimited(60));
        }
        state.enrollment_global.push_back(now);
        state
            .enrollment_peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        state
            .enrollment_accounts
            .entry(account_key)
            .or_default()
            .push_back(now);
        Ok(())
    }
}

fn lock_rate<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    mutex
        .lock()
        .map_err(|_| Error::Unavailable("authentication rate limiter unavailable".into()))
}

fn purge(values: &mut VecDeque<u64>, now: u64, window: u64) {
    while values
        .front()
        .is_some_and(|value| now.saturating_sub(*value) >= window)
    {
        values.pop_front();
    }
}

fn purge_buckets(buckets: &mut HashMap<String, VecDeque<u64>>, now: u64, window: u64) {
    buckets.retain(|_, values| {
        purge(values, now, window);
        !values.is_empty()
    });
}

#[derive(Clone)]
pub(crate) struct DirectPeer(String);
pub struct ApiError(pub Error);
impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let Error::RateLimited(seconds) = self.0 {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, seconds.to_string())],
                Json(serde_json::json!({"error":{"code":"rate_limited","message":"Too many requests; try again later."}})),
            )
                .into_response();
        }
        let (status, code, message) = match &self.0 {
            Error::Invalid(m) => (StatusCode::BAD_REQUEST, "invalid_request", m.clone()),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found".into()),
            Error::UnknownAccount => (
                StatusCode::NOT_FOUND,
                "unknown_account",
                "No account has that username".into(),
            ),
            Error::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign in to continue".into(),
            ),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "Access denied".into()),
            Error::RecentAuthenticationRequired => (
                StatusCode::FORBIDDEN,
                "recent_authentication_required",
                "For your safety, sign in again to do this".into(),
            ),
            Error::LastAdministrator => (
                StatusCode::CONFLICT,
                "last_administrator",
                "At least one enabled administrator must remain".into(),
            ),
            Error::LastOwner => (
                StatusCode::CONFLICT,
                "last_owner",
                "Every collection needs an enabled owner".into(),
            ),
            Error::DefaultReassignmentRequired => (
                StatusCode::CONFLICT,
                "default_reassignment_required",
                "Choose another default account before disabling this one".into(),
            ),
            Error::EnrollmentExpired => (
                StatusCode::GONE,
                "expired_enrollment",
                "That enrollment has expired; start a new one".into(),
            ),
            Error::EnrollmentCancelled => (
                StatusCode::GONE,
                "cancelled_enrollment",
                "That enrollment was cancelled".into(),
            ),
            Error::CredentialRevoked => (
                StatusCode::UNAUTHORIZED,
                "revoked_credential",
                "Credential revoked or expired".into(),
            ),
            Error::Conflict => (
                StatusCode::CONFLICT,
                "revision_conflict",
                "This changed since you loaded it; refresh and try again".into(),
            ),
            Error::IdempotencyConflict => (
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "That Idempotency-Key was already used for a different command".into(),
            ),
            Error::CommandInProgress => (
                StatusCode::CONFLICT,
                "command_in_progress",
                "Already in progress".into(),
            ),
            Error::JobCancelled => (
                StatusCode::CONFLICT,
                "job_cancelled",
                "That job was cancelled".into(),
            ),
            Error::CancellationTooLate => (
                StatusCode::CONFLICT,
                "cancellation_too_late",
                "Too late to cancel".into(),
            ),
            Error::RateLimited(_) => unreachable!("handled above"),
            Error::CatalogBusy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "catalog_busy",
                self.0.to_string(),
            ),
            Error::ArchiveCheckOverdue => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                self.0.to_string(),
            ),
            Error::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable", m.clone()),
            Error::Busy(m) => (StatusCode::CONFLICT, "busy", m.clone()),
            Error::Storage(_) => {
                tracing::error!(error=%self.0,"storage operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "storage_error",
                    "Storage error; see the server log".into(),
                )
            }
            Error::PreparedMediaInvalid => (
                StatusCode::CONFLICT,
                "prepared_media_invalid",
                "An extra format file is damaged; the original files are intact. Make the extra format again."
                    .into(),
            ),
        };
        (
            status,
            Json(serde_json::json!({"error":{"code":code,"message":message}})),
        )
            .into_response()
    }
}
type ApiResult<T> = std::result::Result<T, ApiError>;
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> collector_core::Result<T> + Send + 'static,
) -> ApiResult<T> {
    let enqueued = Instant::now();
    tokio::task::spawn_blocking(move || {
        let wait = enqueued.elapsed();
        if wait >= std::time::Duration::from_millis(50) {
            tracing::debug!(wait_ms = wait.as_millis(), "blocking request queue wait");
        }
        f()
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "blocking request worker failed");
        ApiError(Error::Unavailable(
            if error.is_panic() {
                "Internal error; see the server log"
            } else {
                "Request cancelled"
            }
            .into(),
        ))
    })?
    .map_err(Into::into)
}
fn browser_session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| {
            s.split(';')
                .map(str::trim)
                .find_map(|p| p.strip_prefix("collector_session="))
        })
}
async fn authenticated(state: &AppState, headers: &HeaderMap) -> ApiResult<AuthenticatedPrincipal> {
    let service = state.service.clone();
    let headers = headers.clone();
    blocking(move || authenticate_request(&service, &headers)).await
}

fn authenticate_request(
    service: &CollectionService,
    headers: &HeaderMap,
) -> collector_core::Result<AuthenticatedPrincipal> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let cookie = browser_session_cookie(headers);
    let authenticated = if let Some(cookie) = cookie {
        service.authenticate(cookie)?
    } else {
        let bearer = bearer.ok_or(Error::Unauthenticated)?;
        bearer_authentication(service.authenticate_native(bearer), || {
            service.authenticate(bearer)
        })?
    };
    // This is a precondition, never an alternative source of authentication.
    // It binds a browser command to its submitting account across cookie changes.
    if let Some(expected) = headers.get("x-collector-actor") {
        let expected = expected
            .to_str()
            .ok()
            .and_then(|value| value.parse::<UserId>().ok());
        if expected != Some(authenticated.principal.user_id) {
            return Err(Error::Unauthenticated);
        }
    }
    Ok(authenticated)
}
async fn principal(state: &AppState, headers: &HeaderMap) -> ApiResult<Principal> {
    Ok(authenticated(state, headers).await?.principal)
}

// Reject untrusted large uploads before body extractors allocate or parse them.
// Collection-specific authority is still checked by each application command.
async fn authenticated_api(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> ApiResult<Response> {
    principal(&state, request.headers()).await?;
    Ok(next.run(request).await)
}

async fn administrator_api(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> ApiResult<Response> {
    state
        .service
        .require_administrator(&principal(&state, request.headers()).await?)?;
    Ok(next.run(request).await)
}
fn command_context(headers: &HeaderMap) -> ApiResult<CommandContext> {
    let key = headers
        .get("idempotency-key")
        .ok_or_else(|| Error::Invalid("Idempotency-Key is required".into()))?
        .to_str()
        .map_err(|_| Error::Invalid("Idempotency-Key must be valid ASCII".into()))?;
    Ok(CommandContext::new(key)?)
}
pub fn router(state: AppState) -> Router {
    let (client_api, _) = client_api_router().split_for_parts();
    let mut router = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(serde_json::json!({"status":"ok"})) }),
        )
        .route("/", get(index))
        .route("/pair", get(index))
        .route("/pair/", get(index))
        .route("/lists", get(index))
        .route("/lists/", get(index))
        // An entry's page and the Settings page; the app reads the rest of
        // the path (tab, section) itself.
        .route("/entry", get(index))
        .route("/entry/", get(index))
        .route("/entry/{*rest}", get(index))
        .route("/settings", get(index))
        .route("/settings/", get(index))
        .route("/settings/{*rest}", get(index))
        .route("/video", get(index))
        .route("/app.js", get(app_js))
        .route("/playback-sw.js", get(local_playback::worker))
        .route("/app.css", get(app_css))
        .route("/security.js", get(security_js))
        .merge(client_api);
    if state.exposure.allows(state.ingress, Surface::Curation) {
        let (curation_api, _) = curation_api_router().split_for_parts();
        router = router
            .route("/purchase-inbox", get(index))
            .route("/purchase-inbox/", get(index))
            .route("/curation.js", get(curation_js))
            .route("/library-care/metadata", get(index))
            .route("/library-care/metadata/", get(index))
            .route("/review", get(index))
            .route("/review/", get(index))
            .route("/library-metadata.js", get(library_metadata_js))
            .route("/imports", get(index))
            .route("/imports/", get(index))
            .route("/library-care/music-preparation", get(index))
            .route("/library-care/music-preparation/", get(index))
            .route("/activity", get(index))
            .route("/activity/", get(index))
            .route("/library-preparation.js", get(library_preparation_js))
            .route("/library-activity.js", get(library_activity_js))
            .route("/library-imports.js", get(library_imports_js))
            .route("/purchase-inbox.js", get(purchase_inbox_js))
            .route("/collection-access.js", get(collection_access_js))
            .merge(curation_api.route_layer(middleware::from_fn_with_state(
                state.clone(),
                authenticated_api,
            )));
    }
    if administration_reachable(&state) {
        let (administration_api, _) = administration_api_router().split_for_parts();
        router = router
            .route("/administration.js", get(administration_js))
            .merge(
                administration_api.route_layer(middleware::from_fn_with_state(
                    state.clone(),
                    administrator_api,
                )),
            );
    }
    router
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), security))
        .with_state(state)
}

fn client_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(identity))
        .routes(routes!(local_playback::routes))
        .routes(routes!(local_playback::browser_grant))
        .routes(routes!(remote_media::remote_grant))
        .routes(routes!(remote_media::remote_test))
        .routes(routes!(features))
        .routes(routes!(login))
        .routes(routes!(recover))
        .routes(routes!(logout))
        .routes(routes!(passkeys::register_start))
        .routes(routes!(passkeys::register_finish))
        .routes(routes!(passkeys::login_start))
        .routes(routes!(passkeys::login_finish))
        .routes(routes!(me))
        .routes(routes!(profile, update_profile))
        .routes(routes!(metadata_preferences, update_metadata_preferences))
        .routes(routes!(pairing))
        .routes(routes!(revoke))
        .routes(routes!(sessions))
        .routes(routes!(recovery_codes_status, replace_recovery_codes))
        .routes(routes!(dismiss_recovery_prompt))
        .routes(routes!(change_password))
        .routes(routes!(revoke_other_access))
        .routes(routes!(list_passkeys))
        .routes(routes!(revoke_passkey))
        .routes(routes!(start_enrollment))
        .routes(routes!(approve_enrollment))
        .routes(routes!(preview_enrollment))
        .routes(routes!(enrollment_status))
        .routes(routes!(cancel_native_enrollment))
        .routes(routes!(complete_enrollment))
        .routes(routes!(cancel_enrollment))
        .routes(routes!(native_devices))
        .routes(routes!(revoke_native_device))
        .routes(routes!(collection_types))
        .routes(routes!(collection_search))
        .routes(routes!(collection_detail))
        .routes(routes!(collection_lists))
        .routes(routes!(collection_list_view))
        .routes(routes!(browse))
        .routes(routes!(library_entries))
        .routes(routes!(music_search))
        .routes(routes!(client_collections))
        .routes(routes!(client_albums))
        .routes(routes!(library_summary))
        .routes(routes!(client_library_summary))
        .routes(routes!(client_track_summary))
        .routes(routes!(client_album_playback))
        .routes(routes!(client_music_tracks))
        .routes(routes!(item))
        .routes(routes!(evidence))
        .routes(routes!(activity, save_activity))
        .routes(routes!(item_asset))
        .routes(routes!(asset_metadata))
        .routes(routes!(asset_original))
        .routes(routes!(asset_text_preview))
        .routes(routes!(asset_thumbnail))
        .routes(routes!(music_track_availability))
        .routes(routes!(music_album_coverage))
        .routes(routes!(media))
        .routes(routes!(video_captures))
        .routes(routes!(video_capture))
        .routes(routes!(video_capture_file))
        .routes(routes!(video_playback::dvd_catalog))
        .routes(routes!(video_playback::dvd_tracks))
        .routes(routes!(video_playback::dvd_stream))
        .routes(routes!(video_playback::saved_video))
        .routes(routes!(video_playback::dvd_access))
        .routes(routes!(music_flac_export))
        .routes(routes!(music_stream))
}

fn curation_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(create_collection_list))
        .routes(routes!(update_collection_list))
        .routes(routes!(collection_grants))
        .routes(routes!(managed_collections))
        .routes(routes!(rename_collection))
        .routes(routes!(delete_collection))
        .routes(routes!(collection_deletion_preview))
        .routes(routes!(cancel_collection_work))
        .routes(routes!(
            get_collection_grant,
            set_collection_grant,
            remove_collection_grant
        ))
        .routes(routes!(save_item))
        .routes(routes!(update_video_capture))
        .routes(routes!(video_playback::save_dvd_selection))
        .routes(routes!(discover_video_inbox))
        .routes(routes!(remove_item))
        .routes(routes!(restore_item))
        .routes(routes!(purge_item))
        .routes(routes!(purge_item_files))
        .routes(routes!(create_specimen))
        .routes(routes!(update_specimen, delete_specimen))
        .routes(routes!(create_component))
        .routes(routes!(update_component, remove_component))
        .routes(routes!(start_loan))
        .routes(routes!(return_loan))
        .routes(routes!(correct_loan))
        .routes(routes!(dispose_specimen))
        .routes(routes!(undo_disposal))
        .routes(routes!(verify))
        .routes(routes!(start_processing_operation))
        .routes(routes!(processing_plan))
        .routes(routes!(acquire_accuraterip_snapshot))
        .routes(routes!(capture_processing_summaries))
        .routes(routes!(curation_catalog_snapshots))
        .routes(routes!(create_upload))
        .routes(routes!(create_provisional_import))
        .routes(routes!(create_intake, list_intakes))
        .routes(routes!(intake_detail))
        .routes(
            routes!(append_intake, intake_members).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .routes(routes!(repair_intake_destination))
        .routes(routes!(start_intake))
        .routes(routes!(cancel_intake))
        .routes(routes!(plan_ingest))
        .routes(routes!(suggest_album_groups))
        .routes(routes!(start_ingest, list_ingests))
        .routes(routes!(ingest_detail))
        .routes(routes!(cleanup_ingest_inbox))
        .routes(routes!(discard_ingest))
        .routes(routes!(cancel_ingest))
        .routes(routes!(retry_ingest))
        .routes(routes!(correct_ingest_association))
        .routes(routes!(provisional_import))
        .routes(routes!(analyze_provisional_import))
        .routes(routes!(review_provisional_import))
        .routes(routes!(publish_provisional_import))
        .routes(
            routes!(stage_provisional_import_chunk).layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .routes(routes!(mail_profiles))
        .routes(routes!(discover_profile_folders))
        .routes(routes!(mail_connections))
        .routes(routes!(configure_mail).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(purchase_inbox))
        .routes(routes!(review_purchase).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(dismiss_purchase))
        .routes(routes!(restore_purchase))
        .routes(routes!(reopen_purchase))
        .routes(routes!(collection_inboxes))
        .routes(routes!(inbox_packages))
        .routes(routes!(stage_inbox_import))
        .routes(routes!(upload, cancel_upload))
        .routes(routes!(commit_upload))
        .routes(routes!(jobs))
        .routes(routes!(work_history, change_work_history))
        .routes(routes!(work_history_entry))
        .routes(routes!(work_jobs))
        .routes(routes!(job))
        .routes(routes!(cancel_job))
        .routes(routes!(retry_job))
        .routes(routes!(prepare_music_track))
        .routes(routes!(update_digital_purchase).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(music_album_preparation_plan))
        .routes(routes!(prepare_music_album, music_preparation_batches))
        .routes(routes!(music_preparation_batch))
        .routes(routes!(cancel_music_preparation_batch))
        .routes(routes!(retry_music_preparation_batch))
        .routes(routes!(metadata_review, update_metadata_authority))
        .routes(routes!(metadata_summary))
        .routes(routes!(identify_game_entry))
        .routes(routes!(resolve_metadata, metadata_resolutions))
        .routes(routes!(find_digital_albums, digital_album_matches))
        .routes(
            routes!(submit_acoustid_fingerprints)
                .layer(DefaultBodyLimit::max(ACOUSTID_SUBMISSION_BODY_LIMIT)),
        )
        .routes(routes!(metadata_care))
        .routes(routes!(review_counts))
        .routes(routes!(review_reasons))
        .routes(routes!(review_done))
        .routes(routes!(intake_review_summary))
        .routes(routes!(saved_formats))
        .routes(routes!(remove_saved_format))
        .routes(routes!(preparation_care))
        .routes(routes!(preparation_revision))
        .routes(routes!(discover_bulk_intake).layer(DefaultBodyLimit::max(64 * 1024 * 1024)))
        .routes(routes!(intake_discovery_page))
        .routes(routes!(preview_bulk_library))
        .routes(routes!(start_library_preparation))
        .routes(routes!(bulk_library_page))
        .routes(routes!(bulk_library_detail))
        .routes(routes!(bulk_library_members))
        .routes(routes!(start_bulk_library))
        .routes(routes!(cancel_bulk_library))
        .routes(routes!(retry_bulk_library))
        .routes(routes!(
            cd_library_settings,
            update_cd_library_settings,
            check_accuraterip
        ))
        .routes(routes!(accuraterip_checks))
        .routes(routes!(album_group_proposals))
        .routes(routes!(preview_album_group))
        .routes(routes!(confirm_album_group))
        .routes(routes!(album_group_undo, undo_album_group))
        .routes(routes!(acquire_metadata))
        .routes(routes!(complete_metadata_acquisition))
        .routes(routes!(apply_metadata_snapshot))
        .routes(routes!(metadata_artwork_options))
        .routes(routes!(metadata_artwork_preview))
        .routes(routes!(publish_metadata_artwork))
        .routes(routes!(create_asset).layer(DefaultBodyLimit::max(20 * 1024 * 1024)))
        .routes(routes!(update_asset, tombstone_asset))
        .routes(routes!(purge_asset))
        .routes(routes!(hidden_attachments))
        .routes(routes!(hidden_covers))
        .routes(routes!(chunk).layer(DefaultBodyLimit::max(8 * 1024 * 1024)))
        .routes(routes!(cover).layer(DefaultBodyLimit::max(20 * 1024 * 1024)))
}

fn administration_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(mail_setup))
        .routes(routes!(connect_bridge).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(discover_bridge_folders).layer(DefaultBodyLimit::max(8 * 1024)))
        .routes(routes!(repair_bridge).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(settings))
        .routes(routes!(worker_settings, update_worker_settings))
        .routes(routes!(
            audio_connection_settings,
            update_audio_connection_settings
        ))
        .routes(routes!(inboxes))
        .routes(routes!(import_inbox))
        .routes(routes!(create_user))
        .routes(routes!(list_users))
        .routes(routes!(update_user))
        .routes(routes!(reset_user_password))
        .routes(routes!(account_access, change_account_access))
        .routes(routes!(reassign_default_user))
        .routes(routes!(create_collection))
        .routes(routes!(grant))
        .routes(routes!(reindex))
        .routes(routes!(catalog_sources))
        .routes(
            routes!(upload_catalog_snapshot)
                .layer(DefaultBodyLimit::max(collector_app::MAX_DAT_UPLOAD_BYTES)),
        )
        .routes(
            routes!(inspect_catalog_upload)
                .layer(DefaultBodyLimit::max(512 * 1024 * 1024 + 1024 * 1024)),
        )
        .routes(routes!(accept_catalog_upload))
        .routes(routes!(catalog_snapshots, import_catalog_snapshot))
        .routes(routes!(activate_catalog_snapshot))
}

pub fn openapi() -> OpenApi {
    let mut document = client_api_router()
        .merge(curation_api_router())
        .merge(administration_api_router())
        .into_openapi();
    // This enum appears only in a query parameter, so register its component explicitly.
    document
        .components
        .get_or_insert_with(Default::default)
        .schemas
        .insert(
            "PurchaseInboxView".into(),
            <collector_app::PurchaseInboxView as utoipa::PartialSchema>::schema(),
        );
    document.info.title = "Junk Collector API".into();
    document.info.version = "1.0.0".into();
    for (path, item) in &mut document.paths.paths {
        let limit = if path == "/api/v1/mail/connections/{id}"
            || path == "/api/v1/purchase-suggestions/{id}/accept"
        {
            16 * 1024
        } else if path.ends_with("/acoustid-submissions") {
            ACOUSTID_SUBMISSION_BODY_LIMIT
        } else if path.ends_with("/catalog-upload/inspect") {
            512 * 1024 * 1024 + 1024 * 1024
        } else if path.ends_with("/catalog-upload") {
            collector_app::MAX_DAT_UPLOAD_BYTES
        } else if path.ends_with("/cover") || path.ends_with("/assets") {
            20 * 1024 * 1024
        } else if path.ends_with("/files/{index}") {
            8 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        for operation in [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.patch,
        ]
        .into_iter()
        .flatten()
        {
            // OpenAPI 3.1 requires response descriptions. Utoipa 6 omits empty
            // strings, so supply the HTTP reason when an annotation omitted one.
            for (status, response) in &mut operation.responses.responses {
                if let utoipa::openapi::RefOr::T(response) = response
                    && response.description.is_empty()
                {
                    response.description = axum::http::StatusCode::from_bytes(status.as_bytes())
                        .ok()
                        .and_then(|status| status.canonical_reason())
                        .unwrap_or("Response")
                        .to_owned();
                }
            }
            if let Some(utoipa::openapi::RefOr::T(body)) = &mut operation.request_body {
                body.extensions = Some(utoipa::openapi::extensions::Extensions::from_iter([(
                    "x-body-limit-bytes",
                    limit,
                )]));
            }
        }
    }
    document
}
async fn security(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let modifying = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    let path = request.uri().path();
    let enrollment_bootstrap = path == "/api/v1/enrollments/start"
        || (path.starts_with("/api/v1/enrollments/")
            && (path.ends_with("/complete")
                || path.ends_with("/status")
                || path.ends_with("/cancel")));
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let accepted_origin = origin.is_some_and(|candidate| {
        normalized_origin_header(candidate).is_some_and(|candidate| {
            state.allowed_origins.iter().any(|allowed| {
                normalized_configured_origin(allowed).as_deref() == Some(candidate.as_str())
            })
        })
    });
    // Static ESM requests also carry Origin. They must load on an unconfigured
    // address so the UI can explain the rejected login. Router composition still
    // controls which management assets exist; APIs retain exact-Origin checks.
    if origin.is_some() && !accepted_origin && (modifying || path.starts_with("/api/")) {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({"error": {"code": "origin_not_allowed", "message": "This address is not in allowed_origins. Run doctor on the server."}}))).into_response();
    }
    let native_authenticated = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|credential| state.service.authenticate_native(credential).is_ok());
    if modifying && !accepted_origin && !enrollment_bootstrap && !native_authenticated {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({"error": {"code": "origin_not_allowed", "message": "This address is not in allowed_origins. Run doctor on the server."}}))).into_response();
    }
    let mut request = request;
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|peer| peer.0.ip().to_string())
        .unwrap_or_else(|| "unknown-direct-peer".into());
    request.extensions_mut().insert(DirectPeer(peer));
    let mut response = next.run(request).await;
    for (key, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cache-control", "private, no-store"),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(value));
    }
    response
        .headers_mut()
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(concat!(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; ",
            "media-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; ",
            "base-uri 'none'; form-action 'self'"
        )));
    response
}

fn normalized_configured_origin(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

fn normalized_origin_header(value: &str) -> Option<String> {
    let normalized = normalized_configured_origin(value)?;
    (value == normalized).then_some(normalized)
}
async fn index(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let signed_in = browser_session_cookie(&headers)
        .is_some_and(|token| state.service.authenticate(token).is_ok());
    let html = include_str!("../../../web/dist/index.html");
    let html = if signed_in {
        std::borrow::Cow::Owned(html.replacen(
            "<head>",
            "<head><meta name=\"collector-session\" content=\"active\">",
            1,
        ))
    } else {
        std::borrow::Cow::Borrowed(html)
    };
    let mut response = ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
    // Only signed-in browser documents need the alternate playback origins.
    if signed_in {
        let mut connect_origins = state
            .local_playback
            .as_ref()
            .map(|local| local.connect_origins())
            .unwrap_or_default();
        let media_origin = state
            .remote_media
            .as_ref()
            .and_then(|remote| url::Url::parse(&remote.base_url).ok())
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        if !media_origin.is_empty() {
            connect_origins.push(media_origin.clone());
        }
        if !connect_origins.is_empty() {
            let csp = format!(
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
                 media-src 'self' blob: {media_origin}; connect-src 'self' {}; \
                 frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
                connect_origins.join(" ")
            );
            if let Ok(value) = HeaderValue::from_str(&csp) {
                response
                    .headers_mut()
                    .insert(header::CONTENT_SECURITY_POLICY, value);
            }
        }
    }
    response
}
async fn app_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/app.js"),
    )
}
async fn app_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../../web/dist/app.css"),
    )
}
async fn security_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/security.js"),
    )
}
async fn library_preparation_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-preparation.js"),
    )
}
async fn library_activity_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-activity.js"),
    )
}
async fn library_imports_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-imports.js"),
    )
}

async fn library_metadata_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/library-metadata.js"),
    )
}
async fn curation_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/curation.js"),
    )
}
async fn collection_access_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/collection-access.js"),
    )
}
async fn administration_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/administration.js"),
    )
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct IdentityResponse {
    pub server_id: ServerId,
    pub protocol_version: u16,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct FeaturesResponse {
    pub default_username: Option<String>,
    pub multi_user: bool,
    pub curation: bool,
    pub administration: bool,
    pub passkeys: bool,
    pub passkeys_unavailable_reason: Option<passkeys::UnavailableReason>,
}

#[utoipa::path(get, path = "/api/v1/identity", responses((status = 200, body = IdentityResponse)))]
async fn identity(State(state): State<AppState>) -> Json<IdentityResponse> {
    Json(IdentityResponse {
        server_id: state.pairing.server_id,
        protocol_version: 1,
    })
}
#[utoipa::path(get, path = "/api/v1/features", responses((status = 200, body = FeaturesResponse)))]
async fn features(State(state): State<AppState>) -> ApiResult<Json<FeaturesResponse>> {
    Ok(Json(FeaturesResponse {
        default_username: if state.multi_user {
            None
        } else {
            Some(state.service.default_login_username()?)
        },
        multi_user: state.multi_user,
        curation: state.exposure.allows(state.ingress, Surface::Curation),
        administration: administration_reachable(&state),
        passkeys: state.passkeys.get().is_some(),
        passkeys_unavailable_reason: state.passkeys.unavailable_reason(),
    }))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Login {
    username: String,
    password: String,
    #[serde(default)]
    device_name: String,
}
#[utoipa::path(post, path = "/api/v1/auth/login", request_body = Login, responses((status = 200, body = serde_json::Value), (status = 401)))]
async fn login(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> ApiResult<Response> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_authentication(&input.username, peer)?;
    let (token, actor) = blocking(move || {
        state
            .service
            .login(&input.username, &input.password, &input.device_name)
    })
    .await?;
    session_response(token, actor, &headers)
}
fn session_response(
    token: String,
    actor: AuthenticatedPrincipal,
    _headers: &HeaderMap,
) -> ApiResult<Response> {
    let actor = actor.principal;
    let mut response = Json(serde_json::json!({"principal":actor})).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "collector_session={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=2592000"
        ))
        .map_err(|_| Error::Invalid("invalid session".into()))?,
    );
    Ok(response)
}
#[utoipa::path(post, path = "/api/v1/auth/logout", responses((status = 204), (status = 401)))]
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    if let Some(device) = actor.device_id {
        state.service.logout_session(&actor, device)?;
    }
    Ok((
        [(
            header::SET_COOKIE,
            "collector_session=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0",
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response())
}
#[utoipa::path(get, path = "/api/v1/me", responses((status = 200, body = Principal), (status = 401)))]
async fn me(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Principal>> {
    Ok(Json(principal(&state, &headers).await?))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct ProfileChange {
    expected_revision: Revision,
    display_name: String,
}

#[utoipa::path(put, path = "/api/v1/me/profile", params(("Idempotency-Key" = String, Header)), request_body = ProfileChange, responses((status = 200, body = AccountView), (status = 401), (status = 403), (status = 409)))]
async fn update_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ProfileChange>,
) -> ApiResult<Json<AccountView>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_profile(
                &actor,
                input.expected_revision,
                &input.display_name,
                &context,
            )
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct ChangePassword {
    expected_revision: Revision,
    new_password: String,
    confirmation: String,
}
#[utoipa::path(put, path = "/api/v1/security/password", request_body = ChangePassword, responses((status = 200, body = Revision), (status = 401), (status = 403), (status = 409)))]
async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ChangePassword>,
) -> ApiResult<Json<Revision>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.change_password(
                &actor,
                input.expected_revision,
                &input.new_password,
                &input.confirmation,
                &context,
            )
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/security/revoke-other-access", responses((status = 204), (status = 401), (status = 403)))]
async fn revoke_other_access(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || state.service.revoke_other_access(&actor, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/me/profile", responses((status = 200, body = AccountView), (status = 401)))]
async fn profile(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<AccountView>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(state.service.profile(&actor)?))
}
#[utoipa::path(get, path = "/api/v1/me/metadata-preferences", responses((status = 200, body = MetadataPreferences), (status = 401)))]
async fn metadata_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<MetadataPreferences>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.metadata_preferences(&actor)).await?,
    ))
}
#[utoipa::path(put, path = "/api/v1/me/metadata-preferences", params(("Idempotency-Key" = String, Header)), request_body = UpdateMetadataPreferences, responses((status = 200, body = MetadataPreferences), (status = 401), (status = 409)))]
async fn update_metadata_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<UpdateMetadataPreferences>,
) -> ApiResult<Json<MetadataPreferences>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_metadata_preferences(&actor, command, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct RecoverAccount {
    username: String,
    code: String,
    new_password: String,
    #[serde(default)]
    device_name: String,
}

#[utoipa::path(post, path = "/api/v1/auth/recovery", request_body = RecoverAccount, responses((status = 200, body = serde_json::Value), (status = 401), (status = 429)))]
async fn recover(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<RecoverAccount>,
) -> ApiResult<Response> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_authentication(&input.username, peer)?;
    let (token, actor) = blocking(move || {
        state.service.recover_account(
            &input.username,
            &input.code,
            &input.new_password,
            &input.device_name,
        )
    })
    .await?;
    session_response(token, actor, &headers)
}
#[utoipa::path(get, path = "/api/v1/pairing", responses((status = 200, body = Pairing), (status = 401)))]
async fn pairing(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Pairing>> {
    principal(&state, &headers).await?;
    Ok(Json(state.pairing))
}
#[utoipa::path(delete, path = "/api/v1/devices/{id}", params(("id" = DeviceId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 409)))]
async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<DeviceId>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    state.service.revoke_session(&actor, id, &context)?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize, utoipa::IntoParams)]
struct SecurityPageQuery {
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/security/sessions", params(SecurityPageQuery), responses((status = 200, body = Page<SessionView>), (status = 401)))]
async fn sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<SessionView>>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(state.service.sessions_page(
        &actor,
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
    )?))
}

#[utoipa::path(post, path = "/api/v1/security/recovery-codes", responses((status = 200, body = Vec<String>), (status = 401), (status = 403)))]
async fn replace_recovery_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<String>>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.replace_recovery_codes(&actor)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/security/recovery-codes", responses((status = 200, body = RecoveryCodesStatus), (status = 401)))]
async fn recovery_codes_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<RecoveryCodesStatus>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.recovery_codes_status(&actor)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/security/recovery-prompt/dismiss", responses((status = 204), (status = 401)))]
async fn dismiss_recovery_prompt(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    blocking(move || state.service.dismiss_recovery_prompt(&actor)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/security/passkeys", params(SecurityPageQuery), responses((status = 200, body = Page<PasskeyView>), (status = 401)))]
async fn list_passkeys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<PasskeyView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(state.service.passkeys_page(
        &actor,
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
    )?))
}

#[derive(Deserialize, utoipa::IntoParams)]
struct ExpectedRevision {
    expected_revision: Revision,
}

#[utoipa::path(delete, path = "/api/v1/security/passkeys/{id}", params(("id" = PasskeyId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
async fn revoke_passkey(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<PasskeyId>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    state
        .service
        .revoke_passkey(&actor, id, query.expected_revision, &context)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/v1/enrollments/start", request_body = StartEnrollment, responses((status = 200, body = EnrollmentStart), (status = 401), (status = 429)))]
async fn start_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Json(input): Json<StartEnrollment>,
) -> ApiResult<Json<EnrollmentStart>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment("unbound", peer)?;
    Ok(Json(
        blocking(move || state.service.start_enrollment(&input.device_name, "/pair")).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/preview", request_body = ApproveEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 400)))]
async fn preview_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<ApproveEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let actor = authenticated(&state, &headers).await?;
    let peer = peer
        .as_ref()
        .map(|p| p.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_enrollment(&actor.principal.user_id.to_string(), peer)?;
    Ok(Json(
        blocking(move || state.service.preview_enrollment(&actor, &input.user_code)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/approve", request_body = ApproveEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 403), (status = 410)))]
async fn approve_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<ApproveEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let actor = authenticated(&state, &headers).await?;
    let peer = peer
        .as_ref()
        .map(|p| p.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_enrollment(&actor.principal.user_id.to_string(), peer)?;
    Ok(Json(
        blocking(move || state.service.approve_enrollment(&actor, &input.user_code)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/{id}/complete", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentCompletion<Pairing>), (status = 401), (status = 410), (status = 429)))]
async fn complete_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentCompletion<Pairing>>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment(&id.to_string(), peer)?;
    let issue = blocking({
        let state = state.clone();
        move || {
            state
                .service
                .complete_enrollment(id, &input.completion_secret)
        }
    })
    .await?;
    Ok(Json(EnrollmentCompletion {
        issue,
        pairing: state.pairing,
    }))
}

#[utoipa::path(post, path = "/api/v1/enrollments/{id}/status", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 429)))]
async fn enrollment_status(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment_poll(peer)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .enrollment_status(id, &input.completion_secret, false)
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/enrollments/{id}/cancel", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 429)))]
async fn cancel_native_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment_poll(peer)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .enrollment_status(id, &input.completion_secret, true)
        })
        .await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/enrollments/{id}", params(("id" = EnrollmentId, Path)), responses((status = 204), (status = 401), (status = 410)))]
async fn cancel_enrollment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<EnrollmentId>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    blocking(move || state.service.cancel_enrollment(&actor, id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/security/native-devices", params(SecurityPageQuery), responses((status = 200, body = Page<NativeDeviceView>), (status = 401)))]
async fn native_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<NativeDeviceView>>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(state.service.native_devices_page(
        &actor,
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
    )?))
}

#[utoipa::path(delete, path = "/api/v1/security/native-devices/{id}", params(("id" = NativeCredentialId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
async fn revoke_native_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<NativeCredentialId>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    state
        .service
        .revoke_native_device(&actor, id, query.expected_revision, &context)?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(get, path = "/api/v1/collection-types", responses((status = 200, body = Vec<ModuleDescriptor>), (status = 401)))]
async fn collection_types(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<ModuleDescriptor>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(state.service.collection_type_descriptors(&actor)))
}
#[derive(Deserialize, utoipa::IntoParams)]
struct CollectionSearchQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
    min_role: Option<u8>,
    module: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/collection-search", params(CollectionSearchQuery), responses((status = 200, body = Page<PresentedCollection>), (status = 400), (status = 401)))]
async fn collection_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CollectionSearchQuery>,
) -> ApiResult<Json<Page<PresentedCollection>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state.service.collections_page(
                &actor,
                query.search.as_deref().unwrap_or(""),
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
                query.min_role,
                query.module.as_deref(),
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}", params(("id" = CollectionId, Path)), responses((status = 200, body = PresentedCollection), (status = 401), (status = 403), (status = 404)))]
async fn collection_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<PresentedCollection>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.presented_collection(&actor, id)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/client/collections",responses((status=200,body=Vec<collector_api_types::ClientCollection>)))]
async fn client_collections(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<collector_api_types::ClientCollection>>> {
    let actor = principal(&state, &headers).await?;
    let curation = state.exposure.allows(state.ingress, Surface::Curation);
    let mut values = blocking(move || state.service.listening_collections(&actor)).await?;
    for collection in &mut values {
        collection.can_edit_playlists &= curation;
    }
    Ok(Json(values))
}
#[utoipa::path(get,path="/api/v1/client/albums",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("revision"=Option<String>,Query),("max_bytes"=Option<u32>,Query)),responses((status=200,body=collector_api_types::ClientAlbumPage)))]
async fn client_albums(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::ClientAlbumPage>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.listening_albums(&actor, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-tracks",params(("item"=ItemId,Path),("revision"=Option<String>,Query),("cursor"=Option<u32>,Query),("max_bytes"=Option<u32>,Query)),responses((status=200,body=collector_api_types::TrackPage),(status=403),(status=409)))]
async fn client_music_tracks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Query(query): Query<collector_api_types::TrackPageQuery>,
) -> ApiResult<Json<collector_api_types::TrackPage>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.library_tracks(&actor, item, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-tracks/summary",params(("item"=ItemId,Path)),responses((status=200,body=collector_api_types::TrackSummary),(status=403)))]
async fn client_track_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
) -> ApiResult<Json<collector_api_types::TrackSummary>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.library_track_summary(&actor, item)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/library/summary",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("filter"=inline(Option<BrowseFilter>),Query)),responses((status=200,body=collector_api_types::CatalogSummary),(status=403),(status=409)))]
async fn library_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::CatalogSummary>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.library_summary(&actor, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/client/library",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query)),responses((status=200,body=collector_api_types::CatalogSummary),(status=403),(status=409)))]
async fn client_library_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(mut query): Query<BrowseQuery>,
) -> ApiResult<Json<collector_api_types::CatalogSummary>> {
    let actor = principal(&state, &headers).await?;
    query.listening_only = true;
    Ok(Json(
        blocking(move || state.service.library_summary(&actor, query)).await?,
    ))
}
#[derive(Deserialize)]
struct AlbumPlaybackQuery {
    source: Option<RepresentationId>,
}
#[utoipa::path(get,path="/api/v1/items/{item}/client-playback",params(("item"=ItemId,Path),("source"=Option<RepresentationId>,Query)),responses((status=200,body=collector_api_types::AlbumPlaybackSnapshot),(status=403)))]
async fn client_album_playback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Query(query): Query<AlbumPlaybackQuery>,
) -> ApiResult<Json<collector_api_types::AlbumPlaybackSnapshot>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .album_playback_snapshot(&actor, item, query.source)
        })
        .await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/music-search", params(("collection" = CollectionId, Path), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status=200,body=Page<MusicSearchHit>),(status=403)))]
async fn music_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Query(query): Query<MusicSearchQuery>,
) -> ApiResult<Json<Page<MusicSearchHit>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.music_search(&actor, collection, query)).await?,
    ))
}
#[derive(Deserialize)]
struct LibraryRefreshQuery {
    row_ids: Option<String>,
    membership_revision: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/library", params(("sort" = inline(Option<BrowseSort>), Query), ("filter" = inline(Option<BrowseFilter>), Query), ("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query), ("revision"=Option<String>,Query), ("max_bytes"=Option<u32>,Query), ("row_ids" = Option<String>, Query, description="Comma-separated IDs for refreshing up to 50 visible rows"), ("membership_revision" = Option<String>, Query, description="Required when refreshing visible rows")), responses((status = 200, body = collector_app::LibraryPage), (status = 401), (status = 409)))]
async fn library_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
    Query(refresh): Query<LibraryRefreshQuery>,
) -> ApiResult<Json<collector_app::LibraryPage>> {
    let actor = principal(&state, &headers).await?;
    // Only a listener that serves curation (Review, the entry's fixes) says
    // what needs a curator; the browsing listener shows plain rows.
    let curation = state.exposure.allows(state.ingress, Surface::Curation);
    Ok(Json(
        blocking(
            move || match (refresh.row_ids, refresh.membership_revision) {
                (None, None) => state
                    .service
                    .library_entries_for_listener(&actor, query, curation),
                (Some(ids), Some(revision)) if ids.len() <= 50 * 37 => {
                    let ids = ids
                        .split(',')
                        .map(|id| {
                            id.parse()
                                .map_err(|_| Error::Invalid("invalid Library row ID".into()))
                        })
                        .collect::<collector_core::Result<Vec<ItemId>>>()?;
                    state
                        .service
                        .refresh_library_rows(&actor, query, ids, &revision, curation)
                }
                _ => Err(Error::Invalid(
                    "row IDs and membership revision are required together".into(),
                )),
            },
        )
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items", params(("sort" = inline(Option<BrowseSort>), Query), ("filter" = inline(Option<BrowseFilter>), Query), ("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<PresentedItem>), (status = 401)))]
async fn browse(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<Page<PresentedItem>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.browse_presented(&actor, query)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/items/{id}", params(("id" = ItemId, Path)), responses((status = 200, body = PresentedItem), (status = 403), (status = 404)))]
async fn item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.item_presented(&actor, id)).await?,
    ))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct JobAccepted {
    job_id: JobId,
}

#[utoipa::path(get,path="/api/v1/items/{id}/album-group-proposals",params(("id"=ItemId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<PresentedItem>),(status=403)))]
async fn album_group_proposals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<PresentedItem>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid grouping cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .album_group_proposals(&actor, id, after, query.limit.unwrap_or(25))
        })
        .await?,
    ))
}

#[utoipa::path(post, path="/api/v1/album-groups/preview", request_body=collector_app::PreviewAlbumGroup, responses((status=200,body=collector_app::AlbumGroupPreview),(status=403),(status=409)))]
async fn preview_album_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::PreviewAlbumGroup>,
) -> ApiResult<Json<collector_app::AlbumGroupPreview>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.preview_album_group(&actor, command)).await?,
    ))
}
#[utoipa::path(post, path="/api/v1/album-groups", params(("Idempotency-Key"=String,Header)),request_body=collector_app::ConfirmAlbumGroup, responses((status=200,body=collector_app::AlbumGroupResult),(status=403),(status=409)))]
async fn confirm_album_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::ConfirmAlbumGroup>,
) -> ApiResult<Json<collector_app::AlbumGroupResult>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.confirm_album_group(&actor, command, &context)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/album-groups/{id}/undo",params(("id"=TransactionId,Path)),responses((status=200,body=collector_app::AlbumGroupUndo),(status=403)))]
async fn album_group_undo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<TransactionId>,
) -> ApiResult<Json<collector_app::AlbumGroupUndo>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.album_group_undo(&actor, id)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/album-groups/{id}/undo",params(("id"=TransactionId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::AlbumGroupResult),(status=403),(status=409)))]
async fn undo_album_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<TransactionId>,
) -> ApiResult<Json<collector_app::AlbumGroupResult>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.undo_album_group(&actor, id, &context)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/saved-formats", params(("collection_id" = Option<CollectionId>, Query), ("item_id" = Option<ItemId>, Query), ("search" = Option<String>, Query), ("format" = Option<String>, Query, description = "flac or opus:<kbps>"), ("requested_by" = Option<String>, Query, description = "track, album, batch or import_setting"), ("partial_only" = Option<bool>, Query), ("several_opus" = Option<bool>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = collector_app::SavedFormatsPage), (status = 401), (status = 403)))]
async fn saved_formats(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<collector_app::SavedFormatsQuery>,
) -> ApiResult<Json<collector_app::SavedFormatsPage>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.saved_formats(&actor, query)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/saved-formats/remove", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::RemoveSavedFormat, responses((status = 200, body = collector_app::SavedFormatRemoval), (status = 403), (status = 409), (status = 422)))]
async fn remove_saved_format(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::RemoveSavedFormat>,
) -> ApiResult<Json<collector_app::SavedFormatRemoval>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .remove_saved_format(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/review/counts", params(collector_app::ReviewCountsQuery), responses((status = 200, body = collector_app::ReviewCounts), (status = 401), (status = 403), (status = 422)))]
async fn review_counts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<collector_app::ReviewCountsQuery>,
) -> ApiResult<Json<collector_app::ReviewCounts>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.review_counts(&actor, query)).await?,
    ))
}

#[derive(Deserialize)]
struct ReviewReasonsQuery {
    collection_id: Option<CollectionId>,
}

/// The reasons a Review filter may offer, grouped by collection type: one
/// collection's own type, or every type the person curates.
#[utoipa::path(get, path = "/api/v1/review/reasons", params(("collection_id" = Option<CollectionId>, Query)), responses((status = 200, body = Vec<collector_app::ReviewReasonGroup>), (status = 401), (status = 403)))]
async fn review_reasons(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ReviewReasonsQuery>,
) -> ApiResult<Json<Vec<collector_app::ReviewReasonGroup>>> {
    let actor = principal(&state, &headers).await?;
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
async fn review_done(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<collector_app::ReviewDoneQuery>,
) -> ApiResult<Json<Page<collector_app::ReviewDoneEntry>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.review_done(&actor, query)).await?,
    ))
}

/// What became of one batch import: added, needs you and still working.
#[utoipa::path(get, path = "/api/v1/intakes/{id}/review-summary", params(("id" = JobId, Path)), responses((status = 200, body = collector_app::IntakeReviewSummary), (status = 401), (status = 403), (status = 404)))]
async fn intake_review_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeReviewSummary>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.intake_review_summary(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/library-care/metadata", params(("collection_id" = Option<CollectionId>, Query), ("search" = Option<String>, Query), ("reason" = Option<collector_app::MetadataReviewReason>, Query), ("level" = Option<String>, Query, description = "polish or setup"), ("needs_attention" = Option<bool>, Query), ("setup_system" = Option<String>, Query, description = "a review counts setup_systems key"), ("intake_id" = Option<JobId>, Query, description = "only entries one batch import went into"), ("include_polish" = Option<bool>, Query, description = "with needs_attention, also entries with only nice-to-haves"), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<collector_app::MetadataCareEntry>), (status = 401), (status = 403)))]
async fn metadata_care(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MetadataCareQuery>,
) -> ApiResult<Json<Page<collector_app::MetadataCareEntry>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.metadata_care(&actor, query)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/items/{id}/digital-album-matches",params(("id"=ItemId,Path),("known_result"=Option<String>,Query)),responses((status=200,body=collector_app::DigitalMatchingStatus),(status=403)))]
async fn digital_album_matches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<collector_app::DigitalMatchingStatus>> {
    let actor = principal(&state, &headers).await?;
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
async fn find_digital_albums(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::FindDigitalAlbums>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .find_digital_albums(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

const ACOUSTID_SUBMISSION_BODY_LIMIT: usize = 48 * 1024;

#[utoipa::path(post,path="/api/v1/items/{id}/acoustid-submissions",params(("id"=ItemId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::SubmitAcoustIdFingerprints,responses((status=200,body=collector_app::AcoustIdSubmissionOutcome),(status=400),(status=403),(status=409),(status=413),(status=429)))]
async fn submit_acoustid_fingerprints(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::SubmitAcoustIdFingerprints>,
) -> ApiResult<Json<collector_app::AcoustIdSubmissionOutcome>> {
    let actor = principal(&state, &headers).await?;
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
async fn metadata_resolutions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<MetadataResolutionView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.metadata_resolutions(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/metadata/resolutions", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ResolveMetadataCommand, responses((status = 202, body = JobAccepted), (status = 401), (status = 403), (status = 409)))]
async fn resolve_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<ResolveMetadataCommand>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let actor = principal(&state, &headers).await?;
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
async fn metadata_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<collector_app::MetadataReadRevision>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.metadata_read_revision(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata", params(("id" = ItemId, Path)), responses((status = 200, body = MetadataReviewView), (status = 403), (status = 404)))]
async fn metadata_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<MetadataReviewView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.metadata_review(&actor, id)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{id}/metadata", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = UpdateMetadataAuthorityCommand, responses((status = 200, body = MetadataReviewView), (status = 403), (status = 404), (status = 409), (status = 422)))]
async fn update_metadata_authority(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<UpdateMetadataAuthorityCommand>,
) -> ApiResult<Json<MetadataReviewView>> {
    let actor = principal(&state, &headers).await?;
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
async fn acquire_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<AcquireMetadataCommand>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let actor = principal(&state, &headers).await?;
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
async fn complete_metadata_acquisition(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::CompleteMetadataAcquisitionCommand>,
) -> ApiResult<Json<collector_app::CompletedMetadataAcquisition>> {
    let actor = principal(&state, &headers).await?;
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
async fn apply_metadata_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<ApplyMetadataSnapshotCommand>,
) -> ApiResult<Json<MetadataReviewView>> {
    let actor = principal(&state, &headers).await?;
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
struct MetadataArtworkQuery {
    snapshot_id: SnapshotId,
}

#[utoipa::path(get, path = "/api/v1/items/{id}/metadata/artwork", params(("id" = ItemId, Path), ("snapshot_id" = SnapshotId, Query)), responses((status = 200, body = Vec<MetadataArtworkOption>), (status = 403), (status = 404), (status = 422)))]
async fn metadata_artwork_options(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Query(query): Query<MetadataArtworkQuery>,
) -> ApiResult<Json<Vec<MetadataArtworkOption>>> {
    let actor = principal(&state, &headers).await?;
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
async fn metadata_artwork_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, snapshot_id, image_id)): Path<(ItemId, SnapshotId, String)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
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
async fn publish_metadata_artwork(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<PublishProviderArtworkCommand>,
) -> ApiResult<Json<PresentedAsset>> {
    let actor = principal(&state, &headers).await?;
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
struct SaveItemCommandEnvelope {
    command: SaveItemCommand,
    expected_revision: Revision,
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct SaveItemEditCommandEnvelope {
    edit: SaveItemEditCommand,
    expected_revision: Revision,
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct Wave1SaveItemEnvelope {
    item: Item,
    expected_revision: Revision,
}
#[derive(utoipa::ToSchema)]
#[serde(untagged)]
enum SaveItemEnvelope {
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
async fn save_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<SaveItemEnvelope>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
struct ItemLifecycleCommand {
    expected_revision: Revision,
}

#[utoipa::path(post, path = "/api/v1/items/{id}/remove", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ItemLifecycleCommand, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409)))]
async fn remove_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn purge_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<collector_app::ItemPurgeResult>> {
    let actor = principal(&state, &headers).await?;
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
async fn purge_item_files(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<collector_app::PurgeItemFiles>,
) -> ApiResult<Json<collector_app::ItemPurgeResult>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.purge_item_files(&actor, id, input)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{id}/restore", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = ItemLifecycleCommand, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409)))]
async fn restore_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<ItemLifecycleCommand>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
struct SpecimenChange {
    expected_revision: Revision,
    details: SpecimenDetails,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct ComponentChange {
    expected_revision: Revision,
    details: ComponentDetails,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct StartLoan {
    expected_revision: Revision,
    command: StartLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct ReturnLoan {
    expected_revision: Revision,
    command: ReturnLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct CorrectLoan {
    expected_revision: Revision,
    command: CorrectLoanCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct DisposeSpecimen {
    expected_revision: Revision,
    command: DisposeSpecimenCommand,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct UndoDisposal {
    expected_revision: Revision,
    #[serde(default)]
    command: UndoDisposalCommand,
}

#[utoipa::path(post, path = "/api/v1/items/{id}/specimens", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = SpecimenChange, responses((status = 200, body = PresentedItem), (status = 403), (status = 404), (status = 409), (status = 422)))]
async fn create_specimen(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(input): Json<SpecimenChange>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn update_specimen(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<SpecimenChange>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn delete_specimen(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn create_component(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<ComponentChange>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn update_component(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id, component_id)): Path<(ItemId, SpecimenId, ComponentId)>,
    Json(input): Json<ComponentChange>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn remove_component(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id, component_id)): Path<(ItemId, SpecimenId, ComponentId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn start_loan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<StartLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn return_loan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id, loan_id)): Path<(ItemId, SpecimenId, LoanId)>,
    Json(input): Json<ReturnLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn correct_loan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id, loan_id)): Path<(ItemId, SpecimenId, LoanId)>,
    Json(input): Json<CorrectLoan>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn dispose_specimen(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<DisposeSpecimen>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn undo_disposal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, specimen_id)): Path<(ItemId, SpecimenId)>,
    Json(input): Json<UndoDisposal>,
) -> ApiResult<Json<PresentedItem>> {
    let actor = principal(&state, &headers).await?;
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
async fn evidence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<PresentedEvidence>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.evidence(&actor, id)).await?,
    ))
}
#[utoipa::path(get, path = "/api/v1/items/{id}/activity", params(("id" = ItemId, Path)), responses((status = 200, body = serde_json::Value), (status = 403)))]
async fn activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<serde_json::Value>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.activity(&actor, id)).await?,
    ))
}
#[utoipa::path(put, path = "/api/v1/items/{id}/activity", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), request_body = serde_json::Value, responses((status = 204), (status = 403), (status = 409)))]
async fn save_activity(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(value): Json<serde_json::Value>,
) -> ApiResult<StatusCode> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || state.service.save_activity(&actor, id, value, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize, utoipa::ToSchema)]
struct AssetQuery {
    #[serde(default)]
    thumbnail: bool,
}
#[utoipa::path(get, path = "/api/v1/items/{id}/assets/{asset}", params(("id" = ItemId, Path), ("asset" = AssetId, Path), ("thumbnail" = Option<bool>, Query)), responses((status = 200, content_type = "application/octet-stream"), (status = 403), (status = 404)))]
async fn item_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, asset)): Path<(ItemId, AssetId)>,
    Query(query): Query<AssetQuery>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let resource =
        blocking(move || state.service.asset(&actor, id, asset, query.thumbnail)).await?;
    file_response(resource, headers).await
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), responses((status = 200, body = PresentedAsset), (status = 403), (status = 404)))]
async fn asset_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Json<PresentedAsset>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.asset_presented(&actor, collection, asset)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}/original", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 403), (status = 404), (status = 416)))]
async fn asset_original(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let resource = blocking(move || {
        state
            .service
            .asset_resource(&actor, collection, asset, false, None)
    })
    .await?;
    file_response(resource, headers).await
}

#[utoipa::path(get,path="/api/v1/collections/{collection}/assets/{asset}/text-preview",params(("collection"=CollectionId,Path),("asset"=AssetId,Path)),responses((status=200,body=collector_app::DocumentTextPreview),(status=400),(status=403),(status=404)))]
async fn asset_text_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
) -> ApiResult<Json<collector_app::DocumentTextPreview>> {
    let actor = principal(&state, &headers).await?;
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
struct ThumbnailQuery {
    revision: Option<Revision>,
}
#[utoipa::path(get, path = "/api/v1/collections/{collection}/assets/{asset}/thumbnail", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path), ("revision" = Option<Revision>, Query)), responses((status = 200, content_type = "image/png"), (status = 206, content_type = "image/png"), (status = 304), (status = 403), (status = 404), (status = 409), (status = 416)))]
async fn asset_thumbnail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Query(query): Query<ThumbnailQuery>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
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
enum AssetSubjectKind {
    Work,
    Edition,
    Item,
    Specimen,
    Component,
    Capture,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct CreateAssetQuery {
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
async fn create_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Query(query): Query<CreateAssetQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<PresentedAsset>> {
    let actor = principal(&state, &headers).await?;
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
struct UpdateAssetEnvelope {
    expected_revision: Revision,
    command: UpdateAssetCommand,
}

#[utoipa::path(put, path = "/api/v1/collections/{collection}/assets/{asset}/metadata", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path), ("Idempotency-Key" = String, Header)), request_body = UpdateAssetEnvelope, responses((status = 200, body = PresentedAsset), (status = 403), (status = 404), (status = 409), (status = 422)))]
async fn update_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Json(input): Json<UpdateAssetEnvelope>,
) -> ApiResult<Json<PresentedAsset>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let current = state.service.asset_presented(&actor, collection, asset)?;
    if current.visibility.is_none() {
        return Err(Error::Forbidden.into());
    }
    Ok(Json(
        blocking(move || {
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
async fn tombstone_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<Json<PresentedAsset>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let current = state.service.asset_presented(&actor, collection, asset)?;
    if current.visibility.is_none() {
        return Err(Error::Forbidden.into());
    }
    Ok(Json(
        blocking(move || {
            state
                .service
                .tombstone_asset(&actor, asset, query.expected_revision, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct AssetPurgeCommand {
    /// The attachment's version the person saw.
    expected_revision: Revision,
}

/// Delete one attachment for good, with its stored files. Answers what was
/// freed; asking again after it is done gives the same answer.
#[utoipa::path(post, path = "/api/v1/collections/{collection}/assets/{asset}/purge", params(("collection" = CollectionId, Path), ("asset" = AssetId, Path)), request_body = AssetPurgeCommand, responses((status = 200, body = collector_app::AssetPurgeResult), (status = 403), (status = 404), (status = 409), (status = 422)))]
async fn purge_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, asset)): Path<(CollectionId, AssetId)>,
    Json(input): Json<AssetPurgeCommand>,
) -> ApiResult<Json<collector_app::AssetPurgeResult>> {
    let actor = principal(&state, &headers).await?;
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
async fn hidden_attachments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::HiddenAttachment>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.hidden_attachments(&actor, id)).await?,
    ))
}

/// An entry's covers hidden with the older archive action, still taking
/// space. Curators only.
#[utoipa::path(get, path = "/api/v1/items/{id}/hidden-covers", params(("id" = ItemId, Path)), responses((status = 200, body = Vec<collector_app::HiddenAttachment>), (status = 403), (status = 404)))]
async fn hidden_covers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::HiddenAttachment>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.hidden_covers(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/representations/{representation}/{index}", params(("id" = ItemId, Path), ("representation" = RepresentationId, Path), ("index" = usize, Path)), responses((status = 200, content_type = "application/octet-stream"), (status = 206, content_type = "application/octet-stream"), (status = 403), (status = 404), (status = 416)))]
async fn media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, representation, index)): Path<(ItemId, RepresentationId, usize)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    media_connection_allowed(&state, "Remote playback is disabled")?;
    let resource = blocking(move || {
        state
            .service
            .representation(&actor, id, representation, index)
    })
    .await?;
    file_response(resource, headers).await
}

struct LeasedExportReader {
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
struct CancelOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
#[utoipa::path(get,path="/api/v1/items/{id}/music-exports/{source}/{track}",params(("id"=ItemId,Path),("source"=RepresentationId,Path),("track"=u16,Path)),responses((status=200,content_type="audio/flac"),(status=403),(status=404),(status=409),(status=503)))]
async fn music_flac_export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((item, source, position)): Path<(ItemId, RepresentationId, u16)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    media_connection_allowed(&state, "Download requires a local connection")?;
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
async fn music_track_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<MusicTrackAvailability>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.music_track_availability(&actor, id)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/items/{id}/music-disc-coverage", params(("id" = ItemId, Path)), responses((status = 200, body = MusicAlbumCoverage), (status = 403), (status = 404)))]
async fn music_album_coverage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<MusicAlbumCoverage>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.music_album_coverage(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/items/{item}/captures/{capture}/music-tracks/{track}/prepare", params(("item" = ItemId, Path), ("capture" = CaptureId, Path), ("track" = u16, Path), ("Idempotency-Key" = String, Header)), request_body = PrepareMusicTrack, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409), (status = 503)))]
async fn prepare_music_track(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((item, capture, track)): Path<(ItemId, CaptureId, u16)>,
    Json(command): Json<PrepareMusicTrack>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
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
async fn music_album_preparation_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Query(profile): Query<PreparationProfileQuery>,
) -> ApiResult<Json<MusicAlbumPreparationPlan>> {
    let actor = principal(&state, &headers).await?;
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
async fn prepare_music_album(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
    Json(command): Json<PrepareMusicAlbum>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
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
async fn music_preparation_batches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item): Path<ItemId>,
) -> ApiResult<Json<Vec<MusicPreparationBatchView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.music_preparation_batches(&actor, item)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/music-preparation-batches/{batch}", params(("batch" = JobId, Path)), responses((status = 200, body = MusicPreparationBatchView), (status = 403), (status = 404)))]
async fn music_preparation_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.music_preparation_batch(&actor, batch)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/music-preparation-batches/{batch}/cancel", params(("batch" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = MusicPreparationBatchView), (status = 403), (status = 404), (status = 409)))]
async fn cancel_music_preparation_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    let actor = principal(&state, &headers).await?;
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
async fn retry_music_preparation_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(batch): Path<JobId>,
) -> ApiResult<Json<MusicPreparationBatchView>> {
    let actor = principal(&state, &headers).await?;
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
enum DatBodyError {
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
async fn dat_body(body: Body, maximum: usize) -> std::result::Result<Vec<u8>, DatBodyError> {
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

fn bearer_authentication(
    native: collector_core::Result<AuthenticatedPrincipal>,
    browser: impl FnOnce() -> collector_core::Result<AuthenticatedPrincipal>,
) -> collector_core::Result<AuthenticatedPrincipal> {
    match native {
        Ok(principal) => Ok(principal),
        Err(Error::Unauthenticated | Error::CredentialRevoked) => browser(),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod entry_retry_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_deletion_left_unfinished_is_tried_soon_then_less_often() {
        let (one, two) = (collector_core::ItemId::new(), collector_core::ItemId::new());
        let start = Instant::now();
        let mut retries = EntryRetries::default();
        // Newly seen: tried at once.
        assert_eq!(retries.due(&[one], start), vec![one]);
        retries.failed(one, start);
        assert!(retries.due(&[one], start).is_empty());
        assert_eq!(retries.due(&[one], start + CLEANUP_INTERVAL), vec![one]);
        // Each failure doubles the wait, up to the longest.
        let mut now = start;
        for _ in 0..20 {
            retries.failed(one, now);
            now += ENTRY_RETRY_MAX;
        }
        retries.failed(one, now);
        assert!(
            retries
                .due(&[one], now + ENTRY_RETRY_MAX - Duration::from_secs(1))
                .is_empty()
        );
        // Another deletion left meanwhile doesn't wait for it.
        assert_eq!(retries.due(&[one, two], now), vec![two]);
        // Once settled, or gone from the saved list, it is forgotten.
        retries.settled(two);
        assert_eq!(retries.due(&[two], now), vec![two]);
        assert!(retries.due(&[], now).is_empty());
        assert_eq!(retries.due(&[one], now), vec![one]);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestRateClock(AtomicU64);

    impl RateLimitClock for TestRateClock {
        fn monotonic_millis(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn authentication_buckets_have_deterministic_window_boundaries() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for _ in 0..10 {
            limits.check_authentication("owner", "192.0.2.1").unwrap();
        }
        assert!(matches!(
            limits.check_authentication("owner", "192.0.2.2"),
            Err(Error::RateLimited(60))
        ));
        clock.0.store(59_999, Ordering::SeqCst);
        assert!(matches!(
            limits.check_authentication("owner", "192.0.2.2"),
            Err(Error::RateLimited(60))
        ));
        limits.check_authentication("recent", "192.0.2.3").unwrap();
        clock.0.store(60_000, Ordering::SeqCst);
        limits.check_authentication("owner", "192.0.2.2").unwrap();
        for _ in 0..9 {
            limits.check_authentication("recent", "192.0.2.3").unwrap();
        }
        assert!(matches!(
            limits.check_authentication("recent", "192.0.2.4"),
            Err(Error::RateLimited(60))
        ));
    }

    #[test]
    fn authentication_alias_flood_is_throttled_without_retaining_rejected_identities() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for index in 0..30 {
            limits
                .check_authentication(&format!("account-{index}"), "busy-peer")
                .unwrap();
        }
        assert!(matches!(
            limits.check_authentication("another-account", "busy-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 30..100 {
            limits
                .check_authentication(&format!("account-{index}"), &format!("peer-{index}"))
                .unwrap();
        }
        for index in 0..1000 {
            assert!(matches!(
                limits.check_authentication(
                    &format!("rejected-account-{index}"),
                    &format!("rejected-peer-{index}")
                ),
                Err(Error::RateLimited(60))
            ));
        }
        {
            let state = limits.state.lock().unwrap();
            assert_eq!(state.global.len(), 100);
            assert_eq!(state.accounts.len(), 100);
            assert!(state.peers.len() <= 100);
        }
        clock.0.store(59_999, Ordering::SeqCst);
        assert!(matches!(
            limits.check_authentication("new-account", "new-peer"),
            Err(Error::RateLimited(60))
        ));
        clock.0.store(60_000, Ordering::SeqCst);
        limits
            .check_authentication("new-account", "new-peer")
            .unwrap();
        let state = limits.state.lock().unwrap();
        assert_eq!(state.global.len(), 1);
        assert_eq!(state.accounts.len(), 1);
        assert_eq!(state.peers.len(), 1);
    }

    #[test]
    fn enrollment_and_poll_alias_floods_bound_state_and_reclaim_expired_buckets() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for index in 0..8 {
            limits
                .check_enrollment("account", &format!("peer-{index}"))
                .unwrap();
        }
        assert!(matches!(
            limits.check_enrollment("account", "different-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 0..15 {
            limits
                .check_enrollment(&format!("account-{index}"), "busy-peer")
                .unwrap();
        }
        assert!(matches!(
            limits.check_enrollment("another-account", "busy-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 23..50 {
            limits
                .check_enrollment(&format!("account-{index}"), &format!("peer-{index}"))
                .unwrap();
        }
        for _ in 0..120 {
            limits.check_enrollment_poll("busy-poll-peer").unwrap();
        }
        assert!(matches!(
            limits.check_enrollment_poll("busy-poll-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 120..600 {
            limits
                .check_enrollment_poll(&format!("poll-peer-{index}"))
                .unwrap();
        }
        for index in 0..1000 {
            assert!(matches!(
                limits.check_enrollment(
                    &format!("rejected-account-{index}"),
                    &format!("rejected-peer-{index}")
                ),
                Err(Error::RateLimited(60))
            ));
            assert!(matches!(
                limits.check_enrollment_poll(&format!("rejected-poll-peer-{index}")),
                Err(Error::RateLimited(60))
            ));
        }
        {
            let state = limits.state.lock().unwrap();
            assert_eq!(state.enrollment_global.len(), 50);
            assert!(state.enrollment_peers.len() <= 50);
            assert!(state.enrollment_accounts.len() <= 50);
            assert_eq!(state.enrollment_polls.len(), 600);
            assert!(state.enrollment_poll_peers.len() <= 600);
        }
        clock.0.store(60_000, Ordering::SeqCst);
        limits.check_enrollment("new-account", "new-peer").unwrap();
        limits.check_enrollment_poll("new-poll-peer").unwrap();
        let state = limits.state.lock().unwrap();
        assert_eq!(state.enrollment_global.len(), 1);
        assert_eq!(state.enrollment_peers.len(), 1);
        assert_eq!(state.enrollment_accounts.len(), 1);
        assert_eq!(state.enrollment_polls.len(), 1);
        assert_eq!(state.enrollment_poll_peers.len(), 1);
    }

    #[test]
    fn origin_normalization_rejects_non_origin_serializations() {
        assert_eq!(
            normalized_configured_origin("https://EXAMPLE.com:443"),
            Some("https://example.com".into())
        );
        assert_eq!(
            normalized_origin_header("https://example.com"),
            Some("https://example.com".into())
        );
        assert_eq!(normalized_origin_header("https://example.com/"), None);
        assert_eq!(normalized_origin_header("null"), None);
    }
}
async fn file_response(resource: MediaResource, headers: HeaderMap) -> ApiResult<Response> {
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
struct CoverQuery {
    expected_revision: u64,
    #[serde(default)]
    alt_text: String,
}
#[utoipa::path(post, path = "/api/v1/items/{id}/cover", params(("id" = ItemId, Path), ("expected_revision" = u64, Query), ("alt_text" = Option<String>, Query), ("Idempotency-Key" = String, Header)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = Item), (status = 409), (status = 413)))]
async fn cover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Query(query): Query<CoverQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Item>> {
    let actor = principal(&state, &headers).await?;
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
#[derive(Deserialize, utoipa::ToSchema)]
struct NewUpload {
    item_id: ItemId,
    expected_revision: Revision,
    files: Vec<UploadFile>,
}

#[derive(Deserialize)]
struct PreparationProfileQuery {
    opus_bitrate_kbps: Option<u16>,
}

#[derive(Deserialize)]
struct PreparationCareQuery {
    collection_id: Option<CollectionId>,
    #[serde(default)]
    search: String,
    needs_attention: Option<bool>,
    cursor: Option<String>,
    limit: Option<u16>,
    opus_bitrate_kbps: Option<u16>,
}

#[utoipa::path(get,path="/api/v1/library-care/music-preparation",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("needs_attention"=Option<bool>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("opus_bitrate_kbps"=Option<u16>,Query)),responses((status=200,body=collector_app::PreparationCarePage),(status=403),(status=409)))]
async fn preparation_care(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PreparationCareQuery>,
) -> ApiResult<Json<collector_app::PreparationCarePage>> {
    let actor = principal(&state, &headers).await?;
    let profile = collector_core::ConversionProfile::from_opus_bitrate(query.opus_bitrate_kbps)?;
    let filter = MetadataCareQuery {
        collection_id: query.collection_id,
        search: query.search,
        needs_attention: query.needs_attention.unwrap_or(true),
        reason: None,
        level: None,
        setup_system: None,
        intake_id: None,
        include_polish: false,
        module: None,
        item_id: None,
        cursor: query.cursor,
        limit: query.limit,
    };
    Ok(Json(
        blocking(move || state.service.preparation_care(&actor, filter, &profile)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/library-care/music-preparation/revision",responses((status=200,body=String),(status=401)))]
async fn preparation_revision(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<String>> {
    principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.preparation_revision()).await?,
    ))
}

#[utoipa::path(post,path="/api/v1/bulk-library/preview",params(("Idempotency-Key"=String,Header)),request_body=collector_app::PreviewBulkLibrary,responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
async fn preview_bulk_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::PreviewBulkLibrary>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .preview_bulk_library(&actor, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/music-preparation",params(("Idempotency-Key"=String,Header)),request_body=collector_app::StartLibraryPreparation,responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
async fn start_library_preparation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::StartLibraryPreparation>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .start_library_preparation(&actor, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library",params(("collection_id"=Option<CollectionId>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("active"=Option<bool>,Query,description="Only batches still running, newest first; no cursor")),responses((status=200,body=Page<collector_app::BulkLibrarySummary>),(status=403)))]
async fn bulk_library_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BulkLibraryPageQuery>,
) -> ApiResult<Json<Page<collector_app::BulkLibrarySummary>>> {
    let actor = principal(&state, &headers).await?;
    if query.active == Some(true) {
        return Ok(Json(
            blocking(move || {
                state
                    .service
                    .active_bulk_libraries(&actor, query.collection_id, query.limit.unwrap_or(50))
                    .map(|items| Page {
                        items,
                        next_cursor: None,
                    })
            })
            .await?,
        ));
    }
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid batch cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.bulk_library_page(
                &actor,
                query.collection_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library/{id}",params(("id"=JobId,Path)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403)))]
async fn bulk_library_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.bulk_library(&actor, id)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library/{id}/members",params(("id"=JobId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::BulkLibraryMemberView>),(status=403)))]
async fn bulk_library_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<collector_app::BulkLibraryMemberView>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid batch member cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .bulk_library_members(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/start",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
async fn start_bulk_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.start_bulk_library(&actor, id, &context)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/cancel",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403)))]
async fn cancel_bulk_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_bulk_library(&actor, id, true, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/retry",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
async fn retry_bulk_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_bulk_library(&actor, id, false, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
struct BulkLibraryPageQuery {
    collection_id: Option<CollectionId>,
    cursor: Option<String>,
    limit: Option<u16>,
    active: Option<bool>,
}
#[derive(Deserialize)]
struct IntakePageQuery {
    collection_id: Option<CollectionId>,
    cursor: Option<String>,
    limit: Option<u16>,
}
#[utoipa::path(post,path="/api/v1/intake-discoveries",params(("Idempotency-Key"=String,Header)),request_body=collector_app::DiscoverIngestCommand,responses((status=200,body=collector_app::IntakeDiscovery),(status=403),(status=422)))]
async fn discover_bulk_intake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::DiscoverIngestCommand>,
) -> ApiResult<Json<collector_app::IntakeDiscovery>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .discover_bulk_intake(&actor, command, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize)]
struct DiscoveryPageQuery {
    cursor: Option<u32>,
    unassigned_cursor: Option<u32>,
}
#[utoipa::path(get,path="/api/v1/intake-discoveries/{id}",params(("id"=JobId,Path),("cursor"=Option<u32>,Query),("unassigned_cursor"=Option<u32>,Query)),responses((status=200,body=collector_app::IntakeDiscoveryPage),(status=403)))]
async fn intake_discovery_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Query(q): Query<DiscoveryPageQuery>,
) -> ApiResult<Json<collector_app::IntakeDiscoveryPage>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .intake_discovery_page(&actor, id, q.cursor, q.unassigned_cursor)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes",params(("Idempotency-Key"=String,Header)),request_body=collector_app::CreateIntake,responses((status=200,body=collector_app::IntakeSession),(status=403)))]
async fn create_intake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::CreateIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.create_intake(&actor, command, &context)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/intakes",params(("collection_id"=Option<CollectionId>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::IntakeSession>),(status=403)))]
async fn list_intakes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<collector_app::IntakeSession>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid intake cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.intake_sessions(
                &actor,
                query.collection_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/intakes/{id}",params(("id"=JobId,Path)),responses((status=200,body=collector_app::IntakeSession),(status=403)))]
async fn intake_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.intake(&actor, id)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/members",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::AppendIntake,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409),(status=422)))]
async fn append_intake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Json(command): Json<collector_app::AppendIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .append_intake_with_preflight(&actor, id, command, &context, |plan| {
                    for package in &plan.packages {
                        if package.source.kind == ImportSourceKind::Inbox {
                            let (_, files) = resolve_inbox_package(
                                &state,
                                &package.source,
                                state
                                    .service
                                    .inbox_accepts_selected_files(plan.collection_id)?,
                            )?;
                            if !inbox_matches_review(
                                &state,
                                plan.collection_id,
                                &files,
                                &package.files,
                            )? {
                                return Err(Error::Conflict);
                            }
                        }
                    }
                    Ok(())
                })
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/album-group-suggestions",request_body=collector_app::SuggestAlbumGroups,responses((status=200,body=collector_app::AlbumGroupSuggestions),(status=403),(status=422)))]
async fn suggest_album_groups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::SuggestAlbumGroups>,
) -> ApiResult<Json<collector_app::AlbumGroupSuggestions>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.suggest_album_groups(&actor, command)).await?,
    ))
}

#[derive(Deserialize)]
struct IntakeMemberQuery {
    cursor: Option<String>,
    limit: Option<u16>,
    /// Only members that were refused or whose import needs the curator.
    #[serde(default)]
    problems: bool,
}
#[utoipa::path(get,path="/api/v1/intakes/{id}/members",params(("id"=JobId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("problems"=Option<bool>,Query)),responses((status=200,body=Page<collector_app::IntakeMemberView>),(status=403)))]
async fn intake_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Query(query): Query<IntakeMemberQuery>,
) -> ApiResult<Json<Page<collector_app::IntakeMemberView>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid member cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.intake_member_page(
                &actor,
                id,
                after,
                query.limit.unwrap_or(32),
                query.problems,
            )
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/members/{position}/destination",params(("id"=JobId,Path),("position"=u32,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::RepairIntakeDestination,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409)))]
async fn repair_intake_destination(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, position)): Path<(JobId, u32)>,
    Json(command): Json<collector_app::RepairIntakeDestination>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .repair_intake_destination(&actor, id, position, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/start",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::StartIntake,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409)))]
async fn start_intake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Json(command): Json<collector_app::StartIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.start_intake(&actor, id, command, &context)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/cancel",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::IntakeSession),(status=403)))]
async fn cancel_intake(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.cancel_intake(&actor, id, &context)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/plan", request_body = PlanIngestCommand, responses((status = 200, body = IngestPlan), (status = 403), (status = 409), (status = 422)))]
async fn plan_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut command): Json<PlanIngestCommand>,
) -> ApiResult<Json<IngestPlan>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .authorize(&actor, command.collection_id, Action::Curate)?;
            for package in &mut command.packages {
                if package.source.kind == ImportSourceKind::Inbox {
                    let (_, mut files) = resolve_inbox_package(
                        &state,
                        &package.source,
                        state
                            .service
                            .inbox_accepts_selected_files(command.collection_id)?,
                    )?;
                    if !package.files.is_empty() {
                        if !inbox_matches_review(
                            &state,
                            command.collection_id,
                            &files,
                            &package.files,
                        )? {
                            return Err(Error::Conflict);
                        }
                        files = package.files.clone();
                    }
                    package.files = files;
                }
            }
            state.service.plan_ingest(&actor, command)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests", params(("Idempotency-Key" = String, Header)), request_body = StartIngestCommand, responses((status = 202, body = collector_app::AcceptedIngest), (status = 403), (status = 409), (status = 422)))]
async fn start_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<StartIngestCommand>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let accepted = blocking(move || {
        let mut inbox_paths = Vec::new();
        let accepted =
            state
                .service
                .start_ingest_with_preflight(&actor, command, &context, |plan| {
                    for package in &plan.packages {
                        if package.source.kind == ImportSourceKind::Inbox {
                            let (path, current_files) = resolve_inbox_package(
                                &state,
                                &package.source,
                                state
                                    .service
                                    .inbox_accepts_selected_files(plan.collection_id)?,
                            )?;
                            if !inbox_matches_review(
                                &state,
                                plan.collection_id,
                                &current_files,
                                &package.files,
                            )? {
                                return Err(Error::Conflict);
                            }
                            inbox_paths.push((package.position, path));
                        }
                    }
                    Ok(())
                })?;
        // Best-effort dispatch uses the already validated path. Receipt replay
        // does not resolve mutable inbox configuration; the sweep closes crash gaps.
        for (position, path) in inbox_paths {
            if let (Some(import), Some(path)) =
                (accepted.imports.get(position as usize), path.to_str())
                && let Err(error) = state
                    .service
                    .ensure_guided_inbox_staging(import.import_id, path)
            {
                tracing::warn!(%error, "accepted inbox staging deferred to recovery");
            }
        }
        Ok(accepted)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(accepted)).into_response())
}

#[derive(Deserialize)]
struct IngestPageQuery {
    collection_id: Option<CollectionId>,
    status: Option<collector_app::IngestListStatus>,
    intake_id: Option<JobId>,
    #[serde(default)]
    search: String,
    reason: Option<collector_app::MetadataReviewReason>,
    module: Option<ModuleId>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/ingests", params(("collection_id" = Option<CollectionId>, Query), ("status" = Option<String>, Query, description = "active, attention, added or inbox_files (finished imports whose server folder files are still there)"), ("intake_id" = Option<JobId>, Query), ("search" = Option<String>, Query, description = "with status=attention: words in the folder name"), ("reason" = Option<collector_app::MetadataReviewReason>, Query, description = "with status=attention: only imports with this Review reason"), ("module" = Option<ModuleId>, Query, description = "with status=attention: only imports into collections of this type"), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<IngestSummary>), (status = 403), (status = 422)))]
async fn list_ingests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<IngestPageQuery>,
) -> ApiResult<Json<Page<IngestSummary>>> {
    let actor = principal(&state, &headers).await?;
    let cursor = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid Import cursor".into()))?;
    if query.status == Some(collector_app::IngestListStatus::InboxFiles) {
        return Ok(Json(
            blocking(move || {
                state.service.inbox_files_page(
                    &actor,
                    query.collection_id,
                    query.intake_id,
                    cursor,
                    query.limit.unwrap_or(50),
                    |id, source| inbox_package_present(&state.inboxes, id, source),
                )
            })
            .await?,
        ));
    }
    Ok(Json(
        blocking(move || {
            state.service.ingest_page(
                &actor,
                collector_app::IngestListFilter {
                    collection: query.collection_id,
                    status: query.status,
                    intake: query.intake_id,
                    search: query.search,
                    reason: query.reason,
                    module: query.module,
                },
                cursor,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/ingests/{id}", params(("id" = ImportId, Path)), responses((status = 200, body = IngestDetail), (status = 403), (status = 404)))]
async fn ingest_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
) -> ApiResult<Json<IngestDetail>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.ingest_detail(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path="/api/v1/ingests/{id}/inbox-cleanup", params(("id"=ImportId,Path),("Idempotency-Key"=String,Header)), request_body=collector_app::CleanupInboxCommand, responses((status=202,body=JobId),(status=403),(status=404),(status=409),(status=422)))]
async fn cleanup_ingest_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<collector_app::CleanupInboxCommand>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job = blocking(move || {
        state
            .service
            .request_inbox_cleanup(&actor, id, command, &context, |source| {
                if !inbox_package_present(&state.inboxes, id, source) {
                    return Err(Error::Invalid(collector_app::INBOX_FILES_GONE.into()));
                }
                let (path, _) = resolve_inbox_package(&state, source, false)?;
                path.into_os_string()
                    .into_string()
                    .map_err(|_| Error::Invalid("Inbox path must be UTF-8".into()))
            })
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct DiscardIngestCommand {
    expected_revision: u64,
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/discard", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = DiscardIngestCommand, responses((status = 200, body = IngestDiscardResult), (status = 403), (status = 404), (status = 409)))]
async fn discard_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<DiscardIngestCommand>,
) -> ApiResult<Json<IngestDiscardResult>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .discard_ingest(&actor, id, command.expected_revision, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/cancel", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = DiscardIngestCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409)))]
async fn cancel_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<DiscardIngestCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .cancel_ingest(&actor, id, command.expected_revision, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/retry", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = RetryIngestCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409)))]
async fn retry_ingest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<RetryIngestCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.retry_ingest(&actor, id, command, &context)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/ingests/{id}/association", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = CorrectIngestAssociationCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409), (status = 422)))]
async fn correct_ingest_association(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<CorrectIngestAssociationCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .correct_ingest_association(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct NewProvisionalImport {
    collection_id: CollectionId,
    package_name: String,
    files: Vec<UploadFile>,
}

#[utoipa::path(post, path = "/api/v1/imports", params(("Idempotency-Key" = String, Header)), request_body = NewProvisionalImport, responses((status = 200, body = ImportView), (status = 403), (status = 409)))]
async fn create_provisional_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<NewProvisionalImport>,
) -> ApiResult<Json<ImportView>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.create_provisional_import(
                &actor,
                CreateImportCommand {
                    collection_id: input.collection_id,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: input.package_name,
                    },
                    files: input.files,
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                },
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/imports/{id}", params(("id" = ImportId, Path)), responses((status = 200, body = ImportView), (status = 404)))]
async fn provisional_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
) -> ApiResult<Json<ImportView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.provisional_import(&actor, id)).await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct AnalyzeProvisionalImport {
    module: ModuleId,
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/operations/plan", params(("id" = CaptureId, Path)), request_body = StartProcessingCommand, responses((status = 200, body = collector_app::ScanPlan), (status = 400), (status = 403), (status = 404)))]
async fn processing_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<StartProcessingCommand>,
) -> ApiResult<Json<collector_app::ScanPlan>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.processing_plan(&actor, id, input)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/operations", params(("id" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = StartProcessingCommand, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409)))]
async fn start_processing_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<StartProcessingCommand>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_processing_operation(&actor, id, input, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/accuraterip-snapshots", params(("id" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = AcquireAccurateRipCommand, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409)))]
async fn acquire_accuraterip_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<AcquireAccurateRipCommand>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_accuraterip_acquisition(&actor, id, input, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[derive(Deserialize)]
struct ProcessingPageQuery {
    representation_id: RepresentationId,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/captures/{id}/operations", params(("id" = CaptureId, Path), ("representation_id" = RepresentationId, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<ProcessingSummary>), (status = 400), (status = 403), (status = 404)))]
async fn capture_processing_summaries(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Query(query): Query<ProcessingPageQuery>,
) -> ApiResult<Json<Page<ProcessingSummary>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid processing cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.capture_processing_summaries(
                &actor,
                id,
                query.representation_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/imports/{id}/analysis", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = AnalyzeProvisionalImport, responses((status = 202, body = serde_json::Value), (status = 404), (status = 409)))]
async fn analyze_provisional_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(input): Json<AnalyzeProvisionalImport>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_analysis(&actor, id, input.module, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(put, path = "/api/v1/imports/{id}/review", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = ReviewImportCommand, responses((status = 200, body = ImportView), (status = 404), (status = 409)))]
async fn review_provisional_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<ReviewImportCommand>,
) -> ApiResult<Json<ImportView>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .review_provisional_import(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/imports/{id}/publish", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 404), (status = 409)))]
async fn publish_provisional_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_publication(&actor, id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(put, path = "/api/v1/imports/{id}/files/{index}", params(("id" = ImportId, Path), ("index" = usize, Path), ("offset" = u64, Query)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = ImportView), (status = 404), (status = 409), (status = 413)))]
async fn stage_provisional_import_chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, index)): Path<(ImportId, usize)>,
    Query(query): Query<Offset>,
    body: axum::body::Bytes,
) -> ApiResult<Json<ImportView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .stage_provisional_import_chunk(&actor, id, index, query.offset, &body)
        })
        .await?,
    ))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct InboxSourceView {
    label: String,
    packages: Vec<String>,
}

#[derive(Deserialize)]
struct InboxListQuery {
    packages: Option<bool>,
}

#[derive(Deserialize)]
struct InboxPackagesQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct InboxPackagePage {
    items: Vec<String>,
    next_cursor: Option<String>,
}

/// Media bytes leave only over a connection whose policy allows them.
pub(crate) fn media_connection_allowed(
    state: &AppState,
    refusal: &str,
) -> collector_core::Result<()> {
    if !state.direct_media
        && !state
            .service
            .audio_connection_policy(state.remote_media_allowed)?
            .remote_media_allowed
    {
        return Err(Error::Unavailable(refusal.into()));
    }
    Ok(())
}

fn eligible_inbox_entry(name: &str, metadata: &std::fs::Metadata) -> bool {
    (metadata.is_dir() || metadata.is_file())
        && !metadata.file_type().is_symlink()
        && !name.is_empty()
        && !name.contains(['/', '\\'])
        && !matches!(name, "." | "..")
        && !collector_app::is_intake_housekeeping(name, metadata.is_dir())
        && !collector_app::is_inbox_cleanup_directory(name)
}

fn paged_inbox_packages(
    root: &std::path::Path,
    query: InboxPackagesQuery,
) -> Result<InboxPackagePage> {
    let root = std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let limit = query.limit.unwrap_or(50).clamp(1, 100) as usize;
    let search = query.search.unwrap_or_default().to_lowercase();
    let mut items = Vec::with_capacity(limit + 1);
    for entry in std::fs::read_dir(root).map_err(|error| Error::Storage(error.to_string()))? {
        let entry = entry.map_err(|error| Error::Storage(error.to_string()))?;
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| Error::Storage(error.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !eligible_inbox_entry(&name, &metadata)
            || query.cursor.as_ref().is_some_and(|cursor| &name <= cursor)
            || !name.to_lowercase().contains(&search)
        {
            continue;
        }
        items.push(name);
        items.sort_unstable();
        if items.len() > limit + 1 {
            items.pop();
        }
    }
    let next_cursor = if items.len() > limit {
        items.truncate(limit);
        items.last().cloned()
    } else {
        None
    };
    Ok(InboxPackagePage { items, next_cursor })
}

fn direct_inbox_packages(root: &std::path::Path) -> Result<Vec<String>> {
    let root = std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let mut packages = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|error| Error::Storage(error.to_string()))? {
        let entry = entry.map_err(|error| Error::Storage(error.to_string()))?;
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| Error::Storage(error.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if eligible_inbox_entry(&name, &metadata) {
            packages.push(name);
        }
    }
    packages.sort();
    Ok(packages)
}

fn inbox_matches_review(
    state: &AppState,
    collection: CollectionId,
    current: &[UploadFile],
    selected: &[UploadFile],
) -> Result<bool> {
    if !state.service.inbox_accepts_selected_files(collection)? {
        return Ok(same_upload_inventory(current, selected));
    }
    let names: std::collections::BTreeSet<_> =
        selected.iter().map(|file| file.name.as_str()).collect();
    let subset = current
        .iter()
        .filter(|file| names.contains(file.name.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    Ok(same_upload_inventory(&subset, selected))
}

fn resolve_inbox_package(
    state: &AppState,
    source: &ImportSourceSummary,
    allow_loose_image: bool,
) -> Result<(std::path::PathBuf, Vec<UploadFile>)> {
    resolve_inbox_package_retaining(state, source, None, allow_loose_image)
}

/// Whether an import's folder or file is still in its server folder, either
/// under its own name or in the recovery folder an interrupted removal left
/// (asking again resumes that removal). Existence checks only, never a read
/// of the contents. False when the server folder is no longer configured or
/// the name could not be one of its direct children.
fn inbox_package_present(
    inboxes: &std::collections::BTreeMap<String, std::path::PathBuf>,
    id: ImportId,
    source: &ImportSourceSummary,
) -> bool {
    let Some(root) = source.label.as_ref().and_then(|label| inboxes.get(label)) else {
        return false;
    };
    let name = source.package_name.as_str();
    if name.is_empty() || name.contains(['/', '\\']) || matches!(name, "." | "..") {
        return false;
    }
    std::fs::symlink_metadata(root.join(name)).is_ok()
        || std::fs::symlink_metadata(root.join(format!(".collector-cleanup-{id}"))).is_ok()
}

fn resolve_inbox_package_retaining(
    state: &AppState,
    source: &ImportSourceSummary,
    retained: Option<&[String]>,
    allow_loose_image: bool,
) -> Result<(std::path::PathBuf, Vec<UploadFile>)> {
    let label = source
        .label
        .as_ref()
        .ok_or_else(|| Error::Invalid("an inbox package requires an inbox label".into()))?;
    if source.package_name.is_empty()
        || source.package_name.contains(['/', '\\'])
        || matches!(source.package_name.as_str(), "." | "..")
        || (retained.is_none()
            && (collector_app::is_intake_housekeeping(&source.package_name, true)
                || collector_app::is_inbox_cleanup_directory(&source.package_name)))
    {
        return Err(Error::Invalid(
            "select a direct inbox file or directory".into(),
        ));
    }
    let root = state.inboxes.get(label).ok_or(Error::NotFound)?;
    let canonical_root =
        std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let unresolved = root.join(&source.package_name);
    let metadata = std::fs::symlink_metadata(&unresolved)
        .map_err(|error| Error::Storage(error.to_string()))?;
    let path =
        std::fs::canonicalize(&unresolved).map_err(|error| Error::Storage(error.to_string()))?;
    if metadata.file_type().is_symlink()
        || !(metadata.is_dir() || metadata.is_file())
        || !path.starts_with(&canonical_root)
    {
        return Err(Error::Forbidden);
    }
    // A Video collection imports a loose ISO together with its sidecar files.
    if allow_loose_image
        && metadata.is_file()
        && source.package_name.to_ascii_lowercase().ends_with(".iso")
    {
        if let Some(names) = retained {
            let files =
                Store::inventory_selected_files(&canonical_root, names.iter().map(String::as_str))?;
            return Ok((canonical_root, files));
        }
        let mut names = Vec::new();
        for entry in
            std::fs::read_dir(&canonical_root).map_err(|error| Error::Storage(error.to_string()))?
        {
            let entry = entry.map_err(|error| Error::Storage(error.to_string()))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if collector_app::is_intake_housekeeping(&name, false) {
                continue;
            }
            if name.to_ascii_lowercase().ends_with(".iso")
                && !entry
                    .file_type()
                    .map_err(|error| Error::Storage(error.to_string()))?
                    .is_file()
            {
                continue;
            }
            if let Ok(name) = PackageFileName::new(name) {
                names.push(name);
            }
        }
        names.sort_unstable();
        let group = collector_modules::video::image_packages(&names)
            .into_iter()
            .find(|group| group.label == source.package_name)
            .ok_or(Error::NotFound)?;
        let selected = group
            .file_indices
            .iter()
            .map(|&index| names[index].as_str());
        let files = Store::inventory_selected_files(&canonical_root, selected)?;
        return Ok((canonical_root, files));
    }
    let files = Store::inventory_directory_retaining(&path, retained.unwrap_or_default())?;
    Ok((path, files))
}

/// The one-time release of importer-suggested album titles saved as typed.
/// Failures are logged; the entries involved are looked at again next pass.
fn release_suggested_album_titles(state: &AppState) {
    match state.service.release_suggested_album_titles() {
        Ok(outcome) => {
            for (item, error) in outcome.failed {
                tracing::warn!(%item, %error, "suggested album title release deferred");
            }
        }
        Err(error) => tracing::warn!(%error, "suggested album title release deferred"),
    }
}

fn recover_guided_inbox_staging(state: &AppState) -> Result<()> {
    let mut after = None;
    loop {
        let imports = state.service.resumable_guided_inbox_imports(after)?;
        if imports.is_empty() {
            break;
        }
        after = imports.last().map(|value| value.id);
        for import in imports {
            let retained = import
                .files
                .iter()
                .map(|file| file.name.clone())
                .collect::<Vec<_>>();
            let (path, current) = match resolve_inbox_package_retaining(
                state,
                &import.source,
                Some(&retained),
                state
                    .service
                    .inbox_accepts_selected_files(import.collection_id)?,
            ) {
                Ok(value) => value,
                Err(error) => {
                    state.service.report_guided_staging_failure(
                        import.id,
                        "The server folder is missing; put it back or discard this import.",
                    )?;
                    tracing::warn!(import_id=%import.id, %error, "guided inbox source is unavailable during recovery");
                    continue;
                }
            };
            let by_name = current
                .iter()
                .map(|file| (file.name.as_str(), file))
                .collect::<std::collections::BTreeMap<_, _>>();
            if (!state
                .service
                .inbox_accepts_selected_files(import.collection_id)?
                && current.len() != import.files.len())
                || import.files.iter().any(|declared| {
                    by_name.get(declared.name.as_str()).is_none_or(|source| {
                        source.bytes != declared.bytes
                            || source
                                .sha256
                                .as_ref()
                                .zip(declared.digest.as_ref())
                                .is_some_and(|(source, declared)| source != &declared.hex)
                    })
                })
            {
                state.service.report_guided_staging_failure(
                    import.id,
                    "The server folder's files changed; put them back, or discard this import and check the folder again.",
                )?;
                tracing::warn!(import_id=%import.id, "guided inbox inventory changed before recovery");
                continue;
            }
            let source = path
                .to_str()
                .ok_or_else(|| Error::Invalid("inbox source path must be UTF-8".into()))?;
            if let Err(error) = state.service.ensure_guided_inbox_staging(import.id, source) {
                tracing::warn!(import_id=%import.id, %error, "guided inbox staging recovery was deferred");
            }
        }
    }
    Ok(())
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/inboxes", params(("id" = CollectionId, Path), ("packages" = Option<bool>, Query)), responses((status = 200, body = Vec<InboxSourceView>), (status = 403)))]
async fn collection_inboxes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(query): Query<InboxListQuery>,
) -> ApiResult<Json<Vec<InboxSourceView>>> {
    let actor = principal(&state, &headers).await?;
    state.service.authorize(&actor, id, Action::Curate)?;
    let inboxes = state.inboxes.clone();
    Ok(Json(
        blocking(move || {
            inboxes
                .iter()
                .map(|(label, root)| {
                    Ok(InboxSourceView {
                        label: label.clone(),
                        packages: if query.packages == Some(false) {
                            Vec::new()
                        } else {
                            direct_inbox_packages(root)?
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/inboxes/{label}/packages", params(("id" = CollectionId, Path), ("label" = String, Path), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = InboxPackagePage), (status = 403), (status = 404)))]
async fn inbox_packages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, label)): Path<(CollectionId, String)>,
    Query(query): Query<InboxPackagesQuery>,
) -> ApiResult<Json<InboxPackagePage>> {
    let actor = principal(&state, &headers).await?;
    state.service.authorize(&actor, id, Action::Curate)?;
    let root = state.inboxes.get(&label).ok_or(Error::NotFound)?.clone();
    Ok(Json(
        blocking(move || paged_inbox_packages(&root, query)).await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct StageInboxImport {
    package: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct StagedInboxImport {
    import: ImportView,
    job_id: JobId,
}

#[utoipa::path(post, path = "/api/v1/collections/{collection}/inboxes/{label}/stage", params(("collection" = CollectionId, Path), ("label" = String, Path), ("Idempotency-Key" = String, Header)), request_body = StageInboxImport, responses((status = 202, body = StagedInboxImport), (status = 403), (status = 409)))]
async fn stage_inbox_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, label)): Path<(CollectionId, String)>,
    Json(input): Json<StageInboxImport>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    state
        .service
        .authorize(&actor, collection, Action::Curate)?;
    if input.package.is_empty()
        || input.package.contains(['/', '\\'])
        || matches!(input.package.as_str(), "." | "..")
        || collector_app::is_intake_housekeeping(&input.package, true)
    {
        return Err(Error::Invalid("select a direct inbox file or directory".into()).into());
    }
    let root = state.inboxes.get(&label).ok_or(Error::NotFound)?.clone();
    let source = root.join(&input.package);
    let package = input.package;
    let (source, files) = blocking(move || {
        let root = std::fs::canonicalize(root).map_err(|e| Error::Storage(e.to_string()))?;
        let metadata =
            std::fs::symlink_metadata(&source).map_err(|e| Error::Storage(e.to_string()))?;
        let path = std::fs::canonicalize(&source).map_err(|e| Error::Storage(e.to_string()))?;
        if metadata.file_type().is_symlink()
            || !(metadata.is_dir() || metadata.is_file())
            || !path.starts_with(root)
        {
            return Err(Error::Forbidden);
        }
        let files = Store::inventory_directory(&path)?;
        Ok((path, files))
    })
    .await?;
    let import = state.service.create_provisional_import(
        &actor,
        CreateImportCommand {
            collection_id: collection,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Inbox,
                label: Some(label),
                package_name: package,
            },
            files,
            association: CaptureAssociation::default(),
            expected_item_revision: None,
        },
        &context,
    )?;
    let source_locator = source
        .to_str()
        .ok_or_else(|| Error::Invalid("inbox source path must be UTF-8".into()))?;
    let job_id =
        state
            .service
            .enqueue_inbox_import_staging(&actor, import.id, source_locator, &context)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(StagedInboxImport { import, job_id }),
    )
        .into_response())
}

fn compatibility_upload(user_id: UserId, import: ImportView) -> Result<Upload> {
    let item_id = import
        .association
        .item_id
        .ok_or_else(|| Error::Storage("legacy upload Import lost its Item association".into()))?;
    let expected_revision = import
        .expected_item_revision
        .ok_or_else(|| Error::Storage("legacy upload Import lost its Item revision".into()))?;
    let state = match import.phase {
        collector_app::ImportPhase::Staging
            if import.files.iter().all(|file| file.received_bytes.0 == 0) =>
        {
            JobState::Queued
        }
        collector_app::ImportPhase::Staging
        | collector_app::ImportPhase::Analyzing
        | collector_app::ImportPhase::AwaitingReview
        | collector_app::ImportPhase::Publishing => JobState::Running,
        collector_app::ImportPhase::Published => JobState::Completed,
        collector_app::ImportPhase::Cancelled => JobState::Cancelled,
    };
    Ok(Upload {
        id: JobId(import.id.0),
        user_id,
        item_id,
        expected_revision,
        representation_id: import.representation_id,
        capture_id: import.capture_id,
        offsets: import
            .files
            .iter()
            .map(|file| file.received_bytes.0)
            .collect(),
        files: import
            .files
            .into_iter()
            .map(|file| UploadFile {
                visibility: Default::default(),
                name: file.name,
                bytes: file.bytes,
                sha256: file.digest.map(|digest| digest.hex),
            })
            .collect(),
        state,
    })
}

#[utoipa::path(post, path = "/api/v1/uploads", params(("Idempotency-Key" = String, Header)), request_body = NewUpload, responses((status = 200, body = Upload), (status = 409)))]
async fn create_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<NewUpload>,
) -> ApiResult<Json<collector_store::Upload>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let user_id = actor.user_id;
    Ok(Json(compatibility_upload(
        user_id,
        blocking(move || {
            state.service.create_provisional_import(
                &actor,
                CreateImportCommand {
                    collection_id: state
                        .service
                        .item_presented(&actor, input.item_id)?
                        .collection_id,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "legacy-browser-upload".into(),
                    },
                    files: input.files,
                    association: CaptureAssociation {
                        item_id: Some(input.item_id),
                        ..Default::default()
                    },
                    expected_item_revision: Some(input.expected_revision),
                },
                &context,
            )
        })
        .await?,
    )?))
}
#[utoipa::path(get, path = "/api/v1/uploads/{id}", params(("id" = JobId, Path)), responses((status = 200, body = Upload), (status = 403), (status = 404)))]
async fn upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_store::Upload>> {
    let actor = principal(&state, &headers).await?;
    let user_id = actor.user_id;
    Ok(Json(
        blocking(
            move || match state.service.provisional_import(&actor, ImportId(id.0)) {
                Ok(import) => compatibility_upload(user_id, import),
                Err(Error::NotFound) => state.service.upload(&actor, id),
                Err(error) => Err(error),
            },
        )
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Offset {
    offset: u64,
}
#[utoipa::path(put, path = "/api/v1/uploads/{id}/files/{index}", params(("id" = JobId, Path), ("index" = usize, Path), ("offset" = u64, Query)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = Upload), (status = 409), (status = 413)))]
async fn chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, index)): Path<(JobId, usize)>,
    Query(query): Query<Offset>,
    body: axum::body::Bytes,
) -> ApiResult<Json<collector_store::Upload>> {
    let actor = principal(&state, &headers).await?;
    let user_id = actor.user_id;
    Ok(Json(
        blocking(move || {
            match state.service.stage_provisional_import_chunk(
                &actor,
                ImportId(id.0),
                index,
                query.offset,
                &body,
            ) {
                Ok(import) => compatibility_upload(user_id, import),
                Err(Error::NotFound) => {
                    state
                        .service
                        .upload_chunk(&actor, id, index, query.offset, &body)
                }
                Err(error) => Err(error),
            }
        })
        .await?,
    ))
}
#[utoipa::path(delete, path = "/api/v1/uploads/{id}", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 409)))]
async fn cancel_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<StatusCode> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || {
        match state
            .service
            .cancel_provisional_import(&actor, ImportId(id.0), &context)
        {
            Ok(_) => Ok(()),
            Err(Error::NotFound) => state.service.cancel_upload(&actor, id, &context),
            Err(error) => Err(error),
        }
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/uploads/{id}/commit", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 409)))]
async fn commit_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let import_id = ImportId(id.0);
    let mut import = match state.service.provisional_import(&actor, import_id) {
        Ok(import) => import,
        Err(Error::NotFound) => {
            let job_id =
                blocking(move || state.service.enqueue_upload_commit(&actor, id, &context)).await?;
            return Ok((
                StatusCode::ACCEPTED,
                Json(serde_json::json!({"job_id":job_id})),
            )
                .into_response());
        }
        Err(error) => return Err(error.into()),
    };
    if import.phase == collector_app::ImportPhase::Analyzing {
        import = state.service.review_provisional_import(
            &actor,
            import_id,
            ReviewImportCommand {
                expected_revision: import.revision,
                identity: collector_app::ImportIdentityDecision::Unidentified,
                association: import.association,
                expected_item_revision: import.expected_item_revision,
            },
            &context,
        )?;
    }
    let _ = import;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_publication(&actor, import_id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}
#[utoipa::path(post, path = "/api/v1/items/{id}/verify", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 409)))]
async fn verify(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_integrity_verification(&actor, id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}
#[derive(Deserialize, utoipa::IntoParams)]
struct JobQuery {
    cursor: Option<JobId>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/jobs", params(JobQuery), responses((status = 200, body = Page<JobView>), (status = 401)))]
async fn jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<JobQuery>,
) -> ApiResult<Json<Page<JobView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.job_page(&actor, query.cursor, query.limit)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/jobs/{id}", params(("id" = JobId, Path)), responses((status = 200, body = JobView), (status = 401), (status = 404)))]
async fn job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<JobView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(blocking(move || state.service.job(&actor, id)).await?))
}

#[utoipa::path(post, path = "/api/v1/jobs/{id}/cancel", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = JobView), (status = 401), (status = 404), (status = 409)))]
async fn cancel_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<JobView>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking({
        let state = state.clone();
        let actor = actor.clone();
        move || state.service.cancel_job(&actor, id, &context)
    })
    .await?;
    Ok(Json(blocking(move || state.service.job(&actor, id)).await?))
}

#[utoipa::path(post, path = "/api/v1/jobs/{id}/retry", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = JobView), (status = 401), (status = 404), (status = 409)))]
async fn retry_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking({
        let state = state.clone();
        let actor = actor.clone();
        move || state.service.retry_job(&actor, id, &context)
    })
    .await?;
    let view = blocking(move || state.service.job(&actor, id)).await?;
    Ok((StatusCode::ACCEPTED, Json(view)).into_response())
}
/// What the server's configuration file sets, for the read-only "Server
/// file settings" block in Settings. Built once at start from the file, so
/// it shows what the running server uses; editing the file needs a restart.
/// It never holds a secret: the AcoustID key and the MusicBrainz contact
/// address are reported only as set or not set.
#[derive(Clone, Debug, Default, serde::Serialize, utoipa::ToSchema)]
pub struct ServerFileSettings {
    /// The configuration file the server started from.
    pub path: String,
    pub archive: String,
    pub state: String,
    pub multi_user: bool,
    pub listeners: Vec<ListenerSetting>,
    pub allowed_origins: Vec<String>,
    /// Addresses given to apps when they connect.
    pub endpoints: Vec<String>,
    /// Names put in the certificate when `setup` made it.
    pub tls_names: Vec<String>,
    pub authentication_origin: Option<String>,
    pub exposure: Exposure,
    /// The file's starting value; Settings → Network can override it.
    pub remote_media_allowed: bool,
    /// The separate HTTPS audio address, when one is set.
    pub remote_media_address: Option<String>,
    pub encoders: Vec<EncoderSetting>,
    /// The file's worker limits; Settings → Performance can override them.
    pub jobs: collector_app::JobSettings,
    pub backup_reminder: Option<BackupReminderFileSetting>,
    pub inboxes: Vec<InboxSetting>,
    pub musicbrainz_contact_set: bool,
    pub acoustid_key_set: bool,
    /// Game catalog files named in `[dat_sources]`.
    pub catalog_files: usize,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ListenerSetting {
    /// The option's name in the file, such as `private_bind`.
    pub option: String,
    pub address: String,
    /// What the listener serves. Private and public come from the listener
    /// itself, never from the address a request came from.
    pub access: ListenerAccess,
}
#[derive(Clone, Copy, Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ListenerAccess {
    Private,
    Public,
    Playback,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct EncoderSetting {
    /// `flac`, `opus` or `ffmpeg`.
    pub tool: String,
    pub path: Option<String>,
    pub state: EncoderState,
    pub version: Option<String>,
}
#[derive(Clone, Copy, Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EncoderState {
    /// Not in the file.
    NotSet,
    /// Checked at start and working.
    Found,
    /// In the file, but it did not run at start.
    Unavailable,
    /// Used as named, without a check at start.
    NotChecked,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct BackupReminderFileSetting {
    pub after_days: u16,
    pub externally_managed: bool,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct InboxSetting {
    pub name: String,
    pub path: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct ServerSettingsView {
    default_user_id: UserId,
    current_user_id: UserId,
    exposure: Exposure,
    multi_user: bool,
    server_id: ServerId,
    /// Which listener this request came in on: `Private` or `Public`.
    ingress: String,
    backup_reminder: Option<collector_app::BackupReminder>,
    /// Enabled accounts that are server administrators. The last one can
    /// be neither disabled nor demoted.
    enabled_administrators: u64,
    file: ServerFileSettings,
}
#[utoipa::path(get, path = "/api/v1/admin/settings", responses((status = 200, body = ServerSettingsView), (status = 403)))]
async fn settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<ServerSettingsView>> {
    let actor = principal(&state, &headers).await?;
    let default_user_id = state.service.default_user_id(&actor)?;
    let enabled_administrators = {
        let service = state.service.clone();
        let actor = actor.clone();
        blocking(move || service.enabled_administrators(&actor)).await?
    };
    let reminder = if let Some(settings) = &state.backup_reminder {
        let settings = settings.clone();
        let service = state.service.clone();
        let actor = actor.clone();
        Some(blocking(move || service.backup_reminder(&actor, &settings)).await?)
    } else {
        None
    };

    Ok(Json(ServerSettingsView {
        default_user_id,
        current_user_id: actor.user_id,
        exposure: state.exposure,
        multi_user: state.multi_user,
        server_id: state.pairing.server_id,
        ingress: format!("{:?}", state.ingress),
        backup_reminder: reminder,
        enabled_administrators,
        file: state.file_settings.as_ref().clone(),
    }))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog-sources", responses((status = 200, body = Vec<CatalogSourceView>), (status = 403)))]
async fn catalog_sources(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<CatalogSourceView>>> {
    let actor = principal(&state, &headers).await?;
    state.service.require_administrator(&actor)?;
    Ok(Json(state.catalog_sources.as_ref().clone()))
}

#[derive(Deserialize)]
struct SnapshotPageQuery {
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<CatalogSnapshotStatus>), (status = 400), (status = 403)))]
async fn curation_catalog_snapshots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(query): Query<SnapshotPageQuery>,
) -> ApiResult<Json<Page<CatalogSnapshotStatus>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid snapshot cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .curation_catalog_snapshots(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/admin/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<CatalogSnapshotStatus>), (status = 400), (status = 403)))]
async fn catalog_snapshots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(query): Query<SnapshotPageQuery>,
) -> ApiResult<Json<Page<CatalogSnapshotStatus>>> {
    let actor = principal(&state, &headers).await?;
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid snapshot cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .catalog_snapshots(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct CatalogImportRequest {
    source: String,
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = CatalogImportRequest, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 409)))]
async fn import_catalog_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<CatalogImportRequest>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state.service.import_catalog_snapshot(
            &actor,
            ImportCatalogSnapshotCommand {
                collection_id: id,
                provider: ModuleId(collector_providers::LOCAL_DAT_PROVIDER_ID.into()),
                source: input.source,
            },
            &context,
        )
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header), collector_app::DatUploadMetadata), request_body(content = String, content_type = "application/octet-stream"), responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 409), (status = 413)))]
async fn upload_catalog_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(metadata): Query<collector_app::DatUploadMetadata>,
    request: Request,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    state.service.validate_dat_upload(&actor, id, &metadata)?;
    let _slot = state
        .catalog_upload_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            Error::Unavailable("Another DAT upload is in progress; try again shortly.".into())
        })?;
    let bytes = match dat_body(request.into_body(), collector_app::MAX_DAT_UPLOAD_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return Ok(error.into_response()),
    };
    let job_id = blocking(move || {
        state
            .service
            .upload_dat_catalog(&actor, id, metadata, &bytes, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/items/{id}/identify-game", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = Vec<JobId>), (status = 403), (status = 409)))]
async fn identify_game_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<(StatusCode, Json<Vec<JobId>>)> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(blocking(move || state.service.identify_game_entry(&actor, id, &context)).await?),
    ))
}

/// Browser batch of binary DAT/ZIP uploads; parsing uses bounded multipart chunks.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
struct CatalogUploadForm {
    #[schema(value_type=Vec<String>, format=Binary)]
    files: Vec<String>,
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload/inspect", params(("id" = CollectionId, Path)), request_body(content = CatalogUploadForm, content_type = "multipart/form-data"), responses((status = 200, body = collector_app::CatalogUploadPreview), (status = 400), (status = 403), (status = 413)))]
async fn inspect_catalog_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    request: Request,
) -> ApiResult<Json<collector_app::CatalogUploadPreview>> {
    let actor = principal(&state, &headers).await?;
    let service = state.service.clone();
    let authorized = actor.clone();
    blocking(move || service.authorize_game_catalog_upload(&authorized, id)).await?;
    let _slot = state
        .catalog_upload_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Other catalog uploads are in progress".into()))?;
    let multipart = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/form-data"));
    let mut files = vec![];
    if multipart {
        let mut form = Multipart::from_request(request, &state)
            .await
            .map_err(|_| Error::Invalid("Invalid catalog batch".into()))?;
        let mut total = 0usize;
        while let Some(mut field) = form
            .next_field()
            .await
            .map_err(|_| Error::Invalid("Invalid catalog batch field".into()))?
        {
            if files.len() >= 128 {
                return Err(Error::Invalid("Batch exceeds 128 uploaded files".into()).into());
            }
            let name = field.file_name().unwrap_or("Uploaded DAT").to_owned();
            let mut data = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|_| Error::Invalid("Catalog upload read failed".into()))?
            {
                total = total.checked_add(chunk.len()).ok_or(Error::Conflict)?;
                if data.len() + chunk.len() > collector_app::MAX_DAT_UPLOAD_BYTES
                    || total > 512 * 1024 * 1024
                {
                    return Err(Error::Invalid("Upload too large".into()).into());
                }
                data.extend_from_slice(&chunk);
            }
            files.push((name, data));
        }
    } else {
        let bytes = axum::body::to_bytes(request.into_body(), collector_app::MAX_DAT_UPLOAD_BYTES)
            .await
            .map_err(|_| Error::Invalid("Upload files up to 64 MiB each".into()))?;
        files.push(("Uploaded DAT".into(), bytes.to_vec()));
    }
    Ok(Json(
        blocking(move || {
            let _slot = _slot;
            state.service.inspect_catalog_batch(&actor, id, files)
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload/accept", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::UploadedDatCatalog, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403)))]
async fn accept_catalog_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(upload): Json<collector_app::UploadedDatCatalog>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job = blocking(move || {
        state
            .service
            .import_uploaded_catalog(&actor, id, upload, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job})),
    ))
}

#[utoipa::path(put, path = "/api/v1/admin/collections/{id}/catalog-snapshots/{snapshot_id}/active", params(("id" = CollectionId, Path), ("snapshot_id" = SnapshotId, Path), ("Idempotency-Key" = String, Header)), request_body = ActivateCatalogSnapshotCommand, responses((status = 200, body = CatalogSnapshotStatus), (status = 400), (status = 403), (status = 404), (status = 409)))]
async fn activate_catalog_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, snapshot_id)): Path<(CollectionId, SnapshotId)>,
    Json(input): Json<ActivateCatalogSnapshotCommand>,
) -> ApiResult<Json<CatalogSnapshotStatus>> {
    if input.snapshot_id != snapshot_id {
        return Err(Error::Invalid("snapshot path and body identities differ".into()).into());
    }
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .activate_catalog_snapshot(&actor, id, snapshot_id, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    administrator: bool,
}
#[utoipa::path(post, path = "/api/v1/admin/users", params(("Idempotency-Key" = String, Header)), request_body = NewUser, responses((status = 200, body = serde_json::Value), (status = 400, description = "Account creation is disabled in single-user mode"), (status = 403), (status = 409)))]
async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<NewUser>,
) -> ApiResult<Json<serde_json::Value>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    let id = blocking(move || {
        state.service.create_user(
            &actor,
            &input.username,
            &input.password,
            input.administrator,
            state.multi_user,
            &context,
        )
    })
    .await?;
    Ok(Json(serde_json::json!({"user_id":id})))
}
#[derive(Deserialize, utoipa::IntoParams)]
struct AccountsQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/admin/users", params(AccountsQuery), responses((status = 200, body = Page<AccountView>), (status = 401), (status = 403)))]
async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AccountsQuery>,
) -> ApiResult<Json<Page<AccountView>>> {
    let actor = authenticated(&state, &headers).await?;
    Ok(Json(state.service.accounts(
        &actor,
        query.search.as_deref().unwrap_or(""),
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
    )?))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AccountChange {
    expected_revision: Revision,
    display_name: String,
    enabled: bool,
    administrator: bool,
}

#[utoipa::path(put, path = "/api/v1/admin/users/{id}", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = AccountChange, responses((status = 200, body = AccountView), (status = 401), (status = 403), (status = 409)))]
async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<AccountChange>,
) -> ApiResult<Json<AccountView>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_account(
                &actor,
                AccountUpdate {
                    user: id,
                    expected_revision: input.expected_revision,
                    display_name: input.display_name,
                    enabled: input.enabled,
                    administrator: input.administrator,
                },
                &context,
            )
        })
        .await?,
    ))
}

/// Every collection one account has a role in, with that role.
/// Server administrators only.
#[utoipa::path(get, path = "/api/v1/admin/users/{id}/access", params(("id" = UserId, Path)), responses((status = 200, body = collector_app::AccountAccess), (status = 401), (status = 403), (status = 404)))]
async fn account_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<UserId>,
) -> ApiResult<Json<collector_app::AccountAccess>> {
    let actor = principal(&state, &headers).await?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || state.service.account_access(&actor, id, administration)).await?,
    ))
}

/// Change or remove one account's role in one or more collections it
/// already has access to. Every change is made, or none is: a refusal for
/// one collection (`last_owner`, `revision_conflict`) changes nothing.
#[utoipa::path(put, path = "/api/v1/admin/users/{id}/access", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::ChangeAccountAccess, responses((status = 200, body = collector_app::AccountAccess), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
async fn change_account_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<collector_app::ChangeAccountAccess>,
) -> ApiResult<Json<collector_app::AccountAccess>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_account_access(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct PasswordReset {
    expected_revision: Revision,
    password: String,
}

/// An administrator sets another account's password. That account is
/// signed out of every browser and app; its passkeys and recovery codes keep
/// working. Your own password is changed under /security/password instead.
#[utoipa::path(put, path = "/api/v1/admin/users/{id}/password", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = PasswordReset, responses((status = 200, body = AccountView), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
async fn reset_user_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<PasswordReset>,
) -> ApiResult<Json<AccountView>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.reset_account_password(
                &actor,
                id,
                input.expected_revision,
                &input.password,
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/admin/default-user/{id}", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
async fn reassign_default_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<UserId>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || state.service.reassign_default(&actor, id, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/admin/collections", params(("Idempotency-Key" = String, Header)), request_body = CreateCollectionCommand, responses((status = 200, body = Collection), (status = 403), (status = 409)))]
async fn create_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CreateCollectionCommand>,
) -> ApiResult<Json<Collection>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.create_collection(&actor, input, &context)).await?,
    ))
}

/// Whether administration pages and APIs are served on the listener this
/// request arrived on. Administrators may also manage collections they hold
/// no role in only there.
fn administration_reachable(state: &AppState) -> bool {
    state
        .exposure
        .allows(state.ingress, Surface::Administration)
}

#[utoipa::path(get, path = "/api/v1/managed-collections", responses((status = 200, body = collector_app::ManagedCollections), (status = 401)))]
async fn managed_collections(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<collector_app::ManagedCollections>> {
    let actor = principal(&state, &headers).await?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || state.service.managed_collections(&actor, administration)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/collections/{id}/name", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::RenameCollectionCommand, responses((status = 200, body = collector_app::ManagedCollection), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
async fn rename_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::RenameCollectionCommand>,
) -> ApiResult<Json<collector_app::ManagedCollection>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .rename_collection(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collections/{id}/delete", params(("id" = CollectionId, Path)), request_body = collector_app::DeleteCollectionCommand, responses((status = 200, body = collector_app::CollectionDeletionResult), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
async fn delete_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::DeleteCollectionCommand>,
) -> ApiResult<Json<collector_app::CollectionDeletionResult>> {
    let actor = authenticated(&state, &headers).await?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .delete_collection(&actor, id, input, administration)
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/deletion", params(("id" = CollectionId, Path)), responses((status = 200, body = collector_app::CollectionDeletionPreview), (status = 401), (status = 403), (status = 404)))]
async fn collection_deletion_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<collector_app::CollectionDeletionPreview>> {
    let actor = principal(&state, &headers).await?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .collection_deletion_preview(&actor, id, administration)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collections/{id}/work/cancel", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::CancelCollectionWorkCommand, responses((status = 200, body = collector_app::CollectionDeletionPreview), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
async fn cancel_collection_work(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::CancelCollectionWorkCommand>,
) -> ApiResult<Json<collector_app::CollectionDeletionPreview>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .cancel_collection_work(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct Grant {
    collection_id: CollectionId,
    user_id: UserId,
    role: Role,
}
#[utoipa::path(post, path = "/api/v1/admin/grants", params(("Idempotency-Key" = String, Header)), request_body = Grant, responses((status = 204), (status = 403), (status = 409)))]
async fn grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Grant>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || {
        state.service.grant(
            &actor,
            input.collection_id,
            input.user_id,
            input.role,
            &context,
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::IntoParams)]
struct GrantsQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/grants", params(("id" = CollectionId, Path), GrantsQuery), responses((status = 200, body = Page<GrantView>), (status = 401), (status = 403)))]
async fn collection_grants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(query): Query<GrantsQuery>,
) -> ApiResult<Json<Page<GrantView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(state.service.grants(
        &actor,
        id,
        query.search.as_deref().unwrap_or(""),
        query.cursor.as_deref(),
        query.limit.unwrap_or(50),
    )?))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct GrantChange {
    expected_revision: Revision,
    role: Role,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path)), responses((status = 200, body = Option<GrantView>), (status = 401), (status = 403), (status = 404)))]
async fn get_collection_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, username)): Path<(CollectionId, String)>,
) -> ApiResult<Json<Option<GrantView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        state.service.grant_for_username(&actor, id, &username)?,
    ))
}

#[utoipa::path(put, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path), ("Idempotency-Key" = String, Header)), request_body = GrantChange, responses((status = 200, body = GrantView), (status = 401), (status = 403), (status = 409)))]
async fn set_collection_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, username)): Path<(CollectionId, String)>,
    Json(input): Json<GrantChange>,
) -> ApiResult<Json<GrantView>> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    let grant = blocking(move || {
        state.service.set_grant(
            &actor,
            id,
            &username,
            input.expected_revision,
            Some(input.role),
            &context,
        )
    })
    .await?
    .ok_or(Error::Storage("grant update returned no record".into()))?;
    Ok(Json(grant))
}

#[utoipa::path(delete, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
async fn remove_collection_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, username)): Path<(CollectionId, String)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || {
        state.service.set_grant(
            &actor,
            id,
            &username,
            query.expected_revision,
            None,
            &context,
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/admin/reindex", params(("Idempotency-Key" = String, Header)), responses((status = 204), (status = 403), (status = 409)))]
async fn reindex(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<StatusCode> {
    let actor = authenticated(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || state.service.reindex(&actor, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/admin/inboxes", responses((status = 200, body = Vec<String>), (status = 403)))]
async fn inboxes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Vec<String>>> {
    state
        .service
        .require_administrator(&principal(&state, &headers).await?)?;
    Ok(Json(state.inboxes.keys().cloned().collect()))
}
#[derive(Deserialize, utoipa::ToSchema)]
struct InboxImport {
    item_id: ItemId,
    expected_revision: Revision,
    package: String,
}
#[utoipa::path(post, path = "/api/v1/admin/inboxes/{name}/import", params(("name" = String, Path), ("Idempotency-Key" = String, Header)), request_body = InboxImport, responses((status = 202, body = serde_json::Value), (status = 403), (status = 409)))]
async fn import_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(input): Json<InboxImport>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    state
        .service
        .authorize_import(&actor, input.item_id, input.expected_revision)?;
    if input.package.is_empty()
        || input.package.contains(['/', '\\'])
        || matches!(input.package.as_str(), "." | "..")
        || collector_app::is_intake_housekeeping(&input.package, true)
    {
        return Err(Error::Invalid("select a direct inbox file or directory".into()).into());
    }
    let root = state.inboxes.get(&name).ok_or(Error::NotFound)?.clone();
    let source = root.join(&input.package);
    let source = blocking(move || {
        let root = std::fs::canonicalize(root).map_err(|e| Error::Storage(e.to_string()))?;
        let path = std::fs::canonicalize(&source).map_err(|e| Error::Storage(e.to_string()))?;
        if !path.starts_with(root)
            || std::fs::symlink_metadata(source)
                .map_err(|e| Error::Storage(e.to_string()))?
                .file_type()
                .is_symlink()
        {
            return Err(Error::Forbidden);
        }
        Ok(path)
    })
    .await?;
    let files = {
        let source = source.clone();
        blocking(move || Store::inventory_directory(&source)).await?
    };
    let collection_id = state
        .service
        .item_presented(&actor, input.item_id)?
        .collection_id;
    let import = state.service.create_provisional_import(
        &actor,
        CreateImportCommand {
            collection_id,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Inbox,
                label: Some(name),
                package_name: input.package,
            },
            files,
            association: CaptureAssociation {
                item_id: Some(input.item_id),
                ..Default::default()
            },
            expected_item_revision: Some(input.expected_revision),
        },
        &context,
    )?;
    let source_locator = source
        .to_str()
        .ok_or_else(|| Error::Invalid("inbox source path must be UTF-8".into()))?;
    let job_id =
        state
            .service
            .enqueue_inbox_import_staging(&actor, import.id, source_locator, &context)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"import_id":import.id,"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(get,path="/api/v1/work",params(WorkQuery),responses((status=200,body=Page<WorkEntry>),(status=403),(status=422)))]
async fn work_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WorkQuery>,
) -> ApiResult<Json<Page<WorkEntry>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.work_history(&actor, query)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/work/entry",request_body=WorkTarget,responses((status=200,body=WorkEntry),(status=403),(status=404)))]
async fn work_history_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(target): Json<WorkTarget>,
) -> ApiResult<Json<WorkEntry>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.work_history_entry(&actor, &target)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/work",request_body=WorkHistoryCommand,params(("Idempotency-Key"=String,Header)),responses((status=204),(status=403),(status=409),(status=422)))]
async fn change_work_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<WorkHistoryCommand>,
) -> ApiResult<StatusCode> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    blocking(move || state.service.change_work_history(&actor, command, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post,path="/api/v1/work/jobs",request_body=WorkJobsQuery,responses((status=200,body=Page<WorkJobView>),(status=403),(status=404)))]
async fn work_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(query): Json<WorkJobsQuery>,
) -> ApiResult<Json<Page<WorkJobView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.work_jobs(&actor, query)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/collections/{collection}/lists",params(("collection"=CollectionId,Path),("search"=Option<String>,Query),("cursor"=Option<CollectionListId>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::CollectionListSummary>),(status=403)))]
async fn collection_lists(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Query(query): Query<collector_app::CollectionListsQuery>,
) -> ApiResult<Json<Page<collector_app::CollectionListSummary>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.collection_lists(&actor, collection, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/collections/{collection}/lists/{list}",params(("collection"=CollectionId,Path),("list"=CollectionListId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=collector_app::CollectionListView),(status=403),(status=404),(status=409)))]
async fn collection_list_view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, list)): Path<(CollectionId, CollectionListId)>,
    Query(query): Query<collector_app::ListEntriesQuery>,
) -> ApiResult<Json<collector_app::CollectionListView>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .collection_list_view(&actor, collection, list, query)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/collections/{collection}/lists",params(("collection"=CollectionId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::CreateCollectionList,responses((status=200,body=collector_app::CollectionListSummary),(status=400),(status=403),(status=409)))]
async fn create_collection_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Json(command): Json<collector_app::CreateCollectionList>,
) -> ApiResult<Json<collector_app::CollectionListSummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .create_collection_list(&actor, collection, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(put,path="/api/v1/collections/{collection}/lists/{list}",params(("collection"=CollectionId,Path),("list"=CollectionListId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::UpdateCollectionList,responses((status=200,body=collector_app::CollectionListSummary),(status=400),(status=403),(status=404),(status=409)))]
async fn update_collection_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, list)): Path<(CollectionId, CollectionListId)>,
    Json(command): Json<collector_app::UpdateCollectionList>,
) -> ApiResult<Json<collector_app::CollectionListSummary>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_collection_list(&actor, collection, list, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{item}/captures/{capture}/purchase", params(("item" = ItemId, Path), ("capture" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::UpdateDigitalPurchase, responses((status = 200, body = collector_app::PresentedCapture), (status = 400), (status = 403), (status = 404), (status = 409)))]
async fn update_digital_purchase(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((item, capture)): Path<(ItemId, CaptureId)>,
    Json(command): Json<collector_app::UpdateDigitalPurchase>,
) -> ApiResult<Json<collector_app::PresentedCapture>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_digital_purchase(&actor, item, capture, command, &context)
        })
        .await?,
    ))
}

fn same_upload_inventory(
    actual: &[collector_app::UploadFile],
    reviewed: &[collector_app::UploadFile],
) -> bool {
    let by_name = actual
        .iter()
        .map(|file| (file.name.as_str(), file))
        .collect::<std::collections::BTreeMap<_, _>>();
    actual.len() == reviewed.len()
        && reviewed.iter().all(|file| {
            by_name
                .get(file.name.as_str())
                .is_some_and(|actual| actual.bytes == file.bytes && actual.sha256 == file.sha256)
        })
}

#[utoipa::path(get, path="/api/v1/admin/audio-connection", responses((status=200,body=collector_app::AudioConnectionSettings),(status=403)))]
async fn audio_connection_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<collector_app::AudioConnectionSettings>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .audio_connection_settings(&actor, state.remote_media_allowed)
        })
        .await?,
    ))
}
#[utoipa::path(put, path="/api/v1/admin/audio-connection", request_body=collector_app::UpdateAudioConnectionSettings, responses((status=200,body=collector_app::AudioConnectionSettings),(status=403),(status=409)))]
async fn update_audio_connection_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::UpdateAudioConnectionSettings>,
) -> ApiResult<Json<collector_app::AudioConnectionSettings>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_audio_connection_settings(
                &actor,
                state.remote_media_allowed,
                command,
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path="/api/v1/admin/workers", responses((status=200,body=collector_app::WorkerSettings),(status=403)))]
async fn worker_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<collector_app::WorkerSettings>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.worker_settings(&actor)).await?,
    ))
}
#[utoipa::path(put, path="/api/v1/admin/workers", request_body=collector_app::UpdateWorkerSettings,responses((status=200,body=collector_app::WorkerSettings),(status=403),(status=409)))]
async fn update_worker_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<collector_app::UpdateWorkerSettings>,
) -> ApiResult<Json<collector_app::WorkerSettings>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_worker_settings(&actor, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/collections/{id}/cd-settings",params(("id"=CollectionId,Path)),responses((status=200,body=collector_app::CdLibrarySettings),(status=403)))]
async fn cd_library_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<collector_app::CdLibrarySettings>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.cd_library_settings(&actor, id)).await?,
    ))
}
#[utoipa::path(put,path="/api/v1/collections/{id}/cd-settings",params(("id"=CollectionId,Path)),request_body=collector_app::UpdateCdLibrarySettings,responses((status=200,body=collector_app::CdLibrarySettings),(status=403),(status=409)))]
async fn update_cd_library_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(command): Json<collector_app::UpdateCdLibrarySettings>,
) -> ApiResult<Json<collector_app::CdLibrarySettings>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_cd_library_settings(&actor, id, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/items/{id}/accuraterip-check",params(("id"=ItemId,Path)),request_body=collector_app::CheckAccurateRip,responses((status=202,body=JobAccepted),(status=403)))]
async fn check_accuraterip(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::CheckAccurateRip>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .check_accuraterip(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

#[utoipa::path(get,path="/api/v1/items/{id}/accuraterip-checks",params(("id"=ItemId,Path)),responses((status=200,body=Vec<collector_app::AccurateRipCheckView>),(status=403)))]
async fn accuraterip_checks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::AccurateRipCheckView>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.accuraterip_checks(&actor, id)).await?,
    ))
}

#[cfg(test)]
mod playback_read_tests {
    use super::*;
    use std::io::{self, Cursor, Read, Seek};
    struct NoTail {
        inner: Cursor<Vec<u8>>,
    }
    impl Read for NoTail {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.inner.position() >= 8 {
                return Err(io::Error::other("tail must not be read"));
            }
            let n = buf.len().min((8 - self.inner.position()) as usize);
            self.inner.read(&mut buf[..n])
        }
    }
    impl Seek for NoTail {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.inner.seek(pos)
        }
    }
    #[tokio::test]
    async fn playback_range_never_verifies_or_reads_the_unrequested_tail() {
        let resource = MediaResource {
            visibility: Visibility::Shared,
            reader: Box::new(NoTail {
                inner: Cursor::new(vec![7; 1024 * 1024]),
            }),
            length: 1024 * 1024,
            media_type: "audio/flac".into(),
            digest: Digest::sha256(b"different recorded bytes"),
            download_name: "track.flac".into(),
        };
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, "bytes=0-7".parse().unwrap());
        let response = file_response(resource, headers)
            .await
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 8)
                .await
                .unwrap()
                .as_ref(),
            &[7; 8]
        );
    }
    #[tokio::test]
    async fn truncated_playback_body_is_an_error_not_a_successful_short_file() {
        let resource = MediaResource {
            visibility: Visibility::Shared,
            reader: Box::new(Cursor::new(vec![7; 8])),
            length: 16,
            media_type: "audio/flac".into(),
            digest: Digest::sha256(b"recorded"),
            download_name: "track.flac".into(),
        };
        let response = file_response(resource, HeaderMap::new())
            .await
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "16");
        assert!(
            axum::body::to_bytes(response.into_body(), 32)
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
mod upload_failure_tests {
    use super::*;
    #[tokio::test]
    async fn dat_body_limits_are_distinct_from_interruption_and_accept_exact_bounds() {
        assert_eq!(dat_body(Body::from("1234"), 4).await.unwrap(), b"1234");
        assert_eq!(
            dat_body(Body::from("12345"), 4)
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let body = Body::from_stream(futures_util::stream::iter(vec![
            Ok(axum::body::Bytes::from_static(b"12")),
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "fixture interruption",
            )),
        ]));
        let response = dat_body(body, 4).await.unwrap_err().into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[cfg(test)]
mod bearer_failure_tests {
    use super::*;
    #[test]
    fn operational_native_failure_cannot_be_hidden_by_browser_fallback() {
        let result = bearer_authentication(
            Err(Error::Storage("fixture credential query failed".into())),
            || panic!("storage failure tried a different credential kind"),
        );
        assert!(matches!(result, Err(Error::Storage(_))));
        let result =
            bearer_authentication(Err(Error::Unauthenticated), || Err(Error::Unauthenticated));
        assert!(matches!(result, Err(Error::Unauthenticated)));
    }
}

#[derive(Deserialize)]
struct VideoCaptureQuery {
    cursor: Option<CaptureId>,
    limit: Option<u16>,
}
#[utoipa::path(get, path="/api/v1/collections/{collection}/captures", params(("collection"=CollectionId,Path),("cursor"=Option<CaptureId>,Query),("limit"=Option<u16>,Query)), responses((status=200,body=Page<collector_app::CaptureSummary>),(status=403)))]
async fn video_captures(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Query(query): Query<VideoCaptureQuery>,
) -> ApiResult<Json<Page<collector_app::CaptureSummary>>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .captures_page(&actor, collection, query.cursor, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/captures/{id}",params(("id"=CaptureId,Path)),responses((status=200,body=collector_app::PresentedCapture),(status=403),(status=404)))]
async fn video_capture(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
) -> ApiResult<Json<collector_app::PresentedCapture>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || state.service.video_capture(&actor, id)).await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct UpdateVideoCapture {
    expected_revision: Revision,
    command: collector_app::SaveCaptureCommand,
}
#[utoipa::path(put,path="/api/v1/captures/{id}",params(("id"=CaptureId,Path),("Idempotency-Key"=String,Header)),request_body=UpdateVideoCapture,responses((status=200,body=collector_app::PresentedCapture),(status=403),(status=404),(status=409)))]
async fn update_video_capture(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<UpdateVideoCapture>,
) -> ApiResult<Json<collector_app::PresentedCapture>> {
    let actor = principal(&state, &headers).await?;
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .save_video_capture(&actor, id, input.command, input.expected_revision, &context)
                .map(Into::into)
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/captures/{id}/representations/{representation}/{index}",params(("id"=CaptureId,Path),("representation"=RepresentationId,Path),("index"=usize,Path)),responses((status=200,content_type="application/octet-stream"),(status=206),(status=403),(status=404),(status=416)))]
async fn video_capture_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, representation, index)): Path<(CaptureId, RepresentationId, usize)>,
) -> ApiResult<Response> {
    let actor = principal(&state, &headers).await?;
    media_connection_allowed(&state, "Remote playback is disabled")?;
    let resource = blocking(move || {
        state
            .service
            .capture_file(&actor, id, representation, index)
    })
    .await?;
    file_response(resource, headers).await
}

#[utoipa::path(post,path="/api/v1/collections/{collection}/inboxes/{label}/discover-video",params(("collection"=CollectionId,Path),("label"=String,Path)),request_body=StageInboxImport,responses((status=200,body=collector_app::DiscoveredIngestPlan),(status=403),(status=409)))]
async fn discover_video_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((collection, label)): Path<(CollectionId, String)>,
    Json(input): Json<StageInboxImport>,
) -> ApiResult<Json<collector_app::DiscoveredIngestPlan>> {
    let actor = principal(&state, &headers).await?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .authorize(&actor, collection, Action::Curate)?;
            if !state.service.inbox_accepts_selected_files(collection)? {
                return Err(Error::NotFound);
            }
            let source = ImportSourceSummary {
                kind: ImportSourceKind::Inbox,
                label: Some(label),
                package_name: input.package,
            };
            let (_, files) = resolve_inbox_package(&state, &source, true)?;
            state
                .service
                .discover_inbox_packages(&actor, collection, source, files)
        })
        .await?,
    ))
}

#[cfg(test)]
mod server_folder_presence_tests {
    use super::*;

    // Storage lists an import's server folder files only while they are
    // there, and removing files already gone says so instead of failing with
    // a filesystem error.
    #[test]
    fn server_folder_files_count_as_present_only_while_they_exist() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("drop");
        std::fs::create_dir_all(folder.join("Album")).unwrap();
        std::fs::write(folder.join("single.flac"), b"x").unwrap();
        let inboxes =
            std::collections::BTreeMap::from([("Music drop".to_string(), folder.clone())]);
        let id = ImportId::new();
        let source = |label: &str, name: &str| ImportSourceSummary {
            kind: ImportSourceKind::Inbox,
            label: Some(label.into()),
            package_name: name.into(),
        };
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "single.flac")
        ));
        // Removed by hand: gone.
        std::fs::remove_dir_all(folder.join("Album")).unwrap();
        assert!(!inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        // An interrupted removal left its recovery folder: still there.
        std::fs::create_dir_all(folder.join(format!(".collector-cleanup-{id}/package"))).unwrap();
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        assert!(!inbox_package_present(
            &inboxes,
            ImportId::new(),
            &source("Music drop", "Album")
        ));
        // A server folder no longer configured, or a name outside it.
        assert!(!inbox_package_present(
            &inboxes,
            id,
            &source("Old drop", "single.flac")
        ));
        for name in ["", ".", "..", "../drop", "a/b"] {
            assert!(!inbox_package_present(
                &inboxes,
                id,
                &source("Music drop", name)
            ));
        }
    }
}
