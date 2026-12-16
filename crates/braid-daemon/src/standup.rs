//! The M194 daemon join (`docs/milestones/M194.md`): the only place
//! where the durable work rows — the M195 provenance ledger, the M144
//! artifact ledger and the M72 session store — fold into the standup
//! engine's [`StandupInput`].
//!
//! > **T1.** Deterministic summary from git/forge/session data with
//! > grouping by project and issue.
//! > **A1.** Summaries are accurate on fixtures and contain no session
//! > content beyond titles/notes.
//! > **A2.** Generation runs fully offline.
//!
//! A2 is structural: the fold reads only the local store (no forge, no
//! fetch, no environment). A1 is structural too: session documents parse
//! into the M72 [`SessionRecord`], whose title is the only human-readable
//! field (T4); a corrupted or hostile document is skipped whole rather
//! than partially extracted. Commits deduplicate across the two ledgers
//! by sha — the provenance row (which carries the agent platform and
//! session) wins over the bare M144 apply row.

use anyhow::{Context, Result};
use braid_model::session_identity::SessionRecord;
use braid_model::standup::{
    StandupInput, StandupSessionEntry, StandupWindow, StandupWorkItem, WorkKind, window_bounds_ms,
};
use braid_store::store::{BraidStore, ProvenanceQuery, StoredSessionRecord};

/// INV-13: the fold reads at most this many rows per source; the engine
/// re-sorts and window-filters, so the caps only bound the read.
pub const STANDUP_ROW_CAP: usize = 512;

/// The ledger operations that count as landed work (the M144/M143
/// pipeline): `apply` lands a commit in the worktree, `publish` opens
/// the pull request. `review`/`undo` are process events, not work.
const WORK_OPERATIONS: [&str; 2] = ["apply", "publish"];

/// Folds the store's durable rows into the standup engine's input for
/// the window containing `now_ms` (A1/A2: local rows, titles only).
///
/// # Errors
///
/// Returns an error when the underlying storage fails (the CLI surfaces
/// it through the coded taxonomy); per-row parse failures are skipped
/// whole, never partially extracted.
pub fn collect_standup_input(
    store: &dyn BraidStore,
    now_ms: u64,
    window: StandupWindow,
) -> Result<StandupInput> {
    let (since_ms, until_ms) = window_bounds_ms(now_ms, window);
    let provenance = store
        .provenance_entries(&ProvenanceQuery {
            repo: None,
            since_ms: Some(since_ms),
            until_ms: Some(until_ms),
            limit: STANDUP_ROW_CAP,
        })
        .context("standup: read provenance rows")?;
    // The provenance shas are the dedup set: an M144 apply row whose
    // result sha already rode a provenance row is the same commit.
    let provenance_shas: std::collections::HashSet<&str> = provenance
        .iter()
        .map(|row| row.commit_sha.as_str())
        .collect();
    let mut work: Vec<StandupWorkItem> = provenance
        .iter()
        .map(|row| StandupWorkItem {
            repo: row.repo.clone(),
            kind: WorkKind::Commit,
            subject: row.commit_sha.clone(),
            platform: row.platform.clone(),
            session_id: row.session_id.clone(),
            at_ms: row.at_ms,
        })
        .collect();
    let ledger = store
        .ledger_entries(STANDUP_ROW_CAP)
        .context("standup: read artifact ledger")?;
    for entry in ledger {
        if entry.at_ms < since_ms || entry.at_ms >= until_ms {
            continue;
        }
        if !WORK_OPERATIONS.contains(&entry.operation.as_str()) {
            continue;
        }
        let kind = if entry.operation == "publish" {
            WorkKind::PullRequest
        } else {
            WorkKind::Commit
        };
        if kind == WorkKind::Commit
            && !entry.result_sha.is_empty()
            && provenance_shas.contains(entry.result_sha.as_str())
        {
            // Same commit, already carried by the richer provenance row.
            continue;
        }
        work.push(StandupWorkItem {
            repo: entry.worktree.clone(),
            kind,
            subject: entry.detail.clone(),
            platform: String::new(),
            session_id: String::new(),
            at_ms: entry.at_ms,
        });
    }
    let sessions = store
        .recent_sessions(STANDUP_ROW_CAP)
        .context("standup: read session rows")?;
    let sessions: Vec<StandupSessionEntry> = sessions
        .iter()
        .filter(|row| row.last_activity_ms >= since_ms && row.last_activity_ms < until_ms)
        .filter_map(parse_session_row)
        .collect();
    Ok(StandupInput {
        window,
        now_ms,
        sessions,
        work,
    })
}

/// Parses one stored session row into the standup entry (A1: the title
/// is the only human-readable field; the note slot stays `None` until a
/// notes store exists). A corrupted or hostile document is skipped whole.
fn parse_session_row(row: &StoredSessionRecord) -> Option<StandupSessionEntry> {
    let record: SessionRecord = serde_json::from_str(&row.document).ok()?;
    let turns = u32::try_from(record.turns.len()).unwrap_or(u32::MAX);
    Some(StandupSessionEntry {
        session_id: record.id,
        title: record.title,
        note: None,
        agent_id: record.agent_id,
        repo: record.repo,
        turns,
        last_activity_ms: record.last_activity_ms,
    })
}

#[cfg(test)]
#[path = "standup_tests.rs"]
mod tests;
