//! The M142 T3 daemon-side review triggers (`docs/milestones/M142.md`):
//! "Trigger options: manual, on apply, on artifact received (if opted
//! in)." The manual and on-apply triggers live in the CLI
//! (`cli_artifacts.rs`); this module is the daemon's opt-in worker over
//! the M177 event bus — the daemon learns about applies and ingestions
//! through `artifact.applied` / `artifact.received` events and runs the
//! review loop for artifacts that already carry an apply mapping.
//!
//! ## Policy (INV-09)
//!
//! Both triggers are **off by default**: an artifact arriving never
//! spawns subprocesses until the user opts in (`[review].auto_trigger`,
//! the M14 config section). The decision is a pure function so the
//! matrix (opt-in × kind × mapping) is testable without a live bus.
//!
//! ## Honest states (INV-15)
//!
//! An opted-in trigger with no apply mapping **defers** with a visible
//! reason — the artifact has no worktree yet, so there is nothing to
//! check; the worker never guesses a repo to run in (INV-11: untrusted
//! content is data, and an un-applied artifact is exactly that). A
//! disabled trigger **skips** with its reason. Only
//! applied-and-mapped artifacts **run**.
//!
//! ## INV-01
//!
//! The review loop is blocking subprocess work: the worker moves it to
//! `spawn_blocking` and never holds the bus or the store lock across it.

use anyhow::{Context, Result};
use braid_git::review::ReviewReport;
use braid_model::event_catalogue::{Event, EventKind};
use braid_store::artifacts::ArtifactService;
use braid_store::{StoredArtifactApply, StoredArtifactReview};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

/// The log cap the trigger worker re-checks before recording (INV-13;
/// the same bound the service seam enforces).
const WORKER_LOG_MAX_BYTES: usize = 64 * 1024;

/// The poll window per tick (INV-13: bounded — at most this many rows
/// are inspected per tick, oldest first).
pub const RECENT_WINDOW: usize = 256;

/// The default poll cadence (the apply lands in a separate process, so
/// the durable event log is the seam; 3 s keeps the status fresh within
/// the A1 budget while idling near-free at 4.1's bar).
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// The store event kinds the poller maps onto the trigger matrix (the
/// service records `artifact.ingested`; the catalogue's wire name for
/// the same underlying change is `artifact.received`).
const APPLIED_KINDS: [&str; 1] = ["artifact.applied"];
const RECEIVED_KINDS: [&str; 2] = ["artifact.ingested", "artifact.received"];

/// Maps a raw store event kind onto the trigger matrix's typed kind;
/// `None` when the kind is not a review trigger.
fn trigger_kind(kind: &str) -> Option<EventKind> {
    if APPLIED_KINDS.contains(&kind) {
        return Some(EventKind::ArtifactApplied);
    }
    if RECEIVED_KINDS.contains(&kind) {
        return Some(EventKind::ArtifactReceived);
    }
    None
}

/// Extracts the artifact id from a store event subject: the catalogue
/// grammar (`artifact:<id>`) or the service's applied/ingested form
/// (`<id> <detail>`).
fn subject_artifact_id(subject: &str) -> Option<String> {
    if let Some(rest) = subject.strip_prefix("artifact:") {
        return Some(rest.to_string());
    }
    let id = subject.split_whitespace().next()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Which artifact events may start a review (T3). Both default to
/// `false` — the opt-in is the policy (INV-09).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReviewTriggerPolicy {
    /// Review an artifact when its `artifact.applied` event lands (the
    /// daemon-side twin of the CLI's `apply --review`).
    pub on_apply: bool,
    /// Review an artifact when `artifact.received` lands *and* it
    /// already carries an apply mapping (a re-delivery refreshing the
    /// status; a fresh artifact defers — nothing to check yet).
    pub on_artifact_received: bool,
}

/// One trigger's outcome (INV-15: the caller can always say why).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewTriggerDecision {
    /// The review loop ran (or was attempted) for this artifact.
    Run {
        /// The artifact the loop ran for.
        artifact_id: String,
    },
    /// The trigger matched but the artifact has no worktree yet — the
    /// review will run when an apply event lands.
    Deferred {
        /// The visible reason.
        reason: String,
    },
    /// The policy or the event shape excludes this event.
    Skip {
        /// The visible reason.
        reason: String,
    },
}

