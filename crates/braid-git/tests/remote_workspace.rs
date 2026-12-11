//! M210 acceptance tests (`docs/milestones/M210.md`).
//!
//! The first test in each group encodes the plan's acceptance criterion so a
//! reviewer can verify plan-fidelity against the quoted `ROADMAP.md` line:
//!
//! > **A1.** A VS Code window attached to a dev container maps to the right
//! > repo.
//! > **A2.** Codespaces sessions show in the dashboard with branch and status.

use braid_git::forge::ForgeRepoRef;
use braid_git::remote_workspace::{
    RemoteWorkspaceResolver, RemoteWorkspaceResolverImpl, ResolvedRemoteWorkspace,
};
use braid_model::remote_host::{
    FakeRemoteHostPolicy, HostToken, RemoteHostId, RemoteHostPolicy, RemoteHostTrust, RepoAlias,
};
use braid_platform::workspace_parse::{RemoteKind, RemoteWorkspace, remote_kind_from_authority};
use std::sync::Arc;

fn trusted_policy() -> Arc<dyn RemoteHostPolicy> {
    // buildbot.lab is trusted + aliased to "monorepo".
    Arc::new(
        FakeRemoteHostPolicy::admitting([(
            RemoteHostId::new("buildbot.lab"),
            RemoteHostTrust {
                repo_alias: Some(RepoAlias::new("monorepo")),
                token: HostToken::new("tok-buildbot"),
            },
        )])
        .with_alias("buildbot.lab", RepoAlias::new("monorepo")),
    )
}

/// A1 (quoted above): a dev-container workspace on a trusted host resolves to
/// that host's local repo alias, so the cockpit shows the remote session under
/// the right repo.
#[test]
fn dev_container_workspace_maps_to_the_right_repo() {
    let resolver = RemoteWorkspaceResolverImpl::new(trusted_policy());
    let ws = RemoteWorkspace {
        kind: RemoteKind::DevContainer,
        host: "buildbot.lab".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let outcome = resolver.resolve(&ws, None);
    assert_eq!(
        outcome.repo_alias.as_ref().map(RepoAlias::as_str),
        Some("monorepo"),
        "the dev-container session binds to the host's repo alias (A1)"
    );
    assert_eq!(outcome.kind, RemoteKind::DevContainer);
    assert!(
        outcome.forge_ref.is_none(),
        "no remote URL hint => no forge ref"
    );
}

/// A1 (quoted above): an unknown host resolves no alias (the cockpit falls
/// back to the reporter's own location hint instead of guessing).
#[test]
fn unknown_host_resolves_no_alias() {
    let resolver = RemoteWorkspaceResolverImpl::new(trusted_policy());
    let ws = RemoteWorkspace {
        kind: RemoteKind::DevContainer,
        host: "scratch-box".to_string(),
        path: "/workspaces/x".to_string(),
    };
    let outcome = resolver.resolve(&ws, None);
    assert!(
        outcome.repo_alias.is_none(),
        "an untrusted host never resolves an alias"
    );
}

/// A2 (quoted above): a codespaces workspace carrying the repo's remote URL
/// resolves a forge identity (owner/repo) the dashboard renders alongside the
/// reporter's branch and status.
#[test]
fn codespaces_workspace_resolves_the_forge_owner_repo() {
    let resolver = RemoteWorkspaceResolverImpl::new(trusted_policy());
    let ws = RemoteWorkspace {
        kind: RemoteKind::Codespaces,
        host: "acme-codespace".to_string(),
        path: "/workspaces/widget".to_string(),
    };
    let outcome = resolver.resolve(&ws, Some("https://github.com/acme/widget"));
    assert_eq!(
        outcome.forge_ref.as_ref(),
        Some(&ForgeRepoRef {
            host: "github.com".to_string(),
            owner: "acme".to_string(),
            repo: "widget".to_string(),
        }),
        "the codespaces session maps to its owner/repo forge ref (A2)"
    );
}

/// A2 (quoted above, "codespaces sessions show"): the `codespaces` authority
/// is now a first-class [`RemoteKind`] variant (T1) instead of `Other`, so the
/// resolver branch is match-exhaustive and the dashboard can special-case it.
#[test]
fn codespaces_authority_is_a_first_class_remote_kind() {
    assert_eq!(
        remote_kind_from_authority("codespaces"),
        RemoteKind::Codespaces,
        "codespaces is promoted out of Other (M210 T1)"
    );
    // Round-trips through `authority()`.
    assert_eq!(RemoteKind::Codespaces.authority(), "codespaces");
    // Unknown kinds still survive verbatim (the parser stays total, INV-11).
    assert_eq!(
        remote_kind_from_authority("tunnel"),
        RemoteKind::Other("tunnel".to_string())
    );
}

/// T1: an ssh-remote workspace on a trusted host resolves the repo alias and
/// (with a remote URL hint) the forge ref at once.
#[test]
fn ssh_remote_workspace_resolves_alias_and_forge_ref() {
    let resolver = RemoteWorkspaceResolverImpl::new(trusted_policy());
    let ws = RemoteWorkspace {
        kind: RemoteKind::Ssh,
        host: "buildbot.lab".to_string(),
        path: "/home/z/src/widget".to_string(),
    };
    let ResolvedRemoteWorkspace {
        kind,
        host,
        repo_alias,
        forge_ref,
    } = resolver.resolve(&ws, Some("git@github.com:acme/widget.git"));
    assert_eq!(kind, RemoteKind::Ssh);
    assert_eq!(host, "buildbot.lab");
    assert_eq!(repo_alias.as_ref().map(RepoAlias::as_str), Some("monorepo"));
    assert_eq!(
        forge_ref.as_ref(),
        Some(&ForgeRepoRef {
            host: "github.com".to_string(),
            owner: "acme".to_string(),
            repo: "widget".to_string(),
        }),
        "the scp-like remote URL parses owner/repo and strips .git"
    );
}
