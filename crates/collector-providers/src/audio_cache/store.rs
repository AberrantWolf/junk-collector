//! On-disk LRU conversion cache with active-reader pinning and startup cleanup.
use super::index::{CacheIndex, IndexEntry};
use collector_app::{AudioCacheStats, CacheKey};
use collector_core::{Error, Result};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const ENTRIES_DIR: &str = "entries";
const TMP_DIR: &str = "tmp";
const INDEX_FILE: &str = "index.sqlite";
const MARKER_FILE: &str = ".collector-audio-cache";
const MARKER_MAGIC: &[u8] = b"collector-audio-cache-v1\n";

fn io_err(context: &str, error: io::Error) -> Error {
    Error::Storage(format!("conversion cache {context}: {error}"))
}

fn now_unix_nanos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

fn clean_path_components(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut cleaned = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            other => cleaned.push(other.as_os_str()),
        }
    }
    if cleaned.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        cleaned
    }
}

fn ensure_real_private_dir(path: &Path) -> Result<()> {
    let cleaned = clean_path_components(path);
    match fs::symlink_metadata(&cleaned) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(Error::Invalid(format!(
                    "conversion cache path {} must be a real directory, not a symlink",
                    path.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&cleaned).map_err(|e| io_err("create dir", e))?;
            let meta = fs::symlink_metadata(&cleaned).map_err(|e| io_err("stat dir", e))?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(Error::Invalid(format!(
                    "conversion cache path {} must be a real directory, not a symlink",
                    path.display()
                )));
            }
        }
        Err(err) => return Err(io_err("stat dir", err)),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&cleaned, fs::Permissions::from_mode(0o700))
            .map_err(|e| io_err("dir permissions", e))?;
    }
    Ok(())
}

fn write_cache_marker(marker: &Path) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(marker) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(MARKER_MAGIC)
                .map_err(|e| io_err("write cache marker", e))?;
            file.sync_data()
                .map_err(|e| io_err("sync cache marker", e))?;
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(io_err("create cache marker", err)),
    }
}

/// Verify positive ownership of `root` BEFORE modifying its permissions or
/// creating/reconciling subdirectories. Accepts either a newly created empty
/// directory or an existing directory containing our `.collector-audio-cache`
/// marker file; refuses any non-empty unrecognized directory (including ones
/// that happen to contain another application's `index.sqlite`).
fn prepare_and_verify_cache_root(root: &Path) -> Result<()> {
    let cleaned = clean_path_components(root);
    let marker = cleaned.join(MARKER_FILE);
    match fs::symlink_metadata(&cleaned) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&cleaned).map_err(|e| io_err("create dir", e))?;
            let meta = fs::symlink_metadata(&cleaned).map_err(|e| io_err("stat dir", e))?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(Error::Invalid(format!(
                    "conversion cache path {} must be a real directory, not a symlink",
                    root.display()
                )));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&cleaned, fs::Permissions::from_mode(0o700))
                    .map_err(|e| io_err("dir permissions", e))?;
            }
            write_cache_marker(&marker)?;
            return Ok(());
        }
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(Error::Invalid(format!(
                    "conversion cache path {} must be a real directory, not a symlink",
                    root.display()
                )));
            }
        }
        Err(err) => return Err(io_err("stat dir", err)),
    }

    // Existing directory: verify ownership before touching permissions or files.
    match fs::symlink_metadata(&marker) {
        Ok(meta) if meta.file_type().is_file() => {
            let content = fs::read(&marker).map_err(|e| io_err("read cache marker", e))?;
            if content != MARKER_MAGIC {
                return Err(Error::Invalid(format!(
                    "conversion cache marker {} has unexpected content",
                    marker.display()
                )));
            }
        }
        Ok(_) => {
            return Err(Error::Invalid(format!(
                "conversion cache marker {} must be a regular file",
                marker.display()
            )));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut entries = fs::read_dir(&cleaned).map_err(|e| io_err("read cache dir", e))?;
            if entries
                .next()
                .transpose()
                .map_err(|e| io_err("read cache dir", e))?
                .is_some()
            {
                return Err(Error::Invalid(format!(
                    "conversion cache directory {} is non-empty and does not contain a Collector audio cache marker",
                    root.display()
                )));
            }
            write_cache_marker(&marker)?;
        }
        Err(err) => return Err(io_err("stat cache marker", err)),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&cleaned, fs::Permissions::from_mode(0o700))
            .map_err(|e| io_err("dir permissions", e))?;
    }
    Ok(())
}

