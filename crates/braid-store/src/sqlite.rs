//! The SQLite implementation of [`BraidStore`] (M12 T1,
//! `docs/milestones/M12.md`): WAL journal mode, a single writer plus a small
//! reader pool, integrity check on open with automatic quarantine of a
//! corrupt database (M12 A1: backup, replace, never a crash loop) and
//! forward-only migrations keyed on `PRAGMA user_version` (M12 A2).

use crate::migrations::run_migrations;
use crate::store::{BraidStore, StoredEvent, WriteOp};
use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What [`SqliteStore::open`] had to do to hand back a healthy store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryNotice {
    /// The database opened cleanly, no recovery was needed.
    Clean,
    /// The file was corrupt; it was moved to `backup` and replaced with a
    /// fresh, migrated database (the caller surfaces the doctor warning).
    CorruptQuarantined { backup: PathBuf },
}

/// Health/integrity report behind `braid db check` (M12 T4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    /// `PRAGMA integrity_check` first row (`ok` when healthy).
    pub integrity: String,
    /// The stamped schema version (`PRAGMA user_version`).
    pub user_version: i64,
    /// The journal mode (`wal` for file-backed stores).
    pub journal_mode: String,
}

/// Number of pooled reader connections alongside the single writer.
const READER_POOL_SIZE: usize = 2;

/// The SQLite store: one writer connection (all mutations commit through it
/// in transactions) plus a round-robin pool of reader connections (M12 T1:
/// single writer, multiple readers — WAL keeps readers lock-free against the
/// writer).
pub struct SqliteStore {
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
}

impl SqliteStore {
    /// Opens (or creates) the database at `path`, applies migrations and
    /// reports what recovery was performed.
    ///
    /// The special path `:memory:` opens a shared-cache in-memory database.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be opened or replaced after
    /// quarantine, when an integrity check fails and quarantine cannot
    /// proceed, or when a migration fails — including the forward-only
    /// refusal of a database stamped with a future schema version (that
    /// error propagates; it is never mistaken for corruption).
    pub fn open(path: &Path) -> Result<(Self, RecoveryNotice)> {
        if path.as_os_str() == ":memory:" {
            return Self::open_shared_memory();
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating database directory {}", parent.display()))?;
        }
        // M12 A1/T1: integrity check on open. An unhealthy (or unreadable)
        // existing file is quarantined — backup keeps the original bytes —
        // and replaced with a fresh, migrated database instead of
        // crash-looping. A healthy file flows into the normal open path,
        // where migration errors (e.g. a future schema version) propagate.
        if path.exists() && !file_is_healthy(path) {
            let backup = quarantine(path)
                .with_context(|| format!("quarantining corrupt database {}", path.display()))?;
            let store = Self::try_open(path).with_context(|| {
                format!("reopening database {} after quarantine", path.display())
            })?;
            return Ok((store, RecoveryNotice::CorruptQuarantined { backup }));
        }
        let store = Self::try_open(path)?;
        Ok((store, RecoveryNotice::Clean))
    }

    /// Shared-cache in-memory opening (tests, doctor dry runs).
    fn open_shared_memory() -> Result<(Self, RecoveryNotice)> {
        let uri = format!(
            "file:braid-store-mem-{}?mode=memory&cache=shared",
            std::process::id()
        );
        let flags = OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE;
        let writer = Connection::open_with_flags(&uri, flags)
            .context("opening shared in-memory database")?;
        prepare(&writer)?;
        let mut readers = Vec::with_capacity(READER_POOL_SIZE);
        for _ in 0..READER_POOL_SIZE {
            let reader = Connection::open_with_flags(&uri, flags)
                .context("opening in-memory reader connection")?;
            prepare(&reader)?;
            readers.push(Mutex::new(reader));
        }
        Ok((
            Self {
                writer: Mutex::new(writer),
                readers,
                next_reader: AtomicUsize::new(0),
            },
            RecoveryNotice::Clean,
        ))
    }

    /// Opens, prepares pragmas and migrates. Migration errors (including the
    /// forward-only refusal of a future schema version) propagate to the caller.
    fn try_open(path: &Path) -> Result<Self> {
        let writer = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        prepare(&writer)?;
        let mut writer = writer;
        run_migrations(&mut writer).context("running schema migrations")?;
        let mut readers = Vec::with_capacity(READER_POOL_SIZE);
        for _ in 0..READER_POOL_SIZE {
            let reader = Connection::open(path)
                .with_context(|| format!("opening reader connection for {}", path.display()))?;
            prepare(&reader)?;
            readers.push(Mutex::new(reader));
        }
        Ok(Self {
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
        })
    }

    /// Runs one read against the round-robin reader pool.
    fn read<T>(&self, query: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let index = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let guard = self.readers[index]
            .lock()
            .map_err(|_| anyhow!("reader connection poisoned"))?;
        query(&guard)
    }

