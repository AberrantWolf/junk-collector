//! Single-flight coordinator, concurrency caps, and uncached fallback mode.
use super::{
    progressive::{
        InterestTracker, ProgressSnapshot, ProgressStatus, ProgressiveReader, ProgressiveWriter,
    },
    store::{AudioCacheStore, PinnedCacheEntry},
};
use collector_app::{AudioCacheStats, CacheKey};
use collector_core::{Error, Result};
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, watch};

/// Foreground requests (playback, downloads) vs low-priority tracks-ahead prefetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionPriority {
    Foreground,
    Background,
}

/// Concurrency limits and idle grace policy for the conversion cache coordinator.
#[derive(Clone, Copy, Debug)]
pub struct CoordinatorLimits {
    pub foreground_slots: usize,
    pub background_slots: usize,
    pub uncached_slots: usize,
    /// Short grace window before cancelling a cached foreground conversion when
    /// active readers drop to zero, so sequential browser `Range` requests
    /// (Safari `bytes=0-1` probe, seek re-requests) attach to the same encode.
    pub foreground_grace: Duration,
}

impl Default for CoordinatorLimits {
    fn default() -> Self {
        Self {
            foreground_slots: 8,
            background_slots: 2,
            uncached_slots: 8,
            foreground_grace: Duration::from_millis(1500),
        }
    }
}

/// Context passed into a conversion producer task.
pub struct ProducerContext {
    pub writer: ProgressiveWriter,
    pub interest: Arc<InterestTracker>,
}

/// Result of acquiring a cache key for reading/streaming.
pub enum AcquireOutcome {
    /// Entry was already finalized in the cache and is now pinned.
    Ready(Arc<PinnedCacheEntry>),
    /// Conversion is in progress (either newly started or attached via single-flight).
    InProgress(ProgressiveReader),
}

type ProducerFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

struct InFlightEntry {
    media_type: String,
    watch: watch::Receiver<ProgressSnapshot>,
    interest: Arc<InterestTracker>,
    skip_cache: Arc<AtomicBool>,
}

struct FlightTable {
    enabled: bool,
    entries: HashMap<CacheKey, Arc<InFlightEntry>>,
}

struct ActiveGuard(Arc<AtomicU64>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// RAII guard marking an external foreground audio operation (such as a direct
/// `start_ms > 0` live encode or an album download) so low-priority background
/// prefetch yields until it completes.
pub struct ExternalForegroundGuard(Arc<AtomicUsize>);
impl Drop for ExternalForegroundGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct InFlightGuard {
    table: Arc<Mutex<FlightTable>>,
    key: CacheKey,
    entry: Arc<InFlightEntry>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut table) = self.table.lock()
            && table
                .entries
                .get(&self.key)
                .is_some_and(|current| Arc::ptr_eq(current, &self.entry))
        {
            table.entries.remove(&self.key);
        }
    }
}

/// Coordinates cache lookups, single-flight deduplication, concurrency limits,
/// and uncached temporary-file fallback.
#[derive(Clone)]
pub struct AudioCacheCoordinator {
    store: AudioCacheStore,
    table: Arc<Mutex<FlightTable>>,
    /// Serializes `set_max_bytes` / `clear` so `table.enabled` and
    /// `store.max_bytes` always transition in lockstep.
    admin_lock: Arc<Mutex<()>>,
    /// Monotonic counter bumped on `clear()` and `set_max_bytes(0)` so
    /// background prefetch workers discard stale pre-clear queued jobs.
    clear_generation: Arc<AtomicU64>,
    /// Gates admission of `ConversionPriority::Background` conversions under
    /// `table.lock()` so disabling `tracks_ahead` stops pending prefetches atomically.
    background_enabled: Arc<AtomicBool>,
    foreground_slots: Arc<Semaphore>,
    foreground_capacity: usize,
    background_slots: Arc<Semaphore>,
    uncached_slots: Arc<Semaphore>,
    uncached_capacity: usize,
    external_foreground: Arc<AtomicUsize>,
    foreground_grace: Duration,
    active_conversions: Arc<AtomicU64>,
}

