//! Mechanical M1 A3 split: the scanner/peer-audit/persist methods of
//! [`RegistryHandle`] moved verbatim out of `actors/daemon.rs` so both files
//! stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). The public API is unchanged:
//! inherent `impl` blocks may live anywhere in the crate.

use crate::actors::daemon::RegistryHandle;
use crate::actors::registry::RegistryMsg;
use crate::state::{PeerAudit, RepoScanner};
use anyhow::Result;

impl RegistryHandle {
    /// Swaps the repository scanner (H-026 test seam).
    pub fn set_scanner(&self, scanner: RepoScanner) {
        let _ = self.tx.send(RegistryMsg::SetScanner { scanner });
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
