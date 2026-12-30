//! The repository catalogue (M66 T2/T3, `docs/milestones/M66.md`): the
//! durable mirror and the discovery-engine adapters.
//!
//! Split from `state.rs` by the M1 A3 source-file budget; the behaviour is
//! unchanged (an `impl DaemonState` block may live in any crate module).

use crate::state::DaemonState;
use anyhow::Result;
use braid_git::discovery::{DiscoveredRepo, RepoRoot};
use braid_model::BraidConfig;
use braid_store::{BraidStore, WriteOp};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Injectable repository discovery seam (M66 T1, `docs/milestones/M66.md`):
/// production uses the `braid-git` discovery engine; tests substitute
/// scripted finders to prove that blocking work never runs under the state
/// write lock (H-026). Receives the expanded roots and pinned paths.
pub type RepoDiscovery = Arc<
    dyn Fn(&[RepoRoot], &[PathBuf], &[PathBuf]) -> Result<Vec<(String, PathBuf)>> + Send + Sync,
>;

/// Bounded TTL memo for the injectable discovery seam: the dashboard
/// assembly and the tab-sync label prefilter both ask the same question —
/// walk the configured roots and pinned repositories — and on a host with
/// a large repos root every fresh walk dominates the burst and the
/// dashboard build. The cache keys on the full input tuple
/// (roots, pins, auto candidates), so a config or pin change misses on its
/// own, and the root watcher / config reload invalidate it explicitly.
pub const DISCOVERY_CACHE_TTL_MS: u64 = 5_000;

/// Hard cap on memoized discovery entries (INV-13: bounded memory).
pub const DISCOVERY_CACHE_CAP: usize = 4;

#[derive(Clone, PartialEq, Eq)]
struct DiscoveryKey {
    roots: Vec<RepoRoot>,
    pinned: Vec<PathBuf>,
    auto: Vec<PathBuf>,
}

struct DiscoveryCacheEntry {
    key: DiscoveryKey,
    at_ms: u64,
    repos: Vec<(String, PathBuf)>,
}

/// The memo itself; `lookup` answers from the entry when it is fresh for
/// the supplied clock and otherwise runs the injected discovery once. A
/// generation counter pairs with the entry lock so a pass that was already
/// in flight when the cache was invalidated cannot store its pre-change
/// result afterwards.
#[derive(Default)]
pub struct DiscoveryCache {
    generation: std::sync::atomic::AtomicU64,
    entries: std::sync::Mutex<Vec<DiscoveryCacheEntry>>,
}

impl DiscoveryCache {
    /// Builds an empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the memoized `(name, path)` pairs for this exact discovery
    /// input when the entry is at most [`DISCOVERY_CACHE_TTL_MS`] old on the
    /// caller's clock; otherwise runs `discovery` once and memoizes it.
    ///
    /// # Errors
    ///
    /// Propagates the discovery seam's own error (the cache never stores a
    /// failed pass).
    pub fn lookup(
        &self,
        discovery: &RepoDiscovery,
        roots: &[RepoRoot],
        pinned: &[PathBuf],
        auto: &[PathBuf],
        now_ms: u64,
    ) -> Result<Vec<(String, PathBuf)>> {
        let generation = self.generation();
        self.lookup_at(discovery, roots, pinned, auto, now_ms, generation)
    }

    /// The current invalidation generation: capture it when a closure is
    /// created (`cached_discovery`) so a closure snapshotted before an
    /// invalidation never stores its stale result afterwards.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// [`lookup`](Self::lookup) pinned to a generation captured earlier;
    /// the store is skipped when the cache was invalidated in between.
    ///
    /// # Errors
    ///
    /// Propagates the discovery seam's own error.
    pub fn lookup_at(
        &self,
        discovery: &RepoDiscovery,
        roots: &[RepoRoot],
        pinned: &[PathBuf],
        auto: &[PathBuf],
        now_ms: u64,
        generation: u64,
    ) -> Result<Vec<(String, PathBuf)>> {
        if generation != self.generation() {
            return (discovery)(roots, pinned, auto);
        }
        let key = DiscoveryKey {
            roots: roots.to_vec(),
            pinned: pinned.to_vec(),
            auto: auto.to_vec(),
        };
        if let Some(hit) = self.fresh(&key, now_ms) {
            return Ok(hit);
        }
        let repos = (discovery)(roots, pinned, auto)?;
        self.store(key, repos.clone(), now_ms, generation);
        Ok(repos)
    }

