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
//! `tests/common/mod.rs`).

mod common;

use braid_git::forge::{
    CiState, Forge, ForgeError, ForgeRepoRef, PrMergeState, PrReviewDecision, PrState,
};
use braid_git::forge_azure::AzureDevOpsForge;
use braid_git::forge_bitbucket::BitbucketForge;
use braid_git::forge_capabilities::ForgeCapability;
use braid_git::forge_gitea::GiteaForge;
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
    /// The abbreviated head sha the fixture encodes (GitHub records it
    /// verbatim; the M79 providers render the dashboard's 7-char form).
    head_sha: &'static str,
    failing_checks: [&'static str; 2],
    receipt_number: u64,
    receipt_title: &'static str,
    receipt_url: &'static str,
    receipt_author: &'static str,
    receipt_base: &'static str,
    pr_number: u64,
    pr_title: &'static str,
    pr_reviewers: [&'static str; 1],
    /// Threads the provider exposes on the branch PR — `None` is the
    /// honest answer when the forge does not expose thread resolution
    /// (INV-15), so the battery compares against the fixture's answer.
    pr_threads: Option<u32>,
    /// The merge-state answer the fixture encodes (Bitbucket Cloud exposes
    /// no mergeability signal — honest `Unknown`).
    pr_merge_state: PrMergeState,
    /// The labels the forge carries on the PR (Bitbucket Cloud has none).
    pr_labels: &'static [&'static str],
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
// Bitbucket Cloud fixtures (recorded REST 2.0 shapes, M79)
// ---------------------------------------------------------------------------

/// The Bitbucket commit-status page the dashboard's rollup reads; the
/// `broken` and `racy` variants swap the states.
fn bitbucket_statuses(state_lint: &str, state_tests: &str, state_build: &str) -> String {
    format!(
        r#"{{"values":[
            {{"type":"build","key":"lint","name":"lint","state":"{state_lint}","url":"https://bb/ci/lint","links":{{"commit":{{"href":"https://bb/commit/x"}}}}}},
            {{"type":"build","key":"tests","name":"tests","state":"{state_tests}","url":"https://bb/ci/tests","links":{{"commit":{{"href":"https://bb/commit/x"}}}}}},
            {{"type":"build","key":"build","name":"build","state":"{state_build}","url":"https://bb/ci/build","links":{{"commit":{{"href":"https://bb/commit/x"}}}}}}]}}"#
    )
}

