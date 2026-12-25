//! The M152 note/bookmark SQLite arms (`docs/milestones/M152.md` T1) —
//! the `session_notes` / `session_bookmarks` tables behind the
//! [`BraidStore`] trait (the M150 `handoff_links` seam shape, own module
//! for the M1 A3 source budget). Every function runs inside the caller's
//! single read/write transaction convention.

use crate::store::{StoredSessionBookmark, StoredSessionNote};
use anyhow::{Context, Result};
use rusqlite::Connection;

/// Upserts one note row inside the caller's write path (M152 T1). The id
/// is the primary key: an edit rewrites the row in place (the caller owns
/// the anchor + stamps). Returns whether the row was new.
pub(crate) fn upsert_note(tx: &Connection, note: &StoredSessionNote) -> Result<bool> {
    let existed = tx
        .query_row(
            "SELECT 1 FROM session_notes WHERE id = ?1",
            [note.id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .is_ok();
    tx.execute(
        "INSERT INTO session_notes
           (id, session_id, repo, body, links_json, created_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
           session_id = excluded.session_id,
           repo = excluded.repo,
           body = excluded.body,
           links_json = excluded.links_json,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            note.id,
            note.session_id,
            note.repo,
            note.body,
            note.links_json,
            i64::try_from(note.created_ms).unwrap_or(i64::MAX),
            i64::try_from(note.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting session note")?;
    Ok(!existed)
}

/// Deletes one note row inside the caller's write path. Returns whether a
/// row was removed.
pub(crate) fn delete_note(tx: &Connection, id: &str) -> Result<bool> {
    let removed = tx
        .execute("DELETE FROM session_notes WHERE id = ?1", [id])
        .context("deleting session note")?;
    Ok(removed > 0)
}

/// Reads one note row by id (M152 T3's honest single-document read);
/// `None` when the id is unknown (INV-15).
pub(crate) fn note_by_id(conn: &Connection, id: &str) -> Result<Option<StoredSessionNote>> {
    conn.query_row(
        "SELECT id, session_id, repo, body, links_json, created_ms, updated_ms
         FROM session_notes
         WHERE id = ?1",
        [id],
        parse_note_row,
    )
    .map(Some)
    .or_else(|error| match error {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other).context("reading session note"),
    })
}

/// Lists the notes of one session (M152 T1) inside the caller's read path,
/// newest first, bounded by `limit`.
pub(crate) fn notes_for_session(
    conn: &Connection,
    session_id: &str,
    limit: usize,
) -> Result<Vec<StoredSessionNote>> {
    collect_notes(conn, "WHERE session_id = ?1", session_id, limit)
}

/// Lists the notes of one workspace label (M152 T1) inside the caller's
/// read path, newest first, bounded by `limit`.
pub(crate) fn notes_for_repo(
    conn: &Connection,
    repo: &str,
    limit: usize,
) -> Result<Vec<StoredSessionNote>> {
    collect_notes(conn, "WHERE repo = ?1", repo, limit)
}

/// Searches the note bodies (M152 A1) inside the caller's read path: a
/// bounded substring match. The raw query is data (INV-11), so `%` and `_`
/// are literalized with an explicit `ESCAPE` — a query can never widen
/// into a wildcard scan it did not spell.
pub(crate) fn search_notes(
    conn: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<StoredSessionNote>> {
    let literal = query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("%{literal}%");
    collect_notes_like(conn, &pattern, limit)
}

/// The bounded newest-first note page (the shared `WHERE`-parameterized
/// read; the column order matches the migration). `anchor` is the single
/// bind value the `where_clause` consumes.
fn collect_notes(
    conn: &Connection,
    where_clause: &str,
    anchor: &str,
    limit: usize,
) -> Result<Vec<StoredSessionNote>> {
    let sql = format!(
        "SELECT id, session_id, repo, body, links_json, created_ms, updated_ms
         FROM session_notes
         {where_clause}
         ORDER BY updated_ms DESC, id
         LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).context("preparing notes query")?;
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map(rusqlite::params![anchor, limit_i64], parse_note_row)
        .context("querying notes")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading note row")?);
    }
    Ok(out)
}

/// The search page (the `ESCAPE`-literalized `LIKE` read).
fn collect_notes_like(
    conn: &Connection,
    pattern: &str,
    limit: usize,
) -> Result<Vec<StoredSessionNote>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, repo, body, links_json, created_ms, updated_ms
             FROM session_notes
             WHERE body LIKE ?1 ESCAPE '\\'
             ORDER BY updated_ms DESC, id
             LIMIT ?2",
        )
        .context("preparing note search")?;
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map(rusqlite::params![pattern, limit_i64], parse_note_row)
        .context("querying note search")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading note search row")?);
    }
    Ok(out)
}

/// Parses one note row (column order matches the migration).
pub(crate) fn parse_note_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredSessionNote> {
    Ok(StoredSessionNote {
        id: row.get(0)?,
        session_id: row.get(1)?,
        repo: row.get(2)?,
        body: row.get(3)?,
        links_json: row.get(4)?,
        created_ms: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        updated_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
    })
}

/// Upserts one bookmark row inside the caller's write path (M152 T1). The
/// `(session, kind, target)` triple is the primary key: the same target
/// rewrites the label/stamps in place (INV-14). Returns whether the row
/// was new.
pub(crate) fn upsert_bookmark(tx: &Connection, bookmark: &StoredSessionBookmark) -> Result<bool> {
    let existed = tx
        .query_row(
            "SELECT 1 FROM session_bookmarks WHERE session_id = ?1 AND kind = ?2 AND target = ?3",
            rusqlite::params![bookmark.session_id, bookmark.kind, bookmark.target],
            |row| row.get::<_, i64>(0),
        )
        .is_ok();
    tx.execute(
        "INSERT INTO session_bookmarks
           (id, session_id, kind, target, label, created_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(session_id, kind, target) DO UPDATE SET
           id = excluded.id,
           label = excluded.label,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            bookmark.id,
            bookmark.session_id,
            bookmark.kind,
            bookmark.target,
            bookmark.label,
            i64::try_from(bookmark.created_ms).unwrap_or(i64::MAX),
            i64::try_from(bookmark.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting session bookmark")?;
    Ok(!existed)
}

/// Deletes one bookmark row inside the caller's write path. Returns
/// whether a row was removed.
pub(crate) fn delete_bookmark(tx: &Connection, id: &str) -> Result<bool> {
    let removed = tx
        .execute("DELETE FROM session_bookmarks WHERE id = ?1", [id])
        .context("deleting session bookmark")?;
    Ok(removed > 0)
}

/// Lists the bookmarks of one session (M152 T1) inside the caller's read
/// path, newest first.
pub(crate) fn bookmarks_for_session(
    conn: &Connection,
    session_id: &str,
    limit: usize,
) -> Result<Vec<StoredSessionBookmark>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, kind, target, label, created_ms, updated_ms
             FROM session_bookmarks
             WHERE session_id = ?1
             ORDER BY updated_ms DESC, id
             LIMIT ?2",
        )
        .context("preparing bookmarks query")?;
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map(rusqlite::params![session_id, limit_i64], parse_bookmark_row)
        .context("querying bookmarks")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading bookmark row")?);
    }
    Ok(out)
}

/// Parses one bookmark row (column order matches the migration).
pub(crate) fn parse_bookmark_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<StoredSessionBookmark> {
    Ok(StoredSessionBookmark {
        id: row.get(0)?,
        session_id: row.get(1)?,
        kind: row.get(2)?,
        target: row.get(3)?,
        label: row.get(4)?,
        created_ms: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        updated_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
    })
}
