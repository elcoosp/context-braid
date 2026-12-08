//! M81 (`docs/milestones/M81.md`) — the workflow-run monitor and CI
//! notifications.
//!
//! Roadmap contracts pinned here (quoted for plan-fidelity):
//! - **T1** — "Poll runs adaptively (fast while pending), fetch failing
//!   job names and log excerpt URLs; never download logs without user
//!   action."
//! - **A1** — "A failing run produces exactly one notification with the
//!   failing job names."
//! - **A2** — "Re-run action works with proper token scopes and handles
//!   403 gracefully."
//! - **T3** — "Integrate with rules (M178) as events `ci.failed`" (the
//!   event vocabulary and payload seam; the rules engine itself is a later
//!   milestone).
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1 (`tests/common/mod.rs`).

mod common;

use braid_git::forge::{Forge, ForgeError, ForgeRepoRef, ForgeRunActions, ForgeWorkflowRun};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_gitlab::GitlabForge;
use braid_git::forge_runs::ForgeRunJob;
use braid_git::forge_runs::{WorkflowMonitor, next_poll_delay};
use braid_git::forge_worker::ForgeRefresher;
use braid_git::vault::ResolvedCredential;
use common::{MockForge, error_response, ok_response};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// The monitor fixture: one run the daemon watches across its lifecycle.
fn run(id: u64, status: &str, conclusion: &str) -> ForgeWorkflowRun {
    ForgeWorkflowRun {
        id,
        name: "CI".to_string(),
        status: status.to_string(),
        conclusion: conclusion.to_string(),
        html_url: format!("https://forge/o/r/actions/runs/{id}"),
    }
}

fn job(name: &str, failed: bool) -> ForgeRunJob {
    ForgeRunJob {
        name: name.to_string(),
        html_url: format!("https://forge/o/r/jobs/{name}"),
        failed,
    }
}

/// **M81 A1** (the plan-pinning test): "A failing run produces exactly one
/// notification with the failing job names." The monitor derives exactly
/// one `ci.failed` transition per run id — a re-ingest of the same
/// snapshot yields nothing (INV-14 exactly-once) — and the failure event
/// carries the failing job names from the T1 jobs fetch.
#[test]
fn m81_a1_failing_run_derives_exactly_one_event_with_job_names() {
    let mut monitor = WorkflowMonitor::new();
    let active = vec![run(9001, "in_progress", "")];
    let finished = vec![run(9001, "completed", "failure")];
    let mut jobs: HashMap<u64, Vec<ForgeRunJob>> = HashMap::new();
    jobs.insert(
        9001,
        vec![job("lint", true), job("tests", true), job("build", false)],
    );

    // First sight: the run is active — the baseline, no events (the daemon
    // must never storm the user at start-up).
    let baseline = monitor.ingest("repo-a", "feature/x", &active, &HashMap::new());
    assert!(baseline.is_empty(), "first sight is the baseline");

    // The run finishes failing: exactly one event, with the failing jobs.
    let events = monitor.ingest("repo-a", "feature/x", &finished, &jobs);
    assert_eq!(events.len(), 1, "exactly one notification per failing run");
    let event = &events[0];
    assert_eq!(event.id, "ci:9001:failure");
    assert_eq!(event.run.conclusion, "failure");
    let failing: Vec<&str> = event
        .failing_jobs
        .iter()
        .filter(|job| job.failed)
        .map(|job| job.name.as_str())
        .collect();
    assert_eq!(
        failing,
        vec!["lint", "tests"],
        "the failing job names ride the event"
    );

    // The same snapshot re-ingested derives nothing — the terminal state
    // never re-notifies (INV-14).
    let repeat = monitor.ingest("repo-a", "feature/x", &finished, &jobs);
    assert!(repeat.is_empty(), "a terminal run never re-notifies");
}

/// **M81 T1**: "Poll runs adaptively (fast while pending)" — an active run
/// shortens the interval, a quiet branch falls back to the slow cadence.
#[test]
fn m81_t1_poll_delay_is_adaptive() {
    let pending = vec![run(1, "in_progress", ""), run(2, "queued", "")];
    assert_eq!(next_poll_delay(&pending), Duration::from_secs(10));
    let quiet = vec![run(1, "completed", "success")];
    assert_eq!(next_poll_delay(&quiet), Duration::from_secs(60));
    assert_eq!(next_poll_delay(&[]), Duration::from_secs(60));
}

/// **M81 T2**: the notification vocabulary covers CI success too — a
/// success transition derives one `ci.succeeded` event with no failing
/// jobs.
#[test]
fn m81_t2_success_transition_uses_the_succeeded_vocabulary() {
    let mut monitor = WorkflowMonitor::new();
    let _ = monitor.ingest("repo-b", "main", &[run(7, "queued", "")], &HashMap::new());
    let events = monitor.ingest(
        "repo-b",
        "main",
        &[run(7, "completed", "success")],
        &HashMap::new(),
    );
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id, "ci:7:success");
    assert_eq!(events[0].failing_jobs.len(), 0);
}

