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
    WorktreePruneResult, WorktreeRemoveParams, WorktreeRemoveResult, ZipFetchParams,
    ZipFetchResult,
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
    // M91 note: the v2 `config.set` params stay schema-frozen (M6/M23
    // drift gates); the "Pause `ContextBraid`" toggle rides the v1
    // `update_config` shim until the next schema revision, so `paused` is
    // `None` here and the flag is only touched over the v1 message.
    let changed = registry
        .update_config(
            p.auto_download_zip,
            p.favorite_editor.clone(),
            p.notify_when_focused,
            p.terminal.clone(),
            None,
        )
        .await
        .map_err(V2Error::from)?;
    Ok(braid_proto::v2::ConfigSetResult { changed })
}

/// `config.describe` (M96 T1, `docs/milestones/M96.md`: "show effective
/// values and their source layer"): the layered v2 view the settings
/// panes render — per-section provenance from the same loader inputs the
/// M14 watcher merges, the exact validation problems, and the live
/// `config.get` projection the editable controls bind to. The file reads
/// run off the actor (INV-01: blocking work never on the registry task);
/// a load failure degrades to defaults with the exact problem (M14 A1).
pub(crate) async fn handle_config_describe(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<braid_proto::v2::ConfigDescribeResult, V2Error> {
    // The authoritative in-memory state for the editable keys (INV-15:
    // the panes bind to what the daemon runs, not what a file says).
    let view = registry.config_view().await.map_err(V2Error::from)?;
    let live = braid_proto::v2::ConfigGetResult {
        auto_download_zip: view.auto_download_zip,
        favorite_editor: view.favorite_editor,
        notify_when_focused: view.notify_when_focused,
        min_working_ms: view.min_working_ms,
        editors: view.editors,
        paused: Some(view.paused),
    };
    // The layered provenance: reload from the same files the watcher
    // watches (spawn_blocking — INV-01), describe per section, collect
    // the loader's exact errors plus the effective config's validation.
    // The system layer rides `None` exactly like the daemon's own loader
    // and watcher (no system path is resolved anywhere today, M14 T1's
    // machinery stands ready) — `system_path` stays `None`, never a
    // fabricated path (INV-15).
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let describe = tokio::task::spawn_blocking(move || {
        let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
        braid_model::config_v2::load_layered_for_paths(None, &user, &runtime).map(|report| {
            let effective = report.effective_config(&runtime);
            let mut problems: Vec<String> = report
                .errors()
                .iter()
                .map(|error| match error.line {
                    Some(ln) => format!("{} (line {ln})", error.message),
                    None => error.message.clone(),
                })
                .collect();
            problems.extend(effective.validate());
            let sections = braid_model::config_v2::ConfigSectionProvenance::describe(
                report
                    .system
                    .as_ref()
                    .and_then(|outcome| outcome.specified()),
                report.user.as_ref().and_then(|outcome| outcome.specified()),
                &runtime,
            );
            braid_proto::v2::ConfigDescribeResult {
                schema_version: effective.schema_version,
                sections,
                problems,
                live,
                user_path: Some(user.to_string_lossy().into_owned()),
                system_path: None,
            }
        })
    })
    .await
    .context("config.describe load task failed")?
    .map_err(V2Error::from)?;
    Ok(describe)
}

/// `config.root_options.set` (M96 T2 slice 2, `docs/milestones/M96.md`:
/// "Repositories: roots, depth, ignore"): the new write seam behind the
/// Repositories pane's per-root editing. The actor validates against the
/// configured roots (`E3003` unknown root, `E3004` bound violation),
/// upserts the M66 `RootOption`, persists through the executor and reports
/// the changed keys — the pane re-reads the describe instead of trusting
/// the local flip (INV-15).
pub(crate) async fn handle_root_options_set(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
    p: &braid_proto::v2::ConfigRootOptionsSetParams,
) -> Result<braid_proto::v2::ConfigRootOptionsSetResult, V2Error> {
    let changed = registry
        .set_root_options(
            p.root.clone(),
            p.depth,
            p.ignore.clone(),
            user_path.cloned(),
        )
        .await
        .map_err(V2Error::from)?;
    Ok(braid_proto::v2::ConfigRootOptionsSetResult { changed })
}

/// `platforms.catalogue` (M96 T2 slice 2): the M35 single platform registry
/// served over the protocol — agent platforms, browsers and the terminal
/// catalogue with the M57 focus drivers, each row probed for installation
/// exactly like the editor catalogue (M59 T2). A pure read over the
/// actor-owned state; the per-site consent states stay extension-side
/// (M45's deviation note), so none are served here (INV-15).
pub(crate) async fn handle_platform_catalogue(
    registry: &RegistryHandle,
) -> Result<braid_proto::v2::PlatformCatalogueResult, V2Error> {
    registry.platform_catalogue().await.map_err(V2Error::from)
}

/// `notifications.policies` (M96 T2 slice 2: "Notifications: policies (M110)
/// preview"): the effective policy set the delivery paths evaluate,
/// flattened for the pane, plus the M91 pause gate — while paused the set
/// is empty, the honest "nothing will deliver" state (INV-15).
pub(crate) async fn handle_notification_policies(
    registry: &RegistryHandle,
) -> Result<braid_proto::v2::NotificationPoliciesResult, V2Error> {
    registry
        .notification_policies()
        .await
        .map_err(V2Error::from)
}

/// Routes the M96 slice-2 settings methods (`docs/milestones/M96.md`):
/// `config.root_options.set` is the settings window's per-root write seam,
/// `platforms.catalogue` and `notifications.policies` are the two pane
/// catalogue reads. Routed in one place like the other catalogue groups.
pub(crate) async fn route_settings(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<RouteOutcome, V2Error> {
    if method == "config.root_options.set" {
        let p: braid_proto::v2::ConfigRootOptionsSetParams = params(raw_params)?;
        return result_envelope(
            v,
            id,
            &handle_root_options_set(registry, user_path, &p).await?,
        );
    }
    // Both catalogue reads take the empty params object.
    let _: braid_proto::v2::ConfigDescribeParams = params(raw_params)?;
    if method == "platforms.catalogue" {
        let result = handle_platform_catalogue(registry).await?;
        result_envelope(v, id, &result)
    } else {
        let result = handle_notification_policies(registry).await?;
        result_envelope(v, id, &result)
    }
}

/// Routes the config group (`config.get`, `config.set`, `config.describe`) —
/// moved out of `mod.rs` for the M1 A3 source-file budget; the wire arms and
/// comments are unchanged.
pub(crate) async fn route_config_group(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "config.get" => {
            let view = registry.config_view().await.map_err(V2Error::from)?;
            let result = braid_proto::v2::ConfigGetResult {
                auto_download_zip: view.auto_download_zip,
                favorite_editor: view.favorite_editor,
                notify_when_focused: view.notify_when_focused,
                min_working_ms: view.min_working_ms,
                editors: view.editors,
                paused: Some(view.paused),
            };
            result_envelope(v, id, &result)
        }
        "config.set" => {
            let p: ConfigSetParams = params(raw_params)?;
            let result = handle_config_set(registry, &p).await?;
            result_envelope(v, id, &result)
        }
        // M96 T1 (`docs/milestones/M96.md`): the settings panes' honest
        // read — the layered v2 view with per-section source layers, the
        // exact validation problems and the live `config.get` projection.
        // Read scope like `config.get`; the file reads run off the actor
        // (INV-01).
        _ => {
            let _: braid_proto::v2::ConfigDescribeParams = params(raw_params)?;
            let result = handle_config_describe(registry, user_path).await?;
            result_envelope(v, id, &result)
        }
    }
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
    let inputs = registry.discovery_inputs().await.map_err(V2Error::from)?;
    let repos = tokio::task::spawn_blocking(move || {
        // M66 T1: the auto sources resolve in the same blocking pass as the
        // root walk (INV-01), then validate through the engine's auto stage.
        let auto = inputs
            .auto
            .as_ref()
            .map_or_else(Vec::new, braid_git::auto_detect::candidate_paths);
        discovery::discover_from(&inputs.roots, &inputs.pinned, &auto)
    })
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

/// Routes the five M71 project methods (`docs/milestones/M71.md` T2/T4):
/// `project.set`/`project.remove` mutate the directory (persisted through
/// the store mirror), `project.mute` cascades to every member (A1), and
/// `project.list`/`project.suggest` are deterministic reads.
pub(crate) async fn route_project(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "project.set" => {
            let p: braid_proto::v2::ProjectSetParams = params(raw_params)?;
            registry.set_project(p.group).await.map_err(V2Error::from)?;
            result_envelope(v, id, &serde_json::Value::Null)
        }
        "project.remove" => {
            let p: braid_proto::v2::ProjectRemoveParams = params(raw_params)?;
            let removed = registry
                .remove_project(&p.name)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &braid_proto::v2::ProjectRemoveResult { removed })
        }
        "project.mute" => {
            let p: braid_proto::v2::ProjectMuteParams = params(raw_params)?;
            let result = registry
                .project_mute(&p.name, p.duration_ms)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        "project.suggest" => {
            let suggestions = registry.suggest_projects().await.map_err(V2Error::from)?;
            result_envelope(
                v,
                id,
                &braid_proto::v2::ProjectSuggestResult { suggestions },
            )
        }
        _ => {
            let groups = registry.list_projects().await.map_err(V2Error::from)?;
            result_envelope(v, id, &braid_proto::v2::ProjectListResult { groups })
        }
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

/// `diff.get` (M83 T3, `docs/milestones/M83.md`): the cached tree-pair
/// diff of one repository — the blocking gix work runs off the actor
/// (INV-01), the global [`braid_git::diff::DiffService`] carries the
/// (tree, tree) cache and [`braid_git::diff::paginate_files`] slices the
/// path-sorted page.
pub(crate) async fn handle_diff_get(
    p: &braid_proto::v2::DiffGetParams,
) -> Result<braid_proto::v2::DiffGetResult, V2Error> {
    let repo_path = PathBuf::from(p.repo_path.trim());
    let from = p.from.trim().to_string();
    let to = p.to.trim().to_string();
    let request = braid_git::diff::DiffRequest {
        include_patch: p.include_patch,
    };
    let offset = p.offset;
    let limit = p.limit;
    let result = tokio::task::spawn_blocking(move || {
        braid_git::diff::DiffService::global().diff_trees(&repo_path, &from, &to, request)
    })
    .await
    .context("diff.get task failed")?
    .map_err(V2Error::from)?;
    let (files, total_files) = braid_git::diff::paginate_files(&result.files, offset, limit);
    Ok(braid_proto::v2::DiffGetResult {
        stats: braid_proto::v2::DiffStatsDto {
            files_changed: result.stats.files_changed,
            additions: result.stats.additions,
            deletions: result.stats.deletions,
        },
        files: files.iter().map(file_diff_dto).collect(),
        total_files,
        from_tree: result.from_tree.clone(),
        to_tree: result.to_tree.clone(),
    })
}

/// `repo.health` (M85 T3, `docs/milestones/M85.md`): the health report of
/// one repository — the secret scan over the changed content of
/// `from` → `to` (defaults: the last commit) plus the working-tree health
/// checks. The blocking gix work runs off the actor (INV-01, M85 A2).
pub(crate) async fn handle_repo_health(
    p: &braid_proto::v2::RepoHealthParams,
) -> Result<braid_proto::v2::RepoHealthResult, V2Error> {
    let repo_path = PathBuf::from(p.repo_path.trim());
    let from = p.from.clone().unwrap_or_default();
    let to = p.to.clone().unwrap_or_default();
    let report = tokio::task::spawn_blocking(move || {
        braid_git::health::repo_health_report(&repo_path, &from, &to)
    })
    .await
    .context("repo.health task failed")?
    .map_err(V2Error::from)?;
    Ok(braid_proto::v2::RepoHealthResult {
        findings: report
            .findings
            .iter()
            .map(|finding| braid_proto::v2::SecretFindingDto {
                rule_id: finding.rule_id.clone(),
                path: finding.path.clone(),
                line: finding.line,
                content_hash: finding.content_hash,
                preview: finding.preview.clone(),
            })
            .collect(),
        signals: report
            .signals
            .iter()
            .map(|signal| {
                let (kind, path, value, detail) = match &signal.kind {
                    braid_git::health::HealthSignalKind::UntrackedLargeFile { path, size } => (
                        "untracked_large_file",
                        Some(path.clone()),
                        Some(*size),
                        None,
                    ),
                    braid_git::health::HealthSignalKind::MissingIgnore { path } => {
                        ("missing_ignore", Some(path.clone()), None, None)
                    }
                    braid_git::health::HealthSignalKind::StaleBranch { name, days } => (
                        "stale_branch",
                        Some(name.clone()),
                        Some(u64::try_from(*days).unwrap_or(0)),
                        None,
                    ),
                    braid_git::health::HealthSignalKind::LfsMisconfigured { detail } => {
                        ("lfs_misconfigured", None, None, Some(detail.clone()))
                    }
                    braid_git::health::HealthSignalKind::ConflictMarkers { path, line } => (
                        "conflict_markers",
                        Some(path.clone()),
                        Some(u64::from(*line)),
                        None,
                    ),
                };
                braid_proto::v2::HealthSignalDto {
                    kind: kind.to_string(),
                    path,
                    value,
                    detail,
                }
            })
            .collect(),
        stats: braid_proto::v2::ScanStatsDto {
            files_scanned: u32::try_from(report.stats.files_scanned).unwrap_or(u32::MAX),
            lines_scanned: u32::try_from(report.stats.lines_scanned).unwrap_or(u32::MAX),
            bytes_scanned: u32::try_from(report.stats.bytes_scanned).unwrap_or(u32::MAX),
            skipped_oversized: u32::try_from(report.stats.skipped_oversized).unwrap_or(u32::MAX),
            truncated: report.stats.truncated,
        },
    })
}

/// Maps a service [`braid_git::diff::FileDiff`] onto the wire entry (M83).
fn file_diff_dto(file: &braid_git::diff::FileDiff) -> braid_proto::v2::FileDiffDto {
    braid_proto::v2::FileDiffDto {
        path: file.path.clone(),
        old_path: file.old_path.clone(),
        kind: match file.kind {
            braid_git::diff::FileChangeKind::Added => "added",
            braid_git::diff::FileChangeKind::Modified => "modified",
            braid_git::diff::FileChangeKind::Deleted => "deleted",
            braid_git::diff::FileChangeKind::Renamed => "renamed",
            braid_git::diff::FileChangeKind::Copied => "copied",
        }
        .to_string(),
        additions: file.additions,
        deletions: file.deletions,
        content: match file.content {
            braid_git::diff::ContentSummarization::Inlined => "inlined",
            braid_git::diff::ContentSummarization::Binary => "binary",
            braid_git::diff::ContentSummarization::LfsPointer => "lfs_pointer",
            braid_git::diff::ContentSummarization::Oversized => "oversized",
        }
        .to_string(),
        truncated: file.truncated,
        hunks: file
            .hunks
            .iter()
            .map(|hunk| braid_proto::v2::HunkDto {
                old_start: hunk.old_start,
                old_lines: hunk.old_lines,
                new_start: hunk.new_start,
                new_lines: hunk.new_lines,
                lines: hunk
                    .lines
                    .iter()
                    .map(|line| braid_proto::v2::HunkLineDto {
                        kind: line.kind.clone(),
                        old_number: line.old_number,
                        new_number: line.new_number,
                        content: line.content.clone(),
                    })
                    .collect(),
            })
            .collect(),
        unified: file.unified.clone(),
    }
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

/// Routes the M72 session methods (`docs/milestones/M72.md` T4) plus the
/// M95 timeline read (`docs/milestones/M95.md` T1): `session.list`,
/// `session.get` and `session.timeline` are honest reads;
/// `session.archive` is the user-actioned lifecycle mutation.
pub(crate) async fn route_sessions(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "session.get" => {
            let p: braid_proto::v2::SessionGetParams = params(raw_params)?;
            let session = registry.session_get(&p.id).await.map_err(V2Error::from)?;
            result_envelope(v, id, &braid_proto::v2::SessionGetResult { session })
        }
        "session.timeline" => {
            let p: braid_proto::v2::SessionTimelineParams = params(raw_params)?;
            let timeline = registry
                .session_timeline(&p.id, p.limit)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &timeline)
        }
        "session.archive" => {
            let p: braid_proto::v2::SessionArchiveParams = params(raw_params)?;
            let archived = registry
                .session_archive(&p.id)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &braid_proto::v2::SessionArchiveResult { archived })
        }
        _ => {
            let p: braid_proto::v2::SessionListParams = params(raw_params)?;
            let sessions = registry
                .session_list(p.kind.as_deref(), p.status.as_deref())
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &braid_proto::v2::SessionListResult { sessions })
        }
    }
}