fn bitbucket_routes(path: &str) -> Vec<u8> {
    let base = "/repositories/o/r";
    if path.starts_with(&format!("{base}/refs/branches/auth-branch")) {
        return error_response("401 Unauthorized", &[]);
    }
    if path.starts_with(&format!("{base}/refs/branches/nf-branch")) {
        return error_response("404 Not Found", &[]);
    }
    if path.starts_with(&format!("{base}/refs/branches/rl-branch")) {
        return error_response("429 Too Many Requests", &["Retry-After: 17"]);
    }
    if path.contains("ref_name=main") {
        return ok_response(
            r#"{"values":[
                {"build_number":101,"state":{"name":"COMPLETED","result":{"name":"SUCCESSFUL"}},"target":{"ref_name":"main"},"links":{"html":{"href":"https://bitbucket.org/o/r/pipelines/results/101"}}},
                {"build_number":104,"state":{"name":"IN_PROGRESS"},"target":{"ref_name":"main"},"links":{"html":{"href":"https://bitbucket.org/o/r/pipelines/results/104"}}}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/commit/abc123def4567890/statuses")) {
        return ok_response(
            &bitbucket_statuses("SUCCESSFUL", "SUCCESSFUL", "SUCCESSFUL"),
            &[],
        );
    }
    if path.starts_with(&format!("{base}/commit/abc123def4577890/statuses")) {
        return ok_response(
            &bitbucket_statuses("INPROGRESS", "SUCCESSFUL", "SUCCESSFUL"),
            &[],
        );
    }
    if path.starts_with(&format!("{base}/commit/abc123def4587890/statuses")) {
        return ok_response(&bitbucket_statuses("FAILED", "FAILED", "SUCCESSFUL"), &[]);
    }
    if path.starts_with(&format!("{base}/commit/abc123def4597890/statuses")) {
        return ok_response(r#"{"values":[]}"#, &[]);
    }
    if path.starts_with(&format!("{base}/refs/branches/main")) {
        return ok_response(
            r#"{"name":"main","target":{"hash":"abc123def4567890"}} "#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/refs/branches/racy")) {
        return ok_response(
            r#"{"name":"racy","target":{"hash":"abc123def4577890"}}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/refs/branches/broken")) {
        return ok_response(
            r#"{"name":"broken","target":{"hash":"abc123def4587890"}}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/refs/branches/empty")) {
        return ok_response(
            r#"{"name":"empty","target":{"hash":"abc123def4597890"}}"#,
            &[],
        );
    }
    if path.contains("state=MERGED") {
        return ok_response(
            r#"{"values":[{"id":7,"title":"feat: trunk rollup","state":"MERGED","merged_at":"2026-12-01T00:00:00+00:00","author":{"display_name":"alice"},"destination":{"branch":{"name":"main"}},"source":{"branch":{"name":"feature/x"}},"links":{"html":{"href":"https://bitbucket.org/o/r/pull-requests/7"}}}]}"#,
            &[],
        );
    }
    if path.contains("source.branch.name=empty") {
        return ok_response(r#"{"values":[]}"#, &[]);
    }
    if path.contains("source.branch.name=feature/x") {
        return ok_response(
            r#"{"values":[{"id":8,"title":"Draft: fix thing","state":"OPEN","draft":true,"source":{"branch":{"name":"feature/x"}},"destination":{"branch":{"name":"main"}},"reviewers":[{"display_name":"bob","uuid":"{u1}"}],"participants":[{"role":"REVIEWER","approved":true,"user":{"display_name":"carol"}},{"role":"PARTICIPANT","approved":false,"user":{"display_name":"dave"}}],"links":{"html":{"href":"https://bitbucket.org/o/r/pull-requests/8"}}}]}"#,
            &[],
        );
    }
    if path.contains("/pipelines?") {
        // Same recorded runs page the `ref_name=main` branch serves; the
        // battery only asks for the default branch's runs.
        return ok_response(
            r#"{"values":[{"build_number":101,"state":{"name":"COMPLETED","result":{"name":"SUCCESSFUL"}},"target":{"ref_name":"main"},"links":{"html":{"href":"https://bitbucket.org/o/r/pipelines/results/101"}}},{"build_number":104,"state":{"name":"IN_PROGRESS"},"target":{"ref_name":"main"},"links":{"html":{"href":"https://bitbucket.org/o/r/pipelines/results/104"}}}]}"#,
            &[],
        );
    }
    if path.contains("/issues?") {
        return ok_response(
            r#"{"values":[{"id":3,"title":"crash on empty","links":{"html":{"href":"https://bitbucket.org/o/r/issues/3"}}}]}"#,
            &[],
        );
    }
    if path == base || path.starts_with(&format!("{base}?")) {
        return ok_response(
            r#"{"uuid":"{r1}","mainbranch":{"name":"main"},"links":{"html":{"href":"https://bitbucket.org/o/r"}}}"#,
            &[],
        );
    }
    error_response("404 Not Found", &[])
}

// ---------------------------------------------------------------------------
// Gitea/Forgejo fixtures (recorded API v1 shapes, M79)
// ---------------------------------------------------------------------------

fn gitea_routes(path: &str) -> Vec<u8> {
    let base = "/repos/o/r";
    if path.starts_with(&format!("{base}/commits/auth-branch/status")) {
        return error_response("401 Unauthorized", &[]);
    }
    if path.starts_with(&format!("{base}/commits/nf-branch/status")) {
        return error_response("404 Not Found", &[]);
    }
    if path.starts_with(&format!("{base}/commits/rl-branch/status")) {
        return error_response("429 Too Many Requests", &["Retry-After: 17"]);
    }
    if path.starts_with(&format!("{base}/commits/main/status")) {
        return ok_response(
            r#"{"sha":"abc123","status":"success","statuses":[
                {"status":"success","context":"lint","target_url":"https://tea/ci/lint"},
                {"status":"success","context":"tests","target_url":"https://tea/ci/tests"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/commits/racy/status")) {
        return ok_response(
            r#"{"sha":"abc123","status":"pending","statuses":[
                {"status":"pending","context":"lint","target_url":"https://tea/ci/lint"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/commits/broken/status")) {
        return ok_response(
            r#"{"sha":"abc123","status":"failure","statuses":[
                {"status":"failure","context":"lint","target_url":"https://tea/ci/lint"},
                {"status":"failure","context":"tests","target_url":"https://tea/ci/tests"},
                {"status":"success","context":"build","target_url":"https://tea/ci/build"}]}"#,
            &[],
        );
    }
    if path.contains("state=closed") {
        return ok_response(
            r#"[{"number":7,"title":"feat: trunk rollup","html_url":"https://gitea.test/o/r/pulls/7","merged":true,"merged_at":"2026-12-01T00:00:00Z","user":{"login":"alice"},"base":{"ref":"main"},"head_ref":"feature/x"},
                {"number":9,"title":"fix: closed unmerged","html_url":"https://gitea.test/o/r/pulls/9","merged":false,"user":{"login":"dave"},"base":{"ref":"main"},"head_ref":"scratch/y"}]"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/pulls/8/reviews")) {
        return ok_response(r#"[{"user":{"login":"carol"},"state":"APPROVED"}]"#, &[]);
    }
    if path.contains("state=open") && path.contains("pulls?") {
        return ok_response(
            r#"[{"number":8,"title":"Draft: fix thing","html_url":"https://gitea.test/o/r/pulls/8","draft":true,"head_ref":"feature/x","mergeable":true,"user":{"login":"alice"},"labels":[{"name":"bug"},{"name":"ci"}],"requested_reviewers":[{"login":"bob"}]}]"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/actions/runs/9002/jobs")) {
        return ok_response(
            r#"{"total_count":3,"jobs":[
                {"id":1,"name":"lint","status":"failure","conclusion":"failure","html_url":"https://gitea.test/o/r/actions/jobs/1"},
                {"id":2,"name":"tests","status":"failure","conclusion":"failure","html_url":"https://gitea.test/o/r/actions/jobs/2"},
                {"id":3,"name":"build","status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/jobs/3"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{base}/actions/runs?")) {
        return ok_response(
            r#"{"total_count":2,"workflow_runs":[
                {"id":9001,"status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/runs/9001","display_title":"CI"},
                {"id":9004,"status":"running","conclusion":"","html_url":"https://gitea.test/o/r/actions/runs/9004","display_title":"CI"}]}"#,
            &[],
        );
    }
    if path.contains("/issues?") {
        return ok_response(
            r#"[{"number":3,"title":"crash on empty","html_url":"https://gitea.test/o/r/issues/3"}]"#,
            &[],
        );
    }
    if path == base || path.starts_with(&format!("{base}?")) {
        return ok_response(
            r#"{"full_name":"o/r","default_branch":"main","html_url":"https://gitea.test/o/r"}"#,
            &[],
        );
    }
    error_response("404 Not Found", &[])
}

// ---------------------------------------------------------------------------
// Azure DevOps fixtures (recorded REST 7.1 shapes, M79)
// ---------------------------------------------------------------------------

/// The Azure commit-status page (`state` values: succeeded / failed /
/// inProgress).
fn azure_statuses(state_lint: &str, state_tests: &str, state_build: &str) -> String {
    format!(
        r#"{{"count":3,"value":[
            {{"state":"{state_lint}","context":{{"name":"lint","genre":"ci"}},"description":"lint"}},
            {{"state":"{state_tests}","context":{{"name":"tests","genre":"ci"}},"description":"tests"}},
            {{"state":"{state_build}","context":{{"name":"build","genre":"ci"}},"description":"build"}}]}}"#
    )
}

fn azure_routes(path: &str) -> Vec<u8> {
    let git = "/o/p/_apis/git/repositories/r";
    if path.starts_with(&format!("{git}/refs?filter=heads/auth-branch")) {
        return error_response("401 Unauthorized", &[]);
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/nf-branch")) {
        return error_response("404 Not Found", &[]);
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/rl-branch")) {
        return error_response("429 Too Many Requests", &["Retry-After: 17"]);
    }
    if path.starts_with(&format!("{git}/statuses/abc123def456")) {
        return ok_response(&azure_statuses("succeeded", "succeeded", "succeeded"), &[]);
    }
    if path.starts_with(&format!("{git}/statuses/abc123def457")) {
        return ok_response(&azure_statuses("inProgress", "succeeded", "succeeded"), &[]);
    }
    if path.starts_with(&format!("{git}/statuses/abc123def458")) {
        return ok_response(&azure_statuses("failed", "failed", "succeeded"), &[]);
    }
    if path.starts_with(&format!("{git}/statuses/abc123def459")) {
        return ok_response(r#"{"count":0,"value":[]}"#, &[]);
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/main")) {
        return ok_response(
            r#"{"count":1,"value":[{"name":"refs/heads/main","objectId":"abc123def4567890"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/racy")) {
        return ok_response(
            r#"{"count":1,"value":[{"name":"refs/heads/racy","objectId":"abc123def4577890"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/broken")) {
        return ok_response(
            r#"{"count":1,"value":[{"name":"refs/heads/broken","objectId":"abc123def4587890"}]}"#,
            &[],
        );
    }
    if path.starts_with(&format!("{git}/refs?filter=heads/empty")) {
        return ok_response(
            r#"{"count":1,"value":[{"name":"refs/heads/empty","objectId":"abc123def4597890"}]}"#,
            &[],
        );
    }
    if path.contains("searchCriteria.status=completed") {
        return ok_response(
            r#"{"count":1,"value":[{"pullRequestId":7,"title":"feat: trunk rollup","status":"completed","closedDate":"2026-12-01T00:00:00Z","closedBy":{"displayName":"alice"},"sourceRefName":"refs/heads/feature/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}}]}"#,
            &[],
        );
    }
    if path.contains("sourceBranchName=refs/heads/empty") {
        return ok_response(r#"{"count":0,"value":[]}"#, &[]);
    }
    if path.contains("searchCriteria.status=active") {
        return ok_response(
            r#"{"count":1,"value":[{"pullRequestId":8,"title":"Draft: fix thing","status":"active","isDraft":true,"sourceRefName":"refs/heads/feature/x","targetRefName":"refs/heads/main","mergeStatus":"succeeded","reviewers":[{"displayName":"carol","vote":10},{"displayName":"bob","vote":0}],"labels":[{"name":"bug"},{"name":"ci"}],"repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}}]}"#,
            &[],
        );
    }
    if path.starts_with("/o/p/_apis/build/builds/9002/timeline") {
        return ok_response(
            r#"{"records":[
                {"id":"r1","type":"Task","name":"lint","result":"failed"},
                {"id":"r2","type":"Task","name":"tests","result":"failed"},
                {"id":"r3","type":"Task","name":"build","result":"succeeded"},
                {"id":"p1","type":"Pipeline","name":"phase","result":"succeeded"}]}"#,
            &[],
        );
    }
    if path.starts_with("/o/p/_apis/build/builds?") {
        return ok_response(
            r#"{"count":2,"value":[
                {"id":9001,"buildNumber":"20261201.1","status":"completed","result":"succeeded","definition":{"name":"CI"},"links":{"web":{"href":"https://dev.azure.com/o/p/_build/results?buildId=9001"}}},
                {"id":9004,"buildNumber":"20261201.2","status":"inProgress","result":null,"definition":{"name":"CI"},"links":{"web":{"href":"https://dev.azure.com/o/p/_build/results?buildId=9004"}}}]}"#,
            &[],
        );
    }
    if path == git || path.starts_with(&format!("{git}?")) {
        return ok_response(
            r#"{"id":"r1","name":"r","defaultBranch":"refs/heads/main","webUrl":"https://dev.azure.com/o/p/_git/r"}"#,
            &[],
        );
    }
    error_response("404 Not Found", &[])
}

// ---------------------------------------------------------------------------
// The provider-neutral battery (A2: declared scenarios must pass;
// undeclared ones must degrade to a typed Unsupported, INV-15)
// ---------------------------------------------------------------------------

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
async fn assert_provider_conformance(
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

/// **M79 A2** (Bitbucket Cloud): the recorded REST 2.0 shapes pass the
/// declared battery; the pipeline steps and the PR-action verbs stay
/// undeclared and the battery never asks for them.
#[tokio::test]
async fn bitbucket_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| bitbucket_routes(path))).await?;
    let forge = BitbucketForge::with_config(&mock.base(), &ForgeConfig::default());
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://bitbucket.org/o/r",
        head_sha: "abc123d",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://bitbucket.org/o/r/pull-requests/7",
        receipt_author: "alice",
        receipt_base: "main",
        pr_number: 8,
        pr_title: "Draft: fix thing",
        pr_reviewers: ["bob"],
        // Bitbucket exposes no thread-resolution count and no mergeability
        // signal — the honest `None`/`Unknown` answers (INV-15).
        pr_threads: None,
        pr_merge_state: PrMergeState::Unknown,
        pr_labels: &[],
        run_one_id: 101,
        issue_number: 3,
        issue_title: "crash on empty",
    };
    assert_provider_conformance(&forge, &exp, "Bitbucket").await?;
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}

/// **M79 A2** (Gitea/Forgejo): the recorded API v1 shapes pass the full
/// battery — combined commit statuses, Actions runs, the review-decision
/// sub-read and the issues page.
#[tokio::test]
async fn gitea_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| gitea_routes(path))).await?;
    let forge = GiteaForge::with_config(&mock.base(), &ForgeConfig::default());
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://gitea.test/o/r",
        head_sha: "abc123",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://gitea.test/o/r/pulls/7",
        receipt_author: "alice",
        receipt_base: "main",
        pr_number: 8,
        pr_title: "Draft: fix thing",
        pr_reviewers: ["bob"],
        // Gitea's API exposes no thread-resolution count — honest `None`.
        pr_threads: None,
        pr_merge_state: PrMergeState::Mergeable,
        pr_labels: &["bug", "ci"],
        run_one_id: 9001,
        issue_number: 3,
        issue_title: "crash on empty",
    };
    assert_provider_conformance(&forge, &exp, "Gitea").await?;
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}

