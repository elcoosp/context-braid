//! The `storage.*` wire methods (M156, `docs/milestones/M156.md`): the
//! protocol surface for the retention/cleanup engine — the storage view's
//! usage read (`storage.usage`), the cleanup preview/apply/undo
//! (`storage.cleanup.preview|apply|undo`) and the whole-store export
//! (`storage.export`).
//!
//! T1's view ("Storage view per category (artifacts, worktrees, logs,
//! caches, DB) with sizes, ages, and policies") rides the bounded scan in
//! [`scan_snapshot`]: real fs du over the run dir's categories, the CAS
//! usage, the SQLite file, the M15 log dir and the M109 chart cache —
//! every walk file-capped (INV-13), every path the daemon's own (INV-10:
//! the peer never names one).
//!
//! A1 (`docs/milestones/M156.md`) is enforced twice by construction: the
//! pure planner never marks a referenced/unapplied artifact as auto
//! reclaimable, and [`handle_storage_cleanup_apply`] re-checks the
//! consent flag against the plan before the executor runs (fail-closed).
//!
//! INV-01: every store/CAS/fs touch runs inside `spawn_blocking` — the
//! store is sync SQLite plus filesystem. The service provider is a seam:
//! production resolves the same construction as the artifact wire; tests
//! wire a temp-rooted service (M24 discipline).

use crate::protocol_v2::{RouteOutcome, V2Error, codes, error_envelope, params, result_envelope};
use anyhow::{Result, anyhow};
use braid_model::storage_policy::{
    CategoryUsage, CleanupItem, OrphanBlob, StorageCategory, StoragePolicy, UsageSnapshot,
    plan_cleanup,
};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    MAX_STORAGE_FACTS, PendingCleanup, StorageCleanupApplyParams, StorageCleanupApplyResult,
    StorageCleanupPreviewParams, StorageCleanupPreviewResult, StorageExportParams,
    StorageExportResult, StorageUndoParams, StorageUndoResult, StorageUsageParams,
    StorageUsageResult, StorageWipeParams, StorageWipeResult, WipedCategory,
};
use braid_store::artifacts::ArtifactService;
use braid_store::cleanup::{self, CleanupReceipt, pending_receipts};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The directories the scan walks (the daemon's own — the peer never
/// names a path, INV-10). Tests inject temp roots (M24 determinism).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanPaths {
    /// The M15 log directory (the `[logs]` section's dir).
    pub log_dir: PathBuf,
    /// The M109 chart cache (`<cache>/ContextBraid/charts`).
    pub chart_cache_dir: PathBuf,
    /// The M12 SQLite file (`<run dir>/braid.db`).
    pub db_path: PathBuf,
}

impl ScanPaths {
    /// The production paths from the daemon's configured log dir.
    #[must_use]
    pub fn default_paths(log_dir: PathBuf) -> Self {
        Self {
            log_dir,
            chart_cache_dir: crate::storage_janitor::default_chart_cache_dir(),
            db_path: braid_store::default_db_path(),
        }
    }
}

/// The file-entry cap for one bounded du walk (INV-13).
const DU_FILE_CAP: usize = 65_536;
/// The worktree directories one scan sizes at most (INV-13).
const WORKTREE_DIR_CAP: usize = 64;

/// The production service provider (the same construction as the artifact
/// wire's — one second SQLite handle on the private run dir, opened off
/// the async runtime, INV-01).
///
/// # Errors
///
/// [`anyhow::Error`] when the store or the CAS root fails to open.
pub async fn default_service() -> Result<Arc<ArtifactService>> {
    crate::artifacts_wire::default_service().await
}

/// The `storage.*` catalogue arm (M156): one place, like the other
/// catalogue groups. Params validate before any service is built
/// (REQ-022).
pub(crate) async fn route_storage(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
) -> Result<RouteOutcome, V2Error> {
    route_storage_with(v, id, method, raw_params, default_service).await
}

