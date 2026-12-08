//! M78 (`docs/milestones/M78.md`): the GitLab mapping hot paths (INV-16) —
//! the recorded `/pipelines` page → normalized runs (T2: pipeline ↔ check
//! suite), the merged-`/merge_requests` page → receipts, the encoded
//! project path, and the host→provider registry lookups (T3) the worker
//! pays per refresh. A bench never panics (workspace lints deny
//! `expect`/`panic!`).

use braid_git::forge::ForgeRepoRef;
use braid_git::forge_gitlab::GitlabForge;
use braid_git::forge_registry::{ForgeHostOverrides, ForgeProviderKind, provider_kind_for_host};
use criterion::{Criterion, criterion_group, criterion_main};

/// A recorded `/pipelines` page in the shape GitLab answers for a busy
/// branch: terminal and active pipelines mixed (T2 normalization payload).
fn pipelines_document() -> serde_json::Value {
    serde_json::from_str(
        r#"[{"id":9001,"iid":11,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9001"},
            {"id":9002,"iid":12,"project_id":42,"status":"failed","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9002"},
            {"id":9003,"iid":13,"project_id":42,"status":"running","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9003"},
            {"id":9004,"iid":14,"project_id":42,"status":"canceled","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9004"},
            {"id":9005,"iid":15,"project_id":42,"status":"pending","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9005"},
            {"id":9006,"iid":16,"project_id":42,"status":"skipped","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9006"},
            {"id":9007,"iid":17,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9007"},
            {"id":9008,"iid":18,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9008"},
            {"id":9009,"iid":19,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9009"},
            {"id":9010,"iid":20,"project_id":42,"status":"preparing","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9010"}]"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

/// A recorded merged-`/merge_requests` page (the receipts payload).
fn merged_mrs_document() -> serde_json::Value {
    serde_json::from_str(
        r#"[{"iid":7,"title":"feat: trunk rollup","web_url":"https://gitlab.com/o/r/-/merge_requests/7","state":"merged","merged_at":"2026-12-01T00:00:00Z","author":{"username":"alice"},"target_branch":"main"},
            {"iid":6,"title":"fix: decode","web_url":"https://gitlab.com/o/r/-/merge_requests/6","state":"merged","merged_at":"2026-11-30T10:00:00Z","author":{"username":"bob"},"target_branch":"main"},
            {"iid":5,"title":"chore: deps","web_url":"https://gitlab.com/o/r/-/merge_requests/5","state":"merged","merged_at":"2026-11-29T10:00:00Z","author":{"username":"carol"},"target_branch":"main"},
            {"iid":4,"title":"docs: read","web_url":"https://gitlab.com/o/r/-/merge_requests/4","state":"merged","merged_at":"2026-11-28T10:00:00Z","author":{"username":"dora"},"target_branch":"main"},
            {"iid":3,"title":"ref: api","web_url":"https://gitlab.com/o/r/-/merge_requests/3","state":"merged","merged_at":"2026-11-27T10:00:00Z","author":{"username":"eve"},"target_branch":"main"}]"#,
    )
    .unwrap_or(serde_json::Value::Null)
}

fn bench_gitlab_mapping(c: &mut Criterion) {
    let pipelines = pipelines_document();
    let mrs = merged_mrs_document();
    let repo = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let overrides = ForgeHostOverrides::default();
    c.bench_function("m78_pipelines_to_runs", |b| {
        b.iter(|| GitlabForge::map_pipelines_to_runs(&pipelines).len());
    });
    c.bench_function("m78_merged_mrs_to_receipts", |b| {
        b.iter(|| GitlabForge::map_merged_mrs(&mrs, 10).len());
    });
    c.bench_function("m78_project_path_encoding", |b| {
        b.iter(|| GitlabForge::project_path(&repo).len());
    });
    c.bench_function("m78_registry_kind_lookup", |b| {
        b.iter(|| {
            provider_kind_for_host("gitlab.acme.dev", &overrides) == ForgeProviderKind::GitLab
        });
    });
}

criterion_group!(benches, bench_gitlab_mapping);
criterion_main!(benches);
