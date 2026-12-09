//! Bounded session caches keyed by the stable tab identity (M13 T1): every ! per-tab map is TTL'd, LRU-capped and keyed by [`TabKey`] (browser, profile, ! per-tab maps are TTL'd, LRU-capped and keyed by ! `(browser, profile, window, tab, session_epoch)`, so tab-id reuse after a ! restart never inherits stale bookkeeping (A3); churn leaves memory flat.

use braid_store::BindingKey;

pub use crate::session_caches::{
    ALERTS_CAP, AlertDedup, BINDINGS_CAP, BindingCache, DEDUP_RETENTION_MS, SESSIONS_CAP,
    TAB_TTL_MS, TabSessionCache,
};

/// Profile placeholder for pre-M46 peers; canonical in `braid-proto` (M46 T1).
pub const DEFAULT_PROFILE: &str = braid_proto::DEFAULT_PROFILE_ID;

/// Stable per-tab identity (M13 T1); `session_epoch` bumps on restarts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TabKey {
    pub browser: String,
    pub profile: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub session_epoch: u64,
}

impl TabKey {
    #[must_use]
    pub fn new(browser: &str, window_id: i64, tab_id: i64, session_epoch: u64) -> Self {
        Self::with_profile(browser, DEFAULT_PROFILE, window_id, tab_id, session_epoch)
    }

    /// Builds a tab key for an explicit profile (M46 T2).
    #[must_use]
    pub fn with_profile(
        browser: &str,
        profile: &str,
        window_id: i64,
        tab_id: i64,
        session_epoch: u64,
    ) -> Self {
        Self {
            browser: browser.to_string(),
            profile: profile.to_string(),
            window_id,
            tab_id,
            session_epoch,
        }
    }

    /// The durable binding key this identity maps to (M13 T2).
    #[must_use]
    pub fn to_binding_key(&self) -> BindingKey {
        BindingKey {
            browser: self.browser.clone(),
            profile: self.profile.clone(),
            window_id: self.window_id,
            tab_id: self.tab_id,
            session_epoch: self.session_epoch,
        }
    }

    /// The durable alert dedup id: `(tab, session, turn, kind)` (H-047).
    #[must_use]
    pub fn alert_dedup_id(&self, turn_epoch: u64, kind: u8) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.browser,
            self.profile,
            self.window_id,
            self.tab_id,
            self.session_epoch,
            turn_epoch,
            kind
        )
    }

    /// The durable task-alert dedup id: `(tab, session, task, kind)` (M43).
    #[must_use]
    pub fn task_alert_dedup_id(&self, task_id: &str, kind: u8) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.browser,
            self.profile,
            self.window_id,
            self.tab_id,
            self.session_epoch,
            task_id,
            kind
        )
    }

    /// The stable turn id for one turn epoch (M40 T3).
    #[must_use]
    pub fn turn_id(&self, turn_epoch: u64) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.browser, self.profile, self.window_id, self.tab_id, self.session_epoch, turn_epoch
        )
    }
}

/// Per-tab session bookkeeping (ex-five parallel maps).
#[derive(Debug, Clone)]
pub struct TabSession {
    /// First `sync_tabs` observation of this identity (epoch-scoped).
    pub first_seen_ms: u64,
    /// Last observation; drives the 180 s TTL eviction.
    pub last_seen_ms: u64,
    /// Start of the current unconfirmed `Working` streak, if any.
    pub working_since_ms: Option<u64>,
    /// Whether the working window has been confirmed (≥ `min_working_ms`).
    pub confirmed_working: bool,
    /// Number of confirmed turns completed for this tab (H-071).
    pub turn_epoch: u64,
    /// M37 T4: the open blind streak — `(adapter_id, anchored_at_ms)`.
    pub blind_streak: Option<(String, u64)>,
    /// M38 T2: the per-tab revalidation machine (shared spec + vectors;
    pub machine: braid_model::status_machine::StatusMachineV2,
    /// M43 T1/T3: the per-tab task machine (phase entries raise task alerts).
    pub task_machine: braid_model::task_machine::TaskMachineV1,
}

