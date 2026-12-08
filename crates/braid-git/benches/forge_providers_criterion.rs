//! M79 (`docs/milestones/M79.md`): the provider mapping hot paths (INV-16)
//! — the recorded Bitbucket commit-status pages → rollup and failing
//! checks, the Gitea closed-`/pulls` page → receipts and the Actions runs
//! page → normalized runs, the Azure DevOps pullrequests/builds pages →
//! receipts and typed PR snapshots, plus the host→provider registry
//! lookups (autodetect + capability payload) the worker pays per refresh.
//! A bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::forge::ForgeRepoRef;
use braid_git::forge_azure::AzureDevOpsForge;
use braid_git::forge_bitbucket::BitbucketForge;
use braid_git::forge_gitea::GiteaForge;
use braid_git::forge_registry::{
    ForgeHostOverrides, capabilities_payload_for_remote, provider_kind_for_host,
};
use criterion::{Criterion, criterion_group, criterion_main};

/// A recorded Bitbucket commit-status page in the shape the REST 2.0 API
/// answers for a busy branch: terminal and active statuses mixed.
fn bitbucket_statuses_document() -> serde_json::Value {
    serde_json::from_str(
        r#"{"values":[
            {"type":"build","key":"lint","name":"lint","state":"SUCCESSFUL","url":"https://bb/ci/lint"},
            {"type":"build","key":"tests","name":"tests","state":"FAILED","url":"https://bb/ci/tests"},
            {"type":"build","key":"build","name":"build","state":"INPROGRESS","url":"https://bb/ci/build"},
            {"type":"build","key":"scan","name":"scan","state":"SUCCESSFUL","url":"https://bb/ci/scan"},
            {"type":"build","key":"docs","name":"docs","state":"SUCCESSFUL","url":"https://bb/ci/docs"},
            {"type":"build","key":"deploy","name":"deploy","state":"SUCCESSFUL","url":"https://bb/ci/deploy"},
            {"type":"build","key":"audit","name":"audit","state":"FAILED","url":"https://bb/ci/audit"},
            {"type":"build","key":"bench","name":"bench","state":"SUCCESSFUL","url":"https://bb/ci/bench"},
            {"type":"build","key":"lint2","name":"lint2","state":"SUCCESSFUL","url":"https://bb/ci/lint2"},
            {"type":"build","key":"tests2","name":"tests2","state":"SUCCESSFUL","url":"https://bb/ci/tests2"}]}"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

