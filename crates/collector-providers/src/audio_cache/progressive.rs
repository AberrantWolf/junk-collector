//! Growing-file progressive writer and range-waiting reader for in-progress conversions.
use super::store::{AudioCacheStore, PinnedCacheEntry, TempCacheFile};
use collector_app::CacheKey;
use collector_core::{Error, Result};
use std::{
    fs::File,
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
};

/// Lifecycle state of an in-progress conversion file.
#[derive(Clone, Debug)]
pub enum ProgressStatus {
    /// Temp file is being prepared before the first byte is written.
    Starting,
    /// Bytes are actively being written to the temp `.part` file; readers read
    /// concurrently from the attached read-only file descriptor.
    Writing(Arc<File>),
    /// Conversion (and any required lossless check) succeeded and was promoted
    /// (or kept ephemeral when cache was turned off/cleared mid-flight).
    Ready {
        entry: Arc<PinnedCacheEntry>,
        read_file: Arc<File>,
    },
    /// Conversion or verification failed; `.part` was discarded.
    Failed(String),
}

/// Monotonic snapshot broadcast by `ProgressiveWriter` to all attached readers.
#[derive(Clone, Debug)]
pub struct ProgressSnapshot {
    pub bytes_written: u64,
    pub status: ProgressStatus,
}

/// Outcome of waiting for a requested byte offset to become readable.
#[derive(Clone, Debug)]
pub enum OffsetWaitOutcome {
    /// At least one byte at `offset` is now written and readable (file may still be growing).
    Available {
        bytes_written: u64,
        final_len: Option<u64>,
    },
    /// The file finished before reaching `offset` (e.g. out-of-range seek).
    PastEnd { final_len: u64 },
}

/// Shared cancellation + waiter-interest tracker between readers and producer.
pub struct InterestTracker {
    state: std::sync::Mutex<InterestState>,
    /// Fast read-only mirror of `state.cancelled`, updated only while holding `state`.
    cancelled_flag: AtomicBool,
    notify: Notify,
    /// Idle grace period kept for cached foreground conversions so sequential
    /// HTTP `Range` requests (e.g. Safari `bytes=0-1` probe followed by
    /// `bytes=2-`, or seek closing request 1 before opening request 2) re-attach
    /// to the same in-progress encode instead of restarting it.
    foreground_grace: Duration,
    /// Skip flag shared with `ProgressiveWriter`; when set (ephemeral or cleared),
    /// zero waiters cancel immediately without waiting for `foreground_grace`.
    skip_cache: Arc<AtomicBool>,
}

#[derive(Default)]
struct InterestState {
    foreground: usize,
    background: usize,
    ever_foreground: bool,
    cancelled: bool,
    grace_generation: u64,
    grace_handle: Option<JoinHandle<()>>,
}

