//! The SQLite artifact-row methods (M131 T1/T3, `docs/milestones/M131.md`)
//! — a mechanical split from `sqlite.rs` so both files stay under the
//! 600-line source budget (`braid-model/tests/source_file_budget.rs`).
//! The trait methods ride the same single-writer transaction convention
//! as every other family.

use crate::store::StoredArtifact;
use anyhow::{Context, Result};
use rusqlite::Connection;

/// The `artifacts` row projection (column order matches the migration).
const ROW_COLUMNS: &str =
    "id, sha256, size, name, kind, state, repo, session_id, document, created_ms, updated_ms";

/// Upserts one artifact row inside the caller's write path (M131 T3).
pub(crate) fn record_artifact(tx: &Connection, artifact: &StoredArtifact) -> Result<bool> {
    let changed = tx
        .execute(
            "INSERT INTO artifacts (id, sha256, size, name, kind, state, repo, session_id, document, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
               sha256 = excluded.sha256,
               size = excluded.size,
               name = excluded.name,
               document = excluded.document,
               updated_ms = excluded.updated_ms",
            rusqlite::params![
                artifact.id,
                artifact.sha256,
                i64::try_from(artifact.size).unwrap_or(i64::MAX),
                artifact.name,
                artifact.kind,
                artifact.state,
                artifact.repo,
                artifact.session_id,
                artifact.document,
                i64::try_from(artifact.created_ms).unwrap_or(i64::MAX),
                i64::try_from(artifact.updated_ms).unwrap_or(i64::MAX),
            ],
        )
        .context("upserting artifact")?;
    Ok(changed == 1)
}

/// Reads one artifact row by id (M131 T3 `get`).
pub(crate) fn artifact(tx: &Connection, id: &str) -> Result<Option<StoredArtifact>> {
    let mut statement = tx
        .prepare(&format!(
            "SELECT {ROW_COLUMNS} FROM artifacts WHERE id = ?1"
        ))
        .context("preparing artifact lookup")?;
    let mut rows = statement.query([id]).context("querying artifact")?;
    match rows.next().context("stepping artifact row")? {
        Some(row) => parse_row(row).map(Some).context("parsing artifact row"),
        None => Ok(None),
    }
}

/// Lists up to `limit` most recently created artifacts, newest first
/// (M131 T3 `list`).
pub(crate) fn list_artifacts(tx: &Connection, limit: usize) -> Result<Vec<StoredArtifact>> {
    let mut statement = tx
        .prepare(&format!(
            "SELECT {ROW_COLUMNS} FROM artifacts ORDER BY created_ms DESC, id ASC LIMIT ?1"
        ))
        .context("preparing artifact list")?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = statement
        .query_map([limit], parse_row)
        .context("listing artifacts")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("parsing artifact list row")?);
    }
    Ok(out)
}

/// Moves one artifact's state forward and stamps `updated_ms` (M131 T3).
pub(crate) fn set_artifact_state(
    tx: &Connection,
    id: &str,
    state: &str,
    updated_ms: u64,
) -> Result<bool> {
    let changed = tx
        .execute(
            "UPDATE artifacts SET state = ?2, updated_ms = ?3 WHERE id = ?1",
            rusqlite::params![id, state, i64::try_from(updated_ms).unwrap_or(i64::MAX)],
        )
        .context("updating artifact state")?;
    Ok(changed > 0)
}

/// Deletes one artifact row (M131 T2 retention).
pub(crate) fn delete_artifact(tx: &Connection, id: &str) -> Result<bool> {
    let changed = tx
        .execute("DELETE FROM artifacts WHERE id = ?1", [id])
        .context("deleting artifact")?;
    Ok(changed > 0)
}

/// Parses one row onto the typed record (rusqlite-typed so
/// `query_map` can consume it; callers wrap with context).
pub(crate) fn parse_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredArtifact> {
    Ok(StoredArtifact {
        id: row.get(0)?,
        sha256: row.get(1)?,
        size: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(u64::MAX),
        name: row.get(3)?,
        kind: row.get(4)?,
        state: row.get(5)?,
        repo: row.get(6)?,
        session_id: row.get(7)?,
        document: row.get(8)?,
        created_ms: u64::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
        updated_ms: u64::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
    })
}