/// The routed arm over an injectable service provider (the test seam).
pub(crate) async fn route_storage_with<P, Fut>(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    provider: P,
) -> Result<RouteOutcome, V2Error>
where
    P: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Arc<ArtifactService>>>,
{
    match method {
        "storage.usage" => {
            let p: StorageUsageParams = params(raw_params)?;
            if !p.limit_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    format!(
                        "storage.usage limit exceeds the fact budget (max {MAX_STORAGE_FACTS})"
                    ),
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_usage(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "storage.cleanup.preview" => {
            let _p: StorageCleanupPreviewParams = params(raw_params)?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_cleanup_preview(&service)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "storage.cleanup.apply" => {
            let p: StorageCleanupApplyParams = params(raw_params)?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_cleanup_apply(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "storage.wipe" => {
            let p: StorageWipeParams = params(raw_params)?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_wipe(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "storage.undo" => {
            let p: StorageUndoParams = params(raw_params)?;
            if !p.fields_bounded() {
                return Err(V2Error::new(
                    codes::PARAMS_INVALID,
                    "storage.undo token exceeds the field budget",
                ));
            }
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_undo(&service, &p)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "storage.export" => {
            let _p: StorageExportParams = params(raw_params)?;
            let service = provider().await.map_err(V2Error::from)?;
            let result = handle_storage_export(&service)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // Unreachable: the router arm matches exactly these methods.
        _ => Ok(RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::UNKNOWN_METHOD,
            &format!("unknown method '{method}' (see docs/protocol/v2.md §5)"),
        ))),
    }
}

/// The live cleanup policy the wire serves (the janitor's — one source of
/// truth; A2 coherence: a config change lands here within one poll tick).
#[must_use]
pub fn live_policy() -> (StoragePolicy, u64) {
    let janitor = crate::storage_janitor::current_policy();
    (janitor.planner, janitor.undo_window_ms)
}

/// `storage.usage` (M156 T1): the bounded scan + the policy echo + the
/// pending receipts. Blocking work stays off the async runtime (INV-01).
///
/// # Errors
///
/// The coded `E3004` error for an oversized limit; [`anyhow::Error`] for
/// storage/scan failures.
pub async fn handle_storage_usage(
    service: &Arc<ArtifactService>,
    p: &StorageUsageParams,
) -> Result<StorageUsageResult> {
    let paths = ScanPaths::default_paths(crate::logging::default_log_dir());
    handle_storage_usage_with_paths(service, p, &paths).await
}

/// The paths-injected usage seam (the test deterministic path; M24 — the
/// scan walks the rig's directories, never the production run dir).
///
/// # Errors
///
/// See [`handle_storage_usage`].
pub async fn handle_storage_usage_with_paths(
    service: &Arc<ArtifactService>,
    p: &StorageUsageParams,
    paths: &ScanPaths,
) -> Result<StorageUsageResult> {
    if !p.limit_bounded() {
        return Err(anyhow::Error::new(coded_params(format!(
            "storage.usage limit exceeds the fact budget (max {MAX_STORAGE_FACTS})"
        ))));
    }
    let limit = p
        .limit
        .map_or(usize::try_from(500).unwrap_or(500), |value| {
            usize::try_from(value).unwrap_or(500)
        });
    let (policy, undo_window_ms) = live_policy();
    let service_for_scan = Arc::clone(service);
    let scan_paths = paths.clone();
    let snapshot =
        tokio::task::spawn_blocking(move || scan_snapshot(&service_for_scan, limit, &scan_paths))
            .await
            .map_err(|err| anyhow!("storage.usage scan task panicked: {err}"))??;
    let pending = tokio::task::spawn_blocking({
        let service = Arc::clone(service);
        move || pending_receipts(&service)
    })
    .await
    .map_err(|err| anyhow!("storage.usage receipts task panicked: {err}"))??;
    Ok(StorageUsageResult {
        snapshot,
        policy,
        undo_window_ms,
        pending: pending.iter().map(wire_receipt).collect(),
    })
}

/// `storage.cleanup.preview` (M156 T1): the real scan folded through the
/// live policy — the A1 consent split is part of the answer.
///
/// # Errors
///
/// [`anyhow::Error`] for storage/scan failures.
pub async fn handle_storage_cleanup_preview(
    service: &Arc<ArtifactService>,
) -> Result<StorageCleanupPreviewResult> {
    let paths = ScanPaths::default_paths(crate::logging::default_log_dir());
    handle_storage_cleanup_preview_with_paths(service, &paths).await
}

/// The paths-injected preview seam (the test deterministic path; M24).
///
/// # Errors
///
/// See [`handle_storage_cleanup_preview`].
pub async fn handle_storage_cleanup_preview_with_paths(
    service: &Arc<ArtifactService>,
    paths: &ScanPaths,
) -> Result<StorageCleanupPreviewResult> {
    let (policy, _undo) = live_policy();
    let service_for_scan = Arc::clone(service);
    let scan_paths = paths.clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        scan_snapshot(
            &service_for_scan,
            usize::try_from(MAX_STORAGE_FACTS).unwrap_or(500),
            &scan_paths,
        )
    })
    .await
    .map_err(|err| anyhow!("cleanup preview scan task panicked: {err}"))??;
    Ok(StorageCleanupPreviewResult {
        plan: plan_cleanup(&policy, &snapshot),
    })
}

/// `storage.cleanup.apply` (M156 T1): the plan runs again over a fresh
/// scan, the A1 consent flag is re-checked (fail-closed), the reversible
/// items stage into the trash, and the irreversible log/cache items are
/// executed here (the daemon's own directories). The executor runs off
/// the async runtime (INV-01).
///
/// # Errors
///
/// [`anyhow::Error`] for a refused consent gate and storage failures.
pub async fn handle_storage_cleanup_apply(
    service: &Arc<ArtifactService>,
    p: &StorageCleanupApplyParams,
) -> Result<StorageCleanupApplyResult> {
    let paths = ScanPaths::default_paths(crate::logging::default_log_dir());
    handle_storage_cleanup_apply_with_paths(service, p, &paths).await
}

/// The paths-injected apply seam (the test deterministic path; M24).
///
/// # Errors
///
/// See [`handle_storage_cleanup_apply`].
pub async fn handle_storage_cleanup_apply_with_paths(
    service: &Arc<ArtifactService>,
    p: &StorageCleanupApplyParams,
    paths: &ScanPaths,
) -> Result<StorageCleanupApplyResult> {
    let (policy, undo_window_ms) = live_policy();
    let service_for_scan = Arc::clone(service);
    let paths_for_scan = paths.clone();
    let consent = p.consent;
    let (log_cap, cache_cap) = (policy.logs_max_total_bytes, policy.cache_cap_bytes);
    let (_snapshot, plan, now_ms) = tokio::task::spawn_blocking(move || {
        let snapshot = scan_snapshot(
            &service_for_scan,
            usize::try_from(MAX_STORAGE_FACTS).unwrap_or(500),
            &paths_for_scan,
        )?;
        let plan = plan_cleanup(&policy, &snapshot);
        Ok::<_, anyhow::Error>((snapshot, plan, braid_store::artifacts::now_ms()))
    })
    .await
    .map_err(|err| anyhow!("cleanup apply scan task panicked: {err}"))??;
    // A1 fail-closed: the executor refuses the plan itself, and the wire
    // refuses before the executor when any auto item would touch a
    // consent-gated target (the preview the user confirmed is the plan —
    // a stale auto list is never executed).
    if !consent && plan.items.iter().any(|item| item.consent_required) {
        return Err(anyhow::Error::new(coded_params(
            "the plan contains consent-gated items (artifacts referenced by active sessions \
             or not yet applied) — pass the user's consent to clean them"
                .to_string(),
        )));
    }
    // The irreversible bulk items run against the daemon's directories
    // first (INV-12: they are flagged irreversible in the plan, never
    // undoable). The prunes walk their own directories; the plan only
    // decides whether a category is over its cap.
    let reclaimed_irreversible = {
        let has_log_items = plan
            .items
            .iter()
            .any(|item| item.category == StorageCategory::Logs && !item.consent_required);
        let has_cache_items = plan
            .items
            .iter()
            .any(|item| item.category == StorageCategory::Caches && !item.consent_required);
        let log_dir = paths.log_dir.clone();
        let cache_dir = paths.chart_cache_dir.clone();
        tokio::task::spawn_blocking(move || {
            let mut reclaimed = 0_u64;
            if has_log_items {
                reclaimed = reclaimed
                    .saturating_add(crate::storage_janitor::prune_log_rolls(&log_dir, log_cap)?);
            }
            if has_cache_items {
                reclaimed = reclaimed.saturating_add(crate::storage_janitor::evict_chart_cache(
                    &cache_dir, cache_cap,
                )?);
            }
            Ok::<u64, anyhow::Error>(reclaimed)
        })
        .await
        .map_err(|err| anyhow!("cleanup bulk task panicked: {err}"))??
    };
    let reversible_items: Vec<CleanupItem> = plan
        .items
        .iter()
        .filter(|item| item.category == StorageCategory::Artifacts)
        .cloned()
        .collect();
    let service_for_apply = Arc::clone(service);
    let applied = tokio::task::spawn_blocking(move || {
        cleanup::apply_cleanup(
            &service_for_apply,
            &reversible_items,
            consent,
            now_ms,
            undo_window_ms,
        )
    })
    .await
    .map_err(|err| anyhow!("cleanup apply task panicked: {err}"))??;
    Ok(StorageCleanupApplyResult {
        token: applied.token,
        deadline_ms: applied.deadline_ms,
        staged_blobs: applied.staged_blobs,
        discarded_artifacts: applied.discarded_artifacts,
        reclaimed_bytes: applied.reclaimed_bytes,
        reclaimed_bytes_irreversible: reclaimed_irreversible,
    })
}

/// `storage.undo` (M156 T1): the undo window's restore, by token.
///
/// # Errors
///
/// [`anyhow::Error`] for an unknown token, a closed window and storage
/// failures.
pub async fn handle_storage_undo(
    service: &Arc<ArtifactService>,
    p: &StorageUndoParams,
) -> Result<StorageUndoResult> {
    if !p.fields_bounded() {
        return Err(anyhow!("storage.undo token exceeds the field budget"));
    }
    let token = p.token.clone();
    let service_for_undo = Arc::clone(service);
    let report = tokio::task::spawn_blocking(move || undo_staged_inner(&service_for_undo, &token))
        .await
        .map_err(|err| anyhow!("storage.undo task panicked: {err}"))??;
    Ok(StorageUndoResult {
        restored_blobs: report.restored_blobs,
        restored_artifacts: report.restored_artifacts,
    })
}

/// The undo edge with the honest clock (the executor's window check).
fn undo_staged_inner(
    service: &ArtifactService,
    token: &str,
) -> Result<braid_store::cleanup::UndoReport> {
    let now_ms = braid_store::artifacts::now_ms();
    braid_store::cleanup::undo_staged(service, token, now_ms)
}

/// `storage.export` (M156 T2): the whole-store transfer written into the
/// daemon's Downloads directory (`braid-artifact-store-<stamp>/`); the
/// peer never names a destination (INV-10) and the bytes never ride the
/// wire.
///
/// # Errors
///
/// [`anyhow::Error`] when the Downloads directory cannot be resolved or
/// the transfer fails.
pub async fn handle_storage_export(service: &Arc<ArtifactService>) -> Result<StorageExportResult> {
    let dest = dirs::download_dir()
        .ok_or_else(|| anyhow!("could not resolve the Downloads directory for the export"))?;
    handle_storage_export_with_dest(service, &dest).await
}

/// The dest-injected export seam (the test deterministic path; M24).
///
/// # Errors
///
/// See [`handle_storage_export`].
pub async fn handle_storage_export_with_dest(
    service: &Arc<ArtifactService>,
    dest: &Path,
) -> Result<StorageExportResult> {
    let stamp = braid_store::artifacts::now_ms();
    let target = dest.join(format!("braid-artifact-store-{stamp}"));
    let service_for_export = Arc::clone(service);
    let report = tokio::task::spawn_blocking(move || {
        braid_store::store_transfer::export_store(&service_for_export, &target, stamp)
    })
    .await
    .map_err(|err| anyhow!("storage.export task panicked: {err}"))??;
    Ok(StorageExportResult {
        path: report.path.display().to_string(),
        artifacts: report.artifacts,
        blobs: report.blobs,
        bytes: report.bytes,
    })
}

/// The coded `E3004` validation error (`docs/protocol/v2.md` §9).
fn coded_params(message: String) -> CodedError {
    CodedError::new(ErrorCode::ParamsInvalid, message)
}

/// The wire's lean receipt mirror.
fn wire_receipt(receipt: &CleanupReceipt) -> PendingCleanup {
    PendingCleanup {
        token: receipt.token.clone(),
        deadline_ms: receipt.deadline_ms,
        staged_blobs: receipt.staged_blobs.len(),
        discarded_artifacts: receipt.discarded.len(),
        reclaimed_bytes: receipt.reclaimed_bytes,
    }
}

/// The bounded scan (M156 T1's per-category usage + the artifact facts +
/// the orphan blobs the planner decides on). Every walk is file-capped;
/// ages come from the store stamps and the fs mtimes.
///
/// # Errors
///
/// [`anyhow::Error`] for storage and filesystem failures.
pub fn scan_snapshot(
    service: &ArtifactService,
    fact_limit: usize,
    paths: &ScanPaths,
) -> Result<UsageSnapshot> {
    let now_ms = braid_store::artifacts::now_ms();
    let cas = service.cas();

    // The artifact facts (the planner's A1 input): the bounded page of
    // documents, plus the session-liveness probe (M72: a live session is
    // a row that is neither archived nor pruned).
    let documents = service.list(fact_limit)?;
    let shared = service.store();
    let store = shared.lock().map_err(|_| anyhow!("store lock poisoned"))?;
    let sessions: std::collections::BTreeSet<String> = store
        .recent_sessions(1_000)?
        .into_iter()
        .filter(|session| !session.archived)
        .map(|session| session.id)
        .collect();
    drop(store);
    let mut artifacts = Vec::with_capacity(documents.len());
    let mut worktree_dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for document in &documents {
        if let Some(worktree) = &document.location.worktree
            && worktree_dirs.len() < WORKTREE_DIR_CAP
        {
            worktree_dirs.insert(worktree.clone());
        }
        let referenced = document
            .source
            .session
            .as_ref()
            .is_some_and(|session| sessions.contains(session));
        artifacts.push(braid_model::storage_policy::ArtifactFact {
            id: document.id.clone(),
            name: document.name.clone(),
            sha256: document.sha256.clone(),
            size: document.size,
            age_ms: now_ms.saturating_sub(document.created_at_ms),
            state: document.state.as_str().to_string(),
            referenced_by_active_session: referenced,
        });
    }

    // The orphan blobs (M131 A3 leaks): CAS blobs no row references.
    let referenced_hashes: std::collections::BTreeSet<&str> = documents
        .iter()
        .map(|document| document.sha256.as_str())
        .collect();
    let mut orphan_blobs = Vec::new();
    for sha256 in cas.blobs()? {
        if referenced_hashes.contains(sha256.as_str()) {
            continue;
        }
        let size = cas.size(&sha256)?.unwrap_or(0);
        let age_ms = fs_age_ms(&cas.blob_path(&sha256)?, now_ms);
        orphan_blobs.push(OrphanBlob {
            sha256,
            size,
            age_ms,
        });
    }

    // The CAS bytes (the artifacts category's real on-disk number).
    let artifacts_bytes = cas.usage()?;
    let oldest = artifacts.iter().map(|fact| fact.age_ms).max();
    let newest = artifacts.iter().map(|fact| fact.age_ms).min();
    let mut categories = vec![CategoryUsage {
        category: StorageCategory::Artifacts,
        bytes: artifacts_bytes,
        items: cas.blobs()?.len(),
        oldest_age_ms: oldest,
        newest_age_ms: newest,
    }];

    // Worktrees (report-only): the M140-mapped directories, bounded.
    let mut worktree_bytes = 0_u64;
    let mut worktree_ages: Vec<u64> = Vec::new();
    for dir in worktree_dirs.iter().take(WORKTREE_DIR_CAP) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            let (bytes, entries) = bounded_du(&path)?;
            worktree_bytes = worktree_bytes.saturating_add(bytes);
            if entries > 0 {
                worktree_ages.push(fs_age_ms(&path, now_ms));
            }
        }
    }
    categories.push(CategoryUsage {
        category: StorageCategory::Worktrees,
        bytes: worktree_bytes,
        items: worktree_dirs.len(),
        oldest_age_ms: worktree_ages.iter().max().copied(),
        newest_age_ms: worktree_ages.iter().min().copied(),
    });

    // Logs (the M15 dir) and caches (the M109 chart dir): real walks.
    let (log_bytes, log_items, log_ages) = dir_stats(&paths.log_dir)?;
    categories.push(CategoryUsage {
        category: StorageCategory::Logs,
        bytes: log_bytes,
        items: log_items,
        oldest_age_ms: log_ages.iter().max().copied(),
        newest_age_ms: log_ages.iter().min().copied(),
    });
    let (cache_bytes, cache_items, cache_ages) = dir_stats(&paths.chart_cache_dir)?;
    categories.push(CategoryUsage {
        category: StorageCategory::Caches,
        bytes: cache_bytes,
        items: cache_items,
        oldest_age_ms: cache_ages.iter().max().copied(),
        newest_age_ms: cache_ages.iter().min().copied(),
    });

    // The database file (the M12 store; reclaimed via `braid db vacuum`).
    let db_bytes = std::fs::metadata(&paths.db_path).map_or(0, |meta| meta.len());
    categories.push(CategoryUsage {
        category: StorageCategory::Database,
        bytes: db_bytes,
        items: usize::from(db_bytes > 0),
        oldest_age_ms: None,
        newest_age_ms: None,
    });

    Ok(UsageSnapshot {
        now_ms,
        categories,
        artifacts,
        orphan_blobs,
    })
}

/// One bounded du walk: `(bytes, files)` with the entry cap (INV-13).
fn bounded_du(dir: &Path) -> Result<(u64, usize)> {
    let mut bytes = 0_u64;
    let mut files = 0_usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            if files >= DU_FILE_CAP {
                return Ok((bytes, files));
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                bytes = bytes.saturating_add(meta.len());
                files += 1;
            }
        }
    }
    Ok((bytes, files))
}

/// `(bytes, files, ages)` for one directory (logs/caches), file-capped.
fn dir_stats(dir: &Path) -> Result<(u64, usize, Vec<u64>)> {
    let (bytes, files) = bounded_du(dir)?;
    let mut ages = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok((bytes, files, ages));
    };
    let now_ms = braid_store::artifacts::now_ms();
    for entry in entries.flatten().take(DU_FILE_CAP) {
        ages.push(fs_age_ms(&entry.path(), now_ms));
    }
    Ok((bytes, files, ages))
}

