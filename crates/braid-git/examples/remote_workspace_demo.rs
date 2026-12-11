//! Remote-workspace resolver demo (M210, `docs/milestones/M210.md`): resolves
//! a dev-container workspace to its repo alias and a codespaces workspace to
//! its owner/repo forge ref.
//!
//! Run with: cargo run -p braid-git --example `remote_workspace_demo`.

use braid_git::remote_workspace::{RemoteWorkspaceResolver, RemoteWorkspaceResolverImpl};
use braid_model::remote_host::{
    FakeRemoteHostPolicy, HostToken, RemoteHostId, RemoteHostPolicy, RemoteHostTrust, RepoAlias,
};
use braid_platform::workspace_parse::{RemoteKind, RemoteWorkspace};
use std::sync::Arc;

fn main() {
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
    let resolver = RemoteWorkspaceResolverImpl::new(policy);

    // A1: a dev-container workspace on a trusted host.
    let dev_container = RemoteWorkspace {
        kind: RemoteKind::DevContainer,
        host: "buildbot.lab".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let outcome = resolver.resolve(&dev_container, None);
    println!(
        "dev-container on {}: repo_alias={:?} forge_ref={:?}",
        outcome.host,
        outcome.repo_alias.as_ref().map(RepoAlias::as_str),
        outcome
            .forge_ref
            .as_ref()
            .map(|f| format!("{}/{}", f.owner, f.repo)),
    );

    // A2: a codespaces workspace carrying the repo's remote URL.
    let codespaces = RemoteWorkspace {
        kind: RemoteKind::Codespaces,
        host: "acme-codespace".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let outcome = resolver.resolve(&codespaces, Some("https://github.com/acme/widget"));
    println!(
        "codespaces {}: forge_ref={:?} (branch flows from the ASP report, M58 T2)",
        outcome.host,
        outcome
            .forge_ref
            .as_ref()
            .map(|f| format!("{}/{}/{}", f.host, f.owner, f.repo)),
    );
}
