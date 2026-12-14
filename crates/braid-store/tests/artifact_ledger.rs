//! M144 T1/T3 (`docs/milestones/M144.md`) — the provenance ledger: the
//! store seam behind "Record operations (what, when, base commit,
//! resulting commit/worktree) in the store" and the audit-log retention.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! > **M144 A2.** "Audit entries never include file contents."
//! > **M144 T1.** "Record operations (what, when, base commit,
//! > resulting commit/worktree) in the store; …"
//! > **M144 T3.** "Export audit log; retention controls."
//!
//! The shared scenario runs against both backends (the M12 T3 trait
//! convention). The ledger is append-only: every artifact operation
//! (apply / review / publish / undo) lands exactly one entry (INV-14),
//! the entry shape carries ids, shas, branch names and paths — never
//! bytes (A2) — and retention prunes by age (T3).

#![forbid(unsafe_code)]

use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactApply, StoredArtifactReview};
use std::sync::{Arc, Mutex};

fn ingest_fixture(service: &ArtifactService) -> anyhow::Result<String> {
    let ingested = service.ingest(&IngestRequest {
        name: "fix.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: b"PK\x03\x04 ledger fixture".to_vec(),
        session: Some("sess-ledger".to_string()),
        platform: "cli".to_string(),
        url: None,
        repo: Some("/repo".to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    })?;
    Ok(ingested.id)
}

/// The shared scenario (M12 T3): the four operation families each land
/// exactly one append-only ledger entry, newest first.
fn exercise_ledger<S: BraidStore + 'static>(store: S) -> anyhow::Result<()> {
    let service = ArtifactService::new(
        &std::env::temp_dir().join(format!("braid-m144-{}", std::process::id())),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )?;
    let id = ingest_fixture(&service)?;

    // Before any operation: an honest empty ledger (INV-15).
    anyhow::ensure!(service.ledger(10)?.is_empty());

    // The apply (M140 T3 via the M142 flow): one `apply` entry with the
    // base/result commits and the worktree (T1).
    let apply = StoredArtifactApply {
        artifact_id: id.clone(),
        repo: "/repo".to_string(),
        branch: "braid/sess-ledger/abc1234".to_string(),
        worktree: "/repo-braid-sess-ledger-abc1234".to_string(),
        base_sha: "1111111".to_string(),
        head_sha: "2222222".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 5_000,
    };
    anyhow::ensure!(service.mark_applied(&apply)?);
    // The review (M142 T2): one `review` entry carrying the verdict —
    // not the log (A2).
    let review = StoredArtifactReview {
        artifact_id: id.clone(),
        status: "failed".to_string(),
        summary: "0 of 1 step(s) passed".to_string(),
        first_failure: Some("error: boom — widget.rs:42".to_string()),
        log: "a chatty build log that must never reach the ledger".to_string(),
        duration_ms: 25,
        reviewed_ms: 6_000,
    };
    anyhow::ensure!(service.mark_reviewed(&review)?);
    // The publish (M143 T1): one `publish` entry with the PR URL.
    anyhow::ensure!(service.mark_published(&id, "https://github.com/o/r/pull/7", "2222222")?);
    // The undo (M144 T1): one `undo` entry restoring the base.
    anyhow::ensure!(service.mark_undone(&id, "braid/sess-ledger/abc1234", "1111111")?);

    // The ledger aggregates artifacts → operations, newest first (T2).
    let entries = service.ledger(10)?;
    anyhow::ensure!(
        entries.len() == 4,
        "exactly one entry per operation (INV-14), got {}",
        entries.len()
    );
    anyhow::ensure!(
        entries[0].operation == "undo",
        "newest first: {}",
        entries[0].operation
    );
    anyhow::ensure!(entries[3].operation == "apply");
    let apply_entry = &entries[3];
    anyhow::ensure!(apply_entry.artifact_id == id);
    anyhow::ensure!(apply_entry.base_sha == "1111111" && apply_entry.result_sha == "2222222");
    anyhow::ensure!(apply_entry.worktree == "/repo-braid-sess-ledger-abc1234");

    // A2: no entry ever carries file contents — the review's log is a
    // store detail, not an audit fact; the ledger vocabulary is ids,
    // shas, branches, paths and urls only.
    let serialized: Vec<String> = entries.iter().map(|entry| format!("{entry:?}")).collect();
    for text in &serialized {
        anyhow::ensure!(
            !text.contains("chatty build log"),
            "the ledger never carries file contents (A2): {text}"
        );
    }
    anyhow::ensure!(
        entries
            .iter()
            .find(|entry| entry.operation == "review")
            .is_some_and(|entry| entry.detail.contains("failed")),
        "the review entry carries the verdict"
    );
    anyhow::ensure!(
        entries
            .iter()
            .find(|entry| entry.operation == "publish")
            .is_some_and(|entry| entry.detail.contains("github.com/o/r/pull/7")),
        "the publish entry carries the PR URL"
    );

    // T3: retention — pruning by age removes only the old rows (the
    // apply at 5000 ms; the review/publish/undo ride the real clock,
    // far beyond the 5500 ms horizon).
    let pruned = service.prune_ledger(1_500, 7_000)?;
    anyhow::ensure!(pruned == 1, "the 5000 ms apply is pruned, got {pruned}");
    let entries = service.ledger(10)?;
    anyhow::ensure!(
        entries.len() == 3 && entries.iter().all(|entry| entry.at_ms > 5_500),
        "the audit log keeps the recent operations: {:?}",
        entries.iter().map(|entry| entry.at_ms).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn ledger_memory_store() -> anyhow::Result<()> {
    exercise_ledger(InMemoryStore::new())
}

#[test]
fn ledger_sqlite_store() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _notice) = braid_store::SqliteStore::open(&dir.path().join("braid.db"))?;
    exercise_ledger(store)
}

/// The ledger append-only discipline: recording is keyed by nothing —
/// every operation appends (INV-14 means one entry per operation, not
/// deduped rows), and the export surface (T3) reads the same rows.
#[test]
fn ledger_is_append_only() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _notice) = braid_store::SqliteStore::open(&dir.path().join("braid.db"))?;
    let service = ArtifactService::new(
        &dir.path().join("cas"),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )?;
    let id = ingest_fixture(&service)?;
    let apply = StoredArtifactApply {
        artifact_id: id.clone(),
        repo: "/repo".to_string(),
        branch: "braid/s/1".to_string(),
        worktree: "/w1".to_string(),
        base_sha: "a".to_string(),
        head_sha: "b".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 1_000,
    };
    anyhow::ensure!(service.mark_applied(&apply)?);
    // A re-apply is a new operation: the ledger appends again (the
    // artifact's history shows both).
    let re_apply = StoredArtifactApply {
        applied_ms: 2_000,
        head_sha: "c".to_string(),
        ..apply
    };
    anyhow::ensure!(service.mark_applied(&re_apply)?);
    let entries = service.ledger(10)?;
    anyhow::ensure!(
        entries.len() == 2 && entries.iter().all(|entry| entry.operation == "apply"),
        "append-only: both applies are auditable"
    );
    Ok(())
}
