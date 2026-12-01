use crate::*;

// All Store mutex admission shares the archive guard. Private-only account
// recovery uses its separate existing-state opener and remains available offline.
pub(crate) struct Mutex<T> {
    pub(crate) inner: StdMutex<T>,
    guard: Arc<storage_guard::ArchiveGuard>,
    archive_io: bool,
    admission: Option<write_admission::WriteAdmission>,
}
impl<T> Mutex<T> {
    pub(crate) fn guarded(value: T, guard: &Arc<storage_guard::ArchiveGuard>) -> Self {
        Self {
            inner: StdMutex::new(value),
            guard: guard.clone(),
            archive_io: false,
            admission: None,
        }
    }
    pub(crate) fn with_archive_io(mut self) -> Self {
        self.archive_io = true;
        self
    }

    pub(crate) fn with_write_admission(mut self) -> Self {
        self.admission = Some(write_admission::WriteAdmission::default());
        self
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, T>> {
        self.lock_with_priority(false)
    }

    pub(crate) fn lock_urgent(&self) -> Result<MutexGuard<'_, T>> {
        self.lock_with_priority(true)
    }

    pub(crate) fn lock_with_priority(&self, urgent: bool) -> Result<MutexGuard<'_, T>> {
        if self.archive_io {
            self.guard.check_latched()?;
        } else {
            self.guard.check_local_operation()?;
        }
        let started = std::time::Instant::now();
        let admitted = self
            .admission
            .as_ref()
            .map(|lane| lane.enter(urgent))
            .transpose()?;
        let value = self
            .inner
            .lock()
            .map_err(|_| Error::Unavailable("storage lock poisoned; restart required".into()))?;
        if started.elapsed() >= std::time::Duration::from_millis(50) {
            tracing::debug!(
                archive_io = self.archive_io,
                wait_ms = started.elapsed().as_millis(),
                "store lock wait"
            );
        }
        if self.archive_io {
            self.guard.check()?;
        } else {
            self.guard.check_freshness()?;
        }
        Ok(MutexGuard {
            value,
            _admitted: admitted,
            acquired: std::time::Instant::now(),
            trace_hold: self.archive_io || self.admission.is_some(),
        })
    }
}
pub(crate) struct MutexGuard<'a, T> {
    value: StdMutexGuard<'a, T>,
    _admitted: Option<write_admission::WritePermit<'a>>,
    acquired: std::time::Instant,
    trace_hold: bool,
}

impl<T> std::ops::Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> std::ops::DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        if self.trace_hold && self.acquired.elapsed() >= std::time::Duration::from_millis(50) {
            tracing::debug!(
                sql = self._admitted.is_some(),
                held_ms = self.acquired.elapsed().as_millis(),
                "store lock held"
            );
        }
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock()
}
pub(crate) struct ProcessLock(pub(crate) File);
impl Drop for ProcessLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

pub(crate) fn process_lock_error(error: std::io::Error, area: &str) -> Error {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Error::Unavailable(format!("{area} is already in use"))
    } else {
        Error::Storage(format!("could not acquire {area} process lock: {error}"))
    }
}

#[cfg(test)]
mod process_lock_tests {
    use super::*;

    #[test]
    fn last_owner_releases_lock_even_while_duplicate_descriptor_exists() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("writer.lock");
        let file = File::create(&path).unwrap();
        file.try_lock_exclusive().unwrap();
        let duplicate = file.try_clone().unwrap();
        let guard = Arc::new(ProcessLock(file));
        let other_owner = guard.clone();
        drop(guard);
        let contender = File::open(&path).unwrap();
        assert!(contender.try_lock_exclusive().is_err());
        drop(other_owner);
        contender.try_lock_exclusive().unwrap();
        fs2::FileExt::unlock(&contender).unwrap();
        drop(duplicate);
    }
}
