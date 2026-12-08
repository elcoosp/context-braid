//! The workflow-run monitor (M81, `docs/milestones/M81.md`): adaptive
//! polling (T1), the run-transition derivation over the M81 event seam,
//! and the refresh-cycle integration that mirrors the M76 PR cache — the
//! per-repository run snapshot with its derived events, last-good on
//! failed refreshes, bounded (INV-13). The pure converters
//! ([`ci_run_payload`], [`next_poll_delay`], [`ci_run_events`])
//! are the hot paths the `workflow_monitor_criterion` bench pins.

use crate::forge::{Forge, ForgeRepoRef, ForgeWorkflowRun};
use braid_model::{CiRunJobPayload, CiRunPayload};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// One job of a workflow run (M81 T1, `docs/milestones/M81.md`): `html_url`
/// is the log-excerpt deep link — job log bodies are never fetched without
/// user action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRunJob {
    pub name: String,
    pub html_url: String,
    pub failed: bool,
}

/// One workflow-run transition (M81 T1/T3): the run moved from active to a
/// terminal conclusion between two snapshots. The `id` is stable per
/// `(run, conclusion)` so the daemon's seen-set suppresses repeats —
/// INV-14 exactly-once (A1: "A failing run produces exactly one
/// notification with the failing job names").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiRunEvent {
    /// `ci:{run}:{conclusion}`.
    pub id: String,
    /// The run that finished (the deep link rides `html_url` — the T2
    /// "Open run" action).
    pub run: ForgeWorkflowRun,
    /// The failing jobs with their log-excerpt URLs (empty on success and
    /// when the forge answers no jobs — honest absence, INV-15).
    pub failing_jobs: Vec<ForgeRunJob>,
}

impl CiRunEvent {
    /// The rules-event vocabulary (M81 T3): `ci.failed` for any terminal
    /// conclusion that is not `success` (failed/cancelled/timed-out).
    #[must_use]
    pub fn kind(&self) -> &'static str {
        if self.run.conclusion == "success" {
            "ci.succeeded"
        } else {
            "ci.failed"
        }
    }
}

/// Derives the run transitions between the previous observation and the
/// fresh snapshot (M81 T1, the [`crate::forge::pr_events`] derivation
/// rules):
/// - A run absent from `previous` (first sight) is the baseline — no
///   events, so daemon start-ups never storm the user.
/// - A run that was active and is now `completed` fires exactly one event
///   (the state is terminal; re-deriving with the same snapshot yields
///   nothing — INV-14).
/// - The failing jobs come from the caller's jobs fetch (T1); a run with
///   no jobs answer keeps the event with an empty job list.
///
/// The same snapshot pair always derives the same event ids (pure).
#[must_use]
pub fn ci_run_events<S: std::hash::BuildHasher>(
    previous: &[ForgeWorkflowRun],
    current: &[ForgeWorkflowRun],
    jobs: &HashMap<u64, Vec<ForgeRunJob>, S>,
) -> Vec<CiRunEvent> {
    let mut events: Vec<CiRunEvent> = Vec::new();
    for run in current {
        if run.status != "completed" {
            continue;
        }
        let was_active = previous
            .iter()
            .any(|seen| seen.id == run.id && seen.status != "completed");
        if !was_active {
            continue;
        }
        let failing_jobs = jobs.get(&run.id).map_or_else(Vec::new, |run_jobs| {
            run_jobs.iter().filter(|job| job.failed).cloned().collect()
        });
        events.push(CiRunEvent {
            id: format!("ci:{}:{}", run.id, run.conclusion),
            run: run.clone(),
            failing_jobs,
        });
    }
    events
}

/// T1: "Poll runs adaptively (fast while pending)" — a run in flight is
/// re-polled every 10 s.
#[must_use]
pub fn next_poll_delay(runs: &[ForgeWorkflowRun]) -> Duration {
    let any_active = runs
        .iter()
        .any(|run| run.status != "completed" && !run.status.is_empty());
    if any_active {
        Duration::from_secs(10)
    } else {
        Duration::from_secs(60)
    }
}

/// INV-13: the run cache holds a bounded number of repositories.
const RUNS_CACHE_CAP: usize = 256;