/// **M81 T3**: the payload seam speaks the rules vocabulary — kind
/// `ci.failed` / `ci.succeeded`, the stable event id, the run deep link
/// ("Open run") and the failure summary ("Copy failure summary").
#[test]
fn m81_t3_payloads_carry_the_ci_failed_vocabulary() {
    let mut monitor = WorkflowMonitor::new();
    let _ = monitor.ingest(
        "repo-c",
        "feature/x",
        &[run(9, "in_progress", "")],
        &HashMap::new(),
    );
    let mut jobs: HashMap<u64, Vec<ForgeRunJob>> = HashMap::new();
    jobs.insert(9, vec![job("lint", true), job("tests", true)]);
    let events = monitor.ingest(
        "repo-c",
        "feature/x",
        &[run(9, "completed", "failure")],
        &jobs,
    );
    let payload = braid_git::forge_runs::ci_run_payload(&events[0], "feature/x");
    assert_eq!(payload.kind, "ci.failed");
    assert_eq!(payload.id, "ci:9:failure");
    assert_eq!(payload.branch, "feature/x");
    assert_eq!(payload.url, "https://forge/o/r/actions/runs/9");
    assert_eq!(payload.summary, "lint, tests");
    assert_eq!(
        payload
            .failing_jobs
            .iter()
            .map(|job| job.url.as_str())
            .collect::<Vec<_>>(),
        vec![
            "https://forge/o/r/jobs/lint",
            "https://forge/o/r/jobs/tests"
        ],
        "log excerpt URLs are deep links — bodies are never fetched (T1)"
    );

    // The success vocabulary mirrors it for the M81 T2 notification kind.
    let _ = monitor.ingest(
        "repo-c",
        "feature/x",
        &[run(11, "queued", "")],
        &HashMap::new(),
    );
    let events = monitor.ingest(
        "repo-c",
        "feature/x",
        &[run(11, "completed", "success")],
        &HashMap::new(),
    );
    let payload = braid_git::forge_runs::ci_run_payload(&events[0], "feature/x");
    assert_eq!(payload.kind, "ci.succeeded");
    assert_eq!(payload.summary, "", "a green run has no failure summary");
}

/// **M81 A2** (the plan-pinning test): "Re-run action works with proper
/// token scopes and handles 403 gracefully" — GitHub's re-run-failed-jobs
/// verb answers the typed `Auth` error on 403 (the `workflow` scope is
/// missing) and succeeds on 2xx.
#[tokio::test]
async fn m81_a2_github_rerun_handles_403_gracefully() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/actions/runs/42/rerun-failed-jobs") {
            // The scoped provider is pointed at the mock's `/403` prefix —
            // a 403 there means the token lacks the `workflow` scope.
            if path.starts_with("/403/") {
                return error_response("403 Forbidden", &[]);
            }
            return ok_response("{}", &[]);
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let forge = GithubForge::new(&mock.base());
    let repo = ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    forge
        .rerun_failed_jobs(&repo, 42)
        .await
        .map_err(|err| anyhow::anyhow!("the re-run must succeed against the mock: {err}"))?;
    // A 403 (missing `workflow` scope) surfaces as the typed auth error —
    // the cockpit renders one actionable re-auth signal, not a retry loop.
    let scoped = GithubForge::new(&format!("{}/403", mock.base()));
    assert!(
        matches!(
            scoped.rerun_failed_jobs(&repo, 42).await,
            Err(ForgeError::Auth)
        ),
        "403 on re-run must map to ForgeError::Auth"
    );
    mock.shutdown();
    Ok(())
}

/// **M81 A2** on GitLab: the pipeline retry verb answers the same typed
/// taxonomy (403 → `Auth`, 2xx → `Ok`).
#[tokio::test]
async fn m81_a2_gitlab_retry_handles_403_gracefully() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/projects/o%2Fr/pipelines/42/retry") {
            return error_response("403 Forbidden", &[]);
        }
        if path.starts_with("/projects/o%2Fr/pipelines/43/retry") {
            return ok_response("{}", &[]);
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let credential = ResolvedCredential {
        token: "glpat-test".to_string(),
        source: braid_git::vault::CredentialSource::EnvVar("GITLAB_TOKEN"),
    };
    let forge = GitlabForge::with_token(&mock.base(), &ForgeConfig::default(), Some(credential));
    let repo = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    assert!(
        matches!(
            forge.rerun_failed_jobs(&repo, 42).await,
            Err(ForgeError::Auth)
        ),
        "403 on pipeline retry must map to ForgeError::Auth"
    );
    forge
        .rerun_failed_jobs(&repo, 43)
        .await
        .map_err(|err| anyhow::anyhow!("the retry must succeed against the mock: {err}"))?;
    mock.shutdown();
    Ok(())
}