    /// Drops every memoized entry (config reload, watcher refresh, swapped
    /// scanner) and bumps the generation so an in-flight pass cannot store
    /// its stale result after the invalidation.
    pub fn invalidate(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            self.generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            entries.clear();
        }
    }

    fn fresh(&self, key: &DiscoveryKey, now_ms: u64) -> Option<Vec<(String, PathBuf)>> {
        let mut entries = self.entries.lock().ok()?;
        let index = entries.iter().position(|entry| &entry.key == key)?;
        let entry = entries.remove(index);
        if now_ms < entry.at_ms || now_ms - entry.at_ms > DISCOVERY_CACHE_TTL_MS {
            return None;
        }
        let repos = entry.repos.clone();
        entries.insert(0, entry);
        Some(repos)
    }

    fn store(
        &self,
        key: DiscoveryKey,
        repos: Vec<(String, PathBuf)>,
        now_ms: u64,
        generation: u64,
    ) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if self.generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        entries.retain(|entry| entry.key != key);
        entries.insert(
            0,
            DiscoveryCacheEntry {
                key,
                at_ms: now_ms,
                repos,
            },
        );
        entries.truncate(DISCOVERY_CACHE_CAP);
    }
}

/// Everything one discovery pass needs (M66 T1): the expanded roots, the
/// pins and — when `[repos.auto_detect]` is enabled — the auto-detection
/// inputs the blocking pass resolves into candidate paths.
#[derive(Debug, Clone)]
pub struct DiscoveryInputs {
    /// Expanded discovery roots (M66 T1).
    pub roots: Vec<RepoRoot>,
    /// Explicitly pinned repository paths (M66 T1).
    pub pinned: Vec<PathBuf>,
    /// `Some` when auto-detection is enabled; `None` reads no source at all.
    pub auto: Option<braid_git::auto_detect::AutoDetectInputs>,
}

/// Maps the `[repos.auto_detect]` section onto the engine inputs (tests
/// drive this pure mapping directly); `None` when the section is disabled —
/// no source is ever read (the privacy opt-out is enforced by the mapping).
#[must_use]
pub fn auto_detect_inputs(
    config: &BraidConfig,
    home: &Path,
) -> Option<braid_git::auto_detect::AutoDetectInputs> {
    let section = &config.repos.auto_detect;
    if !section.enabled {
        return None;
    }
    Some(braid_git::auto_detect::AutoDetectInputs {
        home: home.to_path_buf(),
        editors: section.editors,
        shell_history: section.shell_history,
    })
}

/// The registry-facing mapping (M66 T1): config + home → one
/// [`DiscoveryInputs`].
#[must_use]
pub fn discovery_inputs_from(config: &BraidConfig, home: &Path) -> DiscoveryInputs {
    DiscoveryInputs {
        roots: config_roots(config),
        pinned: config.resolved_pinned(),
        auto: auto_detect_inputs(config, home),
    }
}

/// Settings key holding the persisted repository catalogue (M66 T2), a JSON
/// array of [`DiscoveredRepo`] entries refreshed by `repo.list`,
/// `repo.add`/`repo.remove` and the root watcher.
pub const REPO_CATALOGUE_KEY: &str = "repo_catalogue";

/// Hard cap for the persisted catalogue (INV-13: bounded setting payloads).
pub const REPO_CATALOGUE_CAP: usize = 1024;

/// Maps the config's expanded roots onto the discovery engine's root shape
/// (M66 T1 wire-up; `braid-model` stays free of a `braid-git` dependency).
#[must_use]
pub fn config_roots(config: &BraidConfig) -> Vec<RepoRoot> {
    config
        .resolved_roots()
        .into_iter()
        .map(|spec| RepoRoot {
            path: spec.path,
            depth: spec.depth,
            ignore: spec.ignore,
        })
        .collect()
}

/// The production discovery adapter (M66 T1): runs the `braid-git`
/// discovery engine over the config's expanded roots and pinned repos and
/// returns the `(name, path)` pairs the dashboard consumes.
///
/// # Errors
///
/// Infallible in practice: the engine reports invalid inputs as issues, so
/// this only propagates the seam's own `Result` shape (H-026).
pub fn discover_pairs(
    roots: &[RepoRoot],
    pinned: &[PathBuf],
    auto: &[PathBuf],
) -> Result<Vec<(String, PathBuf)>> {
    Ok(braid_git::discovery::discover_from(roots, pinned, auto).pairs())
}

