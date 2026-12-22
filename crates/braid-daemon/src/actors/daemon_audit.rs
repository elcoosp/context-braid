//! Mechanical M1 A3 split: the scanner/peer-audit/persist methods of
//! [`RegistryHandle`] moved verbatim out of `actors/daemon.rs` so both files
//! stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). The public API is unchanged:
//! inherent `impl` blocks may live anywhere in the crate.

use crate::actors::daemon::RegistryHandle;
use crate::actors::registry::RegistryMsg;
use crate::state::{PeerAudit, RepoDiscovery};
use anyhow::Result;
use braid_git::discovery::DiscoveredRepo;
use std::path::PathBuf;

impl RegistryHandle {
    /// Swaps the repository discovery seam (H-026/M66 test seam).
    pub fn set_scanner(&self, discovery: RepoDiscovery) {
        let _ = self.tx.send(RegistryMsg::SetScanner { discovery });
    }

    /// Records one connection attempt in the bounded audit ring (M9 T2).
    pub fn record_peer_audit(&self, audit: PeerAudit) {
        let _ = self.tx.send(RegistryMsg::RecordPeerAudit { audit });
    }

    /// Snapshot of the peer audit ring (M9 T2 operator/test seam).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn peer_audit_ring(&self) -> Result<Vec<PeerAudit>> {
        self.call(|reply| RegistryMsg::PeerAuditRing { reply })
            .await
    }

    /// Persists the current configuration through the executor (M10 T3).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn persist_now(&self) -> Result<()> {
        self.call(|reply| RegistryMsg::PersistNow { reply })
            .await?
            .map(|_keys| ())
            .map_err(|err| anyhow::anyhow!(err))
    }
}

/// M66 T3/T2 (`docs/milestones/M66.md`): the repository-catalogue handle
/// methods (split from `daemon.rs` by the M1 A3 source-file budget).
impl RegistryHandle {
    /// Pins a validated repository (the handler layer canonicalizes and
    /// `gix::discover`-validates first; the actor only mutates config).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable or the
    /// config persist fails.
    pub async fn pin_repo(&self, path: String, name: String) -> Result<()> {
        self.call(|reply| RegistryMsg::RepoPin { path, name, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// Unpins a repository; `Ok(false)` when it was not pinned.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable or the
    /// config persist fails.
    pub async fn unpin_repo(&self, path: String) -> Result<bool> {
        self.call(|reply| RegistryMsg::RepoUnpin { path, reply })
            .await?
            .map_err(|err| anyhow::anyhow!(err))
    }

    /// M96 T2 slice 2 (`docs/milestones/M96.md`: "Repositories: roots,
    /// depth, ignore"): upserts one root's depth/ignore option through the
    /// settings window's write seam and reports the changed keys.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable, the root is
    /// not configured (`E3003`) or a bound is violated (`E3004`).
    pub async fn set_root_options(
        &self,
        root: String,
        depth: Option<u32>,
        ignore: Vec<String>,
        path: Option<PathBuf>,
    ) -> Result<Vec<String>> {
        self.call(|reply| RegistryMsg::RootOptionsSet {
            root,
            depth,
            ignore,
            path,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }

    /// M96 T2 slice 2: the M35 platform-registry catalogue the settings
    /// panes render (agents, browsers, terminals with the installed probe).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn platform_catalogue(&self) -> Result<braid_proto::v2::PlatformCatalogueResult> {
        self.call(|reply| RegistryMsg::PlatformCatalogue { reply })
            .await
    }

    /// M96 T2 slice 2: the M110 policy preview (the effective policy set
    /// plus the pause gate), flattened for the Notifications pane.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn notification_policies(
        &self,
    ) -> Result<braid_proto::v2::NotificationPoliciesResult> {
        self.call(|reply| RegistryMsg::NotifyPolicies { reply })
            .await
    }

    /// M97 (`docs/milestones/M97.md`): the permissions center's fresh
    /// probe run — one tri-state answer per tracked kind. The probe reads
    /// happen on the actor (cheap preflight syscalls, the
    /// `PlatformCatalogue` convention); the run-dir ledger and update
    /// state work stays with the router's blocking task (INV-01).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn permissions_probe(&self) -> Result<crate::permissions_describe::ProbeAnswer> {
        self.call(|reply| RegistryMsg::PermissionsProbe { reply })
            .await
    }

    /// The current catalogue (persisted/last-known repos).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn catalogue(&self) -> Result<Vec<DiscoveredRepo>> {
        self.call(|reply| RegistryMsg::CatalogueView { reply })
            .await
    }

    /// Replaces the catalogue (watcher / `repo.list` refresh); the actor
    /// persists the durable mirror and bumps the dashboard when it changed.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn record_catalogue(&self, repos: Vec<DiscoveredRepo>) -> Result<bool> {
        self.call(|reply| RegistryMsg::RecordCatalogue { repos, reply })
            .await
    }

    /// Watcher input: the expanded roots and pinned paths.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unreachable.
    pub async fn discovery_inputs(&self) -> Result<crate::catalogue::DiscoveryInputs> {
        self.call(|reply| RegistryMsg::DiscoveryInputs { reply })
            .await
    }
}
