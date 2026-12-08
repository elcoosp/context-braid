//! The shared forge conformance suite (M78 A1, `docs/milestones/M78.md`).
//!
//! Plan contract pinned here (quoted for plan-fidelity): **A1** — "The
//! shared forge conformance suite passes for GitHub and GitLab against
//! recorded fixtures." Every scenario below runs against *recorded
//! fixture payloads* (the JSON shapes the two REST APIs answer) and
//! asserts the *same provider-neutral outcomes* for both providers, so a
//! third provider plugs in by supplying fixtures only.
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1 (M73 conventions, shared in
//! `tests/common/mod.rs`).

mod common;

use braid_git::forge::{
    CiState, Forge, ForgeError, ForgeRepoRef, PrMergeState, PrReviewDecision, PrState,
};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_gitlab::GitlabForge;
use common::{MockForge, error_response, ok_response};
use std::sync::Arc;

/// The provider-neutral facts both fixture sets encode. Branch vocabulary:
/// `main` carries finished runs, `racy` a queued one, `broken` a failing
/// one with two failed jobs, `empty` nothing at all; `auth-branch`,
/// `nf-branch` and `rl-branch` exist only as error responses.
struct Expectations {
    default_branch: &'static str,
    html_url: &'static str,
    failing_checks: [&'static str; 2],
    receipt_number: u64,
    receipt_title: &'static str,
    receipt_url: &'static str,
    receipt_author: &'static str,
    receipt_base: &'static str,
    pr_number: u64,
    pr_title: &'static str,
    pr_reviewers: [&'static str; 1],
    run_one_id: u64,
    issue_number: u64,
    issue_title: &'static str,
}

/// The recorded RFC 3339 merge timestamp both fixtures share
/// (`2026-12-01T00:00:00Z`), parsed by the shared M77 parser.
fn receipt_merged_at_ms() -> i64 {
    match braid_git::forge_github::parse_rfc3339_utc_ms("2026-12-01T00:00:00Z") {
        Some(ms) => ms,
        None => i64::MIN,
    }
}

// ---------------------------------------------------------------------------
// GitHub fixtures (recorded REST v3 / GraphQL shapes)
// ---------------------------------------------------------------------------

fn github_routes(path: &str) -> Vec<u8> {
    if path.starts_with("/repos/o/r/commits/auth-branch/") {
        return error_response("401 Unauthorized", &[]);
    }
    if path.starts_with("/repos/o/r/commits/nf-branch/") {
        return error_response("404 Not Found", &[]);
    }
    if path.starts_with("/repos/o/r/commits/rl-branch/") {
        return error_response("429 Too Many Requests", &["Retry-After: 17"]);
    }
    if path.starts_with("/repos/o/r/commits/main/check-runs") {
        return ok_response(
            r#"{"head_sha":"abc123","check_runs":[
                {"name":"lint","status":"completed","conclusion":"success","html_url":"https://gh/lint"},
                {"name":"tests","status":"completed","conclusion":"success","html_url":"https://gh/tests"},
                {"name":"deploy","status":"in_progress","conclusion":null,"html_url":"https://gh/deploy"}]}"#,
            &[],
        );
    }
    if path.starts_with("/repos/o/r/commits/racy/check-runs") {
        return ok_response(
            r#"{"head_sha":"abc123","check_runs":[
                {"name":"lint","status":"in_progress","conclusion":null,"html_url":"https://gh/lint"}]}"#,
            &[],
        );
    }
    if path.starts_with("/repos/o/r/commits/broken/check-runs") {
        return ok_response(
            r#"{"head_sha":"abc123","check_runs":[
                {"name":"lint","status":"completed","conclusion":"failure","html_url":"https://gh/lint"},
                {"name":"tests","status":"completed","conclusion":"failure","html_url":"https://gh/tests"},
                {"name":"build","status":"completed","conclusion":"success","html_url":"https://gh/build"}]}"#,
            &[],
        );
    }
    if path.starts_with("/repos/o/r/commits/main/status") {
        return ok_response(r#"{"state":"success","sha":"abc123"}"#, &[]);
    }
    if path.starts_with("/repos/o/r/commits/racy/status") {
        return ok_response(r#"{"state":"pending","sha":"abc123"}"#, &[]);
    }
    if path.starts_with("/repos/o/r/commits/broken/status") {
        return ok_response(r#"{"state":"failure","sha":"abc123"}"#, &[]);
    }
    if path.starts_with("/repos/o/r/commits/empty/status") {
        return ok_response(r#"{"state":"","sha":"abc123"}"#, &[]);
    }
    if path.starts_with("/repos/o/r/actions/runs") {
        return ok_response(
            r#"{"workflow_runs":[
                {"id":9001,"name":"CI","status":"completed","conclusion":"success","html_url":"https://gh/run/9001"},
                {"id":9004,"name":"CI","status":"in_progress","conclusion":"","html_url":"https://gh/run/9004"}]}"#,
            &[],
        );
    }
    if path.contains("/pulls?state=closed") {
        return ok_response(
            r#"[{"number":7,"title":"feat: trunk rollup","html_url":"https://github.com/o/r/pull/7","merged_at":"2026-12-01T00:00:00Z","user":{"login":"alice"},"base":{"ref":"main"}}]"#,
            &[],
        );
    }
    if path.contains("/pulls/8/reviews") {
        return ok_response(r#"[{"user":{"login":"carol"},"state":"APPROVED"}]"#, &[]);
    }
    if path.contains("head=o:empty") {
        return ok_response("[]", &[]);
    }
    if path.contains("head=o:") {
        return ok_response(
            r#"[{"number":8,"title":"Draft: fix thing","html_url":"https://github.com/o/r/pull/8","state":"open","draft":true,"mergeable_state":"clean","labels":[{"name":"bug"},{"name":"ci"}],"requested_reviewers":[{"login":"bob"}],"head":{"ref":"feature/x"}}]"#,
            &[],
        );
    }
    if path == "/graphql" {
        return ok_response(
            r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"isResolved":false},{"isResolved":true}]}}}}}"#,
            &[],
        );
    }
    if path.contains("/issues?") {
        return ok_response(
            r#"[{"number":3,"title":"crash on empty","html_url":"https://github.com/o/r/issues/3"},{"number":4,"title":"PR shim","html_url":"https://github.com/o/r/pull/4","pull_request":{"url":"x"}}]"#,
            &[],
        );
    }
    if path == "/repos/o/r" {
        return ok_response(
            r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#,
            &[],
        );
    }
    error_response("404 Not Found", &[])
}

