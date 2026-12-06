//! Bounded session caches keyed by the stable tab identity (M13 T1,
//! `docs/milestones/M13.md`): every per-tab map is TTL'd, LRU-capped and
//! keyed by [`TabKey`] = `{browser, profile, window, tab, session_epoch}`, so
//! tab-id reuse after a browser restart (epoch bump) can never inherit stale
//! bookkeeping (A3) and 24 h of churn leaves memory flat (A1, INV-13).
//!
//! The LRU core is a stamp-ordered queue over a `HashMap` — O(1) amortized
//! insert/lookup, no `unsafe`, no dependencies — and the caches are pure:
//! no clock and no I/O, so the policy is unit-testable (M0 H-071 style).

use braid_store::BindingKey;
use std::collections::{HashMap, VecDeque};

/// Profile placeholder the daemon assigns until per-browser profile
/// reporting lands (M46 browser identity); part of [`TabKey`] from day one
/// so the key shape never changes again.
pub const DEFAULT_PROFILE: &str = "default";

/// Stable per-tab identity (M13 T1). The `session_epoch` increments on every
/// detected browser restart, detaching all bookkeeping of the previous
/// browser session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TabKey {
    pub browser: String,
    pub profile: String,
    pub window_id: i64,
    pub tab_id: i64,
    pub session_epoch: u64,
}

impl TabKey {
    /// Builds a tab key for the default profile.
    #[must_use]
    pub fn new(browser: &str, window_id: i64, tab_id: i64, session_epoch: u64) -> Self {
        Self {
            browser: browser.to_string(),
            profile: DEFAULT_PROFILE.to_string(),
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

    /// The durable notification-dedup id for one alert of this tab
    /// (H-047/H-071, M13 A2): `(tab, session, turn, kind)` as one string so
    /// the store can key it and a rehydrated daemon suppresses re-notify.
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

    /// The durable notification-dedup id for one coding-agent task alert
    /// (M43 T3): `(tab, session, task, kind)` — the sticky lifecycle alerts
    /// at most once per phase entry (INV-14), like the turn-scoped id.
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

    /// The stable turn id for one turn epoch (M40 T3): the alert-dedup
    /// tuple minus the kind, so analytics can join turns to alerts (H-071)
    /// and a rehydrated daemon keeps ids stable across restarts.
    #[must_use]
    pub fn turn_id(&self, turn_epoch: u64) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.browser, self.profile, self.window_id, self.tab_id, self.session_epoch, turn_epoch
        )
    }
}

/// Per-tab session bookkeeping that used to live in five parallel maps
/// (`seen_tabs`, `working_since`, `confirmed_working`, `turn_epoch`).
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
    /// M37 T4: the open blind streak — `(adapter_id, anchored_at_ms)` —
    /// while consecutive reports for the same adapter stay `Blind`.
    /// `None` whenever a report is healthy or the adapter changes.
    pub blind_streak: Option<(String, u64)>,
    /// M38 T2 (`docs/milestones/M38.md`): the per-tab revalidation machine.
    /// Every `sync_tabs` claim is fed through it as `Reported` evidence;
    /// its view (shared spec + vectors with the extension twin) is what the
    /// daemon stores and decides on. Lives inside the bounded session cache
    /// so eviction bounds the machine set too (INV-13).
    pub machine: braid_model::status_machine::StatusMachineV2,
    /// M43 T1/T3: the per-tab long-running task machine (shared spec +
    /// vectors with the extension twin); its phase entries raise the task
    /// alerts. Bounded by the same session cache (INV-13).
    pub task_machine: braid_model::task_machine::TaskMachineV1,
}

/// Maps the wire task phase (M43 T1) onto the task machine's grammar — the
/// daemon-side twin of the extension's wire projection.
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

/// A minimal LRU cache: `HashMap` for storage, a stamp-ordered queue for
/// eviction order. Stale queue entries (superseded stamps) are skipped and
/// compacted when the queue grows past `4 × cap`, keeping memory bounded
/// under churn (INV-13).
struct LruCache<K, V> {
    map: HashMap<K, (V, u64)>,
    order: VecDeque<(K, u64)>,
    cap: usize,
    next_stamp: u64,
}

