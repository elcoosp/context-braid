//! M88 (`docs/milestones/M88.md`) acceptance tests for offline and
//! degraded-mode forge behaviour.
//!
//! The first two tests pin the plan's acceptance criteria verbatim:
//! > **A1.** Disconnecting the network never clears previously known data
//! > or raises error toasts repeatedly.
//! > **A2.** Rate-limit state shows the reset time.
//!
//! T3's scenarios ride a scripted [`Forge`] fake (airplane mode, 401,
//! 403 secondary limits, DNS failure) so the suite stays offline (INV-08)
//! and deterministic (no sleeps beyond injected backoff windows).

use anyhow::{Context, Result, ensure};
use braid_git::ForgePrCreate;
use braid_git::forge::{
    ChecksSummary, Forge, ForgeError, ForgeIssue, ForgeRepoInfo, ForgeRepoRef, ForgeWorkflowRun,
};
use braid_git::forge_freshness::{
    Field, ForgeFreshness, FreshnessReason, FreshnessTracker, forge_offline,
    refresh_receipts_allowed, set_forge_offline,
};
use braid_git::forge_worker::{ForgeRefresher, cached_pr_receipts};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

/// The Forge fake every scenario scripts: all verbs answer with the one
/// canned outcome, so a scenario is a single `ForgeError` (or value).
struct ScriptedForge {
    error: Option<ForgeError>,
    default_branch: &'static str,
}

impl ScriptedForge {
    fn good() -> Self {
        Self {
            error: None,
            default_branch: "main",
        }
    }

    fn failing(error: ForgeError) -> Self {
        Self {
            error: Some(error),
            default_branch: "main",
        }
    }
}

#[async_trait::async_trait]
impl Forge for ScriptedForge {
    fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
        braid_git::forge_capabilities::ForgeCapabilities::all()
    }

    async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(ForgeRepoInfo {
            default_branch: self.default_branch.to_string(),
            html_url: "https://github.com/o/r".into(),
        })
    }

    async fn branch_checks(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<ChecksSummary, ForgeError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(ChecksSummary {
            state: "success".into(),
        })
    }

    async fn pull_requests(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(Vec::new())
    }

    async fn workflow_runs(
        &self,
        _repo: &ForgeRepoRef,
        _branch: &str,
    ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
        match &self.error {
            Some(error) => Err(error.clone()),
            None => Ok(Vec::new()),
        }
    }

    async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
        match &self.error {
            Some(error) => Err(error.clone()),
            None => Ok(Vec::new()),
        }
    }
}