// ---------------------------------------------------------------------------
// GitLab fixtures (recorded REST v4 shapes)
// ---------------------------------------------------------------------------

fn gitlab_routes(path: &str) -> Vec<u8> {
    let project = "/projects/o%2Fr";
    if path.starts_with(&format!("{project}/repository/commits/auth-branch/")) {
        return error_response("401 Unauthorized", &[]);
    }
    if path.starts_with(&format!("{project}/repository/commits/nf-branch/")) {
        return error_response("404 Not Found", &[]);
    }
    if path.starts_with(&format!("{project}/repository/commits/rl-branch/")) {
        return error_response("429 Too Many Requests", &["Retry-After: 17"]);
    }
    if path.starts_with(&format!("{project}/pipelines/9002/jobs")) {
        return ok_response(
            r#"[{"id":1,"name":"lint","status":"failed","stage":"test","web_url":"https://gl/job/1"},
                {"id":2,"name":"tests","status":"failed","stage":"test","web_url":"https://gl/job/2"},
                {"id":3,"name":"build","status":"success","stage":"build","web_url":"https://gl/job/3"}]"#,
            &[],
        );
    }
    if path.contains("ref=main") {
        return ok_response(
            r#"[{"id":9001,"iid":11,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9001"},
                {"id":9004,"iid":12,"project_id":42,"status":"running","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9004"}]"#,
            &[],
        );
    }
    if path.contains("ref=racy") {
        return ok_response(
            r#"[{"id":9003,"iid":13,"project_id":42,"status":"running","ref":"racy","sha":"abc123","web_url":"https://gl/pipeline/9003"}]"#,
            &[],
        );
    }
    if path.contains("ref=broken") {
        return ok_response(
            r#"[{"id":9002,"iid":14,"project_id":42,"status":"failed","ref":"broken","sha":"abc123","web_url":"https://gl/pipeline/9002"}]"#,
            &[],
        );
    }
    if path.contains("ref=empty") || path.contains("source_branch=empty") {
        return ok_response("[]", &[]);
    }
    if path.contains("source_branch=feature/x") {
        return ok_response(
            r#"[{"iid":8,"title":"Draft: fix thing","web_url":"https://gitlab.com/o/r/-/merge_requests/8","state":"opened","draft":true,"detailed_merge_status":"mergeable","labels":["bug","ci"],"reviewer":[{"username":"bob"}],"author":{"username":"alice"},"target_branch":"main","source_branch":"feature/x"}]"#,
            &[],
        );
    }
    if path.contains("/merge_requests/8/approvals") {
        return ok_response(
            r#"{"approved":true,"approved_by":[{"user":{"username":"carol"}}]}"#,
            &[],
        );
    }
    if path.contains("/merge_requests/8/discussions") {
        return ok_response(
            r#"[{"id":"d1","notes":[{"resolvable":true,"resolved":false}]},
                {"id":"d2","notes":[{"resolvable":true,"resolved":true}]},
                {"id":"d3","notes":[{"resolvable":false,"resolved":false}]}]"#,
            &[],
        );
    }
    if path.contains("state=merged") {
        return ok_response(
            r#"[{"iid":7,"title":"feat: trunk rollup","web_url":"https://gitlab.com/o/r/-/merge_requests/7","state":"merged","merged_at":"2026-12-01T00:00:00Z","author":{"username":"alice"},"target_branch":"main","source_branch":"feature/x"}]"#,
            &[],
        );
    }
    if path.contains("/issues?") {
        return ok_response(
            r#"[{"iid":3,"title":"crash on empty","web_url":"https://gitlab.com/o/r/-/issues/3"}]"#,
            &[],
        );
    }
    if path.starts_with(&format!("{project}/repository/commits/")) {
        return ok_response(r#"{"status":"success"}"#, &[]);
    }
    if path == project || path.starts_with(&format!("{project}?")) {
        return ok_response(
            r#"{"id":42,"default_branch":"main","web_url":"https://gitlab.com/o/r"}"#,
            &[],
        );
    }
    error_response("404 Not Found", &[])
}

