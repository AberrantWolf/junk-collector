//! SQLite-backed LRU metadata index for the conversion cache.
use collector_app::CacheKey;
use collector_core::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{fs, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexEntry {
    pub key: CacheKey,
    pub file_name: String,
    pub media_type: String,
    pub bytes: u64,
    pub created_at: i64,
    pub last_used_at: i64,
}

pub(crate) struct CacheIndex {
    db: Connection,
}

fn db_err(error: rusqlite::Error) -> Error {
    Error::Storage(format!("conversion cache index error: {error}"))
}

fn to_i64(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| Error::Invalid("conversion cache size overflow".into()))
}

fn from_i64(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| Error::Storage("negative conversion cache size".into()))
}

pub(crate) fn is_safe_file_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".bin") else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 128
        && stem
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
}

fn is_corruption_error(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn remove_sqlite_files(path: &Path) {
    let _ = fs::remove_file(path);
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let _ = fs::remove_file(wal);
    let mut shm = path.as_os_str().to_os_string();
    shm.push("-shm");
    let _ = fs::remove_file(shm);
}

impl CacheIndex {
    /// Open the disposable cache index, recreating it from scratch if corrupt.
    pub(crate) fn open_or_recreate(path: &Path) -> Result<Self> {
        match Self::open_checked(path) {
            Ok(index) => Ok(index),
            Err(OpenError::Corrupt) => {
                remove_sqlite_files(path);
                Self::open_checked(path).map_err(|err| match err {
                    OpenError::Corrupt => {
                        Error::Storage("conversion cache index remained corrupt after reset".into())
                    }
                    OpenError::Other(e) => e,
                })
            }
            Err(OpenError::Other(err)) => Err(err),
        }
    }

    fn open_checked(path: &Path) -> std::result::Result<Self, OpenError> {
        let db = Connection::open(path).map_err(OpenError::from_sqlite)?;
        let quick: String = db
            .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
            .map_err(OpenError::from_sqlite)?;
        if quick != "ok" {
            return Err(OpenError::Corrupt);
        }
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS cache_entries (
                 key TEXT PRIMARY KEY,
                 file_name TEXT NOT NULL,
                 media_type TEXT NOT NULL,
                 bytes INTEGER NOT NULL CHECK(bytes >= 0),
                 created_at INTEGER NOT NULL,
                 last_used_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_cache_entries_lru
                 ON cache_entries(last_used_at ASC, key ASC);",
        )
        .map_err(OpenError::from_sqlite)?;
        let index = Self { db };
        // Verify existing rows decode cleanly; treat schema/row corruption as disposable.
        if index.list_lru().is_err() {
            return Err(OpenError::Corrupt);
        }
        Ok(index)
    }

    pub(crate) fn get(&self, key: &CacheKey) -> Result<Option<IndexEntry>> {
        let row: Option<(String, String, String, i64, i64, i64)> = self
            .db
            .query_row(
                "SELECT key, file_name, media_type, bytes, created_at, last_used_at
                 FROM cache_entries WHERE key = ?1",
                [key.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        row.map(Self::decode_row).transpose()
    }

    pub(crate) fn touch(&self, key: &CacheKey, last_used_at: i64) -> Result<()> {
        self.db
            .execute(
                "UPDATE cache_entries SET last_used_at = ?2 WHERE key = ?1",
                params![key.as_str(), last_used_at],
            )
            .map_err(db_err)?;
        Ok(())
    }

    pub(crate) fn upsert(&self, entry: &IndexEntry) -> Result<()> {
        if !is_safe_file_name(&entry.file_name) {
            return Err(Error::Invalid("invalid conversion cache filename".into()));
        }
        let bytes = to_i64(entry.bytes)?;
        self.db
            .execute(
                "INSERT INTO cache_entries(key, file_name, media_type, bytes, created_at, last_used_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(key) DO UPDATE SET
                     file_name = excluded.file_name,
                     media_type = excluded.media_type,
                     bytes = excluded.bytes,
                     created_at = excluded.created_at,
                     last_used_at = excluded.last_used_at",
                params![
                    entry.key.as_str(),
                    entry.file_name,
                    entry.media_type,
                    bytes,
                    entry.created_at,
                    entry.last_used_at,
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    pub(crate) fn delete(&self, key: &CacheKey) -> Result<bool> {
        let count = self
            .db
            .execute("DELETE FROM cache_entries WHERE key = ?1", [key.as_str()])
            .map_err(db_err)?;
        Ok(count > 0)
    }

    pub(crate) fn list_lru(&self) -> Result<Vec<IndexEntry>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT key, file_name, media_type, bytes, created_at, last_used_at
                 FROM cache_entries
                 ORDER BY last_used_at ASC, key ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(Self::decode_row(row.map_err(db_err)?)?);
        }
        Ok(out)
    }

    pub(crate) fn stats(&self) -> Result<(u64, u64)> {
        let (bytes, count): (i64, i64) = self
            .db
            .query_row(
                "SELECT COALESCE(SUM(bytes), 0), COUNT(*) FROM cache_entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_err)?;
        Ok((from_i64(bytes)?, from_i64(count)?))
    }

    fn decode_row(
        (key, file_name, media_type, bytes, created_at, last_used_at): (
            String,
            String,
            String,
            i64,
            i64,
            i64,
        ),
    ) -> Result<IndexEntry> {
        if !is_safe_file_name(&file_name) {
            return Err(Error::Storage(
                "corrupt conversion cache filename in index".into(),
            ));
        }
        Ok(IndexEntry {
            key: CacheKey::from_hex(&key)?,
            file_name,
            media_type,
            bytes: from_i64(bytes)?,
            created_at,
            last_used_at,
        })
    }
}

enum OpenError {
    Corrupt,
    Other(Error),
}

impl OpenError {
    fn from_sqlite(error: rusqlite::Error) -> Self {
        if is_corruption_error(&error) {
            Self::Corrupt
        } else {
            Self::Other(db_err(error))
        }
    }
}
