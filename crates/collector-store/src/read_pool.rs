//! Bounded leases over separate, read-only SQLite connections.
use crate::{Connection, Error, Path, PathBuf, Result, StdMutex, storage};
use rusqlite::OpenFlags;
use std::{ops::Deref, sync::Condvar, time::Duration};

pub(crate) const CONNECTIONS: usize = 16;
#[cfg(not(test))]
const WAIT: Duration = Duration::from_secs(3);
#[cfg(test)]
const WAIT: Duration = Duration::from_millis(200);
#[cfg(not(test))]
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
const BUSY_TIMEOUT: Duration = Duration::from_millis(200);

struct PoolState {
    idle: Vec<Connection>,
    created: usize,
}

pub(crate) struct ReadPool {
    state_dir: PathBuf,
    inner: StdMutex<PoolState>,
    available: Condvar,
}

impl ReadPool {
    fn open_connection(state: &Path) -> Result<Connection> {
        let db = Connection::open_with_flags(
            state.join("catalog.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(storage)?;
        db.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
        // ATTACH inherits the read-only open flags of the main connection.
        db.execute(
            "ATTACH DATABASE ? AS private",
            [state.join("private.sqlite").to_string_lossy().as_ref()],
        )
        .map_err(storage)?;
        if !db.is_readonly("main").map_err(storage)?
            || !db.is_readonly("private").map_err(storage)?
        {
            return Err(Error::Storage("catalog read connection is writable".into()));
        }
        db.pragma_update(None, "query_only", true)
            .map_err(storage)?;
        db.pragma_update(None, "temp_store", "MEMORY")
            .map_err(storage)?;
        db.pragma_update(None, "cache_size", -4000i64)
            .map_err(storage)?;
        Ok(db)
    }

    pub(crate) fn open(state: &Path) -> Result<Self> {
        // Open one connection eagerly to validate read-only access at startup;
        // open additional readers lazily on demand up to CONNECTIONS.
        let initial = Self::open_connection(state)?;
        let mut idle = Vec::with_capacity(CONNECTIONS);
        idle.push(initial);
        Ok(Self {
            state_dir: state.to_owned(),
            inner: StdMutex::new(PoolState { idle, created: 1 }),
            available: Condvar::new(),
        })
    }

    pub(crate) fn acquire(&self) -> Result<ReadLease<'_>> {
        let mut guard = self.inner.lock().map_err(storage)?;
        if let Some(db) = guard.idle.pop() {
            return Ok(ReadLease {
                pool: self,
                db: Some(db),
            });
        }
        if guard.created < CONNECTIONS {
            guard.created += 1;
            drop(guard);
            match Self::open_connection(&self.state_dir) {
                Ok(db) => {
                    return Ok(ReadLease {
                        pool: self,
                        db: Some(db),
                    });
                }
                Err(error) => {
                    if let Ok(mut guard) = self.inner.lock() {
                        guard.created -= 1;
                        self.available.notify_one();
                    }
                    return Err(error);
                }
            }
        }
        let (mut guard, _) = self
            .available
            .wait_timeout_while(guard, WAIT, |state| state.idle.is_empty())
            .map_err(storage)?;
        Ok(ReadLease {
            pool: self,
            db: Some(guard.idle.pop().ok_or(Error::CatalogBusy)?),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_each(&self, visit: impl Fn(&mut Connection)) {
        let mut guard = self.inner.lock().unwrap();
        assert_eq!(guard.idle.len(), guard.created);
        while guard.created < CONNECTIONS {
            let db = Self::open_connection(&self.state_dir).unwrap();
            guard.idle.push(db);
            guard.created += 1;
        }
        guard.idle.iter_mut().for_each(visit);
    }
}

pub(crate) struct ReadLease<'a> {
    pool: &'a ReadPool,
    db: Option<Connection>,
}

impl Deref for ReadLease<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.db.as_ref().expect("live read lease")
    }
}

impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.pool.inner.lock() {
            guard.idle.push(self.db.take().expect("live read lease"));
            self.pool.available.notify_one();
        }
    }
}