impl AudioCacheCoordinator {
    pub fn new(store: AudioCacheStore, limits: CoordinatorLimits) -> Self {
        let enabled = store.max_bytes().map(|b| b > 0).unwrap_or(false);
        let foreground_capacity = limits.foreground_slots.max(1);
        let uncached_capacity = limits.uncached_slots.max(1);
        Self {
            store,
            table: Arc::new(Mutex::new(FlightTable {
                enabled,
                entries: HashMap::new(),
            })),
            admin_lock: Arc::new(Mutex::new(())),
            clear_generation: Arc::new(AtomicU64::new(0)),
            background_enabled: Arc::new(AtomicBool::new(true)),
            foreground_slots: Arc::new(Semaphore::new(foreground_capacity)),
            foreground_capacity,
            background_slots: Arc::new(Semaphore::new(limits.background_slots.max(1))),
            uncached_slots: Arc::new(Semaphore::new(uncached_capacity)),
            uncached_capacity,
            external_foreground: Arc::new(AtomicUsize::new(0)),
            foreground_grace: limits.foreground_grace,
            active_conversions: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn store(&self) -> &AudioCacheStore {
        &self.store
    }

    pub fn is_in_flight(&self, key: &CacheKey) -> bool {
        self.table
            .lock()
            .map(|table| table.entries.contains_key(key))
            .unwrap_or(false)
    }

    pub fn active_conversions(&self) -> u64 {
        self.active_conversions.load(Ordering::Acquire)
    }

    /// Track an external foreground audio operation (e.g. `start_ms > 0` live
    /// encode or download) so background prefetch yields while it runs.
    pub fn track_external_foreground(&self) -> ExternalForegroundGuard {
        self.external_foreground.fetch_add(1, Ordering::AcqRel);
        ExternalForegroundGuard(self.external_foreground.clone())
    }

    /// Number of foreground, uncached, or external foreground operations
    /// currently in use (used by the low-priority tracks-ahead prefetch worker
    /// to yield behind foreground work).
    pub fn foreground_in_use(&self) -> usize {
        self.foreground_capacity
            .saturating_sub(self.foreground_slots.available_permits())
            + self
                .uncached_capacity
                .saturating_sub(self.uncached_slots.available_permits())
            + self.external_foreground.load(Ordering::Acquire)
    }

    pub fn clear_generation(&self) -> u64 {
        self.clear_generation.load(Ordering::Acquire)
    }

    /// Enable or disable background conversion admission atomically under the
    /// flight lock, cancelling any background-only in-flight conversions when
    /// disabled.
    pub fn set_background_enabled(&self, enabled: bool) {
        let to_cancel: Vec<Arc<InFlightEntry>> = match self.table.lock() {
            Ok(table) => {
                self.background_enabled.store(enabled, Ordering::Release);
                if !enabled {
                    table.entries.values().cloned().collect()
                } else {
                    Vec::new()
                }
            }
            Err(_) => {
                self.background_enabled.store(enabled, Ordering::Release);
                Vec::new()
            }
        };
        for entry in to_cancel {
            entry.interest.cancel_if_background_only();
        }
    }

    pub fn stats(&self) -> Result<AudioCacheStats> {
        self.store.stats(self.active_conversions())
    }

    /// Update cache size limit; when set to `0`, disables cached admission
    /// atomically under the flight lock, cancels background-only in-flight
    /// conversions, and marks active foreground ones ephemeral.
    pub fn set_max_bytes(&self, max_bytes: u64) -> Result<AudioCacheStats> {
        let _admin = self
            .admin_lock
            .lock()
            .map_err(|_| Error::Unavailable("conversion cache admin lock poisoned".into()))?;
        let detached = {
            let mut table = self
                .table
                .lock()
                .map_err(|_| Error::Unavailable("conversion cache flight lock poisoned".into()))?;
            table.enabled = max_bytes > 0;
            if max_bytes == 0 {
                self.clear_generation.fetch_add(1, Ordering::AcqRel);
                table.entries.drain().map(|(_, entry)| entry).collect()
            } else {
                Vec::new()
            }
        };
        for entry in detached {
            entry.skip_cache.store(true, Ordering::Release);
            entry.interest.cancel_if_background_only();
        }
        let mut stats = self.store.set_max_bytes(max_bytes)?;
        stats.active_conversions = self.active_conversions();
        Ok(stats)
    }

    /// Empty the cache, cancelling background-only (and grace-idle) conversions
    /// and detaching active foreground conversions so they finish ephemerally
    /// without repopulating the freshly cleared cache.
    pub fn clear(&self) -> Result<AudioCacheStats> {
        let _admin = self
            .admin_lock
            .lock()
            .map_err(|_| Error::Unavailable("conversion cache admin lock poisoned".into()))?;
        // Advance `store.clear_epoch` and `clear_generation` first so any
        // conversion or queued prefetch admitted right before draining is
        // cancelled and prevented from promoting into the freshly cleared cache.
        self.clear_generation.fetch_add(1, Ordering::AcqRel);
        let mut stats = self.store.clear()?;
        let detached: Vec<Arc<InFlightEntry>> = {
            let mut table = self
                .table
                .lock()
                .map_err(|_| Error::Unavailable("conversion cache flight lock poisoned".into()))?;
            table.entries.drain().map(|(_, entry)| entry).collect()
        };
        for entry in detached {
            entry.skip_cache.store(true, Ordering::Release);
            entry.interest.cancel_if_background_only();
        }
        stats.active_conversions = self.active_conversions();
        Ok(stats)
    }

    /// Lookup a finalized entry only (no conversion started).
    pub async fn lookup_ready(&self, key: CacheKey) -> Result<Option<Arc<PinnedCacheEntry>>> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.lookup_and_pin(&key))
            .await
            .map_err(|e| Error::Storage(format!("cache lookup task failed: {e}")))?
            .map(|opt| opt.map(Arc::new))
    }

