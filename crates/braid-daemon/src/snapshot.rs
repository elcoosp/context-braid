//! The immutable snapshot store and the off-lock refresh pipeline (M11,
//! `docs/milestones/M11.md`).
//!
//! Design (M11 T1/T2/T3): a supervised `snapshot` refresh actor recomputes
//! the dashboard from the registry's cheap input snapshot inside
//! `spawn_blocking` — with a per-task timeout — and publishes immutable,
//! versioned snapshots into an `arc-swap` store. Readers (`dashboard.get`,
//! v1 and v2) clone an `Arc` (O(1)); a recomposition whose payload is
//! unchanged keeps the previous payload `Arc` so dashboard consumers stay
//! reference-stable (INV-04) and `dashboard.get` never rescans repositories
//! (M11 A1). A hung refresh (wedged Accessibility/Git call, M11 A2) can
//! neither publish nor block reads: the per-task timeout abandons the
//! recomposition and the read path falls back to the last good snapshot
//! after a bounded wait. Scheduling is adaptive (M11 T3): fast while tab
//! activity is recent, slow once the daemon idles past the active window.

use crate::actors::daemon::RegistryHandle;
use crate::actors::supervisor::{
    RestartPolicy, SupervisedActor, shutdown_signal, spawn_supervised,
};
use crate::state::{DashboardInputs, RepoMatch, assemble_dashboard};
use anyhow::Result;
use braid_model::ProjectWorkspace;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tracing::{debug, info, warn};

/// Per-task timeout for one off-lock recomposition (M11 T2): a hung OS, Git
/// or Accessibility call abandons its result and never publishes.
pub const REFRESH_TIMEOUT: Duration = Duration::from_secs(5);

/// Bounded wait a `dashboard.get` reader spends catching up with a pending
/// change before serving the last good snapshot (M11 A2: reads never block
/// behind a hung refresh).
pub const REFRESH_WAIT: Duration = Duration::from_secs(1);

/// One immutable dashboard snapshot (M11 T1): readers receive this payload
/// behind an `Arc`; the `version` only moves when the content changes.
#[derive(Debug, Clone)]
pub struct DashboardSnapshot {
    /// Monotonic payload version; unchanged recompositions keep it (INV-04).
    pub version: u64,
    /// Epoch-ms when this payload was composed.
    pub computed_at_ms: u64,
    /// The immutable dashboard payload.
    pub projects: Arc<Vec<ProjectWorkspace>>,
    /// M72 A3 (`docs/milestones/M72.md`): the uniform session summaries —
    /// web, CLI and editor sessions render in one shape.
    pub sessions: Arc<Vec<braid_proto::v2::SessionSummary>>,
}

/// The `arc-swap` snapshot store (M11 T1): lock-free reads for every
/// `dashboard.get`, published by the refresh actor.
pub struct SnapshotStore {
    current: arc_swap::ArcSwap<DashboardSnapshot>,
    /// Highest dashboard-change counter a published snapshot reflects.
    reflects_change: AtomicU64,
    /// Woken after every refresh cycle (content-equal or not) so
    /// read-your-writes waiters can re-check the watermark.
    refreshed: watch::Sender<u64>,
}

impl SnapshotStore {
    /// Creates the store with an empty initial snapshot (version 0).
    #[must_use]
    pub fn new(now_ms: u64) -> Self {
        Self {
            current: arc_swap::ArcSwap::from_pointee(DashboardSnapshot {
                version: 0,
                computed_at_ms: now_ms,
                projects: Arc::new(Vec::new()),
                sessions: Arc::new(Vec::new()),
            }),
            reflects_change: AtomicU64::new(0),
            refreshed: watch::Sender::new(0),
        }
    }

    /// O(1) reader: loads the current snapshot behind an `Arc` clone (M11
    /// T3, `dashboard.get` never recomposes).
    #[must_use]
    pub fn load(&self) -> Arc<DashboardSnapshot> {
        self.current.load_full()
    }

    /// Highest change watermark a published snapshot reflects (test and
    /// read-your-writes seam).
    #[must_use]
    pub fn reflects_change(&self) -> u64 {
        self.reflects_change.load(Ordering::Acquire)
    }