impl DaemonState {
    /// The discovery seam this state hands to the blocking dashboard
    /// assembly: same injected scanner, memoized through the shared
    /// [`DiscoveryCache`] for `now_ms`.
    #[must_use]
    pub fn cached_discovery(&self, now_ms: u64) -> RepoDiscovery {
        let discovery = Arc::clone(&self.discovery);
        let cache = Arc::clone(&self.discovery_cache);
        let generation = cache.generation();
        Arc::new(move |roots, pinned, auto| {
            cache.lookup_at(&discovery, roots, pinned, auto, now_ms, generation)
        })
    }

    /// Drops every memoized discovery result.
    pub fn invalidate_discovery_cache(&self) {
        self.discovery_cache.invalidate();
    }

    /// Replaces the repository catalogue (M66 T2) and reports whether it
    /// changed; the durable mirror rides the caller's store batch (INV-13:
    /// the persisted catalogue is capped).
    pub fn record_catalogue(&mut self, repos: Vec<DiscoveredRepo>) -> bool {
        let mut next = repos;
        next.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });
        next.truncate(REPO_CATALOGUE_CAP);
        let next_json = serde_json::to_string(&next).unwrap_or_else(|_| "[]".to_string());
        let current_json =
            serde_json::to_string(&self.catalogue).unwrap_or_else(|_| "[]".to_string());
        let changed = next_json != current_json;
        if changed {
            self.catalogue = next;
        }
        changed
    }

    /// The catalogue mirror op for the current entries (M66 T2).
    #[must_use]
    pub fn catalogue_op(&self) -> WriteOp {
        WriteOp::SetSetting {
            key: REPO_CATALOGUE_KEY.to_string(),
            value: serde_json::to_string(&self.catalogue).unwrap_or_else(|_| "[]".to_string()),
        }
    }
}

/// Rehydrates the persisted catalogue from the store (M66 T2); a daemon
/// restart starts from the last-known catalogue even before the first scan.
///
/// # Errors
///
/// Returns an error when the store read fails or the persisted JSON is
/// malformed.
pub fn rehydrate_catalogue(state: &mut DaemonState, store: &dyn BraidStore) -> Result<()> {
    if let Some(raw) = store.get_setting(REPO_CATALOGUE_KEY)? {
        let entries: Vec<DiscoveredRepo> = serde_json::from_str(&raw)
            .map_err(|err| anyhow::anyhow!("parsing persisted repo catalogue: {err}"))?;
        state.catalogue = entries;
    }
    Ok(())
}