/// One cached run answer: the last observed snapshot plus the events the
/// latest refresh derived (empty on a steady state — the daemon's
/// notification seam deduplicates per event id, INV-14).
#[derive(Debug, Clone, Default)]
struct RunsEntry {
    runs: Vec<ForgeWorkflowRun>,
    events: Vec<CiRunEvent>,
}

/// The bounded per-repository run cache (INV-13).
#[derive(Debug, Default)]
pub struct RunsCache {
    entries: Mutex<HashMap<String, RunsEntry>>,
}

impl RunsCache {
    /// An empty cache (tests start isolated; production shares the global).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, repo_key: &str) -> Option<RunsEntry> {
        self.entries.lock().ok()?.get(repo_key).cloned()
    }

    /// Stores one refresh (H-031: last-good replacement only — a failed
    /// refresh never wipes the previous entry).
    fn store(&self, repo_key: &str, runs: Vec<ForgeWorkflowRun>, events: Vec<CiRunEvent>) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= RUNS_CACHE_CAP && !entries.contains_key(repo_key) {
                entries.clear(); // INV-13: bounded cache, full reset is safe
            }
            entries.insert(repo_key.to_string(), RunsEntry { runs, events });
        }
    }
}

/// The production run cache (shared by the refresh cycle and the
/// dashboard's non-blocking reads).
fn runs_cache() -> &'static RunsCache {
    static CACHE: OnceLock<RunsCache> = OnceLock::new();
    CACHE.get_or_init(RunsCache::new)
}

/// The stateful monitor over the pure derivation: it keeps the previous
/// snapshot per repository key and answers the transitions each ingest
/// derives. Tests construct isolated monitors; the worker shares
/// [`runs_cache`].
#[derive(Debug, Default)]
pub struct WorkflowMonitor {
    seen: HashMap<String, Vec<ForgeWorkflowRun>>,
}

impl WorkflowMonitor {
    /// An isolated monitor.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One ingest (T1): compares the fresh run snapshot against the
    /// previous one, derives the transitions (the failing jobs come from
    /// the caller's jobs fetch — bodies never downloaded), and stores the
    /// snapshot. The derivation is the M81 event seam ([`ci_run_events`]).
    /// `branch` rides the caller's payload conversion; the monitor keys
    /// its bounded seen-set by repository (INV-13).
    pub fn ingest<S: std::hash::BuildHasher>(
        &mut self,
        repo_key: &str,
        _branch: &str,
        runs: &[ForgeWorkflowRun],
        jobs: &HashMap<u64, Vec<ForgeRunJob>, S>,
    ) -> Vec<CiRunEvent> {
        let previous = self.seen.get(repo_key).cloned().unwrap_or_default();
        let events = ci_run_events(&previous, runs, jobs);
        if self.seen.len() >= RUNS_CACHE_CAP && !self.seen.contains_key(repo_key) {
            self.seen.clear(); // INV-13: bounded set, full reset is safe
        }
        self.seen.insert(repo_key.to_string(), runs.to_vec());
        events
    }
}

/// Converts a derived event into the rules/notification payload (M81 T2/T3):
/// the kind vocabulary (`ci.failed` / `ci.succeeded`), the stable event id,
/// the run deep link ("Open run") and the failure summary ("Copy failure
/// summary" — the failing job names joined; a green run answers empty).
#[must_use]
pub fn ci_run_payload(event: &CiRunEvent, branch: &str) -> CiRunPayload {
    let failing_jobs: Vec<CiRunJobPayload> = event
        .failing_jobs
        .iter()
        .map(|job| CiRunJobPayload {
            name: job.name.clone(),
            url: job.html_url.clone(),
        })
        .collect();
    let summary = if event.kind() == "ci.failed" {
        event
            .failing_jobs
            .iter()
            .map(|job| job.name.as_str())
            .collect::<Vec<&str>>()
            .join(", ")
    } else {
        String::new()
    };
    CiRunPayload {
        id: event.id.clone(),
        kind: event.kind().to_string(),
        branch: branch.to_string(),
        url: event.run.html_url.clone(),
        summary,
        failing_jobs,
    }
}

