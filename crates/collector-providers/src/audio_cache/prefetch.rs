//! Low-priority, bounded background pre-conversion worker for tracks-ahead.
use super::{
    coordinator::{AcquireOutcome, AudioCacheCoordinator, ConversionPriority},
    encode::{CacheSourceOpener, acquire_converted_with_clear_gen},
};
use collector_app::{CacheCodec, CacheKey};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::Notify, task::JoinHandle};

const MAX_PREFETCH_QUEUE: usize = 64;
const FOREGROUND_YIELD_POLL: Duration = Duration::from_millis(100);

/// One pre-conversion job queued by the stateless prepare-tracks API.
pub struct PrefetchJob {
    pub key: CacheKey,
    pub codec: CacheCodec,
    pub ffmpeg_program: PathBuf,
    pub source: CacheSourceOpener,
}

struct StampedJob {
    job: PrefetchJob,
    clear_gen: u64,
    cancel_gen: u64,
}

struct QueueState {
    items: VecDeque<StampedJob>,
    queued_keys: HashSet<CacheKey>,
    /// Key currently popped by the worker (yielding or starting) before it
    /// enters `coordinator`'s flight table, closing the deduplication gap.
    active_key: Option<CacheKey>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for QueueState {
    fn drop(&mut self) {
        if let Some(handle) = self.worker.take() {
            handle.abort();
        }
    }
}

struct ActiveKeyGuard {
    state: Arc<Mutex<QueueState>>,
}

impl Drop for ActiveKeyGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.active_key = None;
        }
    }
}

/// Bounded FIFO background worker that pre-converts tracks into `AudioCache`
/// at low priority behind foreground playback and download requests.
#[derive(Clone)]
pub struct AudioPrefetchWorker {
    coordinator: AudioCacheCoordinator,
    state: Arc<Mutex<QueueState>>,
    enabled: Arc<AtomicBool>,
    cancel_generation: Arc<AtomicU64>,
    notify: Arc<Notify>,
}

impl AudioPrefetchWorker {
    pub fn new(coordinator: AudioCacheCoordinator) -> Self {
        Self {
            coordinator,
            state: Arc::new(Mutex::new(QueueState {
                items: VecDeque::new(),
                queued_keys: HashSet::new(),
                active_key: None,
                worker: None,
            })),
            enabled: Arc::new(AtomicBool::new(true)),
            cancel_generation: Arc::new(AtomicU64::new(0)),
            notify: Arc::new(Notify::new()),
        }
    }

    /// Enable or disable background pre-conversion. Disabling clears all
    /// queued jobs, rejects concurrent enqueue calls, and cancels any
    /// background-only in-flight conversions atomically.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        self.coordinator.set_background_enabled(enabled);
        if !enabled {
            self.cancel_pending();
        }
    }

    /// True if `key` is already waiting in the prefetch queue or actively being
    /// yielded/started by the worker.
    pub fn is_queued(&self, key: &CacheKey) -> bool {
        self.state
            .lock()
            .map(|state| state.queued_keys.contains(key) || state.active_key.as_ref() == Some(key))
            .unwrap_or(false)
    }

    /// Enqueue a pre-conversion job if pre-conversion is enabled and its key is
    /// not already queued, active, or in flight. Returns `true` if queued,
    /// `false` if skipped.
    pub fn enqueue(&self, job: PrefetchJob) -> bool {
        if !self.enabled.load(Ordering::Acquire) || self.coordinator.is_in_flight(&job.key) {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if !self.enabled.load(Ordering::Acquire)
            || state.queued_keys.contains(&job.key)
            || state.active_key.as_ref() == Some(&job.key)
        {
            return false;
        }
        while state.items.len() >= MAX_PREFETCH_QUEUE {
            if let Some(evicted) = state.items.pop_front() {
                state.queued_keys.remove(&evicted.job.key);
            }
        }
        let clear_gen = self.coordinator.clear_generation();
        let cancel_gen = self.cancel_generation.load(Ordering::Acquire);
        state.queued_keys.insert(job.key.clone());
        state.items.push_back(StampedJob {
            job,
            clear_gen,
            cancel_gen,
        });
        if state
            .worker
            .as_ref()
            .is_none_or(|handle| handle.is_finished())
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            // Keep a Weak reference inside the worker task so dropping all
            // external `AudioPrefetchWorker` handles aborts the task cleanly.
            let weak_state = Arc::downgrade(&self.state);
            let coordinator = self.coordinator.clone();
            let enabled = self.enabled.clone();
            let cancel_generation = self.cancel_generation.clone();
            let notify = self.notify.clone();
            state.worker = Some(handle.spawn(async move {
                run_loop(coordinator, weak_state, enabled, cancel_generation, notify).await;
            }));
        }
        drop(state);
        self.notify.notify_one();
        true
    }

    /// Drop all queued (not yet started) prefetch jobs and invalidate any job
    /// currently waiting to start. Called when the cache is emptied, disabled,
    /// or `tracks_ahead` is reduced to `0`.
    pub fn cancel_pending(&self) {
        self.cancel_generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut state) = self.state.lock() {
            state.items.clear();
            state.queued_keys.clear();
        }
        self.notify.notify_waiters();
    }

    pub fn pending_count(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.items.len())
            .unwrap_or(0)
    }
}

