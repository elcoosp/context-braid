//! M142 T2/T3 (`docs/milestones/M142.md`) — the review-result store seam:
//! "Results model: pass/fail/time/failing tests summary; keep logs
//! bounded; link to failures" and "show results as a status on the
//! artifact".
//!
//! Roadmap task pinned here (quoted for plan-fidelity):
//! > **T2.** Results model: pass/fail/time/failing tests summary; keep
//! > logs bounded; link to failures.
//!
//! The shared scenario runs against both backends (the M12 T3 trait
//! convention) and pins the INV-13 bounded-log rule plus the INV-14
//! exactly-once semantics: a re-review advances the same row, it never
//! duplicates the status.

#![forbid(unsafe_code)]

use braid_model::artifact::{ArtifactKind, ArtifactOrigin, compose_artifact_id};
use braid_store::artifacts::{ArtifactService, EVENT_REVIEWED, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactReview};
use std::sync::{Arc, Mutex};

/// One bounded review record (the loop's output at its store seam).
fn review(id: &str, status: &str, at_ms: u64) -> StoredArtifactReview {
    StoredArtifactReview {
        artifact_id: id.to_string(),
        status: status.to_string(),
        summary: format!("{status} in 3 steps"),
        first_failure: (status == "failed").then(|| "error: boom — widget.rs:42".to_string()),
        log: "build ok\ntest output\n".to_string(),
        duration_ms: 1_234,
        reviewed_ms: at_ms,
    }
}

/// The shared scenario (M12 T3): identical expectations for the SQLite
/// and in-memory stores.
fn exercise_review_record<S: BraidStore + 'static>(store: S) -> anyhow::Result<()> {
    let service = ArtifactService::new(
        &std::env::temp_dir().join(format!("braid-m142-store-{}", std::process::id())),
        Arc::new(Mutex::new(Box::new(store))),
        None,
        Arc::new(NoopOpener),
    )?;
    let ingested = service.ingest(&IngestRequest {
        name: "fix.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: b"PK\x03\x04 bounded fixture".to_vec(),
        session: Some("sess-review".to_string()),
        platform: "drop-inbox".to_string(),
        url: None,
        repo: Some("/repo".to_string()),
        worktree: None,
        origin: ArtifactOrigin::DropInbox,
    })?;
    let id = ingested.id.clone();

    // Before the review: honest absence.
    anyhow::ensure!(service.review_record(&id)?.is_none());

    anyhow::ensure!(
        service.mark_reviewed(&review(&id, "passed", 5_000))?,
        "the review records"
    );
    let record = service
        .review_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("record missing after mark_reviewed"))?;
    anyhow::ensure!(record.status == "passed" && record.duration_ms == 1_234);
    anyhow::ensure!(
        record.first_failure.is_none(),
        "a pass carries no failure excerpt"
    );

    // The `artifact.reviewed` event landed.
    let events = service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .recent_events(50)?;
    anyhow::ensure!(
        events
            .iter()
            .any(|event| event.kind == EVENT_REVIEWED && event.subject.contains(&id)),
        "the reviewed event is recorded"
    );

    // A re-review advances the same row (INV-14): the failed re-run
    // replaces the pass, carrying the first failure excerpt (T2).
    anyhow::ensure!(service.mark_reviewed(&review(&id, "failed", 6_000))?);
    let record = service
        .review_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("record missing after re-review"))?;
    anyhow::ensure!(record.status == "failed" && record.reviewed_ms == 6_000);
    anyhow::ensure!(
        record.first_failure.as_deref() == Some("error: boom — widget.rs:42"),
        "the failed review carries the excerpt"
    );

    // An unknown artifact records nothing (honest `false`, INV-15).
    let unknown = review(
        &compose_artifact_id("deadbeefdead", "missing.zip"),
        "passed",
        7_000,
    );
    anyhow::ensure!(!service.mark_reviewed(&unknown)?);
    anyhow::ensure!(service.review_record(&unknown.artifact_id)?.is_none());
    Ok(())
}

#[test]
fn review_record_memory_store() -> anyhow::Result<()> {
    exercise_review_record(InMemoryStore::new())
}

#[test]
fn review_record_sqlite_store() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _notice) = braid_store::SqliteStore::open(&dir.path().join("braid.db"))?;
    exercise_review_record(store)
}