fn open_private_new(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).map_err(|e| io_err("create temp file", e))
}

fn remove_file_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(io_err("remove file", err)),
    }
}

struct StoreState {
    index: CacheIndex,
    max_bytes: u64,
    /// Monotonic counter incremented on every `clear()` or `set_max_bytes(0)`.
    /// Prevents any conversion started before a clear from repopulating the
    /// cache even if it was already detached/replaced in the flight table.
    clear_epoch: u64,
    /// In-memory mirror of indexed bytes so normal unpins avoid SQLite I/O.
    used_bytes: u64,
    /// Active pin refcounts keyed by immutable storage filename (`{uuid}.bin`).
    /// Each promoted generation gets its own unique filename, so replacing or
    /// clearing a key never overwrites or unlinks a file held by an active pin.
    pins: HashMap<String, usize>,
    /// Unindexed (cleared or superseded) filenames still held by active pins
    /// along with their byte sizes; deleted as soon as their last pin drops.
    retired_files: HashMap<String, u64>,
}

impl StoreState {
    fn is_file_pinned(&self, file_name: &str) -> bool {
        self.pins.get(file_name).copied().unwrap_or(0) > 0
    }

    fn refresh_used_bytes(&mut self) -> Result<(u64, u64)> {
        let (used, count) = self.index.stats()?;
        self.used_bytes = used;
        Ok((used, count))
    }
}

struct AudioCacheStoreInner {
    root: PathBuf,
    entries_dir: PathBuf,
    tmp_dir: PathBuf,
    state: Mutex<StoreState>,
}

impl AudioCacheStoreInner {
    fn entry_path(&self, file_name: &str) -> PathBuf {
        self.entries_dir.join(file_name)
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, StoreState>> {
        self.state
            .lock()
            .map_err(|_| Error::Unavailable("conversion cache state lock poisoned".into()))
    }

    fn evict_to_limit_locked(&self, state: &mut StoreState) -> Result<()> {
        let (mut used, _) = state.refresh_used_bytes()?;
        if used <= state.max_bytes {
            return Ok(());
        }
        for entry in state.index.list_lru()? {
            if used <= state.max_bytes {
                break;
            }
            if state.is_file_pinned(&entry.file_name) {
                continue;
            }
            // Remove file before dropping index row so failed deletions never
            // cause index usage to underreport disk usage.
            remove_file_if_exists(&self.entry_path(&entry.file_name))?;
            state.index.delete(&entry.key)?;
            used = used.saturating_sub(entry.bytes);
            state.used_bytes = used;
        }
        Ok(())
    }

    fn clear_locked(&self, state: &mut StoreState) -> Result<()> {
        for entry in state.index.list_lru()? {
            if state.is_file_pinned(&entry.file_name) {
                // Remove from index immediately so cleared entries cannot reappear
                // after a crash; the file itself stays alive until its last pin drops.
                state.index.delete(&entry.key)?;
                state.retired_files.insert(entry.file_name, entry.bytes);
                continue;
            }
            remove_file_if_exists(&self.entry_path(&entry.file_name))?;
            state.index.delete(&entry.key)?;
        }
        state.refresh_used_bytes()?;
        Ok(())
    }

    fn unpin_and_cleanup(self: &Arc<Self>, file_name: &str) {
        let (retired_path, check_evict) = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            let remaining = match state.pins.get_mut(file_name) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    *count
                }
                Some(_) => {
                    state.pins.remove(file_name);
                    0
                }
                None => 0,
            };
            if remaining > 0 {
                return;
            }
            let retired = state
                .retired_files
                .remove(file_name)
                .map(|_| self.entry_path(file_name));
            let over_limit = state.used_bytes > state.max_bytes;
            (retired, over_limit)
        };
        if let Some(path) = retired_path {
            let _ = remove_file_if_exists(&path);
        }
        if check_evict
            && let Ok(mut state) = self.state.lock()
            && state.used_bytes > state.max_bytes
        {
            let _ = self.evict_to_limit_locked(&mut state);
        }
    }
}

/// Handle to a temporary `.part` file in `{cache_dir}/tmp/`.
/// Removed automatically on drop unless promoted or persisted.
pub struct TempCacheFile {
    path: PathBuf,
    keep: bool,
}

