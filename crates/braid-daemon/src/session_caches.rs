//! Mechanical M1 A3 split from `session.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `session.rs` re-exports these items.

use crate::session::{DEFAULT_PROFILE, TabKey, TabSession};
use std::collections::{HashMap, VecDeque};

/// A minimal LRU cache: `HashMap` for storage, a stamp-ordered queue for eviction order. Stale queue entries (superseded stamps) are skipped and compacted when the queue grows past `4 × cap`, keeping memory bounded under churn (INV-13).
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
pub const TAB_TTL_MS: u64 = 180_000;
/// Hard cap for the per-tab session cache (M13 T1).
pub const SESSIONS_CAP: usize = 1_024;
/// Hard cap for the alert-dedup set (H-021, M13 T1).
pub const ALERTS_CAP: usize = 4_096;
/// Hard cap for the persisted-binding mirror (H-021, M13 T1).
pub const BINDINGS_CAP: usize = 1_024;
/// Retention for durable notification dedup ids: a rehydrated daemon never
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

    #[must_use]
    pub fn peek(&self, key: &TabKey) -> Option<&TabSession> {
        self.inner.map.get(key).map(|(session, _)| session)
    }

    pub fn edit(&mut self, key: &TabKey) -> Option<&mut TabSession> {
        self.inner.get_mut(key)
    }
    pub fn evict(&mut self, key: &TabKey) {
        let _ = self.inner.remove(key); // unconditional eviction; nothing to handle.
    }

    /// Drops every entry of one browser (restart boundary, M13 A3).
    pub fn evict_browser(&mut self, browser: &str) {
        self.inner.retain(|key, _| key.browser != browser);
    }

    /// Drops every entry of one `(browser, profile)` identity (M46 T2).
    pub fn evict_browser_profile(&mut self, browser: &str, profile: &str) {
        self.inner
            .retain(|key, _| !(key.browser == browser && key.profile == profile));
    }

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

    #[must_use]
    pub fn browser_has_live_sessions(&self, browser: &str, now_ms: u64, ttl_ms: u64) -> bool {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        self.inner
            .iter()
            .any(|(key, session)| key.browser == browser && session.last_seen_ms >= cutoff)
    }

    #[must_use]
    pub fn browser_live_tab_ids(
        &self,
        browser: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> std::collections::HashSet<(i64, i64)> {
        self.browser_profile_live_tab_ids(browser, DEFAULT_PROFILE, now_ms, ttl_ms)
    }

    /// Profile-scoped [`TabSessionCache::browser_has_live_sessions`] (M46 A3).
    #[must_use]
    pub fn browser_profile_has_live_sessions(
        &self,
        browser: &str,
        profile: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> bool {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        self.inner.iter().any(|(key, session)| {
            key.browser == browser && key.profile == profile && session.last_seen_ms >= cutoff
        })
    }

    /// Profile-scoped [`TabSessionCache::browser_live_tab_ids`] (M46 A3).
    #[must_use]
    pub fn browser_profile_live_tab_ids(
        &self,
        browser: &str,
        profile: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> std::collections::HashSet<(i64, i64)> {
        let cutoff = now_ms.saturating_sub(ttl_ms);
        self.inner
            .iter()
            .filter(|(key, session)| {
                key.browser == browser && key.profile == profile && session.last_seen_ms >= cutoff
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

    /// Learns (or refreshes) a binding. A binding under a *new* session epoch supersedes any older-epoch entry for the same tab id (M13 A3: the flattened view then stays unique and deterministic per `(browser, window, tab)`).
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

    /// Drops every binding of one `(browser, profile)` identity (M46 T2).
    pub fn evict_browser_profile(&mut self, browser: &str, profile: &str) {
        self.inner
            .retain(|key, _| !(key.browser == browser && key.profile == profile));
    }

    /// The flattened `(browser, window, tab) → repo` view the matching engine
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

    /// The M69 recency view (T1, `docs/milestones/M69.md`): repo name →
    /// the newest binding update seen for it — the "recency of repo
    /// activity" input for the matching engine's decay bump.
    #[must_use]
    pub fn repo_activity(&self) -> std::collections::BTreeMap<String, u64> {
        let mut activity: std::collections::BTreeMap<String, u64> =
            std::collections::BTreeMap::new();
        for (_, (repo, updated_ms)) in self.inner.iter() {
            let slot = activity.entry(repo.clone()).or_insert(0);
            if *updated_ms > *slot {
                *slot = *updated_ms;
            }
        }
        activity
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