impl InterestTracker {
    pub(crate) fn new(foreground_grace: Duration, skip_cache: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            state: std::sync::Mutex::new(InterestState::default()),
            cancelled_flag: AtomicBool::new(false),
            notify: Notify::new(),
            foreground_grace,
            skip_cache,
        })
    }

    /// Atomically attach a waiter if this conversion has not been cancelled.
    pub(crate) fn try_add_waiter(self: &Arc<Self>, foreground: bool) -> Option<InterestGuard> {
        let mut state = self.state.lock().ok()?;
        if state.cancelled {
            return None;
        }
        // Cancel any pending idle grace timer now that an active waiter is back.
        if let Some(handle) = state.grace_handle.take() {
            handle.abort();
        }
        if foreground {
            state.foreground += 1;
            state.ever_foreground = true;
        } else {
            state.background += 1;
        }
        drop(state);
        Some(InterestGuard {
            tracker: self.clone(),
            foreground,
        })
    }

    /// Cancel this conversion only if no active foreground readers are attached.
    /// Also cancels conversions currently sitting in an idle grace window.
    pub(crate) fn cancel_if_background_only(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.foreground > 0 {
            return false;
        }
        if let Some(handle) = state.grace_handle.take() {
            handle.abort();
        }
        state.cancelled = true;
        self.cancelled_flag.store(true, Ordering::Release);
        drop(state);
        self.notify.notify_waiters();
        true
    }

    /// Abort any pending grace timer once the conversion has finished cleanly.
    pub(crate) fn mark_finished(&self) {
        if let Ok(mut state) = self.state.lock()
            && let Some(handle) = state.grace_handle.take()
        {
            handle.abort();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled_flag.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Register waiter before checking the atomic flag so no notification is lost.
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// RAII guard holding one foreground or background reader interest.
/// When the last waiter drops, either cancels immediately (ephemeral or
/// background-only) or starts the short foreground grace timer for sequential
/// HTTP Range requests.
pub struct InterestGuard {
    tracker: Arc<InterestTracker>,
    foreground: bool,
}

impl Drop for InterestGuard {
    fn drop(&mut self) {
        let mut notify_now = false;
        if let Ok(mut state) = self.tracker.state.lock() {
            if self.foreground {
                state.foreground = state.foreground.saturating_sub(1);
            } else {
                state.background = state.background.saturating_sub(1);
            }
            if state.foreground == 0 && state.background == 0 && !state.cancelled {
                let use_grace = state.ever_foreground
                    && !self.tracker.foreground_grace.is_zero()
                    && !self.tracker.skip_cache.load(Ordering::Acquire);
                if use_grace && let Ok(handle) = tokio::runtime::Handle::try_current() {
                    state.grace_generation = state.grace_generation.wrapping_add(1);
                    let my_gen = state.grace_generation;
                    let delay = self.tracker.foreground_grace;
                    let tracker = self.tracker.clone();
                    if let Some(prev) = state.grace_handle.take() {
                        prev.abort();
                    }
                    state.grace_handle = Some(handle.spawn(async move {
                        tokio::time::sleep(delay).await;
                        let mut should_notify = false;
                        if let Ok(mut s) = tracker.state.lock()
                            && s.foreground == 0
                            && s.background == 0
                            && s.grace_generation == my_gen
                            && !s.cancelled
                        {
                            s.cancelled = true;
                            s.grace_handle = None;
                            tracker.cancelled_flag.store(true, Ordering::Release);
                            should_notify = true;
                        }
                        if should_notify {
                            tracker.notify.notify_waiters();
                        }
                    }));
                } else {
                    state.cancelled = true;
                    self.tracker.cancelled_flag.store(true, Ordering::Release);
                    notify_now = true;
                }
            }
        }
        if notify_now {
            self.tracker.notify.notify_waiters();
        }
    }
}

/// Sequential writer for an in-progress conversion file.
pub struct ProgressiveWriter {
    temp: Option<TempCacheFile>,
    file: Option<File>,
    read_file: Option<Arc<File>>,
    bytes_written: u64,
    tx: watch::Sender<ProgressSnapshot>,
    finished: bool,
    /// Set by `clear()` / cache-disable so an active foreground conversion
    /// finishes ephemerally without re-inserting into a freshly cleared cache.
    skip_cache: Arc<AtomicBool>,
    clear_epoch: u64,
    interest: Arc<InterestTracker>,
}

impl ProgressiveWriter {
    pub(crate) fn new_starting(
        skip_cache: Arc<AtomicBool>,
        clear_epoch: u64,
        interest: Arc<InterestTracker>,
    ) -> (Self, watch::Receiver<ProgressSnapshot>) {
        let (tx, rx) = watch::channel(ProgressSnapshot {
            bytes_written: 0,
            status: ProgressStatus::Starting,
        });
        let writer = Self {
            temp: None,
            file: None,
            read_file: None,
            bytes_written: 0,
            tx,
            finished: false,
            skip_cache,
            clear_epoch,
            interest,
        };
        (writer, rx)
    }

    /// Initialize the backing temp `.part` file off the async thread so readers
    /// can begin streaming as soon as chunks arrive.
    pub async fn begin_temp(&mut self, store: &AudioCacheStore) -> Result<()> {
        if self.temp.is_some() {
            return Ok(());
        }
        let store = store.clone();
        let (temp, write_file, read_file) = tokio::task::spawn_blocking(move || {
            let (temp, write_file) = store.create_temp_file()?;
            let read_file = File::open(temp.path())
                .map_err(|e| Error::Storage(format!("open temp cache file for read: {e}")))?;
            Ok::<_, Error>((temp, write_file, Arc::new(read_file)))
        })
        .await
        .map_err(|e| Error::Storage(format!("create temp file task failed: {e}")))??;

        self.temp = Some(temp);
        self.file = Some(write_file);
        self.read_file = Some(read_file.clone());
        let _ = self.tx.send(ProgressSnapshot {
            bytes_written: 0,
            status: ProgressStatus::Writing(read_file),
        });
        Ok(())
    }

    /// Resolve immediately with an already-finalized cache entry (used when a
    /// concurrent conversion finished right before this task began).
    pub async fn finish_with_existing(mut self, entry: Arc<PinnedCacheEntry>) -> Result<()> {
        let entry_for_open = entry.clone();
        let read_file = match tokio::task::spawn_blocking(move || entry_for_open.open_read()).await
        {
            Ok(Ok(file)) => Arc::new(file),
            Ok(Err(err)) => {
                let msg = err.to_string();
                self.fail(msg);
                return Err(err);
            }
            Err(err) => {
                let err = Error::Storage(format!("open existing cache entry failed: {err}"));
                self.fail(err.to_string());
                return Err(err);
            }
        };
        self.finished = true;
        self.interest.mark_finished();
        let _ = self.tx.send(ProgressSnapshot {
            bytes_written: entry.bytes,
            status: ProgressStatus::Ready { entry, read_file },
        });
        Ok(())
    }

    pub fn temp_path(&self) -> Option<&Path> {
        self.temp.as_ref().map(TempCacheFile::path)
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Append a chunk to the temp file off the Tokio worker thread and notify
    /// all waiting readers.
    pub async fn write_chunk(&mut self, data: Vec<u8>) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let mut file = self
            .file
            .take()
            .ok_or_else(|| io::Error::other("progressive writer not initialized or closed"))?;
        let read_file = self
            .read_file
            .clone()
            .ok_or_else(|| io::Error::other("progressive writer missing read handle"))?;
        let len = data.len() as u64;
        let result = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let res = file.write_all(&data);
            (file, res)
        })
        .await
        .map_err(|e| io::Error::other(format!("progressive writer task failed: {e}")))?;
        self.file = Some(result.0);
        result.1?;

        self.bytes_written = self
            .bytes_written
            .checked_add(len)
            .ok_or_else(|| io::Error::other("conversion output exceeded size bounds"))?;
        let _ = self.tx.send(ProgressSnapshot {
            bytes_written: self.bytes_written,
            status: ProgressStatus::Writing(read_file),
        });
        Ok(())
    }

    /// Flush all written bytes to disk and close the write handle so a
    /// post-encode verifier (e.g. `validate_flac`) can inspect `temp_path()`
    /// before promotion.
    pub async fn flush_for_verification(&mut self) -> io::Result<()> {
        let Some(file) = self.file.take() else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || file.sync_data())
            .await
            .map_err(|e| io::Error::other(format!("flush task failed: {e}")))??;
        Ok(())
    }

    /// Promote the finished temp file into `store` (checking `skip_cache`
    /// atomically under the store lock) and broadcast `Ready`.
    pub async fn finish_and_promote(
        mut self,
        store: AudioCacheStore,
        key: CacheKey,
        media_type: String,
        ephemeral_only: bool,
    ) -> Result<Arc<PinnedCacheEntry>> {
        if let Some(file) = self.file.take() {
            let sync_res = tokio::task::spawn_blocking(move || file.sync_data()).await;
            match sync_res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let err = Error::Storage(format!("conversion cache sync: {e}"));
                    self.fail(err.to_string());
                    return Err(err);
                }
                Err(e) => {
                    let err = Error::Storage(format!("sync task failed: {e}"));
                    self.fail(err.to_string());
                    return Err(err);
                }
            }
        }
        let Some(temp) = self.temp.take() else {
            let err = Error::Storage("progressive writer missing temp file".into());
            self.fail(err.to_string());
            return Err(err);
        };
        let Some(read_file) = self.read_file.clone() else {
            drop(temp);
            let err = Error::Storage("progressive writer missing read handle".into());
            self.fail(err.to_string());
            return Err(err);
        };
        let skip_cache = self.skip_cache.clone();
        let clear_epoch = self.clear_epoch;
        let promote_res = tokio::task::spawn_blocking(move || {
            if ephemeral_only {
                PinnedCacheEntry::ephemeral_from_temp(key, temp, media_type)
            } else {
                store.promote_temp_if_allowed(
                    &key,
                    temp,
                    &media_type,
                    None,
                    Some(&skip_cache),
                    Some(clear_epoch),
                )
            }
        })
        .await;
        let pinned = match promote_res {
            Ok(Ok(pinned)) => Arc::new(pinned),
            Ok(Err(err)) => {
                self.fail(err.to_string());
                return Err(err);
            }
            Err(e) => {
                let err = Error::Storage(format!("promote task failed: {e}"));
                self.fail(err.to_string());
                return Err(err);
            }
        };

        self.finished = true;
        self.interest.mark_finished();
        let _ = self.tx.send(ProgressSnapshot {
            bytes_written: pinned.bytes,
            status: ProgressStatus::Ready {
                entry: pinned.clone(),
                read_file,
            },
        });
        Ok(pinned)
    }

    /// Mark the conversion failed, delete `.part`, and wake all waiting readers
    /// with an error.
    pub fn fail(mut self, reason: impl Into<String>) {
        self.finished = true;
        self.interest.mark_finished();
        let reason = reason.into();
        drop(self.file.take());
        drop(self.temp.take());
        let _ = self.tx.send(ProgressSnapshot {
            bytes_written: self.bytes_written,
            status: ProgressStatus::Failed(reason),
        });
    }
}