impl TempCacheFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Disarm automatic cleanup when transferring ownership (e.g. after rename).
    pub fn into_path(mut self) -> PathBuf {
        self.keep = true;
        self.path.clone()
    }
}

impl Drop for TempCacheFile {
    fn drop(&mut self) {
        if !self.keep {
            let path = self.path.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = fs::remove_file(path);
                });
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
}

enum PinBacking {
    /// Entry tracked in `AudioCacheStore` by immutable `file_name`.
    Indexed {
        store: Arc<AudioCacheStoreInner>,
        file_name: String,
    },
    /// Ephemeral file (used if cache was disabled mid-encode); deleted on drop.
    Ephemeral { path: PathBuf },
}

/// Pinned reference to a finalized cached track.
/// While alive, the cached file cannot be overwritten or evicted by LRU pressure.
pub struct PinnedCacheEntry {
    pub key: CacheKey,
    pub path: PathBuf,
    pub media_type: String,
    pub bytes: u64,
    backing: PinBacking,
}

impl std::fmt::Debug for PinnedCacheEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedCacheEntry")
            .field("key", &self.key)
            .field("path", &self.path)
            .field("media_type", &self.media_type)
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl PinnedCacheEntry {
    pub fn open_read(&self) -> Result<File> {
        File::open(&self.path).map_err(|e| io_err("open cached entry", e))
    }

    /// True when this entry is backed by an unindexed temporary file that will
    /// be deleted as soon as the last active reader drops it.
    pub fn is_ephemeral(&self) -> bool {
        matches!(self.backing, PinBacking::Ephemeral { .. })
    }

    pub(crate) fn ephemeral_from_temp(
        key: CacheKey,
        temp: TempCacheFile,
        media_type: String,
    ) -> Result<Self> {
        let meta = fs::symlink_metadata(temp.path()).map_err(|e| io_err("stat temp", e))?;
        if !meta.file_type().is_file() {
            return Err(Error::Invalid(
                "cache temp path must be a regular file".into(),
            ));
        }
        let bytes = meta.len();
        let path = temp.into_path();
        Ok(Self {
            key,
            path: path.clone(),
            media_type,
            bytes,
            backing: PinBacking::Ephemeral { path },
        })
    }
}

impl Drop for PinnedCacheEntry {
    fn drop(&mut self) {
        match &self.backing {
            PinBacking::Indexed { store, file_name } => {
                // Offload both lock acquisition and cleanup when dropped on a Tokio worker thread.
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let store = store.clone();
                    let file_name = file_name.clone();
                    handle.spawn_blocking(move || {
                        store.unpin_and_cleanup(&file_name);
                    });
                } else {
                    store.unpin_and_cleanup(file_name);
                }
            }
            PinBacking::Ephemeral { path } => {
                let path = path.clone();
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn_blocking(move || {
                        let _ = remove_file_if_exists(&path);
                    });
                } else {
                    let _ = remove_file_if_exists(&path);
                }
            }
        }
    }
}

/// Thread-safe on-disk conversion cache store.
#[derive(Clone)]
pub struct AudioCacheStore {
    inner: Arc<AudioCacheStoreInner>,
}

impl AudioCacheStore {
    /// Open or initialize the conversion cache directory and reconcile any
    /// leftover temp files or orphaned entries from a previous crash.
    pub fn open(root: impl AsRef<Path>, max_bytes: u64) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let entries_dir = root.join(ENTRIES_DIR);
        let tmp_dir = root.join(TMP_DIR);
        prepare_and_verify_cache_root(&root)?;
        ensure_real_private_dir(&entries_dir)?;
        ensure_real_private_dir(&tmp_dir)?;

        let index = CacheIndex::open_or_recreate(&root.join(INDEX_FILE))?;
        let (used_bytes, _) = index.stats()?;

        let inner = Arc::new(AudioCacheStoreInner {
            root,
            entries_dir,
            tmp_dir,
            state: Mutex::new(StoreState {
                index,
                max_bytes,
                clear_epoch: 0,
                used_bytes,
                pins: HashMap::new(),
                retired_files: HashMap::new(),
            }),
        });
        let store = Self { inner };
        store.reconcile_on_startup()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    pub fn max_bytes(&self) -> Result<u64> {
        Ok(self.inner.lock_state()?.max_bytes)
    }

    pub fn clear_epoch(&self) -> Result<u64> {
        Ok(self.inner.lock_state()?.clear_epoch)
    }