/// The cached run snapshot for `repo_key` — the monitor's adaptive-cadence
/// input ([`next_poll_delay`]).
#[must_use]
pub fn cached_workflow_runs(repo_key: &str) -> Vec<ForgeWorkflowRun> {
    runs_cache()
        .get(repo_key)
        .map_or_else(Vec::new, |entry| entry.runs)
}

/// The events the latest refresh derived for `repo_key` (empty on a steady
/// state or before the first fetch) — the daemon's notification seam
/// deduplicates them per stable id (INV-14).
#[must_use]
pub fn cached_ci_run_events(repo_key: &str) -> Vec<CiRunEvent> {
    runs_cache()
        .get(repo_key)
        .map_or_else(Vec::new, |entry| entry.events)
}

impl crate::forge_worker::ForgeRefresher {
    /// Refreshes the branch's workflow runs (M81 T1): resolve the branch
    /// like the CI path (checked-out with upstream, default-branch
    /// fallback, detached → honest skip), fetch through the provider, and
    /// derive the transitions against the previous snapshot. A failed
    /// fetch keeps the last-good entry (H-031).
    ///
    /// # Errors
    ///
    /// Returns the transport/repository error when the forge refuses or
    /// the repository carries no forge remote.
    pub async fn refresh_runs(&self, repo_path: &Path) -> anyhow::Result<()> {
        let result = self.refresh_runs_inner(repo_path).await;
        let key = repo_path.to_string_lossy().into_owned();
        match &result {
            Ok(()) => crate::forge_freshness::record_success(
                crate::forge_freshness::Field::RunEvents,
                &key,
            ),
            Err(err) => crate::forge_freshness::record_failure(
                crate::forge_freshness::Field::RunEvents,
                &key,
                err,
            ),
        }
        result
    }

    /// The refresh body ([`ForgeRunRefresher::refresh_runs`] wraps it with
    /// the M88 freshness recording).
    async fn refresh_runs_inner(&self, repo_path: &Path) -> anyhow::Result<()> {
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        let Some(repo_ref) = crate::forge::parse_remote(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        let source = crate::forge_worker::resolve_branch_source(repo_path)?;
        let branch = match source {
            // A detached HEAD has no branch to watch (INV-15).
            crate::forge_worker::BranchSource::Detached => return Ok(()),
            crate::forge_worker::BranchSource::CheckedOut(branch) => branch,
            crate::forge_worker::BranchSource::DefaultBranch => self
                .forge
                .default_branch(&repo_ref)
                .await
                .map_err(anyhow::Error::new)?,
        };
        self.refresh_runs_with(repo_path, &repo_ref, &branch, &self.forge)
            .await
            .map(|_| ())
    }

    /// The dependency-injected variant of [`ForgeRefresher::refresh_runs`]
    /// (the M76 test convention): callers that already resolved the
    /// [`ForgeRepoRef`] and hold a specific [`Forge`] refresh the same
    /// production cache explicitly and receive the events the refresh
    /// derived — exactly one per `(run, conclusion)` (INV-14, A1).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses.
    pub async fn refresh_runs_with(
        &self,
        repo_path: &Path,
        repo_ref: &ForgeRepoRef,
        branch: &str,
        forge: &Arc<dyn Forge>,
    ) -> anyhow::Result<Vec<CiRunEvent>> {
        let repo_key = repo_path.to_string_lossy().into_owned();
        let runs = forge
            .workflow_runs(repo_ref, branch)
            .await
            .map_err(anyhow::Error::new)?;
        let previous = runs_cache()
            .get(&repo_key)
            .map_or_else(Vec::new, |e| e.runs);
        let mut derived = ci_run_events(&previous, &runs, &HashMap::new());
        // T1: the failing job names ride the events — one jobs fetch per
        // derived event, bounded by the page size (INV-13).
        for event in &mut derived {
            if let Ok(jobs) = forge.workflow_run_jobs(repo_ref, event.run.id).await {
                event.failing_jobs = jobs.into_iter().filter(|job| job.failed).collect();
            }
        }
        runs_cache().store(&repo_key, runs, derived.clone());
        Ok(derived)
    }
}