/// `artifact.zip_fetch` (M48 T3, `docs/milestones/M48.md`): the
/// daemon-assisted artifact fetch. The consent gate reads the daemon-owned
/// config (`auto_download_zip`, M108) so the flip applies without any
/// extension-side state; the archive lands through the one M133
/// `DownloadManager` pipeline (streaming, inspection, quarantine, rename).
pub(crate) async fn handle_zip_fetch(
    registry: &RegistryHandle,
    p: &ZipFetchParams,
) -> Result<ZipFetchResult, V2Error> {
    let consent = registry
        .config_view()
        .await
        .map_err(V2Error::from)?
        .auto_download_zip;
    let downloads_dir =
        dirs::download_dir().ok_or_else(|| anyhow::anyhow!("could not resolve ~/Downloads"))?;
    let service = crate::zip_fetch::ZipFetchService::new(
        crate::zip_fetch::shared_http_source(),
        downloads_dir,
        crate::zip_fetch::shared_ledger(),
    )
    .map_err(V2Error::from)?;
    service.fetch(p, consent).await.map_err(V2Error::from)
}

/// Routes the five M182 CI-loop methods (`docs/milestones/M182.md`):
/// `ci_loop.status` is the honest explain read; `ci_loop.bind` declares
/// the branch→session (and optional push) target; `ci_loop.confirm` is
/// the user's one confirmation (A1); `ci_loop.stop`/`ci_loop.resume` are
/// the loop-guard switch (T2). Routed in one place like the other
/// catalogue groups.
pub(crate) async fn route_ci_loop(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        "ci_loop.bind" => {
            let p: braid_proto::v2::CiLoopBindParams = params(raw_params)?;
            registry.ci_loop_bind(p).await.map_err(V2Error::from)?;
            result_envelope(v, id, &serde_json::Value::Null)
        }
        "ci_loop.confirm" => {
            let p: braid_proto::v2::CiLoopConfirmParams = params(raw_params)?;
            let result = registry.ci_loop_confirm(&p.branch).await?;
            result_envelope(v, id, &result)
        }
        "ci_loop.stop" => {
            let p: braid_proto::v2::CiLoopStopParams = params(raw_params)?;
            registry
                .ci_loop_stop(&p.branch)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &serde_json::Value::Null)
        }
        "ci_loop.resume" => {
            let p: braid_proto::v2::CiLoopResumeParams = params(raw_params)?;
            registry
                .ci_loop_resume(&p.branch)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &serde_json::Value::Null)
        }
        _ => {
            let p: braid_proto::v2::CiLoopStatusParams = params(raw_params)?;
            let status = registry.ci_loop_status(&p.branch).await?;
            result_envelope(v, id, &status)
        }
    }
}