    /// Create a fresh temporary file inside `{cache_dir}/tmp/` for writing an
    /// in-progress conversion.
    pub fn create_temp_file(&self) -> Result<(TempCacheFile, File)> {
        let path = self
            .inner
            .tmp_dir
            .join(format!("{}.part", uuid::Uuid::now_v7()));
        let file = open_private_new(&path)?;
        Ok((TempCacheFile { path, keep: false }, file))
    }

    /// Check whether a key is currently present without updating its LRU timestamp.
    pub fn contains(&self, key: &CacheKey) -> Result<bool> {
        let state = self.inner.lock_state()?;
        if state.max_bytes == 0 {
            return Ok(false);
        }
        let Some(entry) = state.index.get(key)? else {
            return Ok(false);
        };
        let path = self.inner.entry_path(&entry.file_name);
        Ok(fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == entry.bytes))
    }

    /// Look up a finalized entry, update its LRU `last_used_at`, and return a
    /// pinned handle that protects its file from overwrite and eviction.
    pub fn lookup_and_pin(&self, key: &CacheKey) -> Result<Option<PinnedCacheEntry>> {
        let mut state = self.inner.lock_state()?;
        if state.max_bytes == 0 {
            return Ok(None);
        }
        let Some(entry) = state.index.get(key)? else {
            return Ok(None);
        };
        let path = self.inner.entry_path(&entry.file_name);
        let valid = fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == entry.bytes);
        if !valid {
            let _ = remove_file_if_exists(&path);
            state.index.delete(key)?;
            state.refresh_used_bytes()?;
            return Ok(None);
        }
        let now = now_unix_nanos();
        state.index.touch(key, now)?;
        *state.pins.entry(entry.file_name.clone()).or_default() += 1;
        Ok(Some(PinnedCacheEntry {
            key: key.clone(),
            path,
            media_type: entry.media_type,
            bytes: entry.bytes,
            backing: PinBacking::Indexed {
                store: self.inner.clone(),
                file_name: entry.file_name,
            },
        }))
    }

    /// Atomically promote a finished temp file into the cache under a fresh
    /// unique filename, returning a pinned handle. If the cache is currently
    /// disabled (`max_bytes == 0`) or `skip_cache` is set when checked under
    /// the store lock, keeps the file ephemeral and deletes it on drop.
    pub fn promote_temp_if_allowed(
        &self,
        key: &CacheKey,
        temp: TempCacheFile,
        media_type: &str,
        last_used_override: Option<i64>,
        skip_cache: Option<&std::sync::atomic::AtomicBool>,
        expected_clear_epoch: Option<u64>,
    ) -> Result<PinnedCacheEntry> {
        let meta = fs::symlink_metadata(temp.path()).map_err(|e| io_err("stat temp", e))?;
        if !meta.file_type().is_file() {
            return Err(Error::Invalid(
                "cache temp path must be a regular file".into(),
            ));
        }
        let bytes = meta.len();

        let mut state = self.inner.lock_state()?;
        let skipped =
            skip_cache.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
        let epoch_mismatch =
            expected_clear_epoch.is_some_and(|expected| expected != state.clear_epoch);
        let pinned_indexed_bytes = state
            .index
            .list_lru()?
            .into_iter()
            .filter(|entry| state.is_file_pinned(&entry.file_name))
            .fold(0u64, |acc, entry| acc.saturating_add(entry.bytes));
        let retired_pinned_bytes = state
            .retired_files
            .values()
            .copied()
            .fold(0u64, u64::saturating_add);
        let pinned_bytes = pinned_indexed_bytes.saturating_add(retired_pinned_bytes);

        // Keep entries ephemeral (deleted when the last active reader drops)
        // whenever caching is disabled/cleared, the entry alone exceeds the
        // budget (avoiding wiping useful entries for one oversized track), or
        // active pinned readers already occupy too much of the budget for
        // eviction to keep persistent cache disk usage within `max_bytes`.
        if state.max_bytes == 0
            || skipped
            || epoch_mismatch
            || bytes > state.max_bytes
            || pinned_bytes.saturating_add(bytes) > state.max_bytes
        {
            let path = temp.into_path();
            return Ok(PinnedCacheEntry {
                key: key.clone(),
                path: path.clone(),
                media_type: media_type.to_owned(),
                bytes,
                backing: PinBacking::Ephemeral { path },
            });
        }

        let previous = state.index.get(key)?;
        let file_name = format!("{}.bin", uuid::Uuid::now_v7());
        let target = self.inner.entry_path(&file_name);
        fs::rename(temp.path(), &target).map_err(|e| io_err("promote temp file", e))?;
        let _ = temp.into_path();

        let now = now_unix_nanos();
        let last_used_at = last_used_override.unwrap_or(now);
        let entry = IndexEntry {
            key: key.clone(),
            file_name: file_name.clone(),
            media_type: media_type.to_owned(),
            bytes,
            created_at: now,
            last_used_at,
        };
        if let Err(err) = state.index.upsert(&entry) {
            let _ = remove_file_if_exists(&target);
            return Err(err);
        }

        // Retire any superseded file without disrupting active pins on it.
        if let Some(prev) = previous {
            if state.is_file_pinned(&prev.file_name) {
                state.retired_files.insert(prev.file_name, prev.bytes);
            } else {
                let _ = remove_file_if_exists(&self.inner.entry_path(&prev.file_name));
            }
        }

        *state.pins.entry(file_name.clone()).or_default() += 1;
        if let Err(err) = self.inner.evict_to_limit_locked(&mut state) {
            // Roll back pin so a failed eviction can never leak a pin count.
            match state.pins.get_mut(&file_name) {
                Some(count) if *count > 1 => *count -= 1,
                Some(_) => {
                    state.pins.remove(&file_name);
                }
                None => {}
            }
            return Err(err);
        }

        Ok(PinnedCacheEntry {
            key: key.clone(),
            path: target,
            media_type: entry.media_type,
            bytes,
            backing: PinBacking::Indexed {
                store: self.inner.clone(),
                file_name,
            },
        })
    }

    /// Convenience wrapper around `promote_temp_if_allowed` without an external skip flag.
    pub fn promote_temp(
        &self,
        key: &CacheKey,
        temp: TempCacheFile,
        media_type: &str,
        last_used_override: Option<i64>,
    ) -> Result<PinnedCacheEntry> {
        self.promote_temp_if_allowed(key, temp, media_type, last_used_override, None, None)
    }

    /// Copy an existing file from another filesystem (e.g. archive migration)
    /// into the cache with an explicit `last_used_at` timestamp in Unix nanos.
    /// Does not evict immediately so callers can batch-import and then call
    /// `enforce_limit()`.
    pub fn import_file(
        &self,
        key: &CacheKey,
        source_path: &Path,
        media_type: &str,
        last_used_at: i64,
    ) -> Result<u64> {
        if self.max_bytes()? == 0 {
            return Ok(0);
        }
        let src_meta =
            fs::symlink_metadata(source_path).map_err(|e| io_err("stat import source", e))?;
        if !src_meta.file_type().is_file() {
            return Err(Error::Invalid(
                "import source must be a regular file".into(),
            ));
        }
        let expected_len = src_meta.len();
        let (temp, mut dest) = self.create_temp_file()?;
        let mut src = File::open(source_path).map_err(|e| io_err("open import source", e))?;
        let copied = io::copy(&mut src, &mut dest).map_err(|e| io_err("copy import source", e))?;
        if copied != expected_len {
            return Err(Error::Storage(
                "imported cache file changed size during copy".into(),
            ));
        }
        dest.sync_data()
            .map_err(|e| io_err("sync imported file", e))?;
        drop(dest);

        let mut state = self.inner.lock_state()?;
        if state.max_bytes == 0 {
            return Ok(0);
        }
        let previous = state.index.get(key)?;
        let file_name = format!("{}.bin", uuid::Uuid::now_v7());
        let target = self.inner.entry_path(&file_name);
        fs::rename(temp.path(), &target).map_err(|e| io_err("place imported file", e))?;
        let _ = temp.into_path();

        let entry = IndexEntry {
            key: key.clone(),
            file_name: file_name.clone(),
            media_type: media_type.to_owned(),
            bytes: copied,
            created_at: now_unix_nanos(),
            last_used_at,
        };
        if let Err(err) = state.index.upsert(&entry) {
            let _ = remove_file_if_exists(&target);
            return Err(err);
        }
        if let Some(prev) = previous {
            if state.is_file_pinned(&prev.file_name) {
                state.retired_files.insert(prev.file_name, prev.bytes);
            } else {
                let _ = remove_file_if_exists(&self.inner.entry_path(&prev.file_name));
            }
        }
        state.refresh_used_bytes()?;
        Ok(copied)
    }

    /// Evict oldest unpinned entries until total size is within `max_bytes`.
    pub fn enforce_limit(&self) -> Result<()> {
        let mut state = self.inner.lock_state()?;
        if state.max_bytes == 0 {
            self.inner.clear_locked(&mut state)?;
        } else {
            self.inner.evict_to_limit_locked(&mut state)?;
        }
        Ok(())
    }

    /// Update the configured size limit and immediately enforce eviction (or
    /// clear all unpinned entries when set to `0`).
    pub fn set_max_bytes(&self, max_bytes: u64) -> Result<AudioCacheStats> {
        let mut state = self.inner.lock_state()?;
        state.max_bytes = max_bytes;
        if max_bytes == 0 {
            state.clear_epoch = state.clear_epoch.wrapping_add(1);
            self.inner.clear_locked(&mut state)?;
        } else {
            self.inner.evict_to_limit_locked(&mut state)?;
        }
        let (used_bytes, file_count) = state.refresh_used_bytes()?;
        Ok(AudioCacheStats {
            used_bytes,
            file_count,
            active_conversions: 0,
        })
    }

    /// Empty the cache: removes all entries from the index immediately, deletes
    /// unpinned files immediately, and retires pinned files for deletion on drop.
    pub fn clear(&self) -> Result<AudioCacheStats> {
        let mut state = self.inner.lock_state()?;
        state.clear_epoch = state.clear_epoch.wrapping_add(1);
        self.inner.clear_locked(&mut state)?;
        let (used_bytes, file_count) = state.refresh_used_bytes()?;
        Ok(AudioCacheStats {
            used_bytes,
            file_count,
            active_conversions: 0,
        })
    }

    pub fn stats(&self, active_conversions: u64) -> Result<AudioCacheStats> {
        let mut state = self.inner.lock_state()?;
        let (used_bytes, file_count) = state.refresh_used_bytes()?;
        Ok(AudioCacheStats {
            used_bytes,
            file_count,
            active_conversions,
        })
    }

    fn reconcile_on_startup(&self) -> Result<()> {
        // 1. Clean abandoned temp files from prior crashes.
        if let Ok(entries) = fs::read_dir(&self.inner.tmp_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }

        let mut state = self.inner.lock_state()?;
        // 2. Drop index rows whose files are missing, non-regular, or mismatched in size.
        let mut valid_filenames = HashSet::new();
        for entry in state.index.list_lru()? {
            let path = self.inner.entry_path(&entry.file_name);
            let ok = fs::symlink_metadata(&path)
                .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == entry.bytes);
            if ok {
                valid_filenames.insert(entry.file_name);
            } else {
                let _ = remove_file_if_exists(&path);
                state.index.delete(&entry.key)?;
            }
        }

        // 3. Remove orphaned or previously cleared-while-pinned files in entries/.
        if let Ok(entries) = fs::read_dir(&self.inner.entries_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let keep = name.to_str().is_some_and(|s| valid_filenames.contains(s));
                if !keep {
                    let path = entry.path();
                    if entry.file_type().is_ok_and(|t| t.is_dir()) {
                        let _ = fs::remove_dir_all(&path);
                    } else {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }

        // 4. Enforce configured limit.
        if state.max_bytes == 0 {
            self.inner.clear_locked(&mut state)?;
        } else {
            self.inner.evict_to_limit_locked(&mut state)?;
        }
        state.refresh_used_bytes()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn key(byte: u8) -> CacheKey {
        CacheKey::from_hex(&format!("{byte:02x}").repeat(32)).unwrap()
    }

    fn write_entry(
        store: &AudioCacheStore,
        key: &CacheKey,
        fill: u8,
        size: usize,
        ts: Option<i64>,
    ) -> PinnedCacheEntry {
        let (temp, mut file) = store.create_temp_file().unwrap();
        file.write_all(&vec![fill; size]).unwrap();
        file.sync_data().unwrap();
        drop(file);
        store.promote_temp(key, temp, "audio/flac", ts).unwrap()
    }

    #[test]
    fn lru_eviction_respects_touch_order_and_pins() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 250).unwrap();
        let k1 = key(1);
        let k2 = key(2);
        let k3 = key(3);

        let p1 = write_entry(&store, &k1, 1, 100, Some(10));
        drop(p1);
        let p2 = write_entry(&store, &k2, 2, 100, Some(20));
        drop(p2);

        // Touch k1 so k2 becomes the oldest.
        let p1_pinned = store.lookup_and_pin(&k1).unwrap().unwrap();
        assert_eq!(p1_pinned.bytes, 100);
        drop(p1_pinned);

        // Insert k3 (100B) -> total 300B > 250B -> k2 evicted, k1 kept.
        let p3 = write_entry(&store, &k3, 3, 100, None);
        drop(p3);
        assert!(store.contains(&k1).unwrap());
        assert!(!store.contains(&k2).unwrap());
        assert!(store.contains(&k3).unwrap());
        assert_eq!(store.stats(0).unwrap().used_bytes, 200);

        // Pin k3, make k1 oldest, insert k2 -> k1 evicted, pinned k3 kept.
        let p3_pinned = store.lookup_and_pin(&k3).unwrap().unwrap();
        let p1_again = write_entry(&store, &k1, 1, 100, Some(1));
        drop(p1_again);
        let p2_new = write_entry(&store, &k2, 2, 100, None);
        drop(p2_new);
        assert!(store.contains(&k3).unwrap());
        assert!(store.contains(&k2).unwrap());
        assert!(!store.contains(&k1).unwrap());
        drop(p3_pinned);
    }

    #[test]
    fn clear_and_repromote_keep_old_pin_readable_without_resurrecting_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 1024).unwrap();
        let k1 = key(1);
        let k2 = key(2);

        let p1 = write_entry(&store, &k1, 0x11, 100, None);
        let p2 = write_entry(&store, &k2, 0x22, 100, None);
        drop(p2);

        store.clear().unwrap();
        assert!(!store.contains(&k2).unwrap());
        assert!(!store.contains(&k1).unwrap());
        assert!(store.lookup_and_pin(&k1).unwrap().is_none());
        assert_eq!(store.stats(0).unwrap().file_count, 0);

        // Re-promote k1 with different size/bytes while p1 is still pinned.
        let p1_new = write_entry(&store, &k1, 0x33, 120, None);
        assert_ne!(p1.path, p1_new.path);

        // Old handle p1 still opens and reads its exact original 100 bytes.
        let mut old_bytes = Vec::new();
        p1.open_read().unwrap().read_to_end(&mut old_bytes).unwrap();
        assert_eq!(old_bytes, vec![0x11; 100]);

        // Even if p1_new is dropped and cleared, p1 remains readable until dropped.
        drop(p1_new);
        store.clear().unwrap();
        let mut old_bytes_again = Vec::new();
        p1.open_read()
            .unwrap()
            .read_to_end(&mut old_bytes_again)
            .unwrap();
        assert_eq!(old_bytes_again, vec![0x11; 100]);

        let old_path = p1.path.clone();
        drop(p1);
        assert!(!old_path.exists());
    }

    #[test]
    fn startup_reconciliation_recovers_corrupt_index_and_cleans_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let k1 = key(1);
        let k2 = key(2);
        let k1_path;
        {
            let store = AudioCacheStore::open(dir.path(), 1024).unwrap();
            let p1 = write_entry(&store, &k1, 1, 100, Some(10));
            k1_path = p1.path.clone();
            let p2 = write_entry(&store, &k2, 2, 100, Some(20));
            drop(p1);
            drop(p2);
            let (temp, _f) = store.create_temp_file().unwrap();
            let _ = temp.into_path();
        }
        // Delete k1's file externally and plant an unindexed orphan file.
        fs::remove_file(&k1_path).unwrap();
        let orphan = dir.path().join("entries/orphan.bin");
        fs::write(&orphan, b"stray").unwrap();

        let reopened = AudioCacheStore::open(dir.path(), 1024).unwrap();
        assert!(!reopened.contains(&k1).unwrap());
        assert!(reopened.contains(&k2).unwrap());
        assert!(!orphan.exists());
        assert_eq!(fs::read_dir(dir.path().join("tmp")).unwrap().count(), 0);
        assert_eq!(reopened.stats(0).unwrap().file_count, 1);
        drop(reopened);

        // Corrupt index.sqlite completely -> startup recreates clean empty cache.
        fs::write(dir.path().join(INDEX_FILE), b"not a sqlite database").unwrap();
        let recovered = AudioCacheStore::open(dir.path(), 1024).unwrap();
        assert_eq!(recovered.stats(0).unwrap().file_count, 0);
        assert_eq!(fs::read_dir(dir.path().join("entries")).unwrap().count(), 0);
    }

    #[test]
    fn import_file_preserves_timestamp_and_skips_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        let f1 = src.join("old.flac");
        let f2 = src.join("new.flac");
        fs::write(&f1, vec![1u8; 100]).unwrap();
        fs::write(&f2, vec![2u8; 100]).unwrap();

        let disabled = AudioCacheStore::open(dir.path().join("off"), 0).unwrap();
        assert_eq!(
            disabled
                .import_file(&key(10), &f1, "audio/flac", 1000)
                .unwrap(),
            0
        );
        assert_eq!(disabled.stats(0).unwrap().file_count, 0);

        let store = AudioCacheStore::open(dir.path().join("cache"), 150).unwrap();
        let k_old = key(10);
        let k_new = key(11);
        store.import_file(&k_old, &f1, "audio/flac", 1000).unwrap();
        store.import_file(&k_new, &f2, "audio/flac", 2000).unwrap();
        assert_eq!(store.stats(0).unwrap().used_bytes, 200);

        store.enforce_limit().unwrap();
        assert!(!store.contains(&k_old).unwrap());
        assert!(store.contains(&k_new).unwrap());
        assert_eq!(store.stats(0).unwrap().used_bytes, 100);
    }

    #[cfg(unix)]
    #[test]
    fn open_refuses_symlinked_subdirectories() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"keep").unwrap();

        // Initialize a genuine cache first so ownership passes and the
        // subdirectory symlink guard itself is exercised on reopen.
        let cache = dir.path().join("cache");
        drop(AudioCacheStore::open(&cache, 1024).unwrap());
        fs::remove_dir_all(cache.join("entries")).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("entries")).unwrap();

        assert!(AudioCacheStore::open(&cache, 1024).is_err());
        assert_eq!(fs::read(outside.join("precious.txt")).unwrap(), b"keep");
    }

    #[test]
    fn oversized_and_pinned_limit_entries_stay_ephemeral() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::open(dir.path(), 200).unwrap();
        let k1 = key(1);
        let k2 = key(2);
        let k_big = key(3);
        let k3 = key(4);

        let p1 = write_entry(&store, &k1, 1, 100, Some(10));
        drop(p1);
        assert!(store.contains(&k1).unwrap());

        // Single entry larger than max_bytes stays ephemeral and does not evict k1.
        let p_big = write_entry(&store, &k_big, 9, 250, Some(20));
        let big_path = p_big.path.clone();
        assert!(!store.contains(&k_big).unwrap());
        assert!(store.contains(&k1).unwrap());
        assert!(big_path.exists());
        drop(p_big);
        assert!(!big_path.exists());

        // Pinning entries that fill max_bytes forces new promotions to stay ephemeral
        // rather than growing persistent cache usage past max_bytes.
        let pin1 = store.lookup_and_pin(&k1).unwrap().unwrap();
        let pin2 = write_entry(&store, &k2, 2, 100, Some(30));
        assert_eq!(store.stats(0).unwrap().used_bytes, 200);

        let pin3 = write_entry(&store, &k3, 3, 50, Some(40));
        let p3_path = pin3.path.clone();
        assert!(!store.contains(&k3).unwrap());
        assert_eq!(store.stats(0).unwrap().used_bytes, 200);
        assert!(p3_path.exists());
        drop(pin3);
        assert!(!p3_path.exists());
        drop(pin1);
        drop(pin2);
    }

    #[test]
    fn open_refuses_unrecognized_non_empty_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("unrelated.txt");
        let foreign_index = dir.path().join(INDEX_FILE);
        fs::write(&file, b"do not delete").unwrap();
        fs::write(&foreign_index, b"another app's sqlite").unwrap();
        #[cfg(unix)]
        let orig_mode = {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            fs::symlink_metadata(dir.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };

        assert!(AudioCacheStore::open(dir.path(), 1024).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"do not delete");
        assert_eq!(fs::read(&foreign_index).unwrap(), b"another app's sqlite");
        assert!(!dir.path().join(ENTRIES_DIR).exists());
        assert!(!dir.path().join(MARKER_FILE).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let after_mode = fs::symlink_metadata(dir.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(after_mode, orig_mode);
        }
    }
}