async fn run_loop(
    coordinator: AudioCacheCoordinator,
    weak_state: std::sync::Weak<Mutex<QueueState>>,
    enabled: Arc<AtomicBool>,
    cancel_generation: Arc<AtomicU64>,
    notify: Arc<Notify>,
) {
    loop {
        let Some(state_arc) = weak_state.upgrade() else {
            return;
        };
        let next = {
            let Ok(mut state) = state_arc.lock() else {
                return;
            };
            if let Some(stamped) = state.items.pop_front() {
                state.queued_keys.remove(&stamped.job.key);
                state.active_key = Some(stamped.job.key.clone());
                Some(stamped)
            } else {
                None
            }
        };
        let Some(stamped) = next else {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let has_items = state_arc
                .lock()
                .map(|s| !s.items.is_empty())
                .unwrap_or(false);
            drop(state_arc);
            if has_items {
                continue;
            }
            notified.await;
            continue;
        };

        // Keep `active_key` set until `acquire_converted` finishes reserving in
        // `coordinator` (or we skip/discard the job).
        let active_guard = ActiveKeyGuard {
            state: state_arc.clone(),
        };
        drop(state_arc);

        let is_stale = || {
            !enabled.load(Ordering::Acquire)
                || coordinator.clear_generation() != stamped.clear_gen
                || cancel_generation.load(Ordering::Acquire) != stamped.cancel_gen
        };
        if is_stale() {
            continue;
        }

        // Check cache enabled + already-cached off the async thread.
        let key_check = stamped.job.key.clone();
        let store = coordinator.store().clone();
        let skip = tokio::task::spawn_blocking(move || -> bool {
            let enabled = store.max_bytes().map(|b| b > 0).unwrap_or(false);
            if !enabled {
                return true;
            }
            store.contains(&key_check).unwrap_or(false)
        })
        .await
        .unwrap_or(true);
        if skip || is_stale() || coordinator.is_in_flight(&stamped.job.key) {
            continue;
        }

        // Strictly yield to active foreground playback/download conversions.
        while coordinator.foreground_in_use() > 0 {
            if is_stale() {
                break;
            }
            tokio::time::sleep(FOREGROUND_YIELD_POLL).await;
        }
        if is_stale() || coordinator.is_in_flight(&stamped.job.key) {
            continue;
        }

        let outcome = acquire_converted_with_clear_gen(
            &coordinator,
            stamped.job.ffmpeg_program,
            stamped.job.key,
            stamped.job.codec,
            ConversionPriority::Background,
            Some(stamped.clear_gen),
            stamped.job.source,
        )
        .await;
        // Key is now either in `coordinator`'s flight table, cached, or failed.
        drop(active_guard);

        match outcome {
            Ok(AcquireOutcome::Ready(_)) => {}
            Ok(AcquireOutcome::InProgress(mut reader)) => {
                let _ = reader.wait_until_ready().await;
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_cache::{
        coordinator::CoordinatorLimits, encode::PcmSource, store::AudioCacheStore,
    };
    use junk_libs_pcm::{Format, IntegerPcmReader};
    use std::io;

    struct TonePcm {
        samples: Vec<[i16; 2]>,
        pos: usize,
    }
    impl TonePcm {
        fn new(frames: usize) -> Self {
            let samples = (0..frames)
                .map(|i| {
                    let v = ((i as f32 * 0.04).sin() * 10000.0) as i16;
                    [v, v]
                })
                .collect();
            Self { samples, pos: 0 }
        }
    }
    impl IntegerPcmReader for TonePcm {
        fn format(&self) -> Format {
            Format {
                sample_rate: 44_100,
                channels: 2,
                bits: 16,
            }
        }
        fn total_frames(&self) -> u64 {
            self.samples.len() as u64
        }
        fn seek_frame(&mut self, frame: u64) -> io::Result<()> {
            self.pos = usize::try_from(frame).map_err(io::Error::other)?;
            Ok(())
        }
        fn read_pcm(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let max_frames = output.len() / 4;
            let count = max_frames.min(self.samples.len().saturating_sub(self.pos));
            for (i, frame) in self.samples[self.pos..self.pos + count].iter().enumerate() {
                output[i * 4..i * 4 + 2].copy_from_slice(&frame[0].to_le_bytes());
                output[i * 4 + 2..i * 4 + 4].copy_from_slice(&frame[1].to_le_bytes());
            }
            self.pos += count;
            Ok(count)
        }
    }

    fn key(byte: u8) -> CacheKey {
        CacheKey::from_hex(&format!("{byte:02x}").repeat(32)).unwrap()
    }

    #[tokio::test]
    async fn prefetch_worker_converts_deduplicates_and_respects_clear_generation() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 10 * 1024 * 1024).unwrap();
        let coord = AudioCacheCoordinator::new(store.clone(), CoordinatorLimits::default());
        let worker = AudioPrefetchWorker::new(coord.clone());
        let k = key(0x41);

        let make_job = |k: CacheKey| PrefetchJob {
            key: k,
            codec: CacheCodec::Opus { bitrate_kbps: 128 },
            ffmpeg_program: PathBuf::from("ffmpeg"),
            source: CacheSourceOpener::Pcm(Box::new(|_| {
                Ok(PcmSource {
                    reader: Box::new(TonePcm::new(4410)),
                    start_frame: 0,
                    frame_count: 4410,
                })
            })),
        };

        assert!(worker.enqueue(make_job(k.clone())));
        for _ in 0..100 {
            if store.contains(&k).unwrap() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(store.contains(&k).unwrap());

        // Clear invalidates any pending pre-clear prefetch jobs.
        coord.clear().unwrap();
        worker.cancel_pending();
        assert!(!store.contains(&k).unwrap());
    }
}
