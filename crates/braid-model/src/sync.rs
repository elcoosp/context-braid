//! The M207 sync domain model (`docs/milestones/M207.md`): the pure,
//! transport-free types the multi-Mac sync engine replicates — vector
//! clocks, the syncable category catalogue and the conflict-free
//! last-writer-wins record merge.
//!
//! > **T1.** Device pairing via QR/short code with Noise/mTLS; Bonjour
//! > discovery; conflict-free replication for settings, bindings,
//! > prompts, rules (CRDT or last-writer-wins by key with vector
//! > clocks).
//! > **T2.** Explicit scopes: never sync sessions, artifacts or logs;
//! > per-category toggles; revoke devices.
//!
//! This module is pure domain: it must never depend on the Tokio
//! runtime or Apple frameworks (the crate boundary from
//! `docs/milestones/M1.md`). The daemon's sync engine
//! (`crates/braid-daemon/src/sync/`) wraps it with pairing, the
//! encrypted transport and the store-backed anti-entropy loop.
//!
//! ## Replication semantics (T1: "LWW by key with vector clocks")
//!
//! Every record carries the writer's [`VectorClock`]. Two records for
//! the same key order by their clocks: dominance decides; concurrent
//! clocks (neither dominates) fall back to the deterministic
//! `(updated_ms, device)` tiebreak — later write wins, and a clock-skip
//! tie resolves to the lexicographically greater device id. Both Macs
//! apply the same total order, so they converge (M207 A1) regardless of
//! wall-clock skew (T3) and duplicated frames (T3: merges are
//! idempotent).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The syncable scope catalogue (T2: "never sync sessions, artifacts or
/// logs"). Exactly four categories exist — sessions, artifacts and logs
/// have no sync category at all, so they are unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncCategory {
    /// The layered configuration's user values (`settings`).
    Settings,
    /// The learned repo bindings (`bindings`).
    Bindings,
    /// The prompt library entries (`prompts`).
    Prompts,
    /// The rules-engine definitions (`rules`).
    Rules,
}

impl SyncCategory {
    /// Every syncable category (T2's explicit scope list, in
    /// catalogue order).
    #[must_use]
    pub fn syncable() -> [SyncCategory; 4] {
        [
            SyncCategory::Settings,
            SyncCategory::Bindings,
            SyncCategory::Prompts,
            SyncCategory::Rules,
        ]
    }

    /// The stable wire/store name for this category.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Bindings => "bindings",
            Self::Prompts => "prompts",
            Self::Rules => "rules",
        }
    }

    /// Parses a store/wire name back into a category; `None` for an
    /// unknown name (forward-compatible, never a panic).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "settings" => Self::Settings,
            "bindings" => Self::Bindings,
            "prompts" => Self::Prompts,
            "rules" => Self::Rules,
            _ => return None,
        })
    }
}

/// A per-device monotonic counter set (T1: "vector clocks"). Device ids
/// are opaque strings; the map is total per record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct VectorClock(BTreeMap<String, u64>);

impl VectorClock {
    /// A clock with one device at `counter`.
    #[must_use]
    pub fn new(device: &str, counter: u64) -> Self {
        Self(BTreeMap::from([(device.to_string(), counter)]))
    }

    /// Bumps `device`'s counter (monotonic; the writer's own device).
    pub fn increment(&mut self, device: &str) {
        let counter = self.0.entry(device.to_string()).or_insert(0);
        *counter = counter.saturating_add(1);
    }

    /// The counter for `device` (0 when absent).
    #[must_use]
    pub fn counter_of(&self, device: &str) -> u64 {
        self.0.get(device).copied().unwrap_or(0)
    }

    /// The element-wise maximum of both clocks (the merged causal
    /// history both Macs agree on after a round).
    #[must_use]
    pub fn merged(&self, other: &VectorClock) -> VectorClock {
        let mut merged = self.0.clone();
        for (device, counter) in &other.0 {
            let entry = merged.entry(device.clone()).or_insert(0);
            *entry = (*entry).max(*counter);
        }
        VectorClock(merged)
    }

    /// Whether this clock dominates `other` (every counter ≥ and at
    /// least one > — `other` is causally before or equal).
    #[must_use]
    pub fn dominates(&self, other: &VectorClock) -> bool {
        let mut strictly_greater = false;
        for (device, counter) in &other.0 {
            let own = self.counter_of(device);
            if own < *counter {
                return false;
            }
            strictly_greater |= own > *counter;
        }
        strictly_greater
            || self
                .0
                .keys()
                .any(|device| other.counter_of(device) == 0 && self.counter_of(device) > 0)
    }

    /// Whether neither clock dominates the other (concurrent writes —
    /// the LWW tiebreak decides).
    #[must_use]
    pub fn concurrent(&self, other: &VectorClock) -> bool {
        !self.dominates(other) && !other.dominates(self)
    }