    /// Runs one write transaction against the single writer connection.
    fn write<T>(&self, mutate: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| anyhow!("writer connection poisoned"))?;
        let tx = guard.transaction().context("beginning write transaction")?;
        let outcome = mutate(&tx)?;
        tx.commit().context("committing write transaction")?;
        Ok(outcome)
    }

    /// Integrity + schema health report (`braid db check`, M12 T4).
    ///
    /// # Errors
    ///
    /// Returns an error when the integrity query fails.
    pub fn check(&self) -> Result<CheckReport> {
        self.read(|conn| {
            let integrity: String = conn
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .context("running PRAGMA integrity_check")?;
            let user_version: i64 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .context("reading PRAGMA user_version")?;
            let journal_mode: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .context("reading PRAGMA journal_mode")?;
            Ok(CheckReport {
                integrity,
                user_version,
                journal_mode,
            })
        })
    }

    /// Compacts the database file (`braid db vacuum`, M12 T4).
    ///
    /// # Errors
    ///
    /// Returns an error when the writer pool is poisoned or `VACUUM` fails.
    pub fn vacuum(&self) -> Result<()> {
        let guard = self
            .writer
            .lock()
            .map_err(|_| anyhow!("writer connection poisoned"))?;
        guard.execute_batch("VACUUM;").context("running VACUUM")
    }

    /// Dumps every durable table as JSON (`braid db export`, M12 T4) — a
    /// diagnostic over the raw rows, beyond the [`BraidStore`] trait.
    ///
    /// # Errors
    ///
    /// Returns an error when any table cannot be read.
    pub fn export_tables(&self) -> Result<serde_json::Value> {
        self.read(|conn| {
            let dump = |sql: &str| -> Result<Vec<serde_json::Value>> {
                let mut statement = conn.prepare(sql).with_context(|| format!("preparing {sql}"))?;
                let columns: Vec<String> = statement.column_names().map(str::to_string).collect();
                let rows = statement
                    .query_map([], |row| {
                        let mut object = serde_json::Map::new();
                        for (index, column) in columns.iter().enumerate() {
                            let value: serde_json::Value = match row.get_ref(index)? {
                                rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                                rusqlite::types::ValueRef::Integer(v) => serde_json::json!(v),
                                rusqlite::types::ValueRef::Real(v) => serde_json::json!(v),
                                rusqlite::types::ValueRef::Text(_)
                                | rusqlite::types::ValueRef::Blob(_) => {
                                    let text: String = row.get(index)?;
                                    serde_json::json!(text)
                                }
                            };
                            object.insert(column.clone(), value);
                        }
                        Ok(serde_json::Value::Object(object))
                    })
                    .with_context(|| format!("querying {sql}"))?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .with_context(|| format!("reading {sql}"))?;
                Ok(rows)
            };
            Ok(serde_json::json!({
                "settings": dump("SELECT key, value FROM settings ORDER BY key")?,
                "repo_bindings": dump("SELECT browser, window_id, tab_id, repo, updated_ms FROM repo_bindings ORDER BY repo")?,
                "mutes": dump("SELECT repo, muted_until_ms FROM mutes ORDER BY repo")?,
                "sessions": dump("SELECT session_key, browser, window_id, tab_id, repo, first_seen_ms, last_seen_ms FROM sessions ORDER BY session_key")?,
                "notifications": dump("SELECT dedup_key, kind, at_ms FROM notifications ORDER BY at_ms")?,
                "events": dump("SELECT id, kind, subject, at_ms FROM events ORDER BY id")?,
                "artifacts_stub": dump("SELECT id, note FROM artifacts_stub ORDER BY id")?,
            }))
        })
    }
}

/// Applies the opening pragmas (M12 T1/T2): WAL journal, normal sync (the
/// WAL keeps crash safety), foreign keys on and a busy timeout so a reader
/// never fails merely because the writer holds the lock.
fn prepare(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .context("applying database pragmas")
}

/// Integrity probe for an existing file (M12 T1: "integrity check on open").
/// `false` when the file cannot be opened or `integrity_check` reports
/// anything other than `ok` — the caller quarantines those.
fn file_is_healthy(path: &Path) -> bool {
    let Ok(probe) = Connection::open(path) else {
        return false;
    };
    if prepare(&probe).is_err() {
        return false;
    }
    probe
        .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        .is_ok_and(|first_row| first_row == "ok")
}

/// Moves a corrupt database (plus its WAL/SHM sidecars) to a timestamped
/// quarantine backup next to the original file, returning the backup path.
fn quarantine(path: &Path) -> Result<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let extension = path.extension().map_or_else(
        || "tmp".to_string(),
        |e| format!("{}_tmp", e.to_string_lossy()),
    );
    let tmp = path.with_extension(extension);
    let backup = PathBuf::from(format!("{}.corrupt-{stamp}", path.to_string_lossy()));
    // The rename targets must not exist (timestamped names make collisions
    // practically impossible; a leftover tmp file is removed first).
    let _ = std::fs::remove_file(&tmp);
    std::fs::rename(path, &tmp)
        .with_context(|| format!("moving corrupt database {} aside", path.display()))?;
    std::fs::rename(&tmp, &backup)
        .with_context(|| format!("stamping quarantine backup {}", backup.display()))?;
    for sidecar_ext in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{sidecar_ext}", path.to_string_lossy()));
        if sidecar.exists() {
            std::fs::remove_file(&sidecar)
                .with_context(|| format!("removing sidecar {}", sidecar.display()))?;
        }
    }
    Ok(backup)
}