impl Drop for ProgressiveWriter {
    fn drop(&mut self) {
        drop(self.file.take());
        drop(self.temp.take());
        self.interest.mark_finished();
        if !self.finished {
            let _ = self.tx.send(ProgressSnapshot {
                bytes_written: self.bytes_written,
                status: ProgressStatus::Failed("conversion cancelled".into()),
            });
        }
    }
}

/// Independent reader attached to an in-progress (or just-finalized) conversion.
/// Reads from any byte offset and waits when reading ahead of `bytes_written`.
pub struct ProgressiveReader {
    media_type: String,
    watch: watch::Receiver<ProgressSnapshot>,
    offset: u64,
    pinned: Option<Arc<PinnedCacheEntry>>,
    _interest: InterestGuard,
}

impl ProgressiveReader {
    pub(crate) fn new(
        media_type: String,
        watch: watch::Receiver<ProgressSnapshot>,
        interest: InterestGuard,
    ) -> Self {
        Self {
            media_type,
            watch,
            offset: 0,
            pinned: None,
            _interest: interest,
        }
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn seek_to(&mut self, offset: u64) {
        self.offset = offset;
    }

    /// Snapshot current state without awaiting.
    pub fn current_snapshot(&self) -> ProgressSnapshot {
        self.watch.borrow().clone()
    }

    /// Wait until at least one byte at `target_offset` has been written, or
    /// until the conversion finishes or fails.
    pub async fn wait_for_offset(&mut self, target_offset: u64) -> Result<OffsetWaitOutcome> {
        loop {
            let snap = self.watch.borrow_and_update().clone();
            match snap.status {
                ProgressStatus::Starting => {}
                ProgressStatus::Writing(_) => {
                    if snap.bytes_written > target_offset {
                        return Ok(OffsetWaitOutcome::Available {
                            bytes_written: snap.bytes_written,
                            final_len: None,
                        });
                    }
                }
                ProgressStatus::Ready { entry, .. } => {
                    let final_len = entry.bytes;
                    self.pinned = Some(entry);
                    if target_offset < final_len {
                        return Ok(OffsetWaitOutcome::Available {
                            bytes_written: final_len,
                            final_len: Some(final_len),
                        });
                    }
                    return Ok(OffsetWaitOutcome::PastEnd { final_len });
                }
                ProgressStatus::Failed(reason) => {
                    return Err(Error::Unavailable(reason));
                }
            }
            if self.watch.changed().await.is_err() {
                let final_snap = self.watch.borrow_and_update().clone();
                return match final_snap.status {
                    ProgressStatus::Ready { entry, .. } => {
                        let final_len = entry.bytes;
                        self.pinned = Some(entry);
                        if target_offset < final_len {
                            Ok(OffsetWaitOutcome::Available {
                                bytes_written: final_len,
                                final_len: Some(final_len),
                            })
                        } else {
                            Ok(OffsetWaitOutcome::PastEnd { final_len })
                        }
                    }
                    ProgressStatus::Failed(reason) => Err(Error::Unavailable(reason)),
                    ProgressStatus::Starting | ProgressStatus::Writing(_) => {
                        Err(Error::Unavailable("conversion cancelled".into()))
                    }
                };
            }
        }
    }

    /// Wait until the conversion finishes (and passes verification) and return
    /// its pinned finalized handle. Used by downloads.
    pub async fn wait_until_ready(&mut self) -> Result<Arc<PinnedCacheEntry>> {
        loop {
            let snap = self.watch.borrow_and_update().clone();
            match snap.status {
                ProgressStatus::Starting | ProgressStatus::Writing(_) => {}
                ProgressStatus::Ready { entry, .. } => {
                    self.pinned = Some(entry.clone());
                    return Ok(entry);
                }
                ProgressStatus::Failed(reason) => {
                    return Err(Error::Unavailable(reason));
                }
            }
            if self.watch.changed().await.is_err() {
                let final_snap = self.watch.borrow_and_update().clone();
                return match final_snap.status {
                    ProgressStatus::Ready { entry, .. } => {
                        self.pinned = Some(entry.clone());
                        Ok(entry)
                    }
                    ProgressStatus::Failed(reason) => Err(Error::Unavailable(reason)),
                    ProgressStatus::Starting | ProgressStatus::Writing(_) => {
                        Err(Error::Unavailable("conversion cancelled".into()))
                    }
                };
            }
        }
    }

    /// Read the next chunk at `self.offset`, waiting if the producer has not
    /// written that far yet. Returns an empty `Vec` on clean EOF.
    pub async fn read_chunk(&mut self, max_len: usize) -> io::Result<Vec<u8>> {
        let max_len = max_len.max(1);
        loop {
            let snap = self.watch.borrow_and_update().clone();
            // Fail fast: stop sending bytes as soon as an encode or verification fails.
            if let ProgressStatus::Failed(reason) = snap.status {
                return Err(io::Error::other(reason));
            }
            let read_file = match &snap.status {
                ProgressStatus::Starting => None,
                ProgressStatus::Writing(file) => Some(file.clone()),
                ProgressStatus::Ready { entry, read_file } => {
                    self.pinned = Some(entry.clone());
                    if self.offset >= entry.bytes {
                        return Ok(Vec::new());
                    }
                    Some(read_file.clone())
                }
                ProgressStatus::Failed(_) => unreachable!(),
            };

            if let Some(file) = read_file
                && self.offset < snap.bytes_written
            {
                let to_read = (snap.bytes_written - self.offset).min(max_len as u64) as usize;
                let offset = self.offset;
                let buf = tokio::task::spawn_blocking(move || {
                    read_at_exact_up_to(&file, offset, to_read)
                })
                .await
                .map_err(|e| io::Error::other(format!("progressive read task failed: {e}")))??;
                if buf.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "conversion cache file truncated before expected length",
                    ));
                }
                self.offset += buf.len() as u64;
                return Ok(buf);
            }

            if self.watch.changed().await.is_err() {
                let final_snap = self.watch.borrow_and_update().clone();
                if matches!(
                    final_snap.status,
                    ProgressStatus::Ready { .. } | ProgressStatus::Failed(_)
                ) {
                    continue;
                }
                return Err(io::Error::other("conversion cancelled"));
            }
        }
    }
}

#[cfg(unix)]
fn read_at_exact_up_to(file: &File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0u8; len];
    loop {
        match file.read_at(&mut buf, offset) {
            Ok(n) => {
                buf.truncate(n);
                return Ok(buf);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(not(unix))]
fn read_at_exact_up_to(file: &File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut cloned = file.try_clone()?;
    cloned.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    loop {
        match cloned.read(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                return Ok(buf);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}