    /// Publishes one recomposition (refresh actor only). Content-equal
    /// payloads keep the previous `Arc` and version (structural sharing,
    /// INV-04); changed content swaps in a new versioned snapshot. The
    /// watermark advances and the `refreshed` watch wakes waiters in both
    /// cases.
    pub fn mark_refreshed(
        &self,
        reflects_change: u64,
        projects: Vec<ProjectWorkspace>,
        sessions: Vec<braid_proto::v2::SessionSummary>,
        computed_at_ms: u64,
    ) {
        let unchanged = {
            let current = self.current.load();
            serde_json::to_value(projects.as_slice()).ok()
                == serde_json::to_value(current.projects.as_ref()).ok()
                && serde_json::to_value(sessions.as_slice()).ok()
                    == serde_json::to_value(current.sessions.as_ref()).ok()
        };
        self.reflects_change
            .store(reflects_change, Ordering::Release);
        if !unchanged {
            let next_version = self.current.load().version + 1;
            debug!(version = next_version, "snapshot recomposed; publishing");
            self.current.swap(Arc::new(DashboardSnapshot {
                version: next_version,
                computed_at_ms,
                projects: Arc::new(projects),
                sessions: Arc::new(sessions),
            }));
        }
        let bumped = self.refreshed.borrow().wrapping_add(1);
        let _ = self.refreshed.send(bumped); // best-effort: the receiver may be gone.
    }

    /// Subscribe to refresh-cycle wakeups (read-your-writes waiters).
    #[must_use]
    pub fn subscribe_refreshed(&self) -> watch::Receiver<u64> {
        self.refreshed.subscribe()
    }
}

/// Whether a published watermark covers `needed` (wrap-aware: the refresh
/// actor can never run ahead of the registry counter by more than a wrap).
#[must_use]
pub fn caught_up(reflects: u64, needed: u64) -> bool {
    let back = needed.wrapping_sub(reflects);
    back == 0 || back > u64::MAX / 2
}

/// Adaptive refresh scheduling (M11 T3): the fast interval while activity
/// is inside the active window, the slow interval once the daemon idles.
#[derive(Debug, Clone, Copy)]
pub struct RefreshPolicy {
    /// Poll period while tab activity is recent.
    pub active_interval_ms: u64,
    /// Poll period after the daemon idles past the active window.
    pub idle_interval_ms: u64,
    /// How long after the last change the daemon counts as active.
    pub active_window_ms: u64,
}

impl Default for RefreshPolicy {
    fn default() -> Self {
        Self {
            active_interval_ms: 1_000,
            idle_interval_ms: 5_000,
            active_window_ms: 15_000,
        }
    }
}

/// The interval the refresh actor waits before the next opportunistic
/// recomposition (M11 T3).
#[must_use]
pub fn next_refresh_interval(policy: &RefreshPolicy, last_activity_ms: u64, now_ms: u64) -> u64 {
    if now_ms.saturating_sub(last_activity_ms) <= policy.active_window_ms {
        policy.active_interval_ms
    } else {
        policy.idle_interval_ms
    }
}

/// One recomposition cycle: capture the change watermark, snapshot the
/// registry inputs (cheap, under the actor's turn), assemble off-lock with a
/// per-task timeout (M11 T2), publish and write learned matches back. The
/// successful recomposition time feeds the M17 `snapshot.rebuild_ms` metric
/// (the M17 T3 budget seam).
async fn refresh_once(
    registry: &crate::actors::daemon::RegistryHandle,
    store: &SnapshotStore,
    changes: &mut watch::Receiver<u64>,
) -> Result<()> {
    // Capture the watermark BEFORE the input snapshot: every mutation with a
    // lower-or-equal counter is already visible to the registry actor, so the
    // published watermark never overstates the payload.
    let reflects = *changes.borrow_and_update();
    let inputs: DashboardInputs = registry.dashboard_inputs().await?;
    let rebuild_started = Instant::now();
    let outcome = tokio::time::timeout(
        REFRESH_TIMEOUT,
        tokio::task::spawn_blocking(move || assemble_dashboard(inputs)),
    )
    .await;
    match outcome {
        Err(_) => {
            warn!(
                timeout = ?REFRESH_TIMEOUT,
                "snapshot refresh timed out; keeping the previous snapshot (M11 A2)"
            );
        }
        Ok(Err(join)) => return Err(anyhow::anyhow!("refresh task failed: {join}")),
        Ok(Ok(Err(err))) => {
            warn!("snapshot refresh failed; keeping the previous snapshot: {err:#}");
        }
        Ok(Ok(Ok((projects, learned)))) => {
            crate::metrics::record_duration_ms(
                crate::metrics::SNAPSHOT_REBUILD_MS,
                &[],
                rebuild_started.elapsed().as_secs_f64() * 1_000.0,
            );
            write_back_learned_matches(registry, learned);
            // M72 A3: the session summaries ride the same snapshot version.
            let sessions = registry.sessions_snapshot().await.unwrap_or_default();
            let computed_at_ms = registry.clock.now_millis();
            store.mark_refreshed(reflects, projects, sessions, computed_at_ms);
        }
    }
    Ok(())
}