/// Decides whether one event starts a review (the pure trigger matrix:
/// policy × kind × subject × mapping).
#[must_use]
pub fn decide(
    policy: &ReviewTriggerPolicy,
    kind: EventKind,
    subject: &braid_model::event_catalogue::EventSubject,
    has_apply_mapping: bool,
) -> ReviewTriggerDecision {
    let is_artifact_subject = subject.as_str().starts_with("artifact:");
    if !is_artifact_subject {
        return ReviewTriggerDecision::Skip {
            reason: "the event subject is not an artifact".to_string(),
        };
    }
    let artifact_id = subject.as_str()["artifact:".len()..].to_string();
    match kind {
        EventKind::ArtifactApplied => {
            if !policy.on_apply {
                return ReviewTriggerDecision::Skip {
                    reason: "[review] auto_trigger is off".to_string(),
                };
            }
            if has_apply_mapping {
                ReviewTriggerDecision::Run { artifact_id }
            } else {
                ReviewTriggerDecision::Deferred {
                    reason: "the artifact has no apply mapping — nothing to review yet".to_string(),
                }
            }
        }
        EventKind::ArtifactReceived => {
            if !policy.on_artifact_received {
                return ReviewTriggerDecision::Skip {
                    reason: "[review] auto_trigger is off".to_string(),
                };
            }
            if has_apply_mapping {
                ReviewTriggerDecision::Run { artifact_id }
            } else {
                ReviewTriggerDecision::Deferred {
                    reason: "the artifact has no apply mapping — nothing to review yet".to_string(),
                }
            }
        }
        _ => ReviewTriggerDecision::Skip {
            reason: "the event kind is not a review trigger".to_string(),
        },
    }
}

/// The injected loop invocation: `(artifact_id, apply mapping) → report`.
/// The production closure runs [`braid_git::review`] against the
/// mapping's worktree; tests inject a recording closure.
pub type ReviewRunner =
    Arc<dyn Fn(&str, &StoredArtifactApply) -> Result<ReviewReport> + Send + Sync + 'static>;

/// Handles one bus event end-to-end: decide → (optionally) look up the
/// mapping → run the loop off the async runtime (INV-01) → record the
/// result through the store seam.
///
/// # Errors
///
/// [`anyhow::Error`] for storage failures and a failed loop run.
pub async fn handle_bus_event(
    service: Arc<ArtifactService>,
    policy: ReviewTriggerPolicy,
    runner: ReviewRunner,
    event: Event,
) -> Result<ReviewTriggerDecision> {
    let artifact_probe = match event.kind {
        EventKind::ArtifactApplied | EventKind::ArtifactReceived => {
            Some(subject_id(&event.subject))
        }
        _ => None,
    };
    let Some(artifact_probe) = artifact_probe else {
        return Ok(ReviewTriggerDecision::Skip {
            reason: "the event kind is not a review trigger".to_string(),
        });
    };
    // The mapping lookup touches the store: off the async runtime (INV-01).
    let service_for_lookup = Arc::clone(&service);
    let probe = artifact_probe.clone();
    let mapping = tokio::task::spawn_blocking(move || service_for_lookup.apply_record(&probe))
        .await
        .map_err(|err| anyhow::anyhow!("apply-mapping lookup task panicked: {err}"))??;
    let decision = decide(&policy, event.kind, &event.subject, mapping.is_some());
    match decision {
        ReviewTriggerDecision::Run { artifact_id } => {
            let Some(mapping) = mapping else {
                return Ok(ReviewTriggerDecision::Deferred {
                    reason: "the mapping vanished before the review ran".to_string(),
                });
            };
            let report = {
                let runner = Arc::clone(&runner);
                let id = artifact_id.clone();
                tokio::task::spawn_blocking(move || runner(&id, &mapping))
                    .await
                    .map_err(|err| anyhow::anyhow!("review runner task panicked: {err}"))??
            };
            record_report(service, &artifact_id, &report).await?;
            Ok(ReviewTriggerDecision::Run { artifact_id })
        }
        decided => Ok(decided),
    }
}

/// Converts one report into the store record and marks the artifact
/// reviewed (T2: the status lands on the artifact).
async fn record_report(
    service: Arc<ArtifactService>,
    artifact_id: &str,
    report: &ReviewReport,
) -> Result<()> {
    let summary = match report.status {
        braid_git::review::ReviewStatus::NoCommands => "no review commands detected".to_string(),
        _ => format!(
            "{} of {} step(s) passed",
            report
                .steps
                .iter()
                .filter(|step| matches!(step.status, braid_git::review::StepStatus::Passed))
                .count(),
            report.steps.len()
        ),
    };

    let mut log = report.steps.iter().fold(String::new(), |mut acc, step| {
        acc.push_str("$ ");
        acc.push_str(&step.program);
        acc.push('\n');
        acc.push_str(&step.log);
        acc.push('\n');
        acc
    });
    if log.len() > WORKER_LOG_MAX_BYTES {
        let mut cut = log.len() - WORKER_LOG_MAX_BYTES;
        while !log.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(pos) = log[cut..].find('\n') {
            cut += pos + 1;
        }
        log = format!("(log truncated)\n{}", &log[cut..]);
    }
    let record = StoredArtifactReview {
        artifact_id: artifact_id.to_string(),
        status: report.status.as_str().to_string(),
        summary,
        first_failure: report.first_failure.clone(),
        log,
        duration_ms: report.duration_ms,
        reviewed_ms: braid_store::artifacts::now_ms(),
    };
    tokio::task::spawn_blocking(move || service.mark_reviewed(&record))
        .await
        .map_err(|err| anyhow::anyhow!("review record task panicked: {err}"))??;
    Ok(())
}

