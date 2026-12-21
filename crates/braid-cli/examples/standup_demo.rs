//! M194 (`docs/milestones/M194.md`) demo — fold the durable store rows
//! (provenance commits, an M144 apply, an M143 publish and two M72
//! sessions) into the standup engine and print all three T2 formats,
//! fully offline (A2) against the in-memory store.
//!
//! Run: `cargo run -p braid-cli --example standup_demo`

#![forbid(unsafe_code)]

use braid_daemon::standup::collect_standup_input;
use braid_model::session_identity::{SessionKind, SessionRecord, SessionStatus};
use braid_model::standup::{StandupWindow, build_report};
use braid_model::standup_render::{StandupCopy, StandupFormat, render};
use braid_store::InMemoryStore;
use braid_store::store::{
    BraidStore, StoredLedgerEntry, StoredProvenance, StoredSessionRecord, WriteOp,
};

const DAY_MS: u64 = 86_400_000;
/// 2026-01-08 (Thursday) 10:00 UTC — the acceptance-suite instant.
const NOW_MS: u64 = 20_461 * DAY_MS + 10 * 3_600_000;

fn main() {
    let store = InMemoryStore::new();
    // T1's sources: two agent commits (M195 provenance), one publish
    // (M143 PR), one hand-applied commit (M144 ledger) and two sessions.
    let _ = store.record_provenance(&StoredProvenance {
        artifact_id: "art-1".to_string(),
        commit_sha: "9f31c2a".to_string(),
        patch_id: "pid-1".to_string(),
        repo: "/repos/api".to_string(),
        platform: "zai".to_string(),
        session_id: "conv-1".to_string(),
        trailer: String::new(),
        at_ms: NOW_MS - 5 * 3_600_000,
    });
    let _ = store.record_provenance(&StoredProvenance {
        artifact_id: "art-2".to_string(),
        commit_sha: "41bd7e0".to_string(),
        patch_id: "pid-2".to_string(),
        repo: "/repos/api".to_string(),
        platform: "claude-code".to_string(),
        session_id: "conv-2".to_string(),
        trailer: String::new(),
        at_ms: NOW_MS - 4 * 3_600_000,
    });
    for entry in [
        StoredLedgerEntry {
            artifact_id: "art-2".to_string(),
            operation: "publish".to_string(),
            detail: "opened PR #45 — Harden the parser against hostile input".to_string(),
            base_sha: "1a2b3c4".to_string(),
            result_sha: "41bd7e0".to_string(),
            worktree: "/repos/api".to_string(),
            at_ms: NOW_MS - 3 * 3_600_000,
        },
        StoredLedgerEntry {
            artifact_id: "art-3".to_string(),
            operation: "apply".to_string(),
            detail: "hand-edited the flake config".to_string(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: "/repos/web".to_string(),
            at_ms: NOW_MS - 2 * 3_600_000,
        },
    ] {
        let _ = store.record_ledger_entry(&entry);
    }
    for (id, title, agent, repo, at_ms) in [
        (
            "conv-1",
            Some("Refactor the auth flow"),
            "zai",
            "/repos/api",
            NOW_MS - 3_600_000,
        ),
        (
            "conv-2",
            None,
            "claude-code",
            "/repos/api",
            NOW_MS - 2 * 3_600_000,
        ),
    ] {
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
            open_turn: None,
            turns: Vec::new(),
            artifact_count: 1,
            archived: false,
        };
        let document = serde_json::to_string(&record).unwrap_or_default();
        let _ = store.write_batch(&[WriteOp::UpsertSession {
            record: StoredSessionRecord {
                id: id.to_string(),
                document,
                last_activity_ms: at_ms,
                archived: false,
            },
        }]);
    }

    let input = collect_standup_input(&store, NOW_MS, StandupWindow::Day).unwrap_or_else(|err| {
        eprintln!("standup demo: fold failed: {err}");
        std::process::exit(1);
    });
    let report = build_report(&input);
    assert_eq!(report.totals.work_items, 4);
    assert_eq!(report.totals.commits, 3);
    assert_eq!(report.totals.pulls, 1);
    assert_eq!(report.totals.sessions, 2);
    let copy = StandupCopy::english();
    println!("{}", render(&report, StandupFormat::Markdown, &copy));
    println!("{}", render(&report, StandupFormat::Slack, &copy));
    println!("{}", render(&report, StandupFormat::ReleaseNotes, &copy));
}
