//! The M194 daemon-fold tests (`docs/milestones/M194.md`): the store →
//! engine fold against the in-memory store, pinning A1 (titles/notes
//! only, corrupted rows skipped whole) and A2 (local rows only).

use super::collect_standup_input;
use braid_model::session_identity::{SessionKind, SessionRecord, SessionStatus};
use braid_model::standup::{StandupWindow, WorkKind, window_bounds_ms};
use braid_store::InMemoryStore;
use braid_store::store::{
    BraidStore, ProvenanceQuery, StoredLedgerEntry, StoredProvenance, StoredSessionRecord, WriteOp,
};

const DAY_MS: u64 = 86_400_000;
/// 2026-01-08 (Thursday) 10:00 UTC — the same fixture instant the model
/// acceptance suite pins.
const NOW_MS: u64 = 20_461 * DAY_MS + 10 * 3_600_000;

fn session_doc(id: &str, title: Option<&str>, agent: &str, repo: &str, at_ms: u64) -> String {
    let record = SessionRecord {
        id: id.to_string(),
        kind: SessionKind::Web,
        agent_id: agent.to_string(),
        profile: "default".to_string(),
        conversation_id: format!("conv-{id}"),
        repo: Some(repo.to_string()),
        worktree: None,
        title: title.map(str::to_string),
        started_at_ms: at_ms - 3_600_000,
        last_activity_ms: at_ms,
        status: SessionStatus::Live,
        turns: Vec::new(),
        open_turn: None,
        artifact_count: 0,
        archived: false,
    };
    serde_json::to_string(&record).unwrap_or_default()
}