    /// Acquire a cache entry for reading or start/attach to a single-flight
    /// conversion.
    pub async fn acquire<F>(
        &self,
        key: CacheKey,
        media_type: String,
        priority: ConversionPriority,
        producer: F,
    ) -> Result<AcquireOutcome>
    where
        F: FnOnce(ProducerContext, AudioCacheStore, CacheKey, String, bool) -> ProducerFuture
            + Send
            + 'static,
    {
        self.acquire_with_clear_gen(key, media_type, priority, None, producer)
            .await
    }

    /// Acquire a cache entry, aborting with `JobCancelled` if `expected_clear_gen`
    /// no longer matches `clear_generation()` when reserving under the flight lock.
    pub async fn acquire_with_clear_gen<F>(
        &self,
        key: CacheKey,
        media_type: String,
        priority: ConversionPriority,
        expected_clear_gen: Option<u64>,
        producer: F,
    ) -> Result<AcquireOutcome>
    where
        F: FnOnce(ProducerContext, AudioCacheStore, CacheKey, String, bool) -> ProducerFuture
            + Send
            + 'static,
    {
        let foreground = priority == ConversionPriority::Foreground;

        // Fast path: check finalized cache first when enabled.
        let initially_enabled = self
            .table
            .lock()
            .map_err(|_| Error::Unavailable("conversion cache flight lock poisoned".into()))?
            .enabled;

        if initially_enabled && let Some(pinned) = self.lookup_ready(key.clone()).await? {
            return Ok(AcquireOutcome::Ready(pinned));
        }

        // Atomically inspect flight table: attach to an active/ready entry or
        // reserve a new single-flight slot BEFORE any async temp-file creation
        // so simultaneous misses for the same key deduplicate immediately.
        struct ReservedFlight {
            writer: ProgressiveWriter,
            interest: Arc<InterestTracker>,
            watch_rx: watch::Receiver<ProgressSnapshot>,
            reader_guard: super::progressive::InterestGuard,
            entry: Option<Arc<InFlightEntry>>,
            permit: tokio::sync::OwnedSemaphorePermit,
            ephemeral_only: bool,
        }

        // Capture clear_epoch before reserving so any clear occurring while
        // this conversion is running (even if detached/replaced) prevents promotion.
        let clear_epoch = {
            let store = self.store.clone();
            tokio::task::spawn_blocking(move || store.clear_epoch())
                .await
                .map_err(|e| Error::Storage(format!("cache epoch task failed: {e}")))??
        };

        let reserved = {
            let mut table = self
                .table
                .lock()
                .map_err(|_| Error::Unavailable("conversion cache flight lock poisoned".into()))?;

            if let Some(expected) = expected_clear_gen
                && self.clear_generation.load(Ordering::Acquire) != expected
            {
                return Err(Error::JobCancelled);
            }
            if !foreground && !self.background_enabled.load(Ordering::Acquire) {
                return Err(Error::JobCancelled);
            }

            if !table.enabled {
                if !foreground {
                    return Err(Error::Unavailable("Conversion cache is disabled".into()));
                }
                let permit = self
                    .uncached_slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Error::RateLimited(1))?;
                let skip_cache = Arc::new(AtomicBool::new(true));
                let interest = InterestTracker::new(Duration::ZERO, skip_cache.clone());
                let (writer, watch_rx) =
                    ProgressiveWriter::new_starting(skip_cache, clear_epoch, interest.clone());
                let reader_guard = interest
                    .try_add_waiter(true)
                    .expect("fresh tracker accepts first waiter");
                ReservedFlight {
                    writer,
                    interest,
                    watch_rx,
                    reader_guard,
                    entry: None,
                    permit,
                    ephemeral_only: true,
                }
            } else {
                if let Some(outcome) = try_attach_locked(&table.entries, &key, foreground) {
                    return Ok(outcome);
                }
                // Acquire permit atomically (non-blocking) only when starting a new encode.
                let permit = match priority {
                    ConversionPriority::Foreground => self
                        .foreground_slots
                        .clone()
                        .try_acquire_owned()
                        .map_err(|_| Error::RateLimited(1))?,
                    ConversionPriority::Background => self
                        .background_slots
                        .clone()
                        .try_acquire_owned()
                        .map_err(|_| Error::RateLimited(1))?,
                };
                let skip_cache = Arc::new(AtomicBool::new(false));
                let interest = InterestTracker::new(self.foreground_grace, skip_cache.clone());
                let (writer, watch_rx) = ProgressiveWriter::new_starting(
                    skip_cache.clone(),
                    clear_epoch,
                    interest.clone(),
                );
                let reader_guard = interest
                    .try_add_waiter(foreground)
                    .expect("fresh tracker accepts first waiter");
                let entry = Arc::new(InFlightEntry {
                    media_type: media_type.clone(),
                    watch: watch_rx.clone(),
                    interest: interest.clone(),
                    skip_cache,
                });
                table.entries.insert(key.clone(), entry.clone());
                ReservedFlight {
                    writer,
                    interest,
                    watch_rx,
                    reader_guard,
                    entry: Some(entry),
                    permit,
                    ephemeral_only: false,
                }
            }
        };

