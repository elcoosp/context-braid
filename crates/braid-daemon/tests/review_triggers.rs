//! M142 T3 (`docs/milestones/M142.md`) — the trigger options: "manual,
//! on apply, on artifact received (if opted in)". The manual trigger is
//! the `braid artifacts review` verb (pinned in the CLI acceptance
//! suite); the daemon-side triggers ride the M177 event bus seam as an
//! opt-in worker (INV-09: off by default).
//!
//! The pure decision rules are pinned first; then the recording end-to-end
//! path (event → mapping lookup → loop → record).

#![forbid(unsafe_code)]

use braid_daemon::review_triggers::{
    ReviewRunner, ReviewTriggerDecision, ReviewTriggerPolicy, decide, handle_bus_event,
    spawn_review_trigger_worker,
};
use braid_git::review::{ReviewReport, ReviewStatus, StepResult, StepStatus};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactApply};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// A recording runner: counts invocations and answers a fixed report.
fn recording_runner(calls: Arc<AtomicUsize>, status: ReviewStatus) -> ReviewRunner {
    Arc::new(move |_artifact_id, _mapping| {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(ReviewReport {
            status,
            steps: vec![StepResult {
                label: "test".to_string(),
                program: "sh".to_string(),
                status: match status {
                    ReviewStatus::Passed => StepStatus::Passed,
                    _ => StepStatus::Failed,
                },
                exit_code: Some(0),
                duration_ms: 12,
                log: "step log".to_string(),
                sandbox: None,
            }],
            duration_ms: 12,
            first_failure: None,
        })
    })
}

fn ingest_fixture(service: &ArtifactService) -> anyhow::Result<String> {
    let ingested = service.ingest(&IngestRequest {
        name: "fix.zip".to_string(),
        kind: ArtifactKind::Archive,
        bytes: b"PK\x03\x04 fixture".to_vec(),
        session: Some("sess-trigger".to_string()),
        platform: "cli".to_string(),
        url: None,
        repo: Some("/repo".to_string()),
        worktree: None,
        origin: ArtifactOrigin::CliIngest,
    })?;
    Ok(ingested.id)
}

fn apply_fixture(service: &ArtifactService, id: &str) -> anyhow::Result<StoredArtifactApply> {
    let apply = StoredArtifactApply {
        artifact_id: id.to_string(),
        repo: "/repo".to_string(),
        branch: "braid/sess-trigger/abc1234".to_string(),
        worktree: "/tmp/braid-sess-trigger-abc1234".to_string(),
        base_sha: "1111111".to_string(),
        head_sha: "2222222".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 5_000,
    };
    anyhow::ensure!(service.mark_applied(&apply)?);
    Ok(apply)
}

/// The decision rules (pure): the policy gates, the mapping gates, the
/// kind gates.
#[test]
fn decision_rules_cover_the_trigger_matrix() -> anyhow::Result<()> {
    let on = ReviewTriggerPolicy {
        on_apply: true,
        on_artifact_received: true,
    };
    let off = ReviewTriggerPolicy {
        on_apply: false,
        on_artifact_received: false,
    };
    let subject = EventSubject::artifact("artifact-1");

    // Opted in + applied + mapping → run.
    anyhow::ensure!(matches!(
        decide(&on, EventKind::ArtifactApplied, &subject, true),
        ReviewTriggerDecision::Run { .. }
    ));
    // Opted in + received + mapping → run (a re-delivery of an applied
    // artifact refreshes the status).
    anyhow::ensure!(matches!(
        decide(&on, EventKind::ArtifactReceived, &subject, true),
        ReviewTriggerDecision::Run { .. }
    ));
    // Opted in + received + no mapping → defer with a visible reason
    // (INV-15: honest state, never a silent no-op).
    match decide(&on, EventKind::ArtifactReceived, &subject, false) {
        ReviewTriggerDecision::Deferred { reason } => {
            anyhow::ensure!(!reason.is_empty(), "the deferral names its reason");
        }
        other => anyhow::bail!("expected a deferral, got {other:?}"),
    }
    // Opted in + applied + no mapping → defer too.
    anyhow::ensure!(matches!(
        decide(&on, EventKind::ArtifactApplied, &subject, false),
        ReviewTriggerDecision::Deferred { .. }
    ));
    // Not opted in → skip (INV-09: the opt-in gates everything).
    anyhow::ensure!(matches!(
        decide(&off, EventKind::ArtifactApplied, &subject, true),
        ReviewTriggerDecision::Skip { .. }
    ));
    // Unrelated kinds never trigger.
    anyhow::ensure!(matches!(
        decide(&on, EventKind::SessionUpdated, &subject, true),
        ReviewTriggerDecision::Skip { .. }
    ));
    // Non-artifact subjects never trigger (the subject grammar gates).
    let session_subject = EventSubject::session("sess-1");
    anyhow::ensure!(matches!(
        decide(&on, EventKind::ArtifactApplied, &session_subject, true),
        ReviewTriggerDecision::Skip { .. }
    ));
    Ok(())
}