/// A recorded Gitea closed-`/pulls` page (the receipts payload).
fn gitea_pulls_document() -> serde_json::Value {
    serde_json::from_str(
        r#"[{"number":7,"title":"feat: trunk rollup","html_url":"https://gitea.test/o/r/pulls/7","merged":true,"merged_at":"2026-12-01T00:00:00Z","user":{"login":"alice"},"base":{"ref":"main"},"head_ref":"feature/x"},
            {"number":6,"title":"fix: decode","html_url":"https://gitea.test/o/r/pulls/6","merged":true,"merged_at":"2026-11-30T10:00:00Z","user":{"login":"bob"},"base":{"ref":"main"},"head_ref":"fix/x"},
            {"number":5,"title":"chore: deps","html_url":"https://gitea.test/o/r/pulls/5","merged":true,"merged_at":"2026-11-29T10:00:00Z","user":{"login":"carol"},"base":{"ref":"main"},"head_ref":"chore/x"},
            {"number":4,"title":"docs: read","html_url":"https://gitea.test/o/r/pulls/4","merged":false,"user":{"login":"dora"},"base":{"ref":"main"},"head_ref":"docs/x"},
            {"number":3,"title":"ref: api","html_url":"https://gitea.test/o/r/pulls/3","merged":true,"merged_at":"2026-11-27T10:00:00Z","user":{"login":"eve"},"base":{"ref":"main"},"head_ref":"ref/x"}]"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

/// A recorded Gitea `/actions/runs` page (the monitor's input shape).
fn gitea_runs_document() -> serde_json::Value {
    serde_json::from_str(
        r#"{"total_count":10,"workflow_runs":[
            {"id":9001,"status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/runs/9001","display_title":"CI"},
            {"id":9002,"status":"failure","conclusion":"failure","html_url":"https://gitea.test/o/r/actions/runs/9002","display_title":"CI"},
            {"id":9003,"status":"running","conclusion":"","html_url":"https://gitea.test/o/r/actions/runs/9003","display_title":"CI"},
            {"id":9004,"status":"queued","conclusion":"","html_url":"https://gitea.test/o/r/actions/runs/9004","display_title":"CI"},
            {"id":9005,"status":"cancelled","conclusion":"cancelled","html_url":"https://gitea.test/o/r/actions/runs/9005","display_title":"CI"},
            {"id":9006,"status":"skipped","conclusion":"skipped","html_url":"https://gitea.test/o/r/actions/runs/9006","display_title":"CI"},
            {"id":9007,"status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/runs/9007","display_title":"CI"},
            {"id":9008,"status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/runs/9008","display_title":"CI"},
            {"id":9009,"status":"success","conclusion":"success","html_url":"https://gitea.test/o/r/actions/runs/9009","display_title":"CI"},
            {"id":9010,"status":"waiting","conclusion":"","html_url":"https://gitea.test/o/r/actions/runs/9010","display_title":"CI"}]}"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

/// A recorded Azure completed-`/pullrequests` page (the receipts payload).
fn azure_completed_document() -> serde_json::Value {
    serde_json::from_str(
        r#"{"count":5,"value":[
            {"pullRequestId":7,"title":"feat: trunk rollup","status":"completed","closedDate":"2026-12-01T00:00:00Z","closedBy":{"displayName":"alice"},"sourceRefName":"refs/heads/feature/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}},
            {"pullRequestId":6,"title":"fix: decode","status":"completed","closedDate":"2026-11-30T10:00:00Z","closedBy":{"displayName":"bob"},"sourceRefName":"refs/heads/fix/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}},
            {"pullRequestId":5,"title":"chore: deps","status":"completed","closedDate":"2026-11-29T10:00:00Z","closedBy":{"displayName":"carol"},"sourceRefName":"refs/heads/chore/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}},
            {"pullRequestId":4,"title":"docs: read","status":"completed","closedDate":"2026-11-28T10:00:00Z","closedBy":{"displayName":"dora"},"sourceRefName":"refs/heads/docs/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}},
            {"pullRequestId":3,"title":"ref: api","status":"completed","closedDate":"2026-11-27T10:00:00Z","closedBy":{"displayName":"eve"},"sourceRefName":"refs/heads/ref/x","targetRefName":"refs/heads/main","repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}}]}"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

/// A recorded Azure active-`/pullrequests` row (the typed PR payload).
fn azure_active_row() -> serde_json::Value {
    serde_json::from_str(
        r#"{"pullRequestId":8,"title":"Draft: fix thing","status":"active","isDraft":true,"sourceRefName":"refs/heads/feature/x","targetRefName":"refs/heads/main","mergeStatus":"succeeded","reviewers":[{"displayName":"carol","vote":10},{"displayName":"bob","vote":0}],"labels":[{"name":"bug"},{"name":"ci"}],"repository":{"webUrl":"https://dev.azure.com/o/p/_git/r"}}"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

fn bench_provider_mappings(c: &mut Criterion) {
    let statuses = bitbucket_statuses_document();
    let pulls = gitea_pulls_document();
    let runs = gitea_runs_document();
    let completed = azure_completed_document();
    let active = azure_active_row();
    let overrides = ForgeHostOverrides::default();

    c.bench_function("m79_bitbucket_status_rollup", |b| {
        b.iter(|| BitbucketForge::rollup_statuses(&statuses).len());
    });
    c.bench_function("m79_bitbucket_failing_statuses", |b| {
        b.iter(|| BitbucketForge::map_failing_statuses(&statuses).len());
    });
    c.bench_function("m79_gitea_merged_pulls_to_receipts", |b| {
        b.iter(|| GiteaForge::map_merged_pulls(&pulls, 10).len());
    });
    c.bench_function("m79_gitea_runs_to_rows", |b| {
        b.iter(|| GiteaForge::map_runs(&runs).len());
    });
    c.bench_function("m79_azure_completed_prs_to_receipts", |b| {
        b.iter(|| AzureDevOpsForge::map_completed_prs(&completed, 10).len());
    });
    c.bench_function("m79_azure_active_pr_to_snapshot", |b| {
        b.iter(|| AzureDevOpsForge::map_active_pr(&active).is_some());
    });
    c.bench_function("m79_registry_host_autodetect", |b| {
        b.iter(|| provider_kind_for_host("ssh.dev.azure.com", &overrides));
    });
    c.bench_function("m79_remote_capability_payload", |b| {
        b.iter(|| {
            capabilities_payload_for_remote("git@ssh.dev.azure.com:v3/acme/widgets/api")
                .map(|payload| payload.capabilities.len())
        });
    });
    c.bench_function("m79_azure_remote_parse", |b| {
        b.iter(|| {
            AzureDevOpsForge::parse_remote("https://alice@dev.azure.com/acme/widgets/_git/api")
                .map(|r| ForgeRepoRef::web_url(&r))
        });
    });
}

criterion_group!(benches, bench_provider_mappings);
criterion_main!(benches);
