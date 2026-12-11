//! Criterion timing bench for the remote-workspace resolver
//! (M210 T1/T2, `docs/milestones/M210.md`: "associate them to repos via
//! remote URL and aliases").
//!
//! Runs with: `cargo bench -p braid-git --bench remote_workspace_criterion`.

use braid_git::remote_workspace::{RemoteWorkspaceResolver, RemoteWorkspaceResolverImpl};
use braid_model::remote_host::{
    FakeRemoteHostPolicy, HostToken, RemoteHostId, RemoteHostPolicy, RemoteHostTrust, RepoAlias,
};
use braid_platform::workspace_parse::{RemoteKind, RemoteWorkspace};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

fn resolver() -> RemoteWorkspaceResolverImpl {
    let policy: Arc<dyn RemoteHostPolicy> = Arc::new(
        FakeRemoteHostPolicy::admitting([(
            RemoteHostId::new("buildbot.lab"),
            RemoteHostTrust {
                repo_alias: Some(RepoAlias::new("monorepo")),
                token: HostToken::new("tok-buildbot"),
            },
        )])
        .with_alias("buildbot.lab", RepoAlias::new("monorepo")),
    );
    RemoteWorkspaceResolverImpl::new(policy)
}

fn bench_resolve(c: &mut Criterion) {
    let resolver = resolver();
    let dev_container = RemoteWorkspace {
        kind: RemoteKind::DevContainer,
        host: "buildbot.lab".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let codespaces = RemoteWorkspace {
        kind: RemoteKind::Codespaces,
        host: "acme-codespace".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let remote_url = "https://github.com/acme/widget";
    let mut group = c.benchmark_group("remote_workspace");
    group.bench_function("resolve_dev_container_alias", |b| {
        b.iter(|| {
            let outcome = resolver.resolve(black_box(&dev_container), black_box(None));
            black_box(outcome);
        });
    });
    group.bench_function("resolve_codespaces_forge_ref", |b| {
        b.iter(|| {
            let outcome = resolver.resolve(black_box(&codespaces), black_box(Some(remote_url)));
            black_box(outcome);
        });
    });
    group.finish();
}

criterion_group!(benches, bench_resolve);
criterion_main!(benches);