        let ReservedFlight {
            writer,
            interest,
            watch_rx,
            reader_guard,
            entry: entry_opt,
            permit,
            ephemeral_only,
        } = reserved;

        self.active_conversions.fetch_add(1, Ordering::AcqRel);
        let active = ActiveGuard(self.active_conversions.clone());
        let flight = entry_opt.map(|entry| InFlightGuard {
            table: self.table.clone(),
            key: key.clone(),
            entry,
        });
        let store = self.store.clone();
        let key_for_task = key.clone();
        let media_for_task = media_type.clone();
        let coord_for_task = self.clone();

        tokio::spawn(async move {
            let _active = active;
            let _permit = permit;
            let _flight = flight;

            // Close the microsecond window where another conversion promoted to
            // the cache right between `lookup_ready` and our table reservation.
            if !ephemeral_only
                && let Ok(Some(existing)) = coord_for_task.lookup_ready(key_for_task.clone()).await
            {
                let _ = writer.finish_with_existing(existing).await;
                return;
            }

            let mut writer = writer;
            if let Err(err) = writer.begin_temp(&store).await {
                writer.fail(err.to_string());
                return;
            }
            let ctx = ProducerContext { writer, interest };
            let fut = producer(ctx, store, key_for_task, media_for_task, ephemeral_only);
            fut.await;
        });

        Ok(AcquireOutcome::InProgress(ProgressiveReader::new(
            media_type,
            watch_rx,
            reader_guard,
        )))
    }
}