/// **M81 T1** through the real providers: the jobs fetch maps failing job
/// names and log-excerpt URLs for both the GitHub jobs endpoint and the
/// GitLab pipeline-jobs endpoint — never downloading log bodies.
#[tokio::test]
async fn m81_t1_jobs_fetch_maps_failing_jobs_for_both_providers() -> anyhow::Result<()> {
    let github = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/repos/o/r/actions/runs/9001/jobs") {
            return ok_response(
                r#"{"jobs":[
                    {"id":1,"name":"lint","status":"completed","conclusion":"failure","html_url":"https://gh/jobs/1"},
                    {"id":2,"name":"build","status":"completed","conclusion":"success","html_url":"https://gh/jobs/2"},
                    {"id":3,"name":"deploy","status":"in_progress","conclusion":null,"html_url":"https://gh/jobs/3"}]}"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let forge = GithubForge::new(&github.base());
    let repo = ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let jobs = forge
        .workflow_run_jobs(&repo, 9001)
        .await
        .map_err(|err| anyhow::anyhow!("github jobs fetch failed: {err}"))?;
    assert_eq!(jobs.len(), 3);
    assert!(jobs[0].failed && jobs[0].name == "lint" && jobs[0].html_url == "https://gh/jobs/1");
    assert!(!jobs[1].failed);
    assert!(!jobs[2].failed, "an in-progress job is not a failure");
    github.shutdown();

    let gitlab = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/projects/o%2Fr/pipelines/9001/jobs") {
            return ok_response(
                r#"[{"id":1,"name":"lint","status":"failed","stage":"test","web_url":"https://gl/jobs/1"},
                    {"id":2,"name":"build","status":"success","stage":"build","web_url":"https://gl/jobs/2"}]"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let credential = ResolvedCredential {
        token: "glpat-test".to_string(),
        source: braid_git::vault::CredentialSource::EnvVar("GITLAB_TOKEN"),
    };
    let forge = GitlabForge::with_token(&gitlab.base(), &ForgeConfig::default(), Some(credential));
    let jobs = forge
        .workflow_run_jobs(&repo, 9001)
        .await
        .map_err(|err| anyhow::anyhow!("gitlab jobs fetch failed: {err}"))?;
    assert_eq!(jobs.len(), 2);
    assert!(jobs[0].failed && jobs[0].html_url == "https://gl/jobs/1");
    assert!(!jobs[1].failed);
    gitlab.shutdown();
    Ok(())
}

/// The refresh-cycle integration (the M76 pattern): a watched repository's
/// workflow runs ride the forge worker; the events land in the
/// last-good cache and surface through `cached_ci_run_events`.
#[tokio::test]
async fn refresh_cycle_derivs_run_events_into_the_cache() -> anyhow::Result<()> {
    let repo = tempfile::tempdir()?;
    let path = repo.path().join("watched");
    std::fs::create_dir_all(&path)?;
    std::fs::write(path.join("seed.txt"), "seed\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@contextbraid.dev"][..],
        &["config", "user.name", "test"][..],
        &["remote", "add", "origin", "https://github.com/o/r.git"][..],
    ] {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&path)
            .output()?;
    }

    // The mock serves an active run first, then the finished failure —
    // the two ingest rounds the monitor needs (routed by endpoint).
    let runs_round = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let runs_round_clone = Arc::clone(&runs_round);
    let mock = MockForge::spawn(Arc::new(move |path, _headers| {
        if path.contains("/jobs") {
            return ok_response(
                r#"{"jobs":[{"id":1,"name":"lint","status":"completed","conclusion":"failure","html_url":"https://gh/jobs/1"}]}"#,
                &[],
            );
        }
        if path.contains("/actions/runs") {
            let n = runs_round_clone.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n == 0 {
                return ok_response(
                    r#"{"workflow_runs":[{"id":5001,"name":"CI","status":"in_progress","conclusion":"","html_url":"https://gh/runs/5001"}]}"#,
                    &[],
                );
            }
            return ok_response(
                r#"{"workflow_runs":[{"id":5001,"name":"CI","status":"completed","conclusion":"failure","html_url":"https://gh/runs/5001"}]}"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;

    // The refresher with a provider pointed at the mock (dependency
    // injection, the M76 test convention).
    let forge: Arc<dyn Forge> = Arc::new(GithubForge::new(&mock.base()));
    let refresher = ForgeRefresher::new(Arc::clone(&forge));
    let repo_ref = ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    refresher
        .refresh_runs_with(&path, &repo_ref, "main", &forge)
        .await
        .map_err(|err| anyhow::anyhow!("first refresh failed: {err}"))?;
    let first = braid_git::forge_worker::cached_ci_run_events(&path.to_string_lossy());
    assert!(first.is_empty(), "first sight is the baseline");

    refresher
        .refresh_runs_with(&path, &repo_ref, "main", &forge)
        .await
        .map_err(|err| anyhow::anyhow!("second refresh failed: {err}"))?;
    let events = braid_git::forge_worker::cached_ci_run_events(&path.to_string_lossy());
    assert_eq!(events.len(), 1, "the failure transition derives one event");
    let payload = braid_git::forge_runs::ci_run_payload(&events[0], "main");
    assert_eq!(payload.kind, "ci.failed");
    assert_eq!(payload.summary, "lint");
    mock.shutdown();
    Ok(())
}
