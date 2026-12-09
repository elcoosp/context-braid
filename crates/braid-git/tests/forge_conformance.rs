//! The shared forge conformance suite (M78 A1, `docs/milestones/M78.md`;
//! capability-gated by M79, `docs/milestones/M79.md`).
//!
//! Plan contracts pinned here (quoted for plan-fidelity):
//! - **M78 A1** — "The shared forge conformance suite passes for GitHub
//!   and GitLab against recorded fixtures."
//! - **M79 A2** — "Each provider passes the conformance suite for its
//!   declared capabilities." Every scenario below runs against *recorded
//!   fixture payloads* (the JSON shapes the REST APIs answer) and asserts
//!   the *same provider-neutral outcomes* for every provider, gated on the
//!   capability set the provider declares: a declared scenario must pass,
//!   an undeclared one must degrade gracefully to
//!   [`ForgeError::Unsupported`] (INV-15: never a silent guess).
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1 (M73 conventions, shared in
//! `tests/common/mod.rs`). The provider-neutral battery itself moved there
//! (mechanical M1 A3 split, `docs/milestones/M1.md` A3); this binary keeps
//! the GitHub and GitLab fixture suites, the M79 providers live in
//! `tests/forge_conformance_providers.rs`.

mod common;

use braid_git::forge::PrMergeState;
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_gitlab::GitlabForge;
use common::{Expectations, MockForge, assert_provider_conformance, error_response, ok_response};
use std::sync::Arc;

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

#[tokio::test]
async fn github_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| github_routes(path))).await?;
    let forge = GithubForge::with_config(&mock.base(), &ForgeConfig::default());
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://github.com/o/r",
        head_sha: "abc123",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://github.com/o/r/pull/7",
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
    assert_provider_conformance(&forge, &exp, "GitHub").await?;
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
        head_sha: "abc123",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://gitlab.com/o/r/-/merge_requests/7",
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
    assert_provider_conformance(&forge, &exp, "GitLab").await?;
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}
