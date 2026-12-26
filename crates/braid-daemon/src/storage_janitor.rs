//! The M156 background janitor (`docs/milestones/M156.md` T2: "Background
//! janitor honoring policies"): the daemon's periodic storage pass over
//! the real seams — a bounded scan (`crate::storage_wire::scan_snapshot`),
//! the pure planner (`braid_model::storage_policy::plan_cleanup`), the
//! trash-staged executor (`braid_store::cleanup`) for the reversible
//! artifact items, and the direct oldest-first prunes for the
//! regenerable logs/caches — then the undo-window purge.
//!
//! ## A2 ("Policy changes take effect without restart")
//!
//! The janitor subscribes to a module-level policy watch that
//! `config_watch`'s reload path publishes ([`publish_policy`]): a
//! `[storage]` edit lands within one poll tick and the next pass runs
//! with the new policy — the loop wakes on the watch change, not just on
//! the ticker, so a tightened horizon applies immediately.
//!
//! ## INV-01
//!
//! Every scan/execute touch is sync fs/SQLite work: the pass runs in
//! `spawn_blocking` and the loop never holds anything across it.
//!
//! ## INV-09 / defaults
//!
//! The janitor is on by default but its auto pass only ever touches
//! settled artifacts past the horizon, orphan-blob repair and the
//! regenerable logs/caches caps — A1's consent-gated items are never
//! auto-executed (the executor refuses them without the user's consent
//! flag, which only the wire's apply verb carries).

use crate::storage_wire::{ScanPaths, scan_snapshot};
use anyhow::{Context as _, Result};
use braid_model::config_v2::StorageV2;
use braid_model::storage_policy::{CleanupItem, StorageCategory, StoragePolicy, plan_cleanup};
use braid_store::artifacts::ArtifactService;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::watch;

/// The chart-cache directory the M109 seam owns (H-005: the per-user
/// cache directory, never `/tmp`).
#[must_use]
pub fn default_chart_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ContextBraid")
        .join("charts")
}

/// The janitor's effective policy: the config section's decision fields
/// plus the owning sections' caps (M15 logs, M109 charts) and the undo
/// window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JanitorPolicy {
    /// Whether the janitor runs at all (`[storage].janitor_enabled`).
    pub enabled: bool,
    /// The pass cadence (`[storage].interval_secs`).
    pub interval: Duration,
    /// The planner policy (`[storage]` + the `[logs]`/chart caps).
    pub planner: StoragePolicy,
    /// The undo window the executor stages into (ms).
    pub undo_window_ms: u64,
}

impl JanitorPolicy {
    /// Builds the policy from the effective config: the `[storage]`
    /// section plus the `[logs].max_total_mb` cap (the M15 convention the
    /// janitor honors) and the M109 chart-cache cap.
    #[must_use]
    pub fn from_config(storage: &StorageV2, logs_max_total_mb: u32) -> Self {
        let mut planner = storage.cleanup_policy();
        if logs_max_total_mb > 0 {
            planner.logs_max_total_bytes = u64::from(logs_max_total_mb).saturating_mul(1024 * 1024);
        }
        planner.cache_cap_bytes = braid_git::graphics::DEFAULT_CACHE_CAP_BYTES;
        Self {
            enabled: storage.janitor_enabled,
            interval: Duration::from_secs(storage.interval_secs.max(1)),
            planner,
            undo_window_ms: storage.undo_window_secs.saturating_mul(1000),
        }
    }
}

/// The module-level policy watch (the `braid_git::set_forge_offline`
/// convention: the reload path publishes, the worker subscribes). It
/// initializes to the default-config policy, so every reader answers
/// before the first reload.
static POLICY: OnceLock<watch::Sender<JanitorPolicy>> = OnceLock::new();

/// The policy cell (one initialization site).
fn policy_cell() -> &'static watch::Sender<JanitorPolicy> {
    POLICY.get_or_init(|| {
        let default_logs = braid_model::config::LogsConfig::default();
        watch::channel(JanitorPolicy::from_config(
            &StorageV2::default(),
            default_logs.max_total_mb,
        ))
        .0
    })
}

/// Publishes the janitor policy (the config reload path). Returns
/// `true` when the policy changed — the reload path logs it like the
/// other reload publishes.
#[must_use]
pub fn publish_policy(policy: &JanitorPolicy) -> bool {
    let sender = policy_cell();
    sender.send_if_modified(|current| {
        if *current == *policy {
            return false;
        }
        current.clone_from(policy);
        true
    })
}

/// The live policy (the wire handlers read the same source the janitor
/// enforces — one source of truth, A2 coherence). Before the first
/// publish this is the default-config policy.
#[must_use]
pub fn current_policy() -> JanitorPolicy {
    policy_cell().borrow().clone()
}

