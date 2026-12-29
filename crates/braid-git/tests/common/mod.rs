//! Shared test harness for the forge provider test-suites (M78): the same
//! deterministic HTTP/1.1 mock the M73 suite hand-rolls, extracted once so
//! the provider fixtures and the shared conformance battery speak one
//! transport vocabulary. The provider-neutral battery itself lives here
//! (mechanical M1 A3 split from `forge_conformance.rs`, the source-file
//! budget, `docs/milestones/M1.md` A3) and is exercised by the
//! fixture-backed suites in `forge_conformance.rs` /
//! `forge_conformance_providers.rs` plus the synthetic-provider smoke
//! self-check below.

#![forbid(unsafe_code)]

use braid_git::forge::{
    CiState, Forge, ForgeError, ForgeRepoRef, PrMergeState, PrReviewDecision, PrState,
};
use braid_git::forge_capabilities::ForgeCapability;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers) -> full response
/// bytes`.
pub type Responder = Arc<dyn Fn(&str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock: routes are matched by path prefix
/// and answered with the pre-built response bytes (M73 harness
/// conventions, shared).
pub struct MockForge {
    addr: String,
    hits: Arc<AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    /// Spawns the mock; `answer` receives the request path (and the raw
    /// headers block) and returns the full HTTP response bytes.
    pub async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer, hits).await;
                });
            }
        });
        Ok(Self { addr, hits, handle })
    }

    /// The API root the provider is pointed at.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// How many requests the mock answered (budget/304 evidence).
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    pub fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(
    stream: TcpStream,
    answer: Responder,
    hits: Arc<AtomicUsize>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    hits.fetch_add(1, Ordering::Relaxed);
    // The request line rides the header block so verb-level assertions can
    // read the method (M79 action-verb tests); the recorded fixtures
    // ignore it.
    let mut with_request_line = request_line;
    with_request_line.push_str("\r\n");
    with_request_line.push_str(&headers);
    let body = answer(&path, &with_request_line);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

/// A 200 JSON response with optional extra headers.
pub fn ok_response(body: &str, extra_headers: &[&str]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

/// A non-2xx JSON response with optional extra headers.
pub fn error_response(status: &str, extra_headers: &[&str]) -> Vec<u8> {
    let body = "{\"message\":\"nope\"}";
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

// ---------------------------------------------------------------------------
// The provider-neutral battery (A2: declared scenarios must pass;
// undeclared ones must degrade to a typed Unsupported, INV-15)
// ---------------------------------------------------------------------------

/// The provider-neutral facts both fixture sets encode. Branch vocabulary:
/// `main` carries finished runs, `racy` a queued one, `broken` a failing
/// one with two failed jobs, `empty` nothing at all; `auth-branch`,
/// `nf-branch` and `rl-branch` exist only as error responses.
pub struct Expectations {
    pub default_branch: &'static str,
    pub html_url: &'static str,
    /// The abbreviated head sha the fixture encodes (GitHub records it
    /// verbatim; the M79 providers render the dashboard's 7-char form).
    pub head_sha: &'static str,
    pub failing_checks: [&'static str; 2],
    pub receipt_number: u64,
    pub receipt_title: &'static str,
    pub receipt_url: &'static str,
    pub receipt_author: &'static str,
    pub receipt_base: &'static str,
    pub pr_number: u64,
    pub pr_title: &'static str,
    pub pr_reviewers: [&'static str; 1],
    /// Threads the provider exposes on the branch PR — `None` is the
    /// honest answer when the forge does not expose thread resolution
    /// (INV-15), so the battery compares against the fixture's answer.
    pub pr_threads: Option<u32>,
    /// The merge-state answer the fixture encodes (Bitbucket Cloud exposes
    /// no mergeability signal — honest `Unknown`).
    pub pr_merge_state: PrMergeState,
    /// The labels the forge carries on the PR (Bitbucket Cloud has none).
    pub pr_labels: &'static [&'static str],
    pub run_one_id: u64,
    pub issue_number: u64,
    pub issue_title: &'static str,
}

/// The recorded RFC 3339 merge timestamp both fixtures share
/// (`2026-12-01T00:00:00Z`), parsed by the shared M77 parser.
fn receipt_merged_at_ms() -> i64 {
    braid_git::forge_github::parse_rfc3339_utc_ms("2026-12-01T00:00:00Z").unwrap_or(i64::MIN)
}

/// The full scenario catalogue (M78 A1 battery; M79 gates it per
/// declared capability — see `declared_scenarios`).
const FULL_BATTERY: [&str; 12] = [
    "repo_info",
    "branch_checks",
    "branch_ci_pending",
    "branch_ci_failure_names",
    "pull_requests_receipts",
    "pull_request_for_branch",
    "pull_request_for_branch_absent",
    "workflow_runs",
    "issues",
    "error_auth",
    "error_not_found",
    "error_rate_limit",
];

/// The scenario names the provider's declared capabilities gate on (M79
/// A2: "the conformance suite for its declared capabilities").
fn declared_scenarios(
    caps: &braid_git::forge_capabilities::ForgeCapabilities,
) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if caps.supports(ForgeCapability::RepoInfo) {
        out.push("repo_info");
    }
    if caps.supports(ForgeCapability::BranchChecks) {
        out.push("branch_checks");
    }
    if caps.supports(ForgeCapability::BranchCi) {
        out.push("branch_ci_pending");
        out.push("branch_ci_failure_names");
    }
    if caps.supports(ForgeCapability::PrReceipts) {
        out.push("pull_requests_receipts");
    }
    if caps.supports(ForgeCapability::PrAwareness) {
        out.push("pull_request_for_branch");
        out.push("pull_request_for_branch_absent");
    }
    if caps.supports(ForgeCapability::RunMonitor) {
        out.push("workflow_runs");
    }
    if caps.supports(ForgeCapability::Issues) {
        out.push("issues");
    }
    // The error taxonomy is universal: every provider maps 401/404/429.
    out.push("error_auth");
    out.push("error_not_found");
    out.push("error_rate_limit");
    out
}

async fn conformance_battery(
    forge: &dyn Forge,
    exp: &Expectations,
) -> anyhow::Result<Vec<&'static str>> {
    let repo = ForgeRepoRef {
        host: "forge.test".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let caps = forge.capabilities();
    let mut passed: Vec<&'static str> = Vec::new();

    if caps.supports(ForgeCapability::RepoInfo) {
        let info = forge.repo_info(&repo).await?;
        if info.default_branch == exp.default_branch && info.html_url == exp.html_url {
            passed.push("repo_info");
        }
    } else {
        assert!(
            matches!(
                forge.repo_info(&repo).await,
                Err(ForgeError::Unsupported(_))
            ),
            "an undeclared repo_info must degrade to ForgeError::Unsupported (INV-15)"
        );
    }

    if caps.supports(ForgeCapability::BranchChecks) {
        let summary = forge.branch_checks(&repo, exp.default_branch).await?;
        if summary.state == "success" {
            passed.push("branch_checks");
        }
    } else {
        assert!(
            matches!(
                forge.branch_checks(&repo, exp.default_branch).await,
                Err(ForgeError::Unsupported(_))
            ),
            "an undeclared branch_checks must degrade to ForgeError::Unsupported (INV-15)"
        );
    }

    if caps.supports(ForgeCapability::BranchCi) {
        let racy = forge.branch_ci(&repo, "racy").await?;
        if racy.state == CiState::Pending && racy.failing_checks.is_empty() {
            passed.push("branch_ci_pending");
        }

        let broken = forge.branch_ci(&repo, "broken").await?;
        let failing_names: Vec<String> = broken
            .failing_checks
            .iter()
            .map(|check| check.name.clone())
            .collect();
        let expected_names: Vec<String> = exp
            .failing_checks
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        if broken.state == CiState::Failure
            && failing_names == expected_names
            && broken.head_sha == exp.head_sha
        {
            passed.push("branch_ci_failure_names");
        }
    }

    if caps.supports(ForgeCapability::PrReceipts) {
        let receipts = forge.pull_requests(&repo, exp.default_branch).await?;
        let merged_ms = receipt_merged_at_ms();
        if receipts.len() == 1
            && receipts[0].number == exp.receipt_number
            && receipts[0].title == exp.receipt_title
            && receipts[0].url == exp.receipt_url
            && receipts[0].author == exp.receipt_author
            && receipts[0].base_branch == exp.receipt_base
            && receipts[0].merged_at_ms == merged_ms
            && merged_ms > 1_700_000_000_000
        {
            passed.push("pull_requests_receipts");
        }
    }

    if caps.supports(ForgeCapability::PrAwareness) {
        let pr = forge.pull_request_for_branch(&repo, "feature/x").await?;
        let pr_matches = pr.is_some_and(|pr| {
            pr.number == exp.pr_number
                && pr.title == exp.pr_title
                && pr.state == PrState::Draft
                && pr.review_decision == Some(PrReviewDecision::Approved)
                && pr.unresolved_comment_threads == exp.pr_threads
                && pr.merge_state == exp.pr_merge_state
                && pr.labels
                    == exp
                        .pr_labels
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect::<Vec<_>>()
                && pr.requested_reviewers == exp.pr_reviewers.to_vec()
                && pr.head_branch == "feature/x"
        });
        if pr_matches {
            passed.push("pull_request_for_branch");
        }

        if forge
            .pull_request_for_branch(&repo, "empty")
            .await?
            .is_none()
        {
            passed.push("pull_request_for_branch_absent");
        }
    }

    if caps.supports(ForgeCapability::RunMonitor) {
        let runs = forge.workflow_runs(&repo, exp.default_branch).await?;
        if runs.len() == 2
            && runs[0].id == exp.run_one_id
            && runs[0].status == "completed"
            && runs[0].conclusion == "success"
            && runs[1].status == "in_progress"
            && runs[1].conclusion.is_empty()
        {
            passed.push("workflow_runs");
        }
    }

    if caps.supports(ForgeCapability::Issues) {
        let issues = forge.issues(&repo).await?;
        if issues.len() == 1
            && issues[0].number == exp.issue_number
            && issues[0].title == exp.issue_title
        {
            passed.push("issues");
        }
    } else {
        assert!(
            matches!(forge.issues(&repo).await, Err(ForgeError::Unsupported(_))),
            "an undeclared issues must degrade to ForgeError::Unsupported (INV-15)"
        );
    }

    if matches!(
        forge.branch_checks(&repo, "auth-branch").await,
        Err(ForgeError::Auth)
    ) {
        passed.push("error_auth");
    }
    if matches!(
        forge.branch_checks(&repo, "nf-branch").await,
        Err(ForgeError::NotFound(_))
    ) {
        passed.push("error_not_found");
    }
    if matches!(
        forge.branch_checks(&repo, "rl-branch").await,
        Err(ForgeError::RateLimit {
            retry_after_secs: Some(17),
        })
    ) {
        passed.push("error_rate_limit");
    }

    Ok(passed)
}

/// **M79 A2** — the provider passes every scenario its declared
/// capabilities gate on, and the mock was actually reached.
pub async fn assert_provider_conformance(
    forge: &dyn Forge,
    exp: &Expectations,
    label: &str,
) -> anyhow::Result<()> {
    let passed = conformance_battery(forge, exp).await?;
    // The scenario names stay part of the catalogue (no drift).
    assert!(
        passed
            .iter()
            .all(|scenario| FULL_BATTERY.contains(scenario)),
        "{label}: a passed scenario left the FULL_BATTERY catalogue"
    );
    let missing: Vec<&str> = declared_scenarios(&forge.capabilities())
        .into_iter()
        .filter(|scenario| !passed.contains(scenario))
        .collect();
    assert!(
        missing.is_empty(),
        "{label} declared scenarios failed: {missing:?} (passed {passed:?})"
    );
    Ok(())
}

/// The in-repo synthetic [`Forge`](braid_git::forge::Forge) provider the
/// battery self-check below runs against — its own module to keep this
/// file inside the source-file budget (M1 A3).
mod synthetic;

/// Every test binary embeds this module as its own target, and the
/// per-target dead-code pass flags helpers some binaries do not touch. A
/// smoke check keeps the shared harness honestly wired in all of them —
/// no lint suppression needed.
#[cfg(test)]
mod shared_harness_self_check {
    use super::*;

    /// `error_response` renders a non-2xx HTTP frame with the extra
    /// headers verbatim.
    #[test]
    fn error_response_renders_status_and_headers() {
        let bytes = error_response("404 Not Found", &["ETag: \"x\""]);
        let text = String::from_utf8(bytes).unwrap_or_default();
        assert!(
            text.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "got: {text}"
        );
        assert!(text.contains("ETag: \"x\""), "got: {text}");
    }

    /// The hit counter is wired into the mock plumbing (fresh mock: zero
    /// hits, and the accessor reads it back).
    #[tokio::test]
    async fn fresh_mock_reports_zero_hits() -> anyhow::Result<()> {
        let forge = MockForge::spawn(Arc::new(|_path, _headers| ok_response("{}", &[]))).await?;
        assert_eq!(forge.hits(), 0);
        forge.shutdown();
        Ok(())
    }

    /// The battery self-check (the harness convention above): the shared
    /// conformance battery runs against the in-repo synthetic provider
    /// (`super::synthetic` — every declared capability answered in-memory,
    /// no HTTP) in every test binary that embeds this module — the battery
    /// stays exercised here even where only the transport helpers are used.
    #[tokio::test]
    async fn the_battery_passes_for_the_in_repo_synthetic_provider() -> anyhow::Result<()> {
        let forge = synthetic::SyntheticForge;
        let exp = Expectations {
            default_branch: "main",
            html_url: "https://synthetic.test/o/r",
            head_sha: "abc123",
            failing_checks: ["lint", "tests"],
            receipt_number: 7,
            receipt_title: "feat: trunk rollup",
            receipt_url: "https://synthetic.test/o/r/pull/7",
            receipt_author: "alice",
            receipt_base: "main",
            pr_number: 8,
            pr_title: "Draft: fix thing",
            pr_reviewers: ["bob"],
            pr_threads: Some(1),
            pr_merge_state: PrMergeState::Mergeable,
            pr_labels: &["bug", "ci"],
            run_one_id: 9001,
            issue_number: 3,
            issue_title: "crash on empty",
        };
        assert_provider_conformance(&forge, &exp, "Synthetic").await?;
        Ok(())
    }
}
