//! The SQLite implementation of [`BraidStore`] (M12 T1,
//! `docs/milestones/M12.md`): WAL journal mode, a single writer plus a small
//! reader pool, integrity check on open with automatic quarantine of a
//! corrupt database (M12 A1: backup, replace, never a crash loop) and
//! forward-only migrations keyed on `PRAGMA user_version` (M12 A2).

use crate::migrations::run_migrations;
use crate::sqlite_ops::{apply_binding_upsert, apply_op};
use crate::store::{
    BindingKey, BraidStore, RepoBinding, StoredAlias, StoredCorrection, StoredEvent,
    StoredNotification, StoredProjectGroup, StoredSessionRecord, WriteOp,
};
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

/// Number of pooled reader connections alongside the single writer.
const READER_POOL_SIZE: usize = 2;

/// The SQLite store: one writer connection (all mutations commit through it
/// in transactions) plus a round-robin pool of reader connections (M12 T1:
/// single writer, multiple readers — WAL keeps readers lock-free against the
/// writer).
pub struct SqliteStore {
    pub(crate) writer: Mutex<Connection>,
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

    /// Shared-cache in-memory opening (tests, doctor dry runs). The URI
    /// carries a per-store counter so parallel opens in one process never
    /// share a schema (each store migrates independently).
    fn open_shared_memory() -> Result<(Self, RecoveryNotice)> {
        use std::sync::atomic::AtomicU64;
        static NEXT_MEMORY_STORE: AtomicU64 = AtomicU64::new(0);
        let uri = format!(
            "file:braid-store-mem-{}-{}?mode=memory&cache=shared",
            std::process::id(),
            NEXT_MEMORY_STORE.fetch_add(1, Ordering::Relaxed),
        );
        let flags = OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE;
        let writer = Connection::open_with_flags(&uri, flags)
            .context("opening shared in-memory database")?;
        prepare(&writer)?;
        // M12 A2 applies here too: every open migrates. The shared-memory
        // path skipped this, so an in-memory store came up with no tables
        // (surfaced by the M71 project-group round trip).
        let mut writer = writer;
        run_migrations(&mut writer).context("running schema migrations")?;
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
    pub(crate) fn read<T>(&self, query: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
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
    let _ = std::fs::remove_file(&tmp); // best-effort filesystem hygiene; failure is non-fatal.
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

    fn remember_binding(&self, binding: &RepoBinding) -> Result<()> {
        self.write(|tx| {
            apply_binding_upsert(tx, binding)?;
            Ok(())
        })
    }

    fn forget_binding(&self, key: &BindingKey) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "DELETE FROM repo_bindings WHERE browser = ?1 AND profile = ?2
                   AND window_id = ?3 AND tab_id = ?4 AND session_epoch = ?5",
                rusqlite::params![
                    key.browser,
                    key.profile,
                    key.window_id,
                    key.tab_id,
                    i64::try_from(key.session_epoch).unwrap_or(i64::MAX),
                ],
            )
            .context("forgetting binding")?;
            Ok(())
        })
    }

    fn forget_browser_bindings(
        &self,
        browser: &str,
        profile: &str,
        before_epoch: u64,
    ) -> Result<usize> {
        self.write(|tx| {
            let purged = tx
                .execute(
                    "DELETE FROM repo_bindings WHERE browser = ?1 AND profile = ?2
                       AND session_epoch < ?3",
                    rusqlite::params![
                        browser,
                        profile,
                        i64::try_from(before_epoch).unwrap_or(i64::MAX)
                    ],
                )
                .context("forgetting browser bindings")?;
            Ok(purged)
        })
    }

    fn recent_bindings(&self, limit: usize) -> Result<Vec<RepoBinding>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT browser, profile, window_id, tab_id, session_epoch, repo, updated_ms
                     FROM repo_bindings ORDER BY updated_ms DESC LIMIT ?1",
                )
                .context("preparing recent bindings query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(RepoBinding {
                        key: BindingKey {
                            browser: row.get(0)?,
                            profile: row.get(1)?,
                            window_id: row.get(2)?,
                            tab_id: row.get(3)?,
                            session_epoch: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                        },
                        repo: row.get(5)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
                    })
                })
                .context("querying recent bindings")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent bindings")?;
            Ok(rows)
        })
    }

    fn prune_bindings(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM repo_bindings WHERE updated_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning bindings")?;
            Ok(pruned)
        })
    }

    fn record_notification(&self, dedup_key: &str, kind: i64, at_ms: u64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO notifications (dedup_key, kind, at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(dedup_key) DO NOTHING",
                rusqlite::params![dedup_key, kind, i64::try_from(at_ms).unwrap_or(i64::MAX)],
            )
            .context("recording notification dedup id")?;
            Ok(())
        })
    }

    fn recent_notifications(&self, limit: usize) -> Result<Vec<StoredNotification>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT dedup_key, kind, at_ms FROM notifications
                     ORDER BY at_ms DESC LIMIT ?1",
                )
                .context("preparing recent notifications query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredNotification {
                        dedup_key: row.get(0)?,
                        kind: row.get(1)?,
                        at_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    })
                })
                .context("querying recent notifications")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent notifications")?;
            Ok(rows)
        })
    }

    fn prune_notifications(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM notifications WHERE at_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning notifications")?;
            Ok(pruned)
        })
    }

    fn project_groups(&self) -> Result<Vec<StoredProjectGroup>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT name, document, updated_ms FROM project_groups ORDER BY name")
                .context("preparing project groups query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredProjectGroup {
                        name: row.get(0)?,
                        document: row.get(1)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    })
                })
                .context("querying project groups")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading project groups")?;
            Ok(rows)
        })
    }

    fn match_corrections(&self) -> Result<Vec<StoredCorrection>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT platform, conversation_id, action, updated_ms FROM match_corrections
                     ORDER BY updated_ms",
                )
                .context("preparing match corrections query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredCorrection {
                        platform: row.get(0)?,
                        conversation_id: row.get(1)?,
                        action: row.get(2)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying match corrections")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading match corrections")?;
            Ok(rows)
        })
    }

    fn learned_aliases(&self) -> Result<Vec<StoredAlias>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT alias, repo, weight, updated_ms FROM learned_aliases ORDER BY alias",
                )
                .context("preparing learned aliases query")?;
            let rows = statement
                .query_map([], |row| {
                    Ok(StoredAlias {
                        alias: row.get(0)?,
                        repo: row.get(1)?,
                        weight: row.get(2)?,
                        updated_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                })
                .context("querying learned aliases")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading learned aliases")?;
            Ok(rows)
        })
    }

    fn recent_sessions(&self, limit: usize) -> Result<Vec<StoredSessionRecord>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, document, last_activity_ms, archived FROM agent_sessions
                     ORDER BY last_activity_ms DESC LIMIT ?1",
                )
                .context("preparing recent sessions query")?;
            let rows = statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                    Ok(StoredSessionRecord {
                        id: row.get(0)?,
                        document: row.get(1)?,
                        last_activity_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        archived: row.get::<_, i64>(3)? != 0,
                    })
                })
                .context("querying recent sessions")?
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("reading recent sessions")?;
            Ok(rows)
        })
    }

    fn prune_sessions(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        let cutoff = now_ms.saturating_sub(older_than_ms);
        self.write(|tx| {
            let pruned = tx
                .execute(
                    "DELETE FROM agent_sessions WHERE archived = 0 AND last_activity_ms < ?1",
                    [i64::try_from(cutoff).unwrap_or(i64::MAX)],
                )
                .context("pruning sessions")?;
            Ok(pruned)
        })
    }
}
