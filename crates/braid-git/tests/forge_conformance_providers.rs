//! Mechanical M1 A3 split from `forge_conformance.rs` (the source-file budget, `docs/milestones/M1.md` A3).
//!
//! The M79 provider suites (`docs/milestones/M79.md`) of the shared forge
//! conformance suite: Bitbucket Cloud, Gitea/Forgejo and Azure DevOps run
//! the same provider-neutral battery — now shared in
//! `tests/common/mod.rs` — against their *recorded fixture payloads* and
//! assert the *same provider-neutral outcomes* for every provider, gated
//! on the capability set the provider declares: a declared scenario must
//! pass, an undeclared one must degrade gracefully to
//! `ForgeError::Unsupported` (INV-15: never a silent guess).

mod common;

use braid_git::forge::{ForgeRepoRef, PrMergeState};
use braid_git::forge_azure::AzureDevOpsForge;
use braid_git::forge_bitbucket::BitbucketForge;
use braid_git::forge_gitea::GiteaForge;
use braid_git::forge_github::ForgeConfig;
use common::{Expectations, MockForge, assert_provider_conformance, error_response, ok_response};
use std::sync::Arc;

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
