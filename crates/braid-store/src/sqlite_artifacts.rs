//! The SQLite artifact-row methods (M131 T1/T3, `docs/milestones/M131.md`)
//! — a mechanical split from `sqlite.rs` so both files stay under the
//! 600-line source budget (`braid-model/tests/source_file_budget.rs`).
//! The trait methods ride the same single-writer transaction convention
//! as every other family.

use crate::store::{
    ProvenancePatchId, ProvenanceQuery, ProvenanceRelink, StoredArtifact, StoredArtifactApply,
    StoredArtifactReview, StoredHandoffLink, StoredLedgerEntry, StoredProvenance,
};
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

/// Inserts one hand-off link row inside the caller's write path (M150 T3).
/// Idempotent on `(source, target, sha256)` (INV-14 exactly-once): a retry
/// inserts nothing and returns `false`.
pub(crate) fn record_handoff_link(tx: &Connection, link: &StoredHandoffLink) -> Result<bool> {
    let inserted = tx
        .execute(
            "INSERT OR IGNORE INTO handoff_links
               (source_session, target_session, handoff_artifact_id, handoff_sha256, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                link.source_session,
                link.target_session,
                link.handoff_artifact_id,
                link.handoff_sha256,
                i64::try_from(link.created_ms).unwrap_or(i64::MAX),
            ],
        )
        .context("inserting handoff link")?;
    Ok(inserted > 0)
}

/// Lists hand-off links visible from `session_id` (M150 T3 A2: both
/// endpoints), newest first, inside the caller's read path.
pub(crate) fn handoff_links_for_session(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<StoredHandoffLink>> {
    let mut stmt = conn
        .prepare(
            "SELECT source_session, target_session, handoff_artifact_id, handoff_sha256, created_ms
             FROM handoff_links
             WHERE source_session = ?1 OR target_session = ?1
             ORDER BY created_ms DESC, source_session, target_session",
        )
        .context("preparing handoff link query")?;
    let rows = stmt
        .query_map([session_id], parse_handoff_row)
        .context("querying handoff links")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading handoff link row")?);
    }
    Ok(out)
}

/// Parses one hand-off link row (column order matches the migration).
pub(crate) fn parse_handoff_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredHandoffLink> {
    Ok(StoredHandoffLink {
        source_session: row.get(0)?,
        target_session: row.get(1)?,
        handoff_artifact_id: row.get(2)?,
        handoff_sha256: row.get(3)?,
        created_ms: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
    })
}

