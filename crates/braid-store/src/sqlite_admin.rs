//! The M12 diagnostic/admin face of [`SqliteStore`] (`braid db
//! {check,vacuum,export,reset}`, M12 T4): integrity and schema reporting,
//! compaction and the raw-table JSON dump. Split from the open/pool core
//! (`sqlite.rs`) so every file stays under the M1 A3 source budget.

use crate::sqlite::SqliteStore;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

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

impl SqliteStore {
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
            .map_err(|_| anyhow::anyhow!("writer connection poisoned"))?;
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
                "repo_bindings": dump("SELECT browser, profile, window_id, tab_id, session_epoch, repo, updated_ms FROM repo_bindings ORDER BY repo")?,
                "mutes": dump("SELECT repo, muted_until_ms FROM mutes ORDER BY repo")?,
                "sessions": dump("SELECT session_key, browser, window_id, tab_id, repo, first_seen_ms, last_seen_ms FROM sessions ORDER BY session_key")?,
                "notifications": dump("SELECT dedup_key, kind, at_ms FROM notifications ORDER BY at_ms")?,
                "events": dump("SELECT id, kind, subject, at_ms FROM events ORDER BY id")?,
                "artifacts": dump("SELECT id, sha256, size, name, kind, state, repo, session_id, created_ms, updated_ms FROM artifacts ORDER BY id")?,
            }))
        })
    }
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
