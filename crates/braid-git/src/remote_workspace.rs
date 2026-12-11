//! Remote-workspace resolver (M210, `docs/milestones/M210.md`): maps a VS
//! Code remote workspace (`vscode-remote://…` — ssh-remote, dev-container,
//! codespaces) onto the local repo alias + forge identity the cockpit shows.
//!
//! M62 already surfaces the raw [`braid_platform::workspace_parse::RemoteWorkspace`]
//! from the editor's `storage.json`; M210 adds the *resolution* step that
//! anchors each remote session to a local repo (so a dev container on a
//! trusted host shows under the right repo — A1) and to its owner/repo forge
//! ref (so a codespaces session shows with branch and status — A2). The
//! branch itself flows from the ASP report's sticky `branch` hint (M58 T2);
//! this module only resolves the repo identity.
//!
//! Public seams:
//! - [`RemoteWorkspaceResolver`] — the object-safe resolution contract the
//!   daemon holds behind an `Arc` (rebuilt when the `[remote]` trust policy
//!   reloads).
//! - [`RemoteWorkspaceResolverImpl`] — the production impl: repo alias via
//!   [`braid_model::remote_host::RemoteHostPolicy`], forge ref via
//!   [`crate::forge::parse_remote`].
//! - [`ResolvedRemoteWorkspace`] — the answer the dashboard renders.
//!
//! `ROADMAP.md` §M210 pins the milestone:
//! > **A1.** A VS Code window attached to a dev container maps to the right
//! > repo.
//! > **A2.** Codespaces sessions show in the dashboard with branch and status.

use braid_model::remote_host::{RemoteHostId, RemoteHostPolicy, RepoAlias};
use braid_platform::workspace_parse::{RemoteKind, RemoteWorkspace};
use std::sync::Arc;

use crate::forge::{ForgeRepoRef, parse_remote};

/// The resolution of one [`RemoteWorkspace`] (M210 T1/T2): the local repo
/// alias it binds to (when the host is trusted) and the forge identity
/// (owner/repo) the dashboard renders alongside the reporter's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRemoteWorkspace {
    /// The remote authority kind (carried through for the dashboard label).
    pub kind: RemoteKind,
    /// The authority detail (host / container id / codespace name).
    pub host: String,
    /// The local repo alias the session binds to (`None` when the host is
    /// untrusted or has no configured alias — the reporter's own hint wins).
    pub repo_alias: Option<RepoAlias>,
    /// The owner/repo forge identity parsed from the workspace's remote URL
    /// hint (`None` when no remote URL was supplied or it did not parse).
    pub forge_ref: Option<ForgeRepoRef>,
}

/// The resolution contract (M210 T1): maps one editor-declared remote
/// workspace onto a [`ResolvedRemoteWorkspace`]. Object-safe so the daemon
/// holds it behind an `Arc<dyn RemoteWorkspaceResolver>` rebuilt when the
/// `[remote]` trust policy reloads.
pub trait RemoteWorkspaceResolver: Send + Sync {
    /// Resolves `workspace`, using `remote_url` (the repo's git remote URL the
    /// editor or ASP report carries) to derive the forge identity when present.
    #[must_use]
    fn resolve(
        &self,
        workspace: &RemoteWorkspace,
        remote_url: Option<&str>,
    ) -> ResolvedRemoteWorkspace;
}

/// The production resolver (M210 T1/T2): repo alias through the M209 trust
/// policy, forge ref through the M73 remote-URL parser. Pure — no I/O, no
/// platform calls (INV-01).
#[derive(Clone)]
pub struct RemoteWorkspaceResolverImpl {
    policy: Arc<dyn RemoteHostPolicy>,
}

impl RemoteWorkspaceResolverImpl {
    /// Builds a resolver over the live remote-host trust policy.
    #[must_use]
    pub fn new(policy: Arc<dyn RemoteHostPolicy>) -> Self {
        Self { policy }
    }
}

impl RemoteWorkspaceResolver for RemoteWorkspaceResolverImpl {
    fn resolve(
        &self,
        workspace: &RemoteWorkspace,
        remote_url: Option<&str>,
    ) -> ResolvedRemoteWorkspace {
        // T1/A1: the host is normalized the same way the trust registry keys,
        // so a `buildbot.lab` dev container resolves the alias it was trusted
        // under regardless of casing in the editor state.
        let host_id = RemoteHostId::new(&workspace.host);
        let repo_alias = self.policy.resolve_repo_alias(&host_id).cloned();
        // T2/A2: a remote-URL hint (the codespace's git remote) parses to the
        // owner/repo forge ref the dashboard renders; a missing or unparsable
        // hint yields `None` (the reporter's own branch still shows, M58 T2).
        let forge_ref = remote_url.and_then(parse_remote);
        ResolvedRemoteWorkspace {
            kind: workspace.kind.clone(),
            host: workspace.host.clone(),
            repo_alias,
            forge_ref,
        }
    }
}