/// Merges the linked worktrees of every discovered repository into the
/// workspace list (M68 T1/A1): each worktree becomes its own
/// `(name, path)` entry so it gets its own alerts and actions. Read errors
/// and worktree-read failures degrade to the unmerged list (a repository
/// whose worktrees cannot be read still serves its dashboard entry).
pub(crate) fn merge_worktrees(repos: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let mut seen: std::collections::HashSet<PathBuf> = repos
        .iter()
        .map(|(_, path)| std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect();
    let mut merged = repos;
    for (_, repo_path) in merged.clone() {
        let Ok(worktrees) = braid_git::worktrees::list_worktrees(&repo_path) else {
            continue;
        };
        for worktree in worktrees
            .into_iter()
            .take(braid_git::worktrees::MAX_WORKTREES)
        {
            if worktree.is_main || worktree.prunable {
                continue;
            }
            let canonical =
                std::fs::canonicalize(&worktree.path).unwrap_or_else(|_| worktree.path.clone());
            if seen.insert(canonical) {
                merged.push((worktree.name, worktree.path));
            }
        }
    }
    merged.sort_by_key(|entry| entry.0.to_lowercase());
    merged
}

#[cfg(test)]
mod tests {
    use super::{DISCOVERY_CACHE_CAP, DISCOVERY_CACHE_TTL_MS, DiscoveryCache, RepoDiscovery};
    use anyhow::Result;
    use braid_git::discovery::RepoRoot;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn root(name: &str) -> RepoRoot {
        RepoRoot {
            path: PathBuf::from(name),
            depth: None,
            ignore: Vec::new(),
        }
    }

    fn counting(calls: Arc<AtomicUsize>) -> RepoDiscovery {
        Arc::new(move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![(
                "widgets".to_string(),
                PathBuf::from("/repos/widgets"),
            )])
        })
    }

    #[test]
    fn lookup_hits_within_the_ttl_and_rescans_after_it() {
        let cache = DiscoveryCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let discovery = counting(Arc::clone(&calls));
        let roots = vec![root("/repos")];
        let first = cache
            .lookup(&discovery, &roots, &[], &[], 10_000)
            .expect("first lookup");
        let hit = cache
            .lookup(
                &discovery,
                &roots,
                &[],
                &[],
                10_000 + DISCOVERY_CACHE_TTL_MS,
            )
            .expect("fresh hit");
        assert_eq!(first, hit);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "the TTL window stayed cached"
        );
        // test setup: outcome is asserted through the recorded call count
        let _ = cache
            .lookup(
                &discovery,
                &roots,
                &[],
                &[],
                10_000 + DISCOVERY_CACHE_TTL_MS + 1,
            )
            .expect("stale rescan");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "an expired entry rescans");
    }

    #[test]
    fn lookup_keys_on_roots_pins_and_auto_candidates() {
        let cache = DiscoveryCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let discovery = counting(Arc::clone(&calls));
        let roots = vec![root("/repos")];
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &roots, &[], &[], 10_000);
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &roots, &[PathBuf::from("/pins/a")], &[], 10_000);
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &[root("/other")], &[], &[], 10_000);
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &roots, &[], &[PathBuf::from("/auto/a")], 10_000);
        assert_eq!(calls.load(Ordering::SeqCst), 4, "every input change misses");
    }

    #[test]
    fn invalidate_forces_the_next_lookup_to_rescan() {
        let cache = DiscoveryCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let discovery = counting(Arc::clone(&calls));
        let roots = vec![root("/repos")];
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &roots, &[], &[], 10_000);
        cache.invalidate();
        // test setup: outcome is asserted through the recorded call count
        let _ = cache.lookup(&discovery, &roots, &[], &[], 10_000);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cache_never_grows_past_the_cap() {
        let cache = DiscoveryCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let discovery = counting(Arc::clone(&calls));
        let cap = u32::try_from(DISCOVERY_CACHE_CAP + 2).expect("cap fits u32");
        for index in 0..cap {
            let roots = vec![root(&format!("/repos-{index}"))];
            // test setup: outcome is asserted through the recorded call count
            let _ = cache.lookup(&discovery, &roots, &[], &[], 10_000);
        }
        let entries = cache.entries.lock().expect("cache lock");
        assert_eq!(
            entries.len(),
            DISCOVERY_CACHE_CAP,
            "bounded memory (INV-13)"
        );
    }

    #[test]
    fn invalidation_during_an_inflight_pass_wins_over_its_store() {
        let cache = Arc::new(DiscoveryCache::new());
        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let entered_closure = Arc::clone(&entered);
        let release_closure = Arc::clone(&release);
        let stale: RepoDiscovery = Arc::new(move |_, _, _| {
            entered_closure.wait();
            release_closure.wait();
            Ok(vec![("stale".to_string(), PathBuf::from("/repos/stale"))])
        });
        let worker_cache = Arc::clone(&cache);
        let roots = vec![root("/repos")];
        let worker_roots = roots.clone();
        let handle = std::thread::spawn(move || {
            worker_cache.lookup(&stale, &worker_roots, &[], &[], 10_000)
        });
        entered.wait();
        cache.invalidate();
        release.wait();
        // test setup: outcome is asserted through the recorded call count
        let _ = handle
            .join()
            .expect("worker joins")
            .expect("in-flight pass");
        let calls = Arc::new(AtomicUsize::new(0));
        let fresh = counting(Arc::clone(&calls));
        let repos = cache
            .lookup(&fresh, &roots, &[], &[], 10_000)
            .expect("post-invalidate lookup");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "the post-invalidate lookup rescanned instead of hitting the stale store"
        );
        assert_eq!(
            repos[0].0, "widgets",
            "the fresh scanner's result is served"
        );
    }

    #[test]
    fn a_failed_pass_is_never_cached() {
        let cache = DiscoveryCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let discovery: RepoDiscovery = Arc::new(move |_, _, _| -> Result<Vec<(String, PathBuf)>> {
            counter.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("scanner unavailable")
        });
        let roots = vec![root("/repos")];
        assert!(cache.lookup(&discovery, &roots, &[], &[], 10_000).is_err());
        assert!(cache.lookup(&discovery, &roots, &[], &[], 10_001).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2, "errors are not memoized");
    }
}