/// Subscribes to the policy watch (the janitor loop).
fn subscribe() -> watch::Receiver<JanitorPolicy> {
    policy_cell().subscribe()
}

/// Spawns the janitor (INV-01: the loop owns its task; the caller only
/// spawns it when the config enables it). Each pass: scan → plan →
/// execute the no-consent items (reversible artifacts staged into the
/// trash, irreversible logs/caches pruned oldest-first) → purge the
/// trash past its undo windows. Exits on shutdown; wakes on policy
/// changes (A2).
pub fn spawn_storage_janitor(
    service: Arc<ArtifactService>,
    paths: ScanPaths,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut policy_rx = subscribe();
    harden_trash(&service);
    tokio::spawn(async move {
        loop {
            let current = policy_rx.borrow().clone();
            let interval = if current.enabled {
                current.interval
            } else {
                // The disabled janitor still wakes on policy changes (the
                // user can enable it without a restart, A2) but never
                // ticks on its own.
                Duration::from_secs(u64::from(u32::MAX))
            };
            let sleep = tokio::time::sleep(interval);
            tokio::select! {
                () = crate::actors::supervisor::shutdown_signal(&mut shutdown) => {
                    tracing::debug!("storage janitor draining on shutdown");
                    return;
                }
                _ = policy_rx.changed() => {
                    tracing::info!("[storage] policy changed — the next janitor pass applies it (M156 A2)");
                }
                () = sleep => {}
            }
            let enabled = policy_rx.borrow().enabled;
            if !enabled {
                continue;
            }
            let Ok(report) = run_pass(&service, &paths).await else {
                continue;
            };
            if report.cleaned_blobs > 0
                || report.discarded_artifacts > 0
                || report.purged_blobs > 0
                || report.reclaimed_irreversible > 0
            {
                tracing::info!(
                    staged = report.cleaned_blobs,
                    discarded = report.discarded_artifacts,
                    purged = report.purged_blobs,
                    irreversible_bytes = report.reclaimed_irreversible,
                    "storage janitor pass complete (M156 T2)"
                );
            }
        }
    });
}

/// One pass's summary (the tracing line and the tests' assertion).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassReport {
    pub cleaned_blobs: usize,
    pub discarded_artifacts: usize,
    pub purged_blobs: usize,
    pub reclaimed_irreversible: u64,
}

/// Runs one janitor pass end-to-end (the worker's body, pub(crate) for
/// the tests' direct drive).
///
/// # Errors
///
/// [`anyhow::Error`] for scan/executor failures (the worker logs and
/// continues; the pass is idempotent, INV-14).
pub async fn run_pass(service: &Arc<ArtifactService>, paths: &ScanPaths) -> Result<PassReport> {
    let (policy, undo_window_ms) = {
        let current = current_policy();
        (current.planner, current.undo_window_ms)
    };
    let service_for_scan = Arc::clone(service);
    let scan_paths = paths.clone();
    let policy_for_plan = policy.clone();
    let plan = tokio::task::spawn_blocking(
        move || -> Result<braid_model::storage_policy::CleanupPlan> {
            let snapshot = scan_snapshot(&service_for_scan, 1_000, &scan_paths)?;
            Ok(plan_cleanup(&policy_for_plan, &snapshot))
        },
    )
    .await
    .map_err(|err| anyhow::anyhow!("janitor scan task panicked: {err}"))??;

    // The irreversible bulk items (logs/caches) run directly — the oldest
    // rolls/charts go first, the caps come from the owning sections.
    let mut reclaimed_irreversible = 0_u64;
    for item in plan.items.iter().filter(|item| {
        !item.consent_required
            && matches!(
                item.category,
                StorageCategory::Logs | StorageCategory::Caches
            )
    }) {
        reclaimed_irreversible = match item.category {
            StorageCategory::Logs => reclaimed_irreversible.saturating_add(prune_log_rolls(
                &paths.log_dir,
                policy.logs_max_total_bytes,
            )?),
            StorageCategory::Caches => reclaimed_irreversible.saturating_add(evict_chart_cache(
                &paths.chart_cache_dir,
                policy.cache_cap_bytes,
            )?),
            _ => reclaimed_irreversible,
        };
    }

    // The reversible artifact items stage through the executor with
    // `consent = false` — A1's gate refuses any consent-gated item here
    // by construction (fail-closed; the janitor never consents).
    let reversible: Vec<CleanupItem> = plan
        .items
        .iter()
        .filter(|item| item.category == StorageCategory::Artifacts)
        .cloned()
        .collect();
    let now_ms = braid_store::artifacts::now_ms();
    let service_for_apply = Arc::clone(service);
    let items = reversible.clone();
    let applied = tokio::task::spawn_blocking(move || {
        braid_store::cleanup::apply_cleanup(
            &service_for_apply,
            &items,
            false,
            now_ms,
            undo_window_ms,
        )
    })
    .await
    .map_err(|err| anyhow::anyhow!("janitor apply task panicked: {err}"))??;

    // The purge: trash past its undo window hard-deletes (INV-12's
    // boundary — restorable until here, gone after).
    let service_for_purge = Arc::clone(service);
    let purged = tokio::task::spawn_blocking(move || {
        braid_store::cleanup::purge_expired(&service_for_purge, now_ms)
    })
    .await
    .map_err(|err| anyhow::anyhow!("janitor purge task panicked: {err}"))??;

    Ok(PassReport {
        cleaned_blobs: applied.staged_blobs,
        discarded_artifacts: applied.discarded_artifacts,
        purged_blobs: purged.purged_blobs,
        reclaimed_irreversible,
    })
}