// ---------------------------------------------------------------------------
// The provider-neutral battery (A1: the same outcomes for both providers)
// ---------------------------------------------------------------------------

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

async fn conformance_battery(
    forge: &dyn Forge,
    exp: &Expectations,
) -> anyhow::Result<Vec<&'static str>> {
    let repo = ForgeRepoRef {
        host: "forge.test".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let mut passed: Vec<&'static str> = Vec::new();

    let info = forge.repo_info(&repo).await?;
    if info.default_branch == exp.default_branch && info.html_url == exp.html_url {
        passed.push("repo_info");
    }

    let summary = forge.branch_checks(&repo, exp.default_branch).await?;
    if summary.state == "success" {
        passed.push("branch_checks");
    }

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
        && broken.head_sha == "abc123"
    {
        passed.push("branch_ci_failure_names");
    }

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

    let pr = forge.pull_request_for_branch(&repo, "feature/x").await?;
    let pr_matches = pr.is_some_and(|pr| {
        pr.number == exp.pr_number
            && pr.title == exp.pr_title
            && pr.state == PrState::Draft
            && pr.review_decision == Some(PrReviewDecision::Approved)
            && pr.unresolved_comment_threads == Some(1)
            && pr.merge_state == PrMergeState::Mergeable
            && pr.labels == vec!["bug".to_string(), "ci".to_string()]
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

    let issues = forge.issues(&repo).await?;
    if issues.len() == 1
        && issues[0].number == exp.issue_number
        && issues[0].title == exp.issue_title
    {
        passed.push("issues");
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

#[tokio::test]
async fn github_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| github_routes(path))).await?;
    let forge = GithubForge::with_config(&mock.base(), &ForgeConfig::default());
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://github.com/o/r",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://github.com/o/r/pull/7",
        receipt_author: "alice",
        receipt_base: "main",
        pr_number: 8,
        pr_title: "Draft: fix thing",
        pr_reviewers: ["bob"],
        run_one_id: 9001,
        issue_number: 3,
        issue_title: "crash on empty",
    };
    let passed = conformance_battery(&forge, &exp).await?;
    let missing: Vec<&str> = FULL_BATTERY
        .iter()
        .copied()
        .filter(|scenario| !passed.contains(scenario))
        .collect();
    assert!(
        missing.is_empty(),
        "GitHub conformance scenarios failed: {missing:?} (passed {passed:?})"
    );
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}

#[tokio::test]
async fn gitlab_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| gitlab_routes(path))).await?;
    let forge = GitlabForge::with_config(&mock.base(), &ForgeConfig::default());
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://gitlab.com/o/r",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://gitlab.com/o/r/-/merge_requests/7",
        receipt_author: "alice",
        receipt_base: "main",
        pr_number: 8,
        pr_title: "Draft: fix thing",
        pr_reviewers: ["bob"],
        run_one_id: 9001,
        issue_number: 3,
        issue_title: "crash on empty",
    };
    let passed = conformance_battery(&forge, &exp).await?;
    let missing: Vec<&str> = FULL_BATTERY
        .iter()
        .copied()
        .filter(|scenario| !passed.contains(scenario))
        .collect();
    assert!(
        missing.is_empty(),
        "GitLab conformance scenarios failed: {missing:?} (passed {passed:?})"
    );
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}