fn try_attach_locked(
    entries: &HashMap<CacheKey, Arc<InFlightEntry>>,
    key: &CacheKey,
    foreground: bool,
) -> Option<AcquireOutcome> {
    let existing = entries.get(key)?;
    let status = existing.watch.borrow().status.clone();
    match status {
        ProgressStatus::Ready { entry, .. } => {
            if existing.skip_cache.load(Ordering::Acquire) {
                return None;
            }
            Some(AcquireOutcome::Ready(entry))
        }
        ProgressStatus::Failed(_) => None,
        ProgressStatus::Starting | ProgressStatus::Writing(_) => {
            let guard = existing.interest.try_add_waiter(foreground)?;
            Some(AcquireOutcome::InProgress(ProgressiveReader::new(
                existing.media_type.clone(),
                existing.watch.clone(),
                guard,
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_cache::progressive::OffsetWaitOutcome;
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::Barrier;

    fn key(byte: u8) -> CacheKey {
        CacheKey::from_hex(&format!("{byte:02x}").repeat(32)).unwrap()
    }

    async fn read_all(reader: &mut ProgressiveReader) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let chunk = reader.read_chunk(16).await.unwrap();
            if chunk.is_empty() {
                break;
            }
            out.extend_from_slice(&chunk);
        }
        out
    }

    #[tokio::test]
    async fn concurrent_requests_deduplicate_single_flight() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store, CoordinatorLimits::default());
        let k = key(1);
        let starts = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(tokio::sync::Notify::new());

        let starts1 = starts.clone();
        let release1 = release.clone();
        let outcome1 = coord
            .acquire(
                k.clone(),
                "audio/ogg; codecs=opus".into(),
                ConversionPriority::Foreground,
                move |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        starts1.fetch_add(1, Ordering::SeqCst);
                        ctx.writer.write_chunk(b"hello ".to_vec()).await.unwrap();
                        release1.notified().await;
                        ctx.writer.write_chunk(b"world!".to_vec()).await.unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap();

        let starts2 = starts.clone();
        let outcome2 = coord
            .acquire(
                k.clone(),
                "audio/ogg; codecs=opus".into(),
                ConversionPriority::Foreground,
                move |_ctx, _store, _key, _media_type, _ephemeral| {
                    Box::pin(async move {
                        starts2.fetch_add(1, Ordering::SeqCst);
                    })
                },
            )
            .await
            .unwrap();

        let (AcquireOutcome::InProgress(mut r1), AcquireOutcome::InProgress(mut r2)) =
            (outcome1, outcome2)
        else {
            panic!("expected both callers to receive InProgress readers");
        };

        release.notify_one();
        let (b1, b2) = tokio::join!(read_all(&mut r1), read_all(&mut r2));
        assert_eq!(b1, b"hello world!");
        assert_eq!(b2, b"hello world!");
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        let hit = coord
            .acquire(
                k,
                "audio/ogg; codecs=opus".into(),
                ConversionPriority::Foreground,
                |_, _, _, _, _| Box::pin(async {}),
            )
            .await
            .unwrap();
        assert!(matches!(hit, AcquireOutcome::Ready(_)));
    }

    #[tokio::test]
    async fn sequential_range_requests_survive_reader_gap_via_foreground_grace() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(
            store,
            CoordinatorLimits {
                foreground_grace: Duration::from_secs(2),
                ..Default::default()
            },
        );
        let k = key(7);
        let starts = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(tokio::sync::Notify::new());

        let starts1 = starts.clone();
        let release1 = release.clone();
        let AcquireOutcome::InProgress(mut probe) = coord
            .acquire(
                k.clone(),
                "audio/flac".into(),
                ConversionPriority::Foreground,
                move |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        starts1.fetch_add(1, Ordering::SeqCst);
                        ctx.writer
                            .write_chunk(b"0123456789".to_vec())
                            .await
                            .unwrap();
                        release1.notified().await;
                        assert!(!ctx.interest.is_cancelled());
                        ctx.writer.write_chunk(b"abcdef".to_vec()).await.unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        // Simulate Safari `Range: bytes=0-1` probe: read 2 bytes and drop reader!
        let head = probe.read_chunk(2).await.unwrap();
        assert_eq!(head, b"01");
        drop(probe);

        // Brief pause before second Range request arrives (within grace period).
        tokio::time::sleep(Duration::from_millis(20)).await;
        let AcquireOutcome::InProgress(mut next_range) = coord
            .acquire(
                k,
                "audio/flac".into(),
                ConversionPriority::Foreground,
                |_, _, _, _, _| Box::pin(async { panic!("must not start second encode") }),
            )
            .await
            .unwrap()
        else {
            panic!("expected re-attach to InProgress");
        };
        next_range.seek_to(2);
        release.notify_one();
        let rest = read_all(&mut next_range).await;
        assert_eq!(rest, b"23456789abcdef");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn seeking_ahead_waits_for_not_yet_written_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store, CoordinatorLimits::default());
        let k = key(2);
        let step = Arc::new(Barrier::new(2));

        let step_p = step.clone();
        let AcquireOutcome::InProgress(mut reader) = coord
            .acquire(
                k,
                "audio/flac".into(),
                ConversionPriority::Foreground,
                move |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        ctx.writer.write_chunk(vec![b'A'; 100]).await.unwrap();
                        step_p.wait().await;
                        ctx.writer.write_chunk(vec![b'B'; 100]).await.unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        let waiter = tokio::spawn(async move {
            let outcome = reader.wait_for_offset(150).await.unwrap();
            assert!(matches!(outcome, OffsetWaitOutcome::Available { .. }));
            reader.seek_to(150);
            read_all(&mut reader).await
        });

        step.wait().await;
        let tail = waiter.await.unwrap();
        assert_eq!(tail, vec![b'B'; 50]);
    }

    #[tokio::test]
    async fn failure_propagates_to_waiters_and_retry_starts_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k = key(3);

        let AcquireOutcome::InProgress(mut reader) = coord
            .acquire(
                k.clone(),
                "audio/flac".into(),
                ConversionPriority::Foreground,
                |mut ctx, _store, _key, _media_type, _ephemeral| {
                    Box::pin(async move {
                        ctx.writer.write_chunk(b"partial".to_vec()).await.unwrap();
                        ctx.writer.fail("PCM verification mismatch");
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        let mut saw_err = false;
        loop {
            match reader.read_chunk(64).await {
                Ok(chunk) if chunk.is_empty() => break,
                Ok(_) => continue,
                Err(err) => {
                    assert!(err.to_string().contains("PCM verification mismatch"));
                    saw_err = true;
                    break;
                }
            }
        }
        assert!(saw_err);
        assert!(!store.contains(&k).unwrap());

        // Retrying immediately starts a fresh encode even while old reader is still alive.
        let AcquireOutcome::InProgress(mut retry_reader) = coord
            .acquire(
                k.clone(),
                "audio/flac".into(),
                ConversionPriority::Foreground,
                |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        ctx.writer.write_chunk(b"good".to_vec()).await.unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected fresh retry");
        };
        assert_eq!(read_all(&mut retry_reader).await, b"good");
        drop(reader);
    }

    #[tokio::test]
    async fn uncached_mode_deletes_temp_file_on_drop_and_rejects_background() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 0).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k = key(4);

        assert!(
            coord
                .acquire(
                    k.clone(),
                    "audio/flac".into(),
                    ConversionPriority::Background,
                    |_, _, _, _, _| Box::pin(async {}),
                )
                .await
                .is_err()
        );

        let AcquireOutcome::InProgress(mut reader) = coord
            .acquire(
                k.clone(),
                "audio/flac".into(),
                ConversionPriority::Foreground,
                |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        assert!(ephemeral);
                        ctx.writer
                            .write_chunk(b"ephemeral audio".to_vec())
                            .await
                            .unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        let pinned = reader.wait_until_ready().await.unwrap();
        let temp_path = pinned.path.clone();
        assert!(temp_path.is_file());
        let bytes = read_all(&mut reader).await;
        assert_eq!(bytes, b"ephemeral audio");
        drop(reader);
        drop(pinned);

        for _ in 0..50 {
            if !temp_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!temp_path.exists());
        assert_eq!(store.stats(0).unwrap().file_count, 0);
    }

    #[tokio::test]
    async fn clear_cancels_background_only_but_preserves_active_foreground_as_ephemeral() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let k_bg = key(5);
        let k_fg = key(6);
        let fg_gate = Arc::new(tokio::sync::Notify::new());
        let bg_cancelled = Arc::new(AtomicBool::new(false));

        let bg_flag = bg_cancelled.clone();
        let AcquireOutcome::InProgress(_bg_reader) = coord
            .acquire(
                k_bg.clone(),
                "audio/flac".into(),
                ConversionPriority::Background,
                move |ctx, _store, _key, _media_type, _ephemeral| {
                    Box::pin(async move {
                        ctx.interest.cancelled().await;
                        bg_flag.store(true, Ordering::SeqCst);
                        ctx.writer.fail("cancelled by clear");
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        let fg_gate_p = fg_gate.clone();
        let AcquireOutcome::InProgress(mut fg_reader) = coord
            .acquire(
                k_fg.clone(),
                "audio/flac".into(),
                ConversionPriority::Foreground,
                move |mut ctx, store, key, media_type, ephemeral| {
                    Box::pin(async move {
                        ctx.writer.write_chunk(b"part1-".to_vec()).await.unwrap();
                        fg_gate_p.notified().await;
                        assert!(!ctx.interest.is_cancelled());
                        ctx.writer.write_chunk(b"part2".to_vec()).await.unwrap();
                        ctx.writer
                            .finish_and_promote(store, key, media_type, ephemeral)
                            .await
                            .unwrap();
                    })
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected InProgress");
        };

        coord.clear().unwrap();
        fg_gate.notify_one();
        let data = read_all(&mut fg_reader).await;
        assert_eq!(data, b"part1-part2");

        for _ in 0..50 {
            if bg_cancelled.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(bg_cancelled.load(Ordering::SeqCst));
        assert!(!store.contains(&k_fg).unwrap());
        assert!(!store.contains(&k_bg).unwrap());
    }
}
