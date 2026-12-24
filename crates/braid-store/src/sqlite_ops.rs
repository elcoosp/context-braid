//! The SQLite write-batch helpers (mechanical M1 A3 split from
//! `sqlite.rs`: the source-file budget test, `docs/milestones/M1.md` A3,
//! keeps hand-written sources under 600 lines). The batch arms for the
//! M71 project-group mirror live here too; public paths are unchanged —
//! `sqlite.rs` imports these helpers.

use crate::store::{
    RepoBinding, StoredAlias, StoredAttentionItem, StoredCorrection, StoredProjectGroup,
    StoredPromptIndex, StoredSessionRecord, WriteOp,
};
use anyhow::{Context, Result};
use rusqlite::Connection;

/// Upserts one binding row inside the caller's transaction.
pub(crate) fn apply_binding_upsert(tx: &Connection, binding: &RepoBinding) -> Result<()> {
    tx.execute(
        "INSERT INTO repo_bindings
           (browser, profile, window_id, tab_id, session_epoch, repo, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(browser, profile, window_id, tab_id, session_epoch)
         DO UPDATE SET repo = excluded.repo, updated_ms = excluded.updated_ms",
        rusqlite::params![
            binding.key.browser,
            binding.key.profile,
            binding.key.window_id,
            binding.key.tab_id,
            i64::try_from(binding.key.session_epoch).unwrap_or(i64::MAX),
            binding.repo,
            i64::try_from(binding.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting binding")?;
    Ok(())
}

/// Applies one batch operation inside the caller's transaction.
pub(crate) fn apply_op(tx: &Connection, op: &WriteOp) -> Result<()> {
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
        WriteOp::RememberBinding { binding } => {
            apply_binding_upsert(tx, binding)?;
        }
        WriteOp::ForgetBinding { key } => {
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
            .context("batch forgetting binding")?;
        }
        WriteOp::ForgetBrowserBindings {
            browser,
            profile,
            before_epoch,
        } => {
            tx.execute(
                "DELETE FROM repo_bindings WHERE browser = ?1 AND profile = ?2
                   AND session_epoch < ?3",
                rusqlite::params![
                    browser,
                    profile,
                    i64::try_from(*before_epoch).unwrap_or(i64::MAX)
                ],
            )
            .context("batch forgetting browser bindings")?;
        }
        WriteOp::RecordNotification {
            dedup_key,
            kind,
            at_ms,
        } => {
            tx.execute(
                "INSERT INTO notifications (dedup_key, kind, at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(dedup_key) DO NOTHING",
                rusqlite::params![dedup_key, kind, i64::try_from(*at_ms).unwrap_or(i64::MAX)],
            )
            .context("batch recording notification dedup id")?;
        }
        WriteOp::UpsertAttention { item } => {
            apply_attention_upsert(tx, item)?;
        }
        WriteOp::DeleteAttention { id } => {
            tx.execute("DELETE FROM attention_items WHERE id = ?1", [id])
                .context("batch deleting attention item")?;
        }
        WriteOp::SetProjectGroup { group } => {
            apply_group_upsert(tx, group)?;
        }
        WriteOp::DeleteProjectGroup { name } => {
            tx.execute("DELETE FROM project_groups WHERE name = ?1", [name])
                .context("batch deleting project group")?;
        }
        WriteOp::UpsertSession { record } => {
            apply_session_upsert(tx, record)?;
        }
        WriteOp::DeleteSession { id } => {
            tx.execute("DELETE FROM agent_sessions WHERE id = ?1", [id])
                .context("batch deleting session")?;
        }
        WriteOp::RememberCorrection { correction } => {
            apply_correction_upsert(tx, correction)?;
        }
        WriteOp::ForgetCorrection {
            platform,
            conversation_id,
        } => {
            tx.execute(
                "DELETE FROM match_corrections WHERE platform = ?1 AND conversation_id = ?2",
                rusqlite::params![platform, conversation_id],
            )
            .context("batch forgetting correction")?;
        }
        WriteOp::RememberAlias { alias } => {
            apply_alias_upsert(tx, alias)?;
        }
        WriteOp::DeleteAlias { alias } => {
            tx.execute("DELETE FROM learned_aliases WHERE alias = ?1", [alias])
                .context("batch deleting alias")?;
        }
        WriteOp::ClearCorrections => {
            tx.execute("DELETE FROM match_corrections", [])
                .context("batch clearing corrections")?;
        }
        WriteOp::ClearAliases => {
            tx.execute("DELETE FROM learned_aliases", [])
                .context("batch clearing aliases")?;
        }
    }
    Ok(())
}

/// Upserts one correction row (M70 T1) inside the caller's transaction:
/// the newest action wins per `(platform, conversation_id)`.
pub(crate) fn apply_correction_upsert(
    tx: &Connection,
    correction: &StoredCorrection,
) -> Result<()> {
    tx.execute(
        "INSERT INTO match_corrections (platform, conversation_id, action, updated_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(platform, conversation_id) DO UPDATE SET
           action = excluded.action,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            correction.platform,
            correction.conversation_id,
            correction.action,
            i64::try_from(correction.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting correction")?;
    Ok(())
}

/// Upserts one learned-alias row (M70 T2) inside the caller's transaction.
pub(crate) fn apply_alias_upsert(tx: &Connection, alias: &StoredAlias) -> Result<()> {
    tx.execute(
        "INSERT INTO learned_aliases (alias, repo, weight, updated_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(alias) DO UPDATE SET
           repo = excluded.repo,
           weight = excluded.weight,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            alias.alias,
            alias.repo,
            alias.weight,
            i64::try_from(alias.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting alias")?;
    Ok(())
}

/// Upserts one agent-session row (M72 T2) inside the caller's transaction.
pub(crate) fn apply_session_upsert(tx: &Connection, record: &StoredSessionRecord) -> Result<()> {
    tx.execute(
        "INSERT INTO agent_sessions (id, document, last_activity_ms, archived, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?3)
         ON CONFLICT(id) DO UPDATE SET
           document = excluded.document,
           last_activity_ms = excluded.last_activity_ms,
           archived = excluded.archived,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            record.id,
            record.document,
            i64::try_from(record.last_activity_ms).unwrap_or(i64::MAX),
            i64::from(record.archived),
        ],
    )
    .context("upserting agent session")?;
    Ok(())
}

/// Upserts one attention-item row (M116 T1) inside the caller's
/// transaction: every state transition rewrites the same row keyed by the
/// delivered alert's stable id (INV-14).
pub(crate) fn apply_attention_upsert(tx: &Connection, item: &StoredAttentionItem) -> Result<()> {
    tx.execute(
        "INSERT INTO attention_items
           (id, session_id, reason, repo, browser, window_id, tab_id, title,
            since_ms, state, snooze_until_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
           session_id = excluded.session_id,
           reason = excluded.reason,
           repo = excluded.repo,
           browser = excluded.browser,
           window_id = excluded.window_id,
           tab_id = excluded.tab_id,
           title = excluded.title,
           since_ms = excluded.since_ms,
           state = excluded.state,
           snooze_until_ms = excluded.snooze_until_ms,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            item.id,
            item.session_id,
            item.reason,
            item.repo,
            item.browser,
            item.window_id,
            item.tab_id,
            item.title,
            i64::try_from(item.since_ms).unwrap_or(i64::MAX),
            item.state,
            i64::try_from(item.snooze_until_ms).unwrap_or(i64::MAX),
            i64::try_from(item.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting attention item")?;
    Ok(())
}

/// Upserts one project-group row (M71 T4) inside the caller's transaction.
pub(crate) fn apply_group_upsert(tx: &Connection, group: &StoredProjectGroup) -> Result<()> {
    tx.execute(
        "INSERT INTO project_groups (name, document, updated_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET
           document = excluded.document, updated_ms = excluded.updated_ms",
        rusqlite::params![
            group.name,
            group.document,
            i64::try_from(group.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("upserting project group")?;
    Ok(())
}

/// Mirrors one prompt-library scan into the `prompt_library` index inside
/// the caller's write path (M149 T1): upserts every row by name and
/// prunes the rows absent from the scan (the folder stays the source of
/// truth). Idempotent (INV-14) — the same scan leaves the same rows
/// except for the caller-supplied `updated_ms` stamp. Returns the live
/// row count (INV-13: bounded by the scan's file cap).
pub(crate) fn sync_prompt_index(tx: &Connection, rows: &[StoredPromptIndex]) -> Result<usize> {
    for row in rows {
        tx.execute(
            "INSERT INTO prompt_library
               (name, scope, path, description, tags_json, sha256, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(name) DO UPDATE SET
               scope = excluded.scope,
               path = excluded.path,
               description = excluded.description,
               tags_json = excluded.tags_json,
               sha256 = excluded.sha256,
               updated_ms = excluded.updated_ms",
            rusqlite::params![
                row.name,
                row.scope,
                row.path,
                row.description,
                row.tags_json,
                row.sha256,
                i64::try_from(row.updated_ms).unwrap_or(i64::MAX),
            ],
        )
        .context("upserting prompt-library index row")?;
    }
    // Prune the rows the scan no longer carries: build the keep-list as
    // an IN clause, bounded by the scan's file cap (INV-13).
    if rows.is_empty() {
        tx.execute("DELETE FROM prompt_library", [])
            .context("pruning prompt-library index")?;
    } else {
        let placeholders = rows.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        let sql = format!("DELETE FROM prompt_library WHERE name NOT IN ({placeholders})");
        tx.execute(&sql, rusqlite::params_from_iter(names))
            .context("pruning prompt-library index")?;
    }
    let live: i64 = tx
        .query_row("SELECT COUNT(*) FROM prompt_library", [], |row| row.get(0))
        .context("counting prompt-library index")?;
    Ok(usize::try_from(live).unwrap_or(usize::MAX))
}

/// Lists the prompt-library index rows inside the caller's read path,
/// name-ordered (M149 T1/T2).
pub(crate) fn prompt_index(conn: &Connection) -> Result<Vec<StoredPromptIndex>> {
    let mut stmt = conn
        .prepare(
            "SELECT name, scope, path, description, tags_json, sha256, updated_ms
             FROM prompt_library
             ORDER BY name",
        )
        .context("preparing prompt-library query")?;
    let rows = stmt
        .query_map([], parse_prompt_index_row)
        .context("querying prompt-library index")?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.context("reading prompt-library row")?);
    }
    Ok(out)
}

/// Parses one prompt-library index row (column order matches the
/// migration).
pub(crate) fn parse_prompt_index_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<StoredPromptIndex> {
    Ok(StoredPromptIndex {
        name: row.get(0)?,
        scope: row.get(1)?,
        path: row.get(2)?,
        description: row.get(3)?,
        tags_json: row.get(4)?,
        sha256: row.get(5)?,
        updated_ms: u64::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
    })
}

/// Reads the attention items inside the caller's read path, oldest raise
/// first (M116 T1 rehydration — the inbox order the daemon re-builds).
pub(crate) fn attention_items(conn: &Connection, limit: usize) -> Result<Vec<StoredAttentionItem>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, reason, repo, browser, window_id, tab_id, title,
                    since_ms, state, snooze_until_ms, updated_ms
             FROM attention_items
             ORDER BY since_ms ASC, id ASC
             LIMIT ?1",
        )
        .context("preparing attention items query")?;
    let rows = stmt
        .query_map(
            [i64::try_from(limit).unwrap_or(i64::MAX)],
            parse_attention_row,
        )
        .context("querying attention items")?
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("reading attention items")?;
    Ok(rows)
}

/// Parses one attention-item row (column order matches the migration).
pub(crate) fn parse_attention_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<StoredAttentionItem> {
    Ok(StoredAttentionItem {
        id: row.get(0)?,
        session_id: row.get(1)?,
        reason: row.get(2)?,
        repo: row.get(3)?,
        browser: row.get(4)?,
        window_id: row.get(5)?,
        tab_id: row.get(6)?,
        title: row.get(7)?,
        since_ms: u64::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
        state: row.get(9)?,
        snooze_until_ms: u64::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
        updated_ms: u64::try_from(row.get::<_, i64>(11)?).unwrap_or(0),
    })
}

/// Retention job over the attention items (M116 A1): deletes only the
/// `resolved` rows last updated before the cutoff — live rows never age
/// here (INV-13: the handled queue's bounded history).
pub(crate) fn prune_attention(conn: &Connection, older_than_ms: u64, now_ms: u64) -> Result<usize> {
    let cutoff = i64::try_from(now_ms.saturating_sub(older_than_ms)).unwrap_or(i64::MAX);
    let removed = conn
        .execute(
            "DELETE FROM attention_items WHERE state = 'resolved' AND updated_ms < ?1",
            [cutoff],
        )
        .context("pruning resolved attention items")?;
    Ok(removed)
}