impl<K: Clone + Eq + std::hash::Hash, V> LruCache<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(1),
            next_stamp: 0,
        }
    }

    /// Inserts (or refreshes) an entry and returns the previous value.
    fn insert(&mut self, key: K, value: V) -> Option<V> {
        let stamp = self.next_stamp;
        self.next_stamp = self.next_stamp.wrapping_add(1);
        self.order.push_back((key.clone(), stamp));
        let previous = self.map.insert(key, (value, stamp)).map(|(old, _)| old);
        self.compact();
        previous
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.refresh(key);
        self.compact();
        self.map.get_mut(key).map(|(value, _)| value)
    }

    /// Refreshes an entry's stamp (present entries only).
    fn refresh(&mut self, key: &K) {
        if let Some((_, stamp)) = self.map.get_mut(key) {
            let fresh = self.next_stamp;
            self.next_stamp = self.next_stamp.wrapping_add(1);
            *stamp = fresh;
            self.order.push_back((key.clone(), fresh));
        }
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        self.map.remove(key).map(|(value, _)| value)
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Evicts the least-recently-stamped entry once over cap.
    fn compact(&mut self) {
        while self.map.len() > self.cap {
            let evicted = self.order.pop_front().and_then(|(key, stamp)| {
                if self
                    .map
                    .get(&key)
                    .is_some_and(|(_, current)| *current == stamp)
                {
                    self.map.remove(&key)
                } else {
                    None
                }
            });
            if evicted.is_none() && self.order.is_empty() {
                // Defensive: a queue without any live entry can only happen
                // through stamp aliasing after 2^64 refreshes; fall back to
                // arbitrary eviction instead of looping forever.
                if let Some(key) = self.map.keys().next().cloned() {
                    self.map.remove(&key);
                }
            }
        }
        if self.order.len() > self.cap.saturating_mul(4) {
            self.order.retain(|(key, stamp)| {
                self.map
                    .get(key)
                    .is_some_and(|(_, current)| *current == *stamp)
            });
        }
    }

    fn retain(&mut self, keep: impl Fn(&K, &V) -> bool) {
        self.map.retain(|key, (value, _)| keep(key, value));
        self.order.retain(|(key, stamp)| {
            self.map
                .get(key)
                .is_some_and(|(_, current)| *current == *stamp)
        });
    }

    fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.map.iter().map(|(key, (value, _))| (key, value))
    }
}

/// How long a tab entry survives without a fresh `sync_tabs` — shared with
/// the tab map's TTL (INV-13).
pub const TAB_TTL_MS: u64 = 180_000;
/// Hard cap for the per-tab session cache (M13 T1).
pub const SESSIONS_CAP: usize = 1_024;
/// Hard cap for the alert-dedup set (H-021, M13 T1).
pub const ALERTS_CAP: usize = 4_096;
/// Hard cap for the persisted-binding mirror (H-021, M13 T1).
pub const BINDINGS_CAP: usize = 1_024;
/// Retention for durable notification dedup ids: a rehydrated daemon never
/// re-notifies a turn seen within this window (M13 A2).
pub const DEDUP_RETENTION_MS: u64 = 24 * 60 * 60 * 1000;

/// TTL + LRU cache of per-tab sessions keyed by [`TabKey`].
pub struct TabSessionCache {
    inner: LruCache<TabKey, TabSession>,
}

