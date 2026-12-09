//! The SQLite implementation of [`BraidStore`] (M12 T1,
//! `docs/milestones/M12.md`): WAL journal mode, a single writer plus a small
//! reader pool, integrity check on open with automatic quarantine of a
//! corrupt database (M12 A1: backup, replace, never a crash loop) and
//! forward-only migrations keyed on `PRAGMA user_version` (M12 A2).

use crate::migrations::run_migrations;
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
    pub(crate) fn write<T>(&self, mutate: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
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