/// The file's age relative to `now_ms` (mtime); `0` when unknowable.
fn fs_age_ms(path: &Path, now_ms: u64) -> u64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            now_ms.saturating_sub(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        })
}

/// `storage.wipe` (M163 T3): the Privacy pane's delete-all. The explicit
/// `confirm` flag is mandatory (the action is irreversible — INV-12's
/// clearly-flagged clause; `E4002` without it) and the whole wipe runs
/// off the async runtime (INV-01).
///
/// # Errors
///
/// See [`handle_storage_wipe_with_paths`].
pub async fn handle_storage_wipe(
    service: &Arc<ArtifactService>,
    p: &StorageWipeParams,
) -> Result<StorageWipeResult> {
    let paths = ScanPaths::default_paths(crate::logging::default_log_dir());
    handle_storage_wipe_with_paths(service, p, &paths).await
}

/// The paths-injected wipe seam (the test deterministic path; M24 — the
/// wipe touches the rig's directories, never the production run dir).
///
/// # Errors
///
/// The coded `E4002` error without the confirmation flag;
/// [`anyhow::Error`] for store/CAS/fs failures.
pub async fn handle_storage_wipe_with_paths(
    service: &Arc<ArtifactService>,
    p: &StorageWipeParams,
    paths: &ScanPaths,
) -> Result<StorageWipeResult> {
    if !p.confirm {
        return Err(anyhow::Error::new(CodedError::new(
            ErrorCode::StateConflict,
            "storage.wipe requires the explicit confirm flag — the delete-all is irreversible (INV-12)",
        )));
    }
    let service = Arc::clone(service);
    let scan = paths.clone();
    let receipt = tokio::task::spawn_blocking(move || wipe_everything(&service, &scan))
        .await
        .map_err(|err| anyhow!("storage.wipe task panicked: {err}"))??;
    Ok(receipt)
}