impl Default for TabSessionCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TabSessionCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: LruCache::new(SESSIONS_CAP),
        }
    }

    /// Inserts or refreshes a session's `last_seen` (returns nothing; read
    /// back with [`Self::edit`], which is `Some` immediately after).
    pub fn touch(&mut self, key: &TabKey, now_ms: u64) {
        let session = self.inner.map.get(key).map_or_else(
            || TabSession {
                first_seen_ms: now_ms,
                last_seen_ms: now_ms,
                working_since_ms: None,
                confirmed_working: false,
                turn_epoch: 0,
                blind_streak: None,
                machine: braid_model::status_machine::StatusMachineV2::new(),
                task_machine: braid_model::task_machine::TaskMachineV1::new(),
            },
            |(session, _)| {
                let mut session = session.clone();
                session.last_seen_ms = now_ms;
                session
            },
        );
        self.inner.insert(key.clone(), session);
    }

    /// Reads a session without refreshing recency.
    #[must_use]
    pub fn peek(&self, key: &TabKey) -> Option<&TabSession> {
        self.inner.map.get(key).map(|(session, _)| session)
    }

    /// Read-write access that refreshes recency.
    pub fn edit(&mut self, key: &TabKey) -> Option<&mut TabSession> {
        self.inner.get_mut(key)
    }
    /// Evicts one tab (tab expiry or `tab.closed`).
    pub fn evict(&mut self, key: &TabKey) {
        let _ = self.inner.remove(key); // unconditional eviction; nothing to handle.
    }

    /// Drops every entry of one browser (restart boundary, M13 A3).
    pub fn evict_browser(&mut self, browser: &str) {
        self.inner.retain(|key, _| key.browser != browser);
    }

    /// Drops entries unseen since `now - ttl` and returns the evicted keys.
    pub fn expire(&mut self, now_ms: u64, ttl_ms: u64) -> Vec<TabKey> {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        let expired: Vec<TabKey> = self
            .inner
            .iter()
            .filter(|(_, session)| session.last_seen_ms < cutoff)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &expired {
            let _ = self.inner.remove(key); // unconditional eviction; nothing to handle.
        }
        expired
    }

    /// Whether the browser has any live session (seen within `ttl_ms`).
    #[must_use]
    pub fn browser_has_live_sessions(&self, browser: &str, now_ms: u64, ttl_ms: u64) -> bool {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        self.inner
            .iter()
            .any(|(key, session)| key.browser == browser && session.last_seen_ms >= cutoff)
    }

    /// Live `(window_id, tab_id)` pairs of one browser (restart detection).
    #[must_use]
    pub fn browser_live_tab_ids(
        &self,
        browser: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> std::collections::HashSet<(i64, i64)> {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        self.inner
            .iter()
            .filter(|(key, session)| {
                key.browser == browser
                    && key.profile == DEFAULT_PROFILE
                    && session.last_seen_ms >= cutoff
            })
            .map(|(key, _)| (key.window_id, key.tab_id))
            .collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

/// Bounded set of notification dedup ids with their first-seen timestamps
/// (M13 T2: the in-memory half of restart-surviving dedup).
pub struct AlertDedup {
    inner: LruCache<String, u64>,
}

impl Default for AlertDedup {
    fn default() -> Self {
        Self::new()
    }
}

impl AlertDedup {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: LruCache::new(ALERTS_CAP),
        }
    }

    /// Records a dedup id; `true` when it was fresh (exactly-once, INV-14).
    pub fn insert(&mut self, dedup_id: String, now_ms: u64) -> bool {
        let fresh = !self.inner.map.contains_key(&dedup_id);
        self.inner.insert(dedup_id, now_ms);
        fresh
    }

    /// Drops ids first seen before `now - retention` (M13 rehydrate window).
    pub fn expire(&mut self, now_ms: u64, retention_ms: u64) {
        let cutoff = now_ms.saturating_sub(retention_ms);
        self.inner.retain(|_, seen| *seen >= cutoff);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

/// Bounded LRU mirror of the persisted tab→repo bindings (M13 T2).
pub struct BindingCache {
    inner: LruCache<TabKey, (String, u64)>,
}

impl Default for BindingCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BindingCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: LruCache::new(BINDINGS_CAP),
        }
    }

    /// Learns (or refreshes) a binding. A binding under a *new* session epoch
    /// supersedes any older-epoch entry for the same tab id (M13 A3: the
    /// flattened view then stays unique and deterministic per
    /// `(browser, window, tab)`).
    pub fn learn(&mut self, key: TabKey, repo: String, updated_ms: u64) {
        self.inner.map.retain(|existing, _| {
            existing.browser != key.browser
                || existing.profile != key.profile
                || existing.window_id != key.window_id
                || existing.tab_id != key.tab_id
                || existing.session_epoch == key.session_epoch
        });
        self.inner.insert(key, (repo, updated_ms));
    }

    /// Reads the bound repo for a tab identity.
    #[must_use]
    pub fn lookup(&self, key: &TabKey) -> Option<&str> {
        self.inner.map.get(key).map(|(repo, _)| repo.0.as_str())
    }

    /// Drops one tab's binding (`tab.closed`).
    pub fn evict(&mut self, key: &TabKey) {
        let _ = self.inner.remove(key); // unconditional eviction; nothing to handle.
    }

    /// Drops every binding of one browser (restart boundary, M13 A3).
    pub fn evict_browser(&mut self, browser: &str) {
        self.inner.retain(|key, _| key.browser != browser);
    }

    /// The flattened `(browser, window, tab) → repo` view the matching engine
    /// consumes; old-epoch entries are unreachable by construction.
    #[must_use]
    pub fn flat_map(&self) -> HashMap<(String, i64, i64), String> {
        self.inner
            .iter()
            .map(|(key, (repo, _))| {
                (
                    (key.browser.clone(), key.window_id, key.tab_id),
                    repo.clone(),
                )
            })
            .collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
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