/// Upserts one apply mapping row inside the caller's write path (M140
/// T3). Idempotent on `artifact_id` (INV-14 exactly-once): a re-apply
/// advances the same row's `head_sha`/`applied_ms` and returns whether
/// the row was new.
pub(crate) fn record_artifact_apply(tx: &Connection, apply: &StoredArtifactApply) -> Result<bool> {
    let inserted = tx
        .execute(
            "INSERT INTO artifact_applies
               (artifact_id, repo, branch, worktree, base_sha, head_sha, mode, applied_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(artifact_id) DO UPDATE SET
               repo = excluded.repo,
               branch = excluded.branch,
               worktree = excluded.worktree,
               base_sha = excluded.base_sha,
               head_sha = excluded.head_sha,
               mode = excluded.mode,
               applied_ms = excluded.applied_ms",
            rusqlite::params![
                apply.artifact_id,
                apply.repo,
                apply.branch,
                apply.worktree,
                apply.base_sha,
                apply.head_sha,
                apply.mode,
                i64::try_from(apply.applied_ms).unwrap_or(i64::MAX),
            ],
        )
        .context("upserting artifact apply mapping")?;
    Ok(inserted > 0)
}

/// Reads one artifact's apply mapping (M140 T3) inside the caller's read
/// path; `None` until the artifact is applied.
pub(crate) fn artifact_apply(
    conn: &Connection,
    artifact_id: &str,
) -> Result<Option<StoredArtifactApply>> {
    let mut stmt = conn
        .prepare(
            "SELECT artifact_id, repo, branch, worktree, base_sha, head_sha, mode, applied_ms
             FROM artifact_applies
             WHERE artifact_id = ?1",
        )
        .context("preparing artifact apply query")?;
    let mut rows = stmt
        .query_map([artifact_id], parse_apply_row)
        .context("querying artifact apply mapping")?;
    rows.next()
        .transpose()
        .context("reading artifact apply row")
}

/// Upserts one review result inside the caller's write path (M142 T2).
/// Idempotent on `artifact_id` (INV-14 exactly-once): a re-review
/// advances the same row's `status`/`reviewed_ms` and returns whether
/// the row was new.
pub(crate) fn record_artifact_review(
    tx: &Connection,
    review: &StoredArtifactReview,
) -> Result<bool> {
    let inserted = tx
        .execute(
            "INSERT INTO artifact_reviews
               (artifact_id, status, summary, first_failure, log, duration_ms, reviewed_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(artifact_id) DO UPDATE SET
               status = excluded.status,
               summary = excluded.summary,
               first_failure = excluded.first_failure,
               log = excluded.log,
               duration_ms = excluded.duration_ms,
               reviewed_ms = excluded.reviewed_ms",
            rusqlite::params![
                review.artifact_id,
                review.status,
                review.summary,
                review.first_failure,
                review.log,
                i64::try_from(review.duration_ms).unwrap_or(i64::MAX),
                i64::try_from(review.reviewed_ms).unwrap_or(i64::MAX),
            ],
        )
        .context("upserting artifact review")?;
    Ok(inserted > 0)
}

/// Reads one artifact's latest review (M142 T2) inside the caller's read
/// path; `None` until the artifact was reviewed.
pub(crate) fn artifact_review(
    conn: &Connection,
    artifact_id: &str,
) -> Result<Option<StoredArtifactReview>> {
    let mut stmt = conn
        .prepare(
            "SELECT artifact_id, status, summary, first_failure, log, duration_ms, reviewed_ms
             FROM artifact_reviews
             WHERE artifact_id = ?1",
        )
        .context("preparing artifact review query")?;
    let mut rows = stmt
        .query_map([artifact_id], parse_review_row)
        .context("querying artifact review")?;
    rows.next()
        .transpose()
        .context("reading artifact review row")
}

/// Parses one review row (column order matches the migration).
pub(crate) fn parse_review_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredArtifactReview> {
    Ok(StoredArtifactReview {
        artifact_id: row.get(0)?,
        status: row.get(1)?,
        summary: row.get(2)?,
        first_failure: row.get(3)?,
        log: row.get(4)?,
        duration_ms: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        reviewed_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
    })
}

/// Parses one apply mapping row (column order matches the migration).
pub(crate) fn parse_apply_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredArtifactApply> {
    Ok(StoredArtifactApply {
        artifact_id: row.get(0)?,
        repo: row.get(1)?,
        branch: row.get(2)?,
        worktree: row.get(3)?,
        base_sha: row.get(4)?,
        head_sha: row.get(5)?,
        mode: row.get(6)?,
        applied_ms: u64::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
    })
}

/// Appends one ledger entry inside the caller's write path (M144 T1).
/// Append-only: every operation inserts exactly one row (INV-14 per
/// operation).
pub(crate) fn record_ledger_entry(tx: &Connection, entry: &StoredLedgerEntry) -> Result<()> {
    tx.execute(
        "INSERT INTO artifact_ledger
           (artifact_id, operation, detail, base_sha, result_sha, worktree, at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            entry.artifact_id,
            entry.operation,
            entry.detail,
            entry.base_sha,
            entry.result_sha,
            entry.worktree,
            i64::try_from(entry.at_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("appending artifact ledger entry")?;
    Ok(())
}

/// Reads the newest ledger entries (M144 T2) inside the caller's read
/// path, newest first, bounded by `limit` (INV-13).
pub(crate) fn ledger_entries(conn: &Connection, limit: usize) -> Result<Vec<StoredLedgerEntry>> {
    let mut stmt = conn
        .prepare(
            "SELECT artifact_id, operation, detail, base_sha, result_sha, worktree, at_ms
             FROM artifact_ledger
             ORDER BY seq DESC
             LIMIT ?1",
        )
        .context("preparing artifact ledger query")?;
    let rows = stmt
        .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], parse_ledger_row)
        .context("querying artifact ledger")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading artifact ledger row")?);
    }
    Ok(out)
}

/// Parses one ledger row (column order matches the migration).
pub(crate) fn parse_ledger_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredLedgerEntry> {
    Ok(StoredLedgerEntry {
        artifact_id: row.get(0)?,
        operation: row.get(1)?,
        detail: row.get(2)?,
        base_sha: row.get(3)?,
        result_sha: row.get(4)?,
        worktree: row.get(5)?,
        at_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
    })
}

/// Prunes ledger entries past the retention horizon (M144 T3) inside
/// the caller's write path; returns the removed row count.
pub(crate) fn prune_ledger(tx: &Connection, older_than_ms: u64, now_ms: u64) -> Result<usize> {
    let horizon = now_ms.saturating_sub(older_than_ms);
    let horizon = i64::try_from(horizon).unwrap_or(i64::MAX);
    let removed = tx
        .execute(
            "DELETE FROM artifact_ledger WHERE at_ms <= ?1",
            rusqlite::params![horizon],
        )
        .context("pruning artifact ledger")?;
    Ok(removed)
}

/// Upserts one agent-provenance row inside the caller's write path
/// (M195 T1). The `(artifact_id, patch_id)` identity replaces in place —
/// a re-apply or a re-link refreshes the same row (INV-14).
pub(crate) fn record_provenance(tx: &Connection, entry: &StoredProvenance) -> Result<()> {
    tx.execute(
        "INSERT INTO agent_provenance
           (artifact_id, commit_sha, patch_id, repo, platform, session_id, trailer, at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (artifact_id, patch_id) DO UPDATE SET
           commit_sha = excluded.commit_sha,
           repo = excluded.repo,
           platform = excluded.platform,
           session_id = excluded.session_id,
           trailer = excluded.trailer,
           at_ms = excluded.at_ms",
        rusqlite::params![
            entry.artifact_id,
            entry.commit_sha,
            entry.patch_id,
            entry.repo,
            entry.platform,
            entry.session_id,
            entry.trailer,
            i64::try_from(entry.at_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("recording agent provenance")?;
    Ok(())
}

/// Reads the provenance rows matching the query (M195 T1) inside the
/// caller's read path, newest first, bounded by the query's limit.
pub(crate) fn provenance_entries(
    conn: &Connection,
    query: &ProvenanceQuery,
) -> Result<Vec<StoredProvenance>> {
    let mut sql = String::from(
        "SELECT artifact_id, commit_sha, patch_id, repo, platform, session_id, trailer, at_ms
         FROM agent_provenance",
    );
    // The named-parameter seats are filled in filter order; numbering is
    // rebuilt per clause so the three optional filters compose (?1 is the
    // LIMIT seat, the filters take the seats after it).
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    let mut seat = 1usize;
    let mut clauses: Vec<String> = Vec::new();
    if let Some(repo) = &query.repo {
        seat += 1;
        clauses.push(format!("repo = ?{seat}"));
        params.push(Box::new(repo.clone()));
    }
    if let Some(since_ms) = query.since_ms {
        seat += 1;
        clauses.push(format!("at_ms >= ?{seat}"));
        params.push(Box::new(i64::try_from(since_ms).unwrap_or(i64::MAX)));
    }
    if let Some(until_ms) = query.until_ms {
        seat += 1;
        clauses.push(format!("at_ms <= ?{seat}"));
        params.push(Box::new(i64::try_from(until_ms).unwrap_or(0)));
    }
    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }
    sql.push_str(" ORDER BY at_ms DESC LIMIT ?1");
    params.insert(0, Box::new(i64::try_from(query.limit).unwrap_or(i64::MAX)));
    let mut stmt = conn
        .prepare(&sql)
        .context("preparing agent provenance query")?;
    let references: Vec<&dyn rusqlite::ToSql> = params.iter().map(Box::as_ref).collect();
    let rows = stmt
        .query_map(references.as_slice(), parse_provenance_row)
        .context("querying agent provenance")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading agent provenance row")?);
    }
    Ok(out)
}

/// Parses one provenance row (column order matches the migration).
pub(crate) fn parse_provenance_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredProvenance> {
    Ok(StoredProvenance {
        artifact_id: row.get(0)?,
        commit_sha: row.get(1)?,
        patch_id: row.get(2)?,
        repo: row.get(3)?,
        platform: row.get(4)?,
        session_id: row.get(5)?,
        trailer: row.get(6)?,
        at_ms: u64::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
    })
}

/// Reads every row's patch-id identity (M195 T3's rebuild input).
pub(crate) fn provenance_patch_ids(conn: &Connection) -> Result<Vec<ProvenancePatchId>> {
    let mut stmt = conn
        .prepare("SELECT artifact_id, commit_sha, patch_id FROM agent_provenance")
        .context("preparing provenance identity query")?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ProvenancePatchId {
                artifact_id: row.get(0)?,
                commit_sha: row.get(1)?,
                patch_id: row.get(2)?,
            })
        })
        .context("querying provenance identities")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading provenance identity row")?);
    }
    Ok(out)
}

/// Re-links rows to their rewritten commits (M195 T3) inside the
/// caller's write path; returns how many rows moved.
pub(crate) fn relink_provenance(tx: &Connection, updates: &[ProvenanceRelink]) -> Result<usize> {
    let mut moved = 0usize;
    for update in updates {
        let changed = tx
            .execute(
                "UPDATE agent_provenance
                 SET commit_sha = ?3
                 WHERE artifact_id = ?1 AND patch_id = ?2 AND commit_sha != ?3",
                rusqlite::params![update.artifact_id, update.patch_id, update.new_commit_sha,],
            )
            .context("re-linking agent provenance")?;
        moved += changed;
    }
    Ok(moved)
}