/// Fire-and-forget match write-back: the next recomposition observes the
/// learned tab→repo pairs (H-026 semantics kept).
fn write_back_learned_matches(
    registry: &crate::actors::daemon::RegistryHandle,
    learned: Vec<RepoMatch>,
) {
    if !learned.is_empty() {
        registry.learn_matches(learned);
    }
}

/// The supervised snapshot refresh actor (M11 T1): publishes an initial
/// snapshot immediately, then recomposes on dashboard changes and on the
/// adaptive interval (fast when tabs are active, slow when idle, M11 T3).
pub(crate) async fn snapshot_refresh_actor(
    registry: crate::actors::daemon::RegistryHandle,
    store: Arc<SnapshotStore>,
    policy: RefreshPolicy,
    shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let mut shutdown = shutdown;
    let mut changes = registry.dashboard_changes.subscribe();
    refresh_once(&registry, &store, &mut changes).await?;
    info!("snapshot refresh pipeline started");
    let mut last_activity_ms = registry.clock.now_millis();
    loop {
        let now = registry.clock.now_millis();
        let interval = Duration::from_millis(next_refresh_interval(&policy, last_activity_ms, now));
        let activity = tokio::select! {
            () = shutdown_signal(&mut shutdown) => {
                debug!("snapshot refresh actor draining on shutdown");
                return Ok(());
            }
            () = tokio::time::sleep(interval) => false,
            woke = changes.changed() => woke.is_ok(),
        };
        if activity {
            last_activity_ms = registry.clock.now_millis();
        }
        refresh_once(&registry, &store, &mut changes).await?;
    }
}

/// Bounded read-your-writes reader (M11 T3): serve the published snapshot
/// immediately when it already covers the registry's change counter; wait at
/// most [`REFRESH_WAIT`] for the refresh actor to catch up otherwise, then
/// serve the last good snapshot (M11 A2: never blocked behind a hung refresh).
///
/// # Errors
///
/// Returns an error only when constructing the wait subscriber fails, which
/// cannot happen for a live store; the snapshot itself is always returned.
pub async fn dashboard_snapshot(
    registry: &crate::actors::daemon::RegistryHandle,
) -> Result<Arc<Vec<ProjectWorkspace>>> {
    let needed = *registry.dashboard_changes.borrow();
    if caught_up(registry.snapshot.reflects_change(), needed) {
        return Ok(Arc::clone(&registry.snapshot.load().projects));
    }
    let mut refreshed = registry.snapshot.subscribe_refreshed();
    let deadline = Instant::now() + REFRESH_WAIT;
    while !caught_up(registry.snapshot.reflects_change(), needed) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, refreshed.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => break,
        }
    }
    Ok(Arc::clone(&registry.snapshot.load().projects))
}

/// Spawns the supervised snapshot refresh actor (M11 T1): the factory
/// rebuilds the actor against the same store on every restart, so a killed
/// pipeline resumes with its published snapshots intact.
pub(crate) fn spawn_snapshot_actor(
    registry: &RegistryHandle,
    store: &Arc<crate::snapshot::SnapshotStore>,
    shutdown: watch::Receiver<bool>,
) -> SupervisedActor {
    let registry_for_factory = registry.clone();
    let store_for_factory = Arc::clone(store);
    spawn_supervised(
        "snapshot",
        shutdown.clone(),
        move || {
            let registry = registry_for_factory.clone();
            let store = Arc::clone(&store_for_factory);
            let policy = crate::snapshot::RefreshPolicy::default();
            let shutdown = shutdown.clone();
            async move {
                crate::snapshot::snapshot_refresh_actor(registry, store, policy, shutdown).await
            }
        },
        RestartPolicy::daemon_default(),
    )
}

/// H-026 pipeline over the actor: cheap input snapshot under the actor's
/// ownership, blocking assembly in `spawn_blocking` with **no** actor lock
/// held, short match write-back. Replaces the pre-M10 `RwLock` variant.
///
/// # Errors
///
/// Returns an error when the registry actor is unavailable or the dashboard
/// assembly fails.
pub async fn dashboard_offlock(registry: &RegistryHandle) -> Result<Vec<ProjectWorkspace>> {
    let inputs = registry.dashboard_inputs().await?;
    let (projects, learned) =
        tokio::task::spawn_blocking(move || crate::state::assemble_dashboard(inputs)).await??;
    if !learned.is_empty() {
        registry.learn_matches(learned);
    }
    Ok(projects)
}