impl BraidStore for SqliteStore {
    fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.read(|conn| {
            let row: Option<String> = conn
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                })
                .map(Some)
                .or_else(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
                .context("reading setting")?;
            Ok(row)
        })
    }

    fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
            .context("upserting setting")?;
            Ok(())
        })
    }

    fn delete_setting(&self, key: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])
                .context("deleting setting")?;
            Ok(())
        })
    }

    fn set_mute(&self, repo: &str, until_ms: u64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO mutes (repo, muted_until_ms) VALUES (?1, ?2)
                 ON CONFLICT(repo) DO UPDATE SET muted_until_ms = excluded.muted_until_ms",
                rusqlite::params![repo, i64::try_from(until_ms).unwrap_or(i64::MAX)],
            )
            .context("upserting mute")?;
            Ok(())
        })
    }

    fn clear_mute(&self, repo: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM mutes WHERE repo = ?1", [repo])
                .context("clearing mute")?;
            Ok(())
        })
    }

    fn active_mutes(&self, now_ms: u64) -> Result<Vec<(String, u64)>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT repo, muted_until_ms FROM mutes WHERE muted_until_ms > ?1 ORDER BY repo")
                .context("preparing active mutes query")?;
            let rows = statement
                .query_map([i64::try_from(now_ms).unwrap_or(i64::MAX)], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    ))
                })
                .context("querying active mutes")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading active mutes")?;
            Ok(rows)
        })
    }

    fn record_event(&self, kind: &str, subject: &str, at_ms: u64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO events (kind, subject, at_ms) VALUES (?1, ?2, ?3)",
                rusqlite::params![kind, subject, i64::try_from(at_ms).unwrap_or(i64::MAX)],
            )
            .context("recording event")?;
            Ok(())
        })
    }

    fn recent_events(&self, limit: usize) -> Result<Vec<StoredEvent>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT id, kind, subject, at_ms FROM events ORDER BY id DESC LIMIT ?1")
                .context("preparing recent events query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredEvent {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        subject: row.get(2)?,
                        at_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying recent events")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent events")?;
            Ok(rows)
        })
    }

    fn prune_events(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM events WHERE at_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning events")?;
            Ok(pruned)
        })
    }

    fn write_batch(&self, ops: &[WriteOp]) -> Result<usize> {
        self.write(|tx| {
            for op in ops {
                apply_op(tx, op)?;
            }
            Ok(ops.len())
        })
    }
}

/// Applies one batch operation inside the caller's transaction.
fn apply_op(tx: &Connection, op: &WriteOp) -> Result<()> {
    match op {
        WriteOp::SetSetting { key, value } => {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![key, value],
            )
            .context("batch upserting setting")?;
        }
        WriteOp::DeleteSetting { key } => {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])
                .context("batch deleting setting")?;
        }
        WriteOp::SetMute { repo, until_ms } => {
            tx.execute(
                "INSERT INTO mutes (repo, muted_until_ms) VALUES (?1, ?2)
                 ON CONFLICT(repo) DO UPDATE SET muted_until_ms = excluded.muted_until_ms",
                rusqlite::params![repo, i64::try_from(*until_ms).unwrap_or(i64::MAX)],
            )
            .context("batch upserting mute")?;
        }
        WriteOp::ClearMute { repo } => {
            tx.execute("DELETE FROM mutes WHERE repo = ?1", [repo])
                .context("batch clearing mute")?;
        }
        WriteOp::RecordEvent {
            kind,
            subject,
            at_ms,
        } => {
            tx.execute(
                "INSERT INTO events (kind, subject, at_ms) VALUES (?1, ?2, ?3)",
                rusqlite::params![kind, subject, i64::try_from(*at_ms).unwrap_or(i64::MAX)],
            )
            .context("batch recording event")?;
        }
    }
    Ok(())
}

/// Removes the database file and its WAL/SHM sidecars (`braid db reset`).
///
/// # Errors
///
/// Returns an error when a file cannot be removed.
pub fn reset_database(path: &Path) -> Result<()> {
    for candidate in [
        PathBuf::from(path),
        PathBuf::from(format!("{}-wal", path.to_string_lossy())),
        PathBuf::from(format!("{}-shm", path.to_string_lossy())),
    ] {
        if candidate.exists() {
            std::fs::remove_file(&candidate)
                .with_context(|| format!("removing {}", candidate.display()))?;
        }
    }
    Ok(())
}