/// Prunes the oldest log rolls until the directory is under `cap_bytes`
/// (the M15 `max_total_mb` convention). Returns the bytes reclaimed.
/// Only the M15-managed files in the daemon's own log dir are touched.
///
/// # Errors
///
/// [`anyhow::Error`] when the directory cannot be read.
pub fn prune_log_rolls(log_dir: &std::path::Path, cap_bytes: u64) -> Result<u64> {
    if cap_bytes == 0 {
        return Ok(0);
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf, u64)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(log_dir) else {
        return Ok(0);
    };
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        // Only the rotation-managed logs (the `.log` family) are janitor
        // domain — the crash bundle and foreign files stay. The family
        // check compares extensions case-insensitively (the pedantic
        // gate's rule); the compound `.log.gz` suffix rides the name.
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(std::path::Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
            || name.ends_with(".log.gz"))
        {
            continue;
        }
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        total = total.saturating_add(meta.len());
        files.push((modified, entry.path(), meta.len()));
    }
    if total <= cap_bytes {
        return Ok(0);
    }
    files.sort_by_key(|file| file.0); // oldest first
    let mut over = total - cap_bytes;
    let mut reclaimed = 0_u64;
    for (_, path, size) in files {
        if over == 0 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            over = over.saturating_sub(size);
            reclaimed = reclaimed.saturating_add(size);
        }
    }
    Ok(reclaimed)
}

/// Evicts the oldest chart files until the M109 cache is under
/// `cap_bytes` (the same cap the render seam enforces on write).
/// Returns the bytes reclaimed. Only files matching the chart stem
/// pattern are touched (INV-02: a foreign file in the cache dir is never
/// deleted).
///
/// # Errors
///
/// [`anyhow::Error`] when the directory cannot be read.
pub fn evict_chart_cache(cache_dir: &std::path::Path, cap_bytes: u64) -> Result<u64> {
    if cap_bytes == 0 {
        return Ok(0);
    }
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return Ok(0);
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf, u64)> = Vec::new();
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        // The M109 stem: `{safe-label}_v4_p{hash}_{theme}_{scale}.png` —
        // the `_v4_` marker is the generation stamp; anything else in the
        // directory is not a chart.
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.contains("_v4_") {
            continue;
        }
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        total = total.saturating_add(meta.len());
        files.push((modified, entry.path(), meta.len()));
    }
    if total <= cap_bytes {
        return Ok(0);
    }
    files.sort_by_key(|file| file.0); // LRU: oldest first
    let mut over = total - cap_bytes;
    let mut reclaimed = 0_u64;
    for (_, path, size) in files {
        if over == 0 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            over = over.saturating_sub(size);
            reclaimed = reclaimed.saturating_add(size);
        }
    }
    Ok(reclaimed)
}

/// Ensures the trash directories are user-private (INV-10: the run dir's
/// 0700 convention) — called once at spawn.
pub fn harden_trash(service: &ArtifactService) {
    let trash = service
        .cas()
        .root()
        .parent()
        .map(|parent| parent.join("trash"));
    if let Some(trash) = trash {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if let Ok(meta) = std::fs::metadata(&trash)
                && meta.is_dir()
            {
                // Best-effort hardening: a failure here leaves the dir as created
                // (0700 by umask); the janitor's moves surface their own errors (M29 T2).
                let _ = std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o700));
            }
        }
        // Best-effort pre-creation: the trash root is (re)created per move, which
        // surfaces the real error where it is actionable (M29 T2 rationale).
        let _ = std::fs::create_dir_all(&trash).context("creating the trash root");
    }
}
