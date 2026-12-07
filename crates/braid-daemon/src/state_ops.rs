//! Mechanical split (the M1 A3 budget convention — `state_timing.rs` and
//! `actors/registry_asp.rs` precedents): the durable-mirror op builders of
//! [`DaemonState`] moved verbatim out of `state.rs` so both files stay
//! under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). Public paths are unchanged.

use crate::state::{BROWSER_EPOCHS_KEY, DaemonState};
use braid_store::WriteOp;
use std::collections::HashMap;

impl DaemonState {
    /// The epoch-map write op for the current epochs (persisted on bump).
    #[must_use]
    pub fn browser_epochs_op(&self) -> WriteOp {
        let map: HashMap<String, u64> = self
            .browser_epochs
            .iter()
            .map(|((browser, profile), epoch)| (format!("{browser}|{profile}"), *epoch))
            .collect();
        WriteOp::SetSetting {
            key: BROWSER_EPOCHS_KEY.to_string(),
            value: serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_string()),
        }
    }

    /// The durable mirror ops for a mute toggle (M13 T2).
    #[must_use]
    pub fn mute_ops(&self, repo: &str, now: u64) -> Vec<WriteOp> {
        match self.muted_until_ms.get(repo) {
            Some(&until) if until > now => vec![WriteOp::SetMute {
                repo: repo.to_string(),
                until_ms: until,
            }],
            _ => vec![WriteOp::ClearMute {
                repo: repo.to_string(),
            }],
        }
    }
}