fn store_with_rows() -> InMemoryStore {
    let store = InMemoryStore::new();
    // Two agent commits (the M195 provenance rows).
    let _ = store.record_provenance(&StoredProvenance {
        artifact_id: "art-1".to_string(),
        commit_sha: "abc123".to_string(),
        patch_id: "pid-1".to_string(),
        repo: "/repos/api".to_string(),
        platform: "zai".to_string(),
        session_id: "conv-1".to_string(),
        trailer: String::new(),
        at_ms: NOW_MS - 3_600_000,
    });
    // test fixture: the seed write is verified through the read path, not here (M29 T2)
    let _ = store.record_provenance(&StoredProvenance {
        artifact_id: "art-2".to_string(),
        commit_sha: "def456".to_string(),
        patch_id: "pid-2".to_string(),
        repo: "/repos/api".to_string(),
        platform: "claude-code".to_string(),
        session_id: "conv-2".to_string(),
        trailer: String::new(),
        at_ms: NOW_MS - 1_800_000,
    });
    // The M144 ledger: the same commit as `abc123` (deduplicated), a
    // hand-applied commit, a publish (PR), a review (process, skipped)
    // and an out-of-window apply.
    for entry in [
        StoredLedgerEntry {
            artifact_id: "art-1".to_string(),
            operation: "apply".to_string(),
            detail: "worktree apply".to_string(),
            base_sha: "base".to_string(),
            result_sha: "abc123".to_string(),
            worktree: "/repos/api".to_string(),
            at_ms: NOW_MS - 2_700_000,
        },
        StoredLedgerEntry {
            artifact_id: "art-3".to_string(),
            operation: "apply".to_string(),
            detail: "hand-edited the flake config".to_string(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: "/repos/web".to_string(),
            at_ms: NOW_MS - 900_000,
        },
        StoredLedgerEntry {
            artifact_id: "art-2".to_string(),
            operation: "publish".to_string(),
            detail: "opened PR #45".to_string(),
            base_sha: "base".to_string(),
            result_sha: "def456".to_string(),
            worktree: "/repos/api".to_string(),
            at_ms: NOW_MS - 600_000,
        },
        StoredLedgerEntry {
            artifact_id: "art-2".to_string(),
            operation: "review".to_string(),
            detail: "build ok, tests ok".to_string(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: "/repos/api".to_string(),
            at_ms: NOW_MS - 300_000,
        },
        StoredLedgerEntry {
            artifact_id: "art-4".to_string(),
            operation: "apply".to_string(),
            detail: "yesterday's apply".to_string(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: "/repos/api".to_string(),
            at_ms: NOW_MS - DAY_MS,
        },
    ] {
        // test fixture: the seed write is verified through the read path, not here (M29 T2)
        let _ = store.record_ledger_entry(&entry);
    }
    // Two session rows: one valid (titled), one corrupted (skipped
    // whole, A1).
    let _ = store.write_batch(&[WriteOp::UpsertSession {
        record: StoredSessionRecord {
            id: "conv-1".to_string(),
            document: session_doc(
                "conv-1",
                Some("Refactor the auth flow"),
                "zai",
                "/repos/api",
                NOW_MS - 3_600_000,
            ),
            last_activity_ms: NOW_MS - 3_600_000,
            archived: false,
        },
    }]);
    // test fixture: the seed write is verified through the read path, not here (M29 T2)
    let _ = store.write_batch(&[WriteOp::UpsertSession {
        record: StoredSessionRecord {
            id: "conv-broken".to_string(),
            document: "{not json".to_string(),
            last_activity_ms: NOW_MS - 1_800_000,
            archived: false,
        },
    }]);
    store
}

/// T1/A1: the fold yields the deduplicated work rows and the titled
/// sessions only; corrupted documents never surface.
#[test]
fn collect_folds_the_durable_rows() {
    let store = store_with_rows();
    let input = collect_standup_input(&store, NOW_MS, StandupWindow::Day)
        .expect("fold succeeds on the in-memory store");
    assert_eq!(
        input.work.len(),
        4,
        "2 provenance commits + hand apply + publish"
    );
    let commits = input
        .work
        .iter()
        .filter(|item| item.kind == WorkKind::Commit)
        .count();
    let pulls = input
        .work
        .iter()
        .filter(|item| item.kind == WorkKind::PullRequest)
        .count();
    assert_eq!(commits, 3);
    assert_eq!(pulls, 1);
    // The dedup: `abc123` appears once, carrying the provenance row's
    // platform and session (the richer shape).
    let abc = input
        .work
        .iter()
        .filter(|item| item.subject == "abc123")
        .count();
    assert_eq!(abc, 1, "the ledger apply row deduplicates into provenance");
    assert!(input.work.iter().any(|item| item.subject == "abc123"
        && item.platform == "zai"
        && item.session_id == "conv-1"));
    // The publish row is the PR with the ledger's bounded detail.
    assert!(
        input
            .work
            .iter()
            .any(|item| item.subject == "opened PR #45" && item.kind == WorkKind::PullRequest)
    );
    // A1: the corrupted session document is skipped whole.
    assert_eq!(input.sessions.len(), 1);
    assert_eq!(
        input.sessions[0].title.as_deref(),
        Some("Refactor the auth flow")
    );
    assert!(input.sessions[0].note.is_none());
}

/// A1 (privacy): unknown fields in a session document (a stand-in for
/// conversation content) never reach the standup entry — the parse
/// keeps the M72 schema's fields only.
#[test]
fn hostile_session_fields_never_reach_the_entry() {
    let store = InMemoryStore::new();
    let mut document = session_doc("conv-x", None, "zai", "/repos/api", NOW_MS - 600_000);
    document.pop();
    document.push_str(r#","content":"SECRET_CONVERSATION_PAYLOAD"}"#);
    // test fixture: the seed write is verified through the read path, not here (M29 T2)
    let _ = store.write_batch(&[WriteOp::UpsertSession {
        record: StoredSessionRecord {
            id: "conv-x".to_string(),
            document,
            last_activity_ms: NOW_MS - 600_000,
            archived: false,
        },
    }]);
    let input = collect_standup_input(&store, NOW_MS, StandupWindow::Day).expect("fold succeeds");
    assert_eq!(input.sessions.len(), 1);
    let entry = &input.sessions[0];
    assert_eq!(entry.session_id, "conv-x");
    assert!(entry.title.is_none());
    let rendered = format!("{entry:?}");
    assert!(
        !rendered.contains("SECRET_CONVERSATION_PAYLOAD"),
        "the hostile field must be dropped by the parse"
    );
}

/// A2 (offline): the fold reads the store only — the inputs to the
/// engine carry no live-forge or network state, so the same rows fold
/// identically on every call (the engine's own determinism test pins
/// the pure side).
#[test]
fn the_fold_is_repeatable_and_window_filtered() {
    let store = store_with_rows();
    let first = collect_standup_input(&store, NOW_MS, StandupWindow::Day).expect("fold succeeds");
    let second =
        collect_standup_input(&store, NOW_MS, StandupWindow::Day).expect("fold succeeds again");
    assert_eq!(first, second, "the same rows fold identically");
    // The weekly window (Monday 2026-01-05 → Monday 2026-01-12) catches
    // yesterday's apply row too.
    let weekly =
        collect_standup_input(&store, NOW_MS, StandupWindow::Week).expect("weekly fold succeeds");
    assert!(weekly.work.len() > first.work.len());
    // The provenance read is window-filtered at the store boundary.
    let (week_since, week_until) = window_bounds_ms(NOW_MS, StandupWindow::Week);
    let direct = store
        .provenance_entries(&ProvenanceQuery {
            repo: None,
            since_ms: Some(week_since),
            until_ms: Some(week_until),
            limit: 512,
        })
        .expect("provenance read succeeds");
    assert!(
        direct
            .iter()
            .all(|row| row.at_ms >= week_since && row.at_ms < week_until)
    );
}
