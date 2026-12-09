//! The SQLite write-batch helpers (mechanical M1 A3 split from
//! `sqlite.rs`: the source-file budget test, `docs/milestones/M1.md` A3,
//! keeps hand-written sources under 600 lines). The batch arms for the
//! M71 project-group mirror live here too; public paths are unchanged —
//! `sqlite.rs` imports these helpers.

use crate::store::{
    RepoBinding, StoredAlias, StoredCorrection, StoredProjectGroup, StoredSessionRecord, WriteOp,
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