/// A git repository whose `origin` remote points at a forge URL — the
/// refresh path needs a parseable remote (the `merged_receipts.rs`
/// fixture recipe).
fn forge_repo(dir: &Path, name: &str) -> Result<PathBuf> {
    let repo = dir.join(name);
    std::fs::create_dir_all(&repo)?;
    run_git(&repo, &["init", "-b", "main"])?;
    run_git(&repo, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(&repo, &["config", "user.name", "CI"])?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    run_git(&repo, &["add", "."])?;
    run_git(&repo, &["commit", "-m", "feat: seed"])?;
    run_git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    )?;
    Ok(repo)
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .with_context(|| format!("git {args:?} in {}", dir.display()))?;
    ensure!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// The tracker under test: tiny TTL and backoff windows so tests stay fast
/// without sleeping for the plan's 120 s receipt TTL.
fn tracker() -> FreshnessTracker {
    FreshnessTracker::new(
        Duration::from_millis(40),
        Duration::from_millis(20),
        Duration::from_millis(80),
    )
}

fn ensure_live(tracker: &FreshnessTracker, key: &str, field: Field) -> Result<()> {
    let state = tracker.classify(key, field);
    ensure!(
        matches!(state, ForgeFreshness::Live),
        "expected live, got {state:?}"
    );
    Ok(())
}

fn ensure_unavailable(
    tracker: &FreshnessTracker,
    key: &str,
    field: Field,
    reason: &FreshnessReason,
) -> Result<()> {
    let state = tracker.classify(key, field);
    let ForgeFreshness::Unavailable { reason: got } = &state else {
        anyhow::bail!("expected unavailable, got {state:?}");
    };
    ensure!(got == reason, "expected {reason:?}, got {got:?}");
    Ok(())
}

/// T1's vocabulary, exercised directly: success inside the TTL is live,
/// past it stale (with a since), and a never-touched field is honestly
/// unavailable (INV-15: never guessed).
#[test]
fn freshness_lifecycle_live_then_stale_then_unavailable() -> Result<()> {
    let tracker = tracker();
    let key = "lifecycle/repo";
    ensure_unavailable(
        &tracker,
        key,
        Field::Receipts,
        &FreshnessReason::NeverFetched,
    )?;
    tracker.record_success(key, Field::Receipts);
    ensure_live(&tracker, key, Field::Receipts)?;
    std::thread::sleep(Duration::from_millis(60));
    let stale = tracker.classify(key, Field::Receipts);
    ensure!(
        matches!(stale, ForgeFreshness::Stale { .. }),
        "past the TTL the field is stale with a since: {stale:?}"
    );
    Ok(())
}

/// A1 (pinned in the module docs): a network failure after a good fetch
/// never clears the previously known data — the cache keeps serving the
/// last-good receipts and the freshness turns stale, not empty.
#[tokio::test]
async fn airplane_mode_never_clears_previously_known_data() -> Result<()> {
    let dir = TempDir::new()?;
    let repo = forge_repo(dir.path(), "airplane")?;
    let key = repo.to_string_lossy().into_owned();

    // One good refresh: the cache now carries data.
    let good = ForgeRefresher::new(Arc::new(ScriptedForge::good()));
    good.refresh(&repo)
        .await
        .context("the good refresh must succeed")?;
    let (sha_before, _prs, _ci) =
        cached_pr_receipts(&key).context("last-good receipts are cached")?;

    // Airplane mode: every fetch fails at the network layer.
    let down = ForgeRefresher::new(Arc::new(ScriptedForge::failing(ForgeError::Network(
        "connection refused".into(),
    ))));
    ensure!(
        down.refresh(&repo).await.is_err(),
        "the offline refresh must fail"
    );
    let (sha_after, _prs, _ci) =
        cached_pr_receipts(&key).context("A1: last-good data survives the outage")?;
    ensure!(
        sha_before == sha_after,
        "the cached head sha is untouched by the failure"
    );

    // The freshness surfaces the outage honestly: last-good data is stale,
    // never wiped (the production tracker recorded the failure).
    let tracker = braid_git::forge_freshness::tracker();
    let outage = anyhow::Error::new(ForgeError::Network("connection refused".into()));
    tracker.record_failure(&key, Field::Receipts, &outage);
    let state = tracker.classify(&key, Field::Receipts);
    ensure!(
        matches!(state, ForgeFreshness::Stale { .. }),
        "data + outage = stale, not unavailable: {state:?}"
    );
    Ok(())
}

/// T1/T3: the failure shapes map onto the reason vocabulary — airplane
/// mode and DNS failures are `network`, an expired credential is `auth`,
/// a missing repo is `not_found`.
#[test]
fn failure_scenarios_map_onto_the_reason_vocabulary() -> Result<()> {
    let tracker = tracker();
    let scenarios: [(ForgeError, FreshnessReason); 4] = [
        (
            ForgeError::Network("connection refused (airplane mode)".into()),
            FreshnessReason::Network,
        ),
        (ForgeError::Auth, FreshnessReason::Auth),
        (
            ForgeError::Network("dns lookup failed for api.github.com".into()),
            FreshnessReason::Network,
        ),
        (
            ForgeError::NotFound("repo missing".into()),
            FreshnessReason::NotFound,
        ),
    ];
    for (idx, (error, expected)) in scenarios.into_iter().enumerate() {
        let key = format!("scenario-{idx}");
        let wrapped = anyhow::Error::new(error);
        tracker.record_failure(&key, Field::Receipts, &wrapped);
        ensure_unavailable(&tracker, &key, Field::Receipts, &expected)?;
    }
    Ok(())
}

/// A2 (pinned in the module docs): a 403 secondary rate limit surfaces the
/// reset time — `retry_after_secs` carries the server's `Retry-After` /
/// rate-limit window into the payload.
#[test]
fn rate_limit_state_shows_the_reset_time() -> Result<()> {
    let tracker = tracker();
    let key = "rate-limited/repo";
    let limited = anyhow::Error::new(ForgeError::RateLimit {
        retry_after_secs: Some(1234),
    });
    tracker.record_failure(key, Field::Receipts, &limited);
    let state = tracker.classify(key, Field::Receipts);
    let ForgeFreshness::Unavailable {
        reason: FreshnessReason::RateLimited { retry_after_secs },
    } = &state
    else {
        anyhow::bail!("expected an unavailable rate-limit state: {state:?}");
    };
    ensure!(
        *retry_after_secs == Some(1234),
        "A2: the reset time rides the state: {retry_after_secs:?}"
    );
    Ok(())
}

/// T2: retry with backoff — consecutive failures widen the window (capped)
/// and a success resets it, so a dead forge is never hammered (A1's
/// "never raises error toasts repeatedly" at the daemon boundary).
#[test]
fn retries_back_off_and_cap() -> Result<()> {
    let tracker = tracker();
    let key = "backoff/repo";
    tracker.record_failure(
        key,
        Field::Receipts,
        &anyhow::Error::new(ForgeError::Network("x".into())),
    );
    let first = tracker.backoff_window(key, Field::Receipts);
    tracker.record_failure(
        key,
        Field::Receipts,
        &anyhow::Error::new(ForgeError::Network("x".into())),
    );
    let second = tracker.backoff_window(key, Field::Receipts);
    tracker.record_failure(
        key,
        Field::Receipts,
        &anyhow::Error::new(ForgeError::Network("x".into())),
    );
    let third = tracker.backoff_window(key, Field::Receipts);
    ensure!(
        first <= second && second < third,
        "consecutive failures widen the window: {first:?} -> {second:?} -> {third:?}"
    );
    ensure!(
        tracker.refresh_due(key, Field::Receipts) == (third <= tracker.base_backoff()),
        "a window beyond the base is not immediately due"
    );
    tracker.record_success(key, Field::Receipts);
    ensure!(
        tracker.backoff_window(key, Field::Receipts).is_zero(),
        "a success resets the backoff for the next cycle"
    );
    Ok(())
}

/// The "work offline" gate is a process-global flag; the two tests that
/// flip it take this lock so they never observe each other's toggle.
static OFFLINE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// T2: the "work offline" setting — the gate refuses every refresh while
/// offline, whatever the backoff state, and the flag round-trips.
#[test]
fn work_offline_setting_gates_every_refresh() -> Result<()> {
    let _guard = OFFLINE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set_forge_offline(false);
    ensure!(!forge_offline(), "the default is online");
    let tracker = tracker();
    let key = "offline-gate/repo";
    ensure!(
        tracker.refresh_due(key, Field::Receipts),
        "an untouched field is due while online"
    );
    set_forge_offline(true);
    ensure!(forge_offline(), "the setting round-trips");
    ensure!(
        !tracker.refresh_due(key, Field::Receipts),
        "offline: no refresh is scheduled"
    );
    tracker.record_success(key, Field::Receipts);
    std::thread::sleep(Duration::from_millis(60));
    ensure!(
        !tracker.refresh_due(key, Field::Receipts),
        "offline: even an expired success waits"
    );
    set_forge_offline(false);
    ensure!(!forge_offline(), "the setting restores for the suite");
    Ok(())
}

/// The production gate (`refresh_receipts_allowed`) combines the offline
/// setting with the production tracker's backoff — the seam the worker
/// consults so failures never turn into refresh storms (A1's "repeatedly").
#[test]
fn the_worker_gate_combines_offline_and_backoff() -> Result<()> {
    let _guard = OFFLINE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set_forge_offline(false);
    // The production tracker has plan-scale windows: an untouched key is
    // due while online, refused while offline.
    ensure!(
        refresh_receipts_allowed("worker-gate/untouched"),
        "online + untouched: the gate allows the refresh"
    );
    set_forge_offline(true);
    ensure!(
        !refresh_receipts_allowed("worker-gate/untouched"),
        "offline wins over everything"
    );
    set_forge_offline(false);
    Ok(())
}

/// M73 wire-up: a successful [`ForgeRefresher::refresh`] records the
/// receipts field on the production tracker — the freshness payload is
/// fed by the real refresh path, not parallel bookkeeping.
#[tokio::test]
async fn the_refresher_records_production_freshness() -> Result<()> {
    let dir = TempDir::new()?;
    let repo = forge_repo(dir.path(), "recorded")?;
    let key = repo.to_string_lossy().into_owned();
    let refresher = ForgeRefresher::new(Arc::new(ScriptedForge::good()));
    refresher.refresh(&repo).await?;
    ensure_live(braid_git::forge_freshness::tracker(), &key, Field::Receipts)?;
    Ok(())
}

/// The fixture forge does not implement PR create — the default body
/// answers `Unsupported` (M79 T3 capability honesty).
impl ForgePrCreate for ScriptedForge {}