/// **M79 A2** (Azure DevOps): the recorded REST 7.1 shapes pass the
/// declared battery; the issues surface and the re-run verb stay
/// undeclared and the battery asserts the typed degradation.
#[tokio::test]
async fn azure_provider_passes_the_conformance_suite() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| azure_routes(path))).await?;
    let repo = ForgeRepoRef {
        host: "dev.azure.com".to_string(),
        owner: "o/p".to_string(),
        repo: "r".to_string(),
    };
    let forge = AzureDevOpsForge::with_config(&mock.base(), &ForgeConfig::default(), &repo);
    let exp = Expectations {
        default_branch: "main",
        html_url: "https://dev.azure.com/o/p/_git/r",
        head_sha: "abc123d",
        failing_checks: ["lint", "tests"],
        receipt_number: 7,
        receipt_title: "feat: trunk rollup",
        receipt_url: "https://dev.azure.com/o/p/_git/r/pullrequest/7",
        receipt_author: "alice",
        receipt_base: "main",
        pr_number: 8,
        pr_title: "Draft: fix thing",
        pr_reviewers: ["bob"],
        pr_threads: None,
        pr_merge_state: PrMergeState::Mergeable,
        pr_labels: &["bug", "ci"],
        run_one_id: 9001,
        issue_number: 3,
        issue_title: "crash on empty",
    };
    assert_provider_conformance(&forge, &exp, "Azure DevOps").await?;
    assert!(
        mock.hits() > 0,
        "the conformance battery must have reached the mock"
    );
    mock.shutdown();
    Ok(())
}