/// Maps the wire task phase (M43 T1) onto the machine grammar.
#[must_use]
pub fn task_phase_from_wire(phase: braid_model::TaskPhase) -> braid_model::task_machine::TaskPhase {
    match phase {
        braid_model::TaskPhase::Queued => braid_model::task_machine::TaskPhase::Queued,
        braid_model::TaskPhase::Running => braid_model::task_machine::TaskPhase::Running,
        braid_model::TaskPhase::WaitingReview => {
            braid_model::task_machine::TaskPhase::WaitingReview
        }
        braid_model::TaskPhase::PrOpened => braid_model::task_machine::TaskPhase::PrOpened,
        braid_model::TaskPhase::Failed => braid_model::task_machine::TaskPhase::Failed,
    }
}

/// Maps a wire (v1) status onto the machine's observation grammar.
#[must_use]
pub fn observed_from_v1(
    status: braid_model::AgentStatus,
) -> braid_model::status_machine::ObservedStatus {
    use braid_model::status_machine::ObservedStatus;
    match status {
        braid_model::AgentStatus::Idle => ObservedStatus::Idle,
        braid_model::AgentStatus::Working => ObservedStatus::Working,
        braid_model::AgentStatus::NeedsAttention => ObservedStatus::NeedsAttention,
        braid_model::AgentStatus::Completed => ObservedStatus::Completed,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ALERTS_CAP, AlertDedup, BindingCache, SESSIONS_CAP, TAB_TTL_MS, TabKey, TabSessionCache,
    };

    #[test]
    fn session_cache_evicts_lru_and_ttl() {
        let mut cache = TabSessionCache::new();
        for tab in 0..SESSIONS_CAP {
            let key = TabKey::new("brave", 1, i64::try_from(tab).unwrap_or(0), 0);
            cache.touch(&key, 100);
        }
        assert_eq!(cache.len(), SESSIONS_CAP, "at cap");
        // Touch the oldest, then insert one: the second-oldest is evicted.
        let oldest = TabKey::new("brave", 1, 0, 0);
        cache.touch(&oldest, 101);
        cache.touch(
            &TabKey::new("brave", 1, i64::try_from(SESSIONS_CAP).unwrap_or(0), 0),
            102,
        );
        assert!(cache.peek(&oldest).is_some(), "recently touched survives");
        assert_eq!(cache.len(), SESSIONS_CAP, "cap enforced by LRU");

        // TTL expiry drops only stale entries and reports them.
        let expired = cache.expire(102 + TAB_TTL_MS + 1, TAB_TTL_MS);
        assert_eq!(
            expired.len(),
            SESSIONS_CAP,
            "every entry predates the cutoff"
        );
        assert!(cache.is_empty());
    }

    #[test]
    fn session_cache_epoch_scope_isolates_reused_ids() {
        let mut cache = TabSessionCache::new();
        let old = TabKey::new("brave", 1, 5, 0);
        let fresh = TabKey::new("brave", 1, 5, 1);
        cache.touch(&old, 10);
        if let Some(session) = cache.edit(&old) {
            session.turn_epoch = 7;
        }
        assert_eq!(
            cache.peek(&fresh).map(|s| s.turn_epoch),
            None,
            "A3: a reused tab id under a new session epoch starts clean"
        );
        cache.touch(&fresh, 20);
        assert_eq!(cache.len(), 2, "both epochs coexist until eviction");
        cache.evict_browser("brave");
        assert!(cache.is_empty(), "restart boundary drops the whole browser");
    }

    #[test]
    fn alert_dedup_is_bounded_and_expires() {
        let mut dedup = AlertDedup::new();
        for turn in 0..(ALERTS_CAP + 64) {
            let id = format!("brave|default|1|1|0|{turn}|1");
            assert!(
                dedup.insert(id, u64::try_from(turn).unwrap_or(0)),
                "fresh id"
            );
        }
        assert!(dedup.len() <= ALERTS_CAP, "cap enforced: {}", dedup.len());
        dedup.expire(10_000, 5_000);
        assert!(dedup.is_empty(), "retention window expired everything");
    }

    #[test]
    fn binding_cache_flattens_and_evicts_by_browser() {
        let mut cache = BindingCache::new();
        cache.learn(TabKey::new("brave", 1, 5, 0), "alpha".into(), 1);
        cache.learn(TabKey::new("brave", 1, 5, 1), "beta".into(), 2);
        let flat = cache.flat_map();
        assert_eq!(
            flat.get(&("brave".into(), 1, 5)),
            Some(&"beta".into()),
            "the current-epoch binding wins the flattened view"
        );
        cache.evict_browser("brave");
        assert!(cache.is_empty());
    }
}