/// The delete-all executor (M163 T3): the CAS blobs, every metadata
/// category (the store's transactional receipt), the M15 log dir and the
/// M109 chart cache. The file walks stay capped (INV-13). Sync by design:
/// the daemon runs it inside `spawn_blocking` (INV-01), the `braid
/// storage --wipe` verb calls it directly (a short-lived process).
///
/// # Errors
///
/// [`anyhow::Error`] for store/CAS/fs failures.
pub fn wipe_everything(service: &ArtifactService, paths: &ScanPaths) -> Result<StorageWipeResult> {
    let mut categories: Vec<WipedCategory> = Vec::new();
    // 1. The content-addressed blobs (the usage before the removal —
    // every blob goes, nothing is "referenced" once the rows are gone).
    let cas_bytes = service.cas().usage()?;
    let mut blobs = 0_u64;
    for sha in service.cas().blobs()? {
        if service.cas().remove(&sha)? {
            blobs = blobs.saturating_add(1);
        }
    }
    categories.push(WipedCategory {
        category: "artifact blobs (CAS)".to_string(),
        items: blobs,
        bytes: cas_bytes,
    });
    // 2. The metadata rows (one transactional receipt from the store).
    let store = service.store();
    let counts = {
        let guard = store.lock().map_err(|_| anyhow!("store lock poisoned"))?;
        guard.wipe_user_data()?
    };
    let row_categories: [(&str, u64); 12] = [
        ("sessions", counts.sessions),
        ("events", counts.events),
        ("notification receipts", counts.notifications),
        ("attention items", counts.attention_items),
        (
            "matching corrections & aliases",
            counts.corrections.saturating_add(counts.aliases),
        ),
        ("artifact records", counts.artifacts),
        (
            "apply/review/ledger rows",
            counts
                .artifact_applies
                .saturating_add(counts.artifact_reviews)
                .saturating_add(counts.ledger_entries),
        ),
        ("hand-off links", counts.handoff_links),
        ("session notes", counts.notes),
        ("session bookmarks", counts.bookmarks),
        ("prompt-library index", counts.prompt_index),
        ("sync records", counts.sync_records),
    ];
    let mut row_categories: Vec<(&str, u64)> = row_categories.into_iter().collect();
    if counts.provenance > 0 {
        row_categories.push(("agent provenance", counts.provenance));
    }
    for (category, items) in row_categories {
        categories.push(WipedCategory {
            category: category.to_string(),
            items,
            bytes: 0,
        });
    }
    // 3. The braid-owned files on disk: the M15 logs and the M109 chart
    // cache (the same dirs the usage scan walks).
    let (log_files, log_bytes) = wipe_dir_files(&paths.log_dir)?;
    categories.push(WipedCategory {
        category: "log files".to_string(),
        items: log_files,
        bytes: log_bytes,
    });
    let (chart_files, chart_bytes) = wipe_dir_files(&paths.chart_cache_dir)?;
    categories.push(WipedCategory {
        category: "chart cache".to_string(),
        items: chart_files,
        bytes: chart_bytes,
    });
    let reclaimed_bytes = categories.iter().fold(0_u64, |total, category| {
        total.saturating_add(category.bytes)
    });
    Ok(StorageWipeResult {
        categories,
        reclaimed_bytes,
    })
}

/// Removes every file directly under `dir` (one level — the log rolls and
/// the chart cache are flat), capped by [`DU_FILE_CAP`] (INV-13). Returns
/// the (files, bytes) the wipe reclaimed.
fn wipe_dir_files(dir: &Path) -> Result<(u64, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok((0, 0));
    };
    let mut files = 0_u64;
    let mut bytes = 0_u64;
    for entry in entries.flatten().take(DU_FILE_CAP) {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        if std::fs::remove_file(entry.path()).is_ok() {
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(size);
        }
    }
    Ok((files, bytes))
}
