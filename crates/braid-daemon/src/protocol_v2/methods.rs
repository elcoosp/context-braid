//! Typed handlers for the v2 method catalogue entries that need results the
//! legacy dispatch does not produce (`docs/protocol/v2.md` §5, M7 T1).
//!
//! M10: handlers drive the registry actor instead of locking `DaemonState`.

use crate::actors::daemon::RegistryHandle;
use crate::dispatch::validate_pinnable_repo;
use crate::protocol_v2::{RouteOutcome, V2Error, params, response_envelope, result_envelope};
use anyhow::Context as _;
use braid_git::discovery;
use braid_proto::v2::{
    ConfigSetParams, ReceiptsSeenParams, ReceiptsSeenResult, RepoAddParams, RepoAddResult,
    RepoEntry, RepoListResult, RepoMuteParams, RepoMuteResult, RepoOpenTarget, RepoRemoveParams,
    RepoRemoveResult, TabSyncParams, TabSyncResult, WorktreeCreateParams, WorktreeCreateResult,
    WorktreeEntry, WorktreeListParams, WorktreeListResult, WorktreeOpenParams, WorktreePruneParams,
    WorktreePruneResult, WorktreeRemoveParams, WorktreeRemoveResult,
};
use std::path::PathBuf;

/// `tab.sync` (REQ-023 idempotent snapshot upload): accepts the snapshot into
/// the session state and reports the H-062 idempotency split.
pub(crate) async fn handle_tab_sync(
    registry: &RegistryHandle,
    p: &TabSyncParams,
) -> Result<TabSyncResult, V2Error> {
    let outcome = registry
        .sync_tabs(p.tabs.clone(), p.profile_id.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(TabSyncResult {
        accepted: outcome.accepted,
        deduplicated: outcome.deduplicated,
    })
}

/// `repo.mute` re-arms (or toggles off, M0 behavior) the mute window and
/// reports the effective `muted_until_ms` (§5).
pub(crate) async fn handle_repo_mute(
    registry: &RegistryHandle,
    p: &RepoMuteParams,
) -> Result<RepoMuteResult, V2Error> {
    let muted_until_ms = registry
        .toggle_mute(p.repo_name.clone(), p.duration_ms)
        .await
        .map_err(V2Error::from)?;
    Ok(RepoMuteResult { muted_until_ms })
}

/// `receipts.seen` (M77 T3): records the visit; receipts merged after the
/// stamp highlight as new on the dashboard.
pub(crate) async fn handle_receipts_seen(
    registry: &RegistryHandle,
    p: &ReceiptsSeenParams,
) -> Result<ReceiptsSeenResult, V2Error> {
    let result = registry
        .receipts_seen(p.repo.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(result)
}

/// `config.set` validates through the M0 handler (H-025 `E3003`) and reports
/// the keys that actually changed (§5).
pub(crate) async fn handle_config_set(
    registry: &RegistryHandle,
    p: &ConfigSetParams,
) -> Result<braid_proto::v2::ConfigSetResult, V2Error> {
    let changed = registry
        .update_config(
            p.auto_download_zip,
            p.favorite_editor.clone(),
            p.notify_when_focused,
            p.terminal.clone(),
        )
        .await
        .map_err(V2Error::from)?;
    Ok(braid_proto::v2::ConfigSetResult { changed })
}

/// `repo.add` (M66 T3): validates the candidate off the actor (blocking gix
/// work, INV-01), pins it into the config (persisted via the executor) and
/// reports the canonical entry — A1 "a new user can add a root from the
/// UI/CLI and see repos immediately".
pub(crate) async fn handle_repo_add(
    registry: &RegistryHandle,
    p: &RepoAddParams,
) -> Result<RepoAddResult, V2Error> {
    let path = PathBuf::from(p.path.trim());
    let (canonical, name) = tokio::task::spawn_blocking(move || validate_pinnable_repo(&path))
        .await
        .context("repo.add validation task failed")?
        .map_err(V2Error::from)?;
    let canonical_text = canonical.to_string_lossy().into_owned();
    registry
        .pin_repo(canonical_text.clone(), name.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(RepoAddResult {
        repo_name: name,
        path: canonical_text,
        pinned: true,
    })
}

/// `repo.remove` (M66 T3): unpins the repository; `removed: false` when the
/// path was not pinned.
pub(crate) async fn handle_repo_remove(
    registry: &RegistryHandle,
    p: &RepoRemoveParams,
) -> Result<RepoRemoveResult, V2Error> {
    let removed = registry
        .unpin_repo(p.path.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(RepoRemoveResult { removed })
}

/// `repo.list` (M66 T3): a live discovery pass over the current roots and
/// pins (blocking work off the actor, INV-01); the fresh catalogue mirrors
/// into the store (M66 T2) and feeds the dashboard (A1 immediacy).
pub(crate) async fn handle_repo_list(registry: &RegistryHandle) -> Result<RepoListResult, V2Error> {
    let (roots, pinned) = registry.discovery_inputs().await.map_err(V2Error::from)?;
    let repos = tokio::task::spawn_blocking(move || discovery::discover(&roots, &pinned))
        .await
        .context("repo.list discovery task failed")?
        .repos;
    registry
        .record_catalogue(repos.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(RepoListResult {
        repos: repos
            .into_iter()
            .map(|repo| RepoEntry {
                name: repo.name,
                path: repo.path.to_string_lossy().into_owned(),
                pinned: repo.pinned,
            })
            .collect(),
    })
}

/// Routes the three M66 repository-catalogue methods (`repo.add`,
/// `repo.remove`, `repo.list`) — one arm in the router keeps the §5
/// catalogue table flat while the handlers live here.
pub(crate) async fn route_repo_catalogue(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "repo.add" => {
            let p: RepoAddParams = params(raw_params)?;
            result_envelope(v, id, &handle_repo_add(registry, &p).await?)
        }
        "repo.remove" => {
            let p: RepoRemoveParams = params(raw_params)?;
            result_envelope(v, id, &handle_repo_remove(registry, &p).await?)
        }
        _ => result_envelope(v, id, &handle_repo_list(registry).await?),
    }
}

/// `worktree.list` (M68 T1): the main + linked worktrees of one repository,
/// the blocking metadata read off the actor (INV-01).
async fn handle_worktree_list(p: &WorktreeListParams) -> Result<WorktreeListResult, V2Error> {
    let repo_path = PathBuf::from(p.repo_path.trim());
    let worktrees =
        tokio::task::spawn_blocking(move || braid_git::worktrees::list_worktrees(&repo_path))
            .await
            .context("worktree.list task failed")?
            .map_err(V2Error::from)?;
    Ok(WorktreeListResult {
        worktrees: worktrees.into_iter().map(worktree_entry).collect(),
    })
}

/// `worktree.create` (M68 T1): the predictable `<repo>-<branch>` worktree;
/// blocking git checkout off the actor (INV-01).
async fn handle_worktree_create(p: &WorktreeCreateParams) -> Result<WorktreeCreateResult, V2Error> {
    let repo_path = PathBuf::from(p.repo_path.trim());
    let parent_dir = p.parent_dir.as_deref().map(PathBuf::from);
    let branch = p.branch.trim().to_string();
    let created = tokio::task::spawn_blocking(move || {
        braid_git::worktrees::create_worktree(&repo_path, &branch, parent_dir.as_deref())
    })
    .await
    .context("worktree.create task failed")?
    .map_err(V2Error::from)?;
    Ok(WorktreeCreateResult {
        worktree: worktree_entry(created),
    })
}

/// `worktree.remove` (M68 T4): dirty worktrees are refused with the coded
/// `E4002` state conflict unless `confirm_dirty` is set; the blocking
/// removal runs off the actor (INV-01).
async fn handle_worktree_remove(p: &WorktreeRemoveParams) -> Result<WorktreeRemoveResult, V2Error> {
    let worktree_path = PathBuf::from(p.worktree_path.trim());
    let confirm_dirty = p.confirm_dirty;
    let removed = tokio::task::spawn_blocking(move || {
        braid_git::worktrees::remove_worktree(&worktree_path, &worktree_path, confirm_dirty)
    })
    .await
    .context("worktree.remove task failed")?
    .map_err(V2Error::from)?;
    Ok(WorktreeRemoveResult {
        removed: removed.removed,
    })
}

/// `worktree.prune` (M68 T1/A2): stale-metadata cleanup, off the actor.
async fn handle_worktree_prune(p: &WorktreePruneParams) -> Result<WorktreePruneResult, V2Error> {
    let repo_path = PathBuf::from(p.repo_path.trim());
    let pruned = tokio::task::spawn_blocking(move || braid_git::worktrees::prune_stale(&repo_path))
        .await
        .context("worktree.prune task failed")?
        .map_err(V2Error::from)?;
    Ok(WorktreePruneResult { pruned })
}

/// Routes the M68 worktree methods (`worktree.list`, `worktree.create`,
/// `worktree.remove`, `worktree.prune`, `worktree.open`).
pub(crate) async fn route_worktree(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "worktree.create" => {
            let p: WorktreeCreateParams = params(raw_params)?;
            result_envelope(v, id, &handle_worktree_create(&p).await?)
        }
        "worktree.remove" => {
            let p: WorktreeRemoveParams = params(raw_params)?;
            result_envelope(v, id, &handle_worktree_remove(&p).await?)
        }
        "worktree.prune" => {
            let p: WorktreePruneParams = params(raw_params)?;
            result_envelope(v, id, &handle_worktree_prune(&p).await?)
        }
        "worktree.open" => {
            let p: WorktreeOpenParams = params(raw_params)?;
            // M68 T1: a worktree opens like any repository target (REQ-048);
            // the validated path keeps the M9 admission semantics.
            crate::dispatch::open_validated_target(
                registry,
                &p.worktree_path,
                p.target == RepoOpenTarget::Editor,
            )
            .await
            .map_err(V2Error::from)?;
            Ok(RouteOutcome::Reply(response_envelope(
                v,
                id,
                serde_json::Value::Null,
            )))
        }
        _ => result_envelope(v, id, &handle_worktree_list_by_params(raw_params).await?),
    }
}

/// The `worktree.list` tail of [`route_worktree`] (params parsed here so
/// the match arm stays flat).
async fn handle_worktree_list_by_params(
    raw_params: &serde_json::Value,
) -> Result<WorktreeListResult, V2Error> {
    let p: WorktreeListParams = params(raw_params)?;
    handle_worktree_list(&p).await
}

/// Maps a service [`braid_git::worktrees::WorktreeInfo`] onto the wire
/// entry (M68 T1).
fn worktree_entry(info: braid_git::worktrees::WorktreeInfo) -> WorktreeEntry {
    WorktreeEntry {
        name: info.name,
        path: info.path.to_string_lossy().into_owned(),
        branch: info.branch,
        head_sha: info.head_sha,
        is_main: info.is_main,
        prunable: info.prunable,
        detached: info.detached,
    }
}