    /// The devices in the clock's causal history.
    pub fn devices(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// One replicated key/value record (T1: "last-writer-wins by key"): the
/// value is category-shaped JSON, the clock is the writer's history,
/// `device` is the last writer, `updated_ms` the writer's timestamp at
/// the change (T3: skew is fine — clocks order causally, the tiebreak
/// only needs a deterministic order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncRecord {
    /// The syncable category this record belongs to.
    pub category: SyncCategory,
    /// The key within the category (unique per category).
    pub key: String,
    /// The category-shaped JSON value.
    pub value: serde_json::Value,
    /// The writer's causal history.
    pub clock: VectorClock,
    /// The device id of the last writer.
    pub device: String,
    /// The writer's epoch-ms at the change.
    pub updated_ms: u64,
}

/// The deterministic outcome of merging two versions of one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeWinner {
    /// The local record wins (it dominates, or the tiebreak favours it).
    Local,
    /// The remote record wins (it dominates, or the tiebreak favours it).
    Remote,
}

/// Merges two versions of one key (T1: LWW by key with vector clocks):
/// clock dominance decides; concurrent clocks fall back to the
/// `(updated_ms, device)` tiebreak — later write wins, ties resolve to
/// the lexicographically greater device id. Deterministic on both Macs
/// (A1), skew-tolerant (T3), and idempotent for duplicated frames (T3).
#[must_use]
pub fn merge_records(local: &SyncRecord, remote: &SyncRecord) -> MergeWinner {
    if local.clock.dominates(&remote.clock) {
        return MergeWinner::Local;
    }
    if remote.clock.dominates(&local.clock) {
        return MergeWinner::Remote;
    }
    // Concurrent writes (T3's hard case): later write wins; equal
    // timestamps resolve to the lexicographically greater device id so
    // both Macs pick the same winner without communicating again.
    match remote.updated_ms.cmp(&local.updated_ms) {
        std::cmp::Ordering::Greater => MergeWinner::Remote,
        std::cmp::Ordering::Less => MergeWinner::Local,
        std::cmp::Ordering::Equal => {
            if remote.device > local.device {
                MergeWinner::Remote
            } else {
                MergeWinner::Local
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Builds a record for `device` at `counter`/`updated_ms`.
    fn record(device: &str, counter: u64, updated_ms: u64, value: &str) -> SyncRecord {
        SyncRecord {
            category: SyncCategory::Settings,
            key: "editor".to_string(),
            value: json!(value),
            clock: VectorClock::new(device, counter),
            device: device.to_string(),
            updated_ms,
        }
    }

    #[test]
    fn dominance_orders_causal_histories() {
        let mut local = VectorClock::new("a", 1);
        local.increment("a");
        let remote = VectorClock::new("a", 1);
        assert!(local.dominates(&remote));
        assert!(!remote.dominates(&local));
        assert!(!local.concurrent(&remote));
        assert!(
            VectorClock::new("a", 1).concurrent(&VectorClock::new("b", 1)),
            "independent devices are concurrent"
        );
    }

    #[test]
    fn merged_clock_is_the_elementwise_max() {
        let mut local = VectorClock::new("a", 2);
        local.increment("a");
        let remote = VectorClock::new("b", 3);
        let merged = local.merged(&remote);
        assert_eq!(merged.counter_of("a"), 3);
        assert_eq!(merged.counter_of("b"), 3);
    }

    #[test]
    fn merge_prefers_dominance_over_timestamps() {
        // A dominates (it has observed b's write) but its timestamp is
        // older: dominance wins.
        let mut local = record("a", 1, 100, "old");
        local.clock.increment("a");
        local.clock.increment("b");
        let remote = record("b", 1, 999, "new");
        assert_eq!(merge_records(&local, &remote), MergeWinner::Local);
    }

    #[test]
    fn concurrent_tiebreak_is_later_write_then_device_id() {
        let local = record("a", 1, 500, "a-value");
        let remote = record("b", 1, 900, "b-value");
        assert_eq!(merge_records(&local, &remote), MergeWinner::Remote);

        let earlier = record("a", 1, 500, "a-value");
        let later_local = record("b", 1, 100, "b-value");
        assert_eq!(merge_records(&earlier, &later_local), MergeWinner::Local);

        // Equal timestamps: the lexicographically greater device id.
        let tie_a = record("a", 1, 700, "a-value");
        let tie_b = record("b", 1, 700, "b-value");
        assert_eq!(merge_records(&tie_a, &tie_b), MergeWinner::Remote);
        assert_eq!(merge_records(&tie_b, &tie_a), MergeWinner::Local);
    }

    #[test]
    fn category_catalogue_never_contains_sessions_or_logs() {
        // T2: sessions, artifacts and logs are unrepresentable — the
        // catalogue is closed over the four syncable categories.
        let catalogue = SyncCategory::syncable();
        assert_eq!(catalogue.len(), 4);
        assert!(SyncCategory::parse("sessions").is_none());
        assert!(SyncCategory::parse("artifacts").is_none());
        assert!(SyncCategory::parse("logs").is_none());
        assert_eq!(SyncCategory::parse("rules"), Some(SyncCategory::Rules));
    }
}