/// The recording path: an applied event runs the loop and records the
/// result as the artifact's review status.
#[tokio::test]
async fn applied_event_runs_the_review_and_records_it() -> anyhow::Result<()> {
    let store = Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
    ));
    let service = Arc::new(ArtifactService::new(
        &std::env::temp_dir().join(format!("braid-m142-trigger-{}", std::process::id())),
        Arc::clone(&store),
        None,
        Arc::new(NoopOpener),
    )?);
    let id = ingest_fixture(&service)?;
    apply_fixture(&service, &id)?;

    let calls = Arc::new(AtomicUsize::new(0));
    let runner = recording_runner(Arc::clone(&calls), ReviewStatus::Failed);
    let policy = ReviewTriggerPolicy {
        on_apply: true,
        on_artifact_received: false,
    };
    let event = Event::new(
        EventKind::ArtifactApplied,
        EventSubject::artifact(&id),
        6_000,
    );
    let decision =
        handle_bus_event(Arc::clone(&service), policy, Arc::clone(&runner), event).await?;
    anyhow::ensure!(calls.load(Ordering::Relaxed) == 1, "the runner ran once");
    match decision {
        ReviewTriggerDecision::Run { artifact_id } => {
            anyhow::ensure!(artifact_id == id, "the run names the artifact");
        }
        other => anyhow::bail!("expected a run, got {other:?}"),
    }
    let record = service
        .review_record(&id)?
        .ok_or_else(|| anyhow::anyhow!("the trigger recorded the review"))?;
    anyhow::ensure!(
        record.status == "failed",
        "the failed report is the recorded status: {}",
        record.status
    );
    Ok(())
}

/// A received event without an apply mapping defers honestly: the runner
/// never fires and nothing records (INV-14/INV-15).
#[tokio::test]
async fn received_event_without_mapping_defers() -> anyhow::Result<()> {
    let store = Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
    ));
    let service = Arc::new(ArtifactService::new(
        &std::env::temp_dir().join(format!("braid-m142-defer-{}", std::process::id())),
        Arc::clone(&store),
        None,
        Arc::new(NoopOpener),
    )?);
    let id = ingest_fixture(&service)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let runner = recording_runner(Arc::clone(&calls), ReviewStatus::Passed);
    let policy = ReviewTriggerPolicy {
        on_apply: true,
        on_artifact_received: true,
    };
    let event = Event::new(
        EventKind::ArtifactReceived,
        EventSubject::artifact(&id),
        6_000,
    );
    let decision =
        handle_bus_event(Arc::clone(&service), policy, Arc::clone(&runner), event).await?;
    anyhow::ensure!(calls.load(Ordering::Relaxed) == 0, "no worktree, no run");
    anyhow::ensure!(matches!(decision, ReviewTriggerDecision::Deferred { .. }));
    anyhow::ensure!(service.review_record(&id)?.is_none());
    Ok(())
}

/// The live worker: the trigger event lands in the durable log (the
/// cross-process seam) and the opted-in worker polls, reviews and
/// records exactly once (INV-14).
#[tokio::test]
async fn worker_loop_reviews_events_from_the_event_log() -> anyhow::Result<()> {
    let store = Arc::new(Mutex::new(
        Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
    ));
    let service = Arc::new(ArtifactService::new(
        &std::env::temp_dir().join(format!("braid-m142-worker-{}", std::process::id())),
        Arc::clone(&store),
        None,
        Arc::new(NoopOpener),
    )?);
    let id = ingest_fixture(&service)?;
    apply_fixture(&service, &id)?;

    let calls = Arc::new(AtomicUsize::new(0));
    let runner = recording_runner(Arc::clone(&calls), ReviewStatus::Passed);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    spawn_review_trigger_worker(
        Arc::clone(&service),
        ReviewTriggerPolicy {
            on_apply: true,
            on_artifact_received: true,
        },
        runner,
        Duration::from_millis(20),
        shutdown_rx,
    );
    // The worker's start cursor snapshots the existing rows; let it
    // settle before the trigger lands (production: the apply arrives
    // after the daemon is up).
    tokio::time::sleep(Duration::from_millis(120)).await;
    // The trigger event rides the durable log (what a separate process's
    // apply leaves behind).
    service
        .store()
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .record_event("artifact.applied", &format!("artifact:{id}"), 6_000)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) == 0 {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "the worker never ran the review"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while service.review_record(&id)?.is_none() {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "the worker never recorded the review"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // INV-14: the same event row never re-runs (the id cursor advanced).
    tokio::time::sleep(Duration::from_millis(80)).await;
    anyhow::ensure!(
        calls.load(Ordering::Relaxed) == 1,
        "the worker ran the review exactly once, got {}",
        calls.load(Ordering::Relaxed)
    );
    let _ = shutdown_tx.send(true);
    Ok(())
}