/// Extracts the opaque id from a `"artifact:<id>"` subject.
fn subject_id(subject: &braid_model::event_catalogue::EventSubject) -> String {
    let text = subject.as_str();
    match text.strip_prefix("artifact:") {
        Some(id) => id.to_string(),
        None => text,
    }
}

/// The production runner (INV-11: the worktree's own check commands are
/// user-repo content; the artifact's bytes are data): detect the plan
/// from the mapped worktree and run it under the default scrubbed-env
/// options.
///
/// # Errors
///
/// [`anyhow::Error`] for detection/config failures and the loop's
/// cancel/missing-worktree errors.
pub fn production_review_runner(
    artifact_id: &str,
    mapping: &StoredArtifactApply,
) -> Result<ReviewReport> {
    let worktree = std::path::PathBuf::from(&mapping.worktree);
    let plan = braid_git::review::detect_commands(&worktree).with_context(|| {
        format!(
            "detecting review commands for artifact {artifact_id} in {}",
            worktree.display()
        )
    })?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let options = braid_git::review::ReviewOptions::new(&cancel);
    braid_git::review::run_review(&worktree, &plan.steps, &options, &mut |_| {})
        .with_context(|| format!("reviewing artifact {artifact_id}"))
}

/// The production service handle over the daemon's default store/CAS
/// roots (the same convention as the Drop Inbox sink: a second SQLite
/// handle on the private run dir, opened off the async runtime, INV-01).
///
/// # Errors
///
/// [`anyhow::Error`] when the store or the service fails to open.
pub async fn default_trigger_service() -> Result<Arc<ArtifactService>> {
    tokio::task::spawn_blocking(|| -> Result<Arc<ArtifactService>> {
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())?;
        let service = ArtifactService::new(
            &ArtifactService::default_root(),
            Arc::new(std::sync::Mutex::new(Box::new(db))),
            None,
            Arc::new(braid_store::artifacts::DesktopOpener),
        )?;
        Ok(Arc::new(service))
    })
    .await
    .map_err(anyhow::Error::msg)?
}

/// Spawns the opt-in worker (INV-01: the loop owns its task; INV-09:
/// the caller only spawns it when the config opts in). Polls the
/// durable event log — applies land from separate processes (the CLI),
/// so the log is the seam, not a broadcast ring — and runs the review
/// for each newly observed trigger event exactly once (the id cursor,
/// INV-14). Exits on shutdown.
pub fn spawn_review_trigger_worker(
    service: Arc<ArtifactService>,
    policy: ReviewTriggerPolicy,
    runner: ReviewRunner,
    poll_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        // Start at the newest existing row: only events observed after
        // the worker starts trigger reviews (no backlog replay storm).
        let mut last_seen = {
            let service = Arc::clone(&service);
            tokio::task::spawn_blocking(move || {
                service
                    .store()
                    .lock()
                    .map_err(|_| anyhow::anyhow!("store lock poisoned"))
                    .and_then(|store| store.recent_events(RECENT_WINDOW))
                    .map(|events| events.iter().map(|event| event.id).max().unwrap_or(0))
            })
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .unwrap_or(i64::MAX)
        };
        if last_seen == i64::MAX {
            tracing::warn!("review trigger worker cannot read the event log; staying idle");
            return;
        }
        loop {
            tokio::select! {
                () = crate::actors::supervisor::shutdown_signal(&mut shutdown) => {
                    tracing::debug!("review trigger worker draining on shutdown");
                    break;
                }
                () = tokio::time::sleep(poll_interval) => {}
            }
            let service_for_poll = Arc::clone(&service);
            let Ok(events) = tokio::task::spawn_blocking(move || {
                service_for_poll
                    .store()
                    .lock()
                    .map_err(|_| anyhow::anyhow!("store lock poisoned"))
                    .and_then(|store| store.recent_events(RECENT_WINDOW))
            })
            .await
            else {
                continue;
            };
            let Ok(events) = events else {
                continue;
            };

            for row in events.iter().filter(|event| event.id > last_seen) {
                let Some(kind) = trigger_kind(&row.kind) else {
                    continue;
                };
                let Some(artifact_id) = subject_artifact_id(&row.subject) else {
                    continue;
                };
                let event = Event::new(
                    kind,
                    braid_model::event_catalogue::EventSubject::artifact(&artifact_id),
                    row.at_ms,
                );
                match handle_bus_event(Arc::clone(&service), policy, Arc::clone(&runner), event)
                    .await
                {
                    Ok(ReviewTriggerDecision::Run { artifact_id }) => {
                        tracing::info!(artifact = %artifact_id, "auto-review recorded (M142 T3)");
                    }
                    Ok(ReviewTriggerDecision::Deferred { reason }) => {
                        tracing::debug!(reason = %reason, "auto-review deferred");
                    }
                    Ok(ReviewTriggerDecision::Skip { .. }) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "auto-review failed; the artifact keeps its previous status");
                    }
                }
            }
            if let Some(max) = events.iter().map(|event| event.id).max() {
                last_seen = last_seen.max(max);
            }
        }
    });
}
