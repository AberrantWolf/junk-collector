use crate::*;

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
    pub(crate) artwork_preview_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) catalog_upload_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) music_export_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) audio_prepare_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) live_audio_slots: Arc<music_stream::LiveSlots>,
    pub audio_cache: Arc<collector_providers::audio_cache::AudioCacheCoordinator>,
    pub audio_prefetch: Arc<collector_providers::audio_cache::AudioPrefetchWorker>,
    pub(crate) audio_cache_admin_lock: Arc<std::sync::Mutex<()>>,
    pub audio_cache_defaults: collector_app::AudioCachePolicy,
    pub live_audio_ffmpeg: std::path::PathBuf,
}
impl AppState {
    pub fn new(store: Arc<Store>, pairing: Pairing) -> Self {
        Self::new_with_registry(store, pairing, Arc::new(Registry::builtins()))
    }

    pub fn new_with_registry(store: Arc<Store>, pairing: Pairing, modules: Arc<Registry>) -> Self {
        let cache_dir = store
            .state_dir()
            .join(collector_app::DEFAULT_AUDIO_CACHE_DIR);
        Self::try_new_with_audio_cache(
            store,
            pairing,
            modules,
            &cache_dir,
            collector_app::AudioCachePolicy::default(),
        )
        .expect("initialize default audio conversion cache")
    }

    /// Construct `AppState` opening the conversion cache once at the validated
    /// `cache_dir` with `audio_cache_defaults`, avoiding premature eviction or
    /// creating unused directories inside `state/`.
    pub fn try_new_with_audio_cache(
        store: Arc<Store>,
        pairing: Pairing,
        modules: Arc<Registry>,
        cache_dir: &std::path::Path,
        audio_cache_defaults: collector_app::AudioCachePolicy,
    ) -> collector_core::Result<Self> {
        let service = CollectionService::new(store.clone(), modules)
            .with_catalog_uploads(store.clone())
            .with_backup_history(store.clone())
            .with_purchase_inbox(store.clone());
        let effective = service.audio_cache_policy(audio_cache_defaults)?;
        let cache_store = collector_providers::audio_cache::AudioCacheStore::open(
            cache_dir,
            effective.max_bytes,
        )?;
        let audio_cache = Arc::new(
            collector_providers::audio_cache::AudioCacheCoordinator::new(
                cache_store,
                collector_providers::audio_cache::CoordinatorLimits::default(),
            ),
        );
        let audio_prefetch = Arc::new(collector_providers::audio_cache::AudioPrefetchWorker::new(
            (*audio_cache).clone(),
        ));
        audio_prefetch.set_enabled(effective.policy().effective_tracks_ahead() > 0);
        Ok(Self {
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
            audio_prepare_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            live_audio_slots: Arc::default(),
            audio_cache,
            audio_prefetch,
            audio_cache_admin_lock: Arc::new(std::sync::Mutex::new(())),
            audio_cache_defaults,
            live_audio_ffmpeg: "ffmpeg".into(),
            passkeys: passkeys::Configuration::Disabled(passkeys::UnavailableReason::NotConfigured),
        })
    }

    /// Run startup upgrade migration moving any legacy server-made saved extra
    /// formats from archive captures into `self.audio_cache`, settling leftover
    /// preparation jobs/batches/intents, and enforcing the cache size limit.
    pub fn migrate_saved_derivatives_on_startup(
        &self,
    ) -> collector_core::Result<collector_store::DerivativeMigrationReport> {
        let cache_store = self.audio_cache.store();
        let max_bytes = cache_store.max_bytes()?;
        let report = self.store.migrate_saved_derivatives(max_bytes, |entry| {
            let (key, media_type) = match self.service.migrated_derivative_cache_key(
                entry.collection_id,
                entry.source_representation_id,
                &entry.recipe,
                &entry.profile,
            ) {
                Ok(Some(pair)) => pair,
                Ok(None) => return collector_store::DerivativeImportOutcome::DiscardedStale,
                Err(err) => {
                    return collector_store::DerivativeImportOutcome::SkippedWithWarning(
                        err.to_string(),
                    );
                }
            };
            match cache_store.contains(&key) {
                Ok(true) => return collector_store::DerivativeImportOutcome::AlreadyCached,
                Ok(false) => {}
                Err(err) => {
                    return collector_store::DerivativeImportOutcome::SkippedWithWarning(
                        err.to_string(),
                    );
                }
            }
            match cache_store.import_file(&key, &entry.payload_path, media_type, entry.last_used_ns)
            {
                Ok(_) => collector_store::DerivativeImportOutcome::Imported,
                Err(err) => {
                    collector_store::DerivativeImportOutcome::SkippedWithWarning(err.to_string())
                }
            }
        })?;
        if report.files_migrated > 0 {
            cache_store.enforce_limit()?;
        }
        Ok(report)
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
pub(crate) const CLEANUP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// The longest wait between tries at a deletion whose clean-up keeps failing.
pub(crate) const ENTRY_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(600);

/// When each unfinished entry deletion is next tried, and how long it waited
/// last. A newly seen one is tried at once; one that fails again waits twice
/// as long each time, up to `ENTRY_RETRY_MAX`.
#[derive(Default)]
pub(crate) struct EntryRetries(
    HashMap<collector_core::ItemId, (std::time::Instant, std::time::Duration)>,
);

impl EntryRetries {
    /// Keep only `saved` and return those due at `now`, in `saved` order.
    pub(crate) fn due(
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

    pub(crate) fn settled(&mut self, id: collector_core::ItemId) {
        self.0.remove(&id);
    }

    pub(crate) fn failed(&mut self, id: collector_core::ItemId, now: std::time::Instant) {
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
    let recovery_interval = recovery_interval();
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
            tokio::time::sleep(recovery_interval).await;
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

/// How often recovery, automatic album grouping and metadata upkeep run.
/// Debug builds let browser journeys shorten it with
/// `JUNK_COLLECTOR_TEST_RECOVERY_INTERVAL_MS`, so a journey doesn't spend most
/// of its time waiting for the next pass. It changes only how soon a pass runs,
/// not what a pass does. Release builds never read it.
pub(crate) fn recovery_interval() -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(millis) = std::env::var("JUNK_COLLECTOR_TEST_RECOVERY_INTERVAL_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|millis| (50..=5000).contains(millis))
    {
        return std::time::Duration::from_millis(millis);
    }
    std::time::Duration::from_secs(5)
}
