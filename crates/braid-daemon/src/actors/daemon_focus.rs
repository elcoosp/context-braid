//! The `RegistryHandle::focus_terminal` call (M57 T1/T2) — split from
//! `actors/daemon.rs` for the M1 A3 source budget; the method rides the
//! same actor mailbox via a second `impl` block.

use super::daemon::RegistryHandle;
use super::registry::RegistryMsg;
use crate::state::{RepoDiscovery, RepoMatch};
use anyhow::Result;
use braid_model::BraidConfig;

impl RegistryHandle {
    pub fn learn_matches(&self, matches: Vec<RepoMatch>) {
        let _ = self.tx.send(RegistryMsg::LearnMatches { matches });
    }

    /// Configuration + discovery seam for the blocking path validation (H-006).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable or the handler
    /// rejected the request.
    pub async fn validation_deps(&self) -> Result<(BraidConfig, RepoDiscovery)> {
        self.call(|reply| RegistryMsg::ValidationDeps { reply })
            .await
    }

    /// Focuses a terminal-backed session through the configured terminal's
    /// driver (M57 T1/T2); the spawns run on the effects executor and the
    /// reply carries the honest-state focus report. M209 T2: a `remote_host`
    /// address resolves the local `ssh <host>` tab through the M53 sweep
    /// instead of a caller-known tty/pid.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry actor is unavailable, the target
    /// is unaddressable (`E3004`), the configured terminal is unknown
    /// (`E3003`) or both the session raise and its fallback failed
    /// (`E5001`).
    pub async fn focus_terminal(
        &self,
        tty: Option<String>,
        pid: Option<u32>,
        remote_host: Option<String>,
    ) -> Result<braid_platform::terminal::FocusReport> {
        self.call(|reply| RegistryMsg::FocusTerminal {
            tty,
            pid,
            remote_host,
            reply,
        })
        .await?
        .map_err(|err| anyhow::anyhow!(err))
    }
}
