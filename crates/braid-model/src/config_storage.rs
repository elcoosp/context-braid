//! The `[storage]` config section (M156 T1, `docs/milestones/M156.md`):
//! the retention/cleanup policies ("keep N days / N GB / applied-only"),
//! the janitor's cadence and the cleanup undo window. Split from
//! `config_v2.rs` by the M1 A3 source-file budget (the M96 slice-3
//! convention); the semantics are unchanged and the type stays reachable
//! as `crate::config_v2::StorageV2`.

use serde::{Deserialize, Serialize};

/// The enabled default (`true` — the janitor's bounded auto pass, the
/// same default the M153 capture section uses).
const fn default_true() -> bool {
    true
}

/// `[storage]` in v2 — M156 T1 (`docs/milestones/M156.md`): "policies
/// (keep N days / N GB / applied-only)" for the artifact store, the
/// janitor's cadence and the cleanup undo window. The janitor is on by
/// default but its auto pass only ever touches settled artifacts
/// (`applied`/`discarded`) past the retention horizon plus orphan-blob
/// repair — A1's consent gate lives in the decision core, not in config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageV2 {
    /// Run the M156 janitor pass on the configured cadence. Defaults
    /// **on** — the auto pass is bounded to the settled-artifact horizon
    /// and stages every artifact delete into the undo window (INV-12).
    #[serde(default = "default_true")]
    pub janitor_enabled: bool,
    /// Seconds between janitor passes (bounded: at least one minute).
    #[serde(default = "default_janitor_interval_secs")]
    pub interval_secs: u64,
    /// Auto-clean applied artifacts older than this many days (T1 "keep
    /// N days"; `0` keeps everything by age).
    #[serde(default = "default_artifacts_keep_days")]
    pub artifacts_keep_days: u32,
    /// The artifact-store quota in MB (T1 "keep N GB"; `0` = unlimited).
    #[serde(default)]
    pub artifacts_max_total_mb: u32,
    /// Only settled artifacts (`applied`/`discarded`) join the janitor's
    /// plan; `false` widens the plan with consent-gated unapplied items
    /// (A1 keeps them behind consent either way).
    #[serde(default = "default_true")]
    pub artifacts_applied_only: bool,
    /// The cleanup undo window in seconds (T1 "undo window"): staged
    /// deletes stay restorable for this long before the janitor purges
    /// them. Bounded to a week.
    #[serde(default = "default_undo_window_secs")]
    pub undo_window_secs: u64,
}

/// The M156 janitor default interval: one hour.
const fn default_janitor_interval_secs() -> u64 {
    3600
}

/// The M156 retention horizon default: 30 days.
const fn default_artifacts_keep_days() -> u32 {
    30
}

/// The M156 undo window default: one hour.
const fn default_undo_window_secs() -> u64 {
    3600
}

impl Default for StorageV2 {
    fn default() -> Self {
        Self {
            janitor_enabled: true,
            interval_secs: default_janitor_interval_secs(),
            artifacts_keep_days: default_artifacts_keep_days(),
            artifacts_max_total_mb: 0,
            artifacts_applied_only: true,
            undo_window_secs: default_undo_window_secs(),
        }
    }
}

impl StorageV2 {
    /// Validates the section (T2): the cadence and the undo window stay
    /// inside their mandatory bounds.
    ///
    /// # Errors
    ///
    /// A message naming the offending field when a bound is violated.
    pub fn validate(&self) -> Result<(), String> {
        const MIN_INTERVAL_SECS: u64 = 60;
        const MAX_UNDO_WINDOW_SECS: u64 = 7 * 24 * 3600;
        if self.interval_secs < MIN_INTERVAL_SECS {
            return Err(format!(
                "storage.interval_secs: must be at least {MIN_INTERVAL_SECS}"
            ));
        }
        if self.undo_window_secs == 0 || self.undo_window_secs > MAX_UNDO_WINDOW_SECS {
            return Err(format!(
                "storage.undo_window_secs: must be 1..={MAX_UNDO_WINDOW_SECS}"
            ));
        }
        Ok(())
    }

    /// The cleanup-planner policy this section projects (`docs/milestones/M156.md`
    /// T1's "keep N days / N GB / applied-only"); the logs and cache caps
    /// are filled by the daemon from their owning sections (M15/M109).
    #[must_use]
    pub fn cleanup_policy(&self) -> crate::storage_policy::StoragePolicy {
        crate::storage_policy::StoragePolicy {
            artifacts_keep_days: self.artifacts_keep_days,
            artifacts_max_total_bytes: u64::from(self.artifacts_max_total_mb) * 1024 * 1024,
            artifacts_applied_only: self.artifacts_applied_only,
            logs_max_total_bytes: 0,
            cache_cap_bytes: 0,
        }
    }
}
