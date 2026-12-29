//! IPC message dispatch: maps every `IpcMessage` variant to its handler.
//!
//! M0 hardening (`docs/milestones/M0.md`): `open_editor`/`open_terminal`
//! reject paths outside the discovered repositories (H-006, coded errors),
//! dashboard requests run their blocking work off the state write lock
//! (H-026) and `set_repos_root` backs the new empty-state action (H-054).
//!
//! M10 (`docs/milestones/M10.md`): handlers talk to the registry actor
//! ([`RegistryHandle`]) instead of locking `DaemonState` — the blocking
//! dashboard assembly and path validation run in `spawn_blocking` off the
//! actor loop, and all platform I/O travels as effects.

use crate::actors::daemon::RegistryHandle;
use crate::commands::Frontmost;
use crate::state::{RepoDiscovery, assemble_dashboard};
use anyhow::{Result, anyhow};
use braid_proto::IpcMessage;
use std::path::{Path, PathBuf};

/// Validates a client-supplied repository path (H-006): it must canonicalize
/// to one of the discovered repositories. Returns the canonical path.
///
/// Pure over the injected config and scanner; the caller runs it inside
/// `spawn_blocking` (M10: the repository scan never touches the actor loop).
///
/// # Errors
///
/// Returns a coded error (`E3001`) when the path escapes the discovered repo
/// set, cannot be canonicalized, or is not a directory.
pub fn validate_repo_path(
    config: &braid_model::BraidConfig,
    discovery: &RepoDiscovery,
    repo_path: &str,
) -> Result<PathBuf> {
    let candidate = Path::new(repo_path);
    if candidate.as_os_str().is_empty() || repo_path.starts_with('-') {
        return Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::InvalidRepoPath,
                "invalid repo_path argument",
            ),
        ));
    }
    // The coded error must sit at the top of the anyhow chain so the M29
    // routing (`V2Error::from`) downcasts the registry code instead of
    // falling through to the generic `4000` handler failure (REQ-046).
    let canonical = candidate.canonicalize().map_err(|err| {
        anyhow::Error::new(braid_proto::error_codes::CodedError::new(
            braid_proto::error_codes::ErrorCode::InvalidRepoPath,
            format!("repo_path {repo_path} does not exist ({err})"),
        ))
    })?;
    if !canonical.is_dir() {
        return Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::InvalidRepoPath,
                format!("repo_path {repo_path} is not a directory"),
            ),
        ));
    }
    let repos = (discovery)(
        &crate::catalogue::config_roots(config),
        &config.resolved_pinned(),
        &[],
    )?;
    // Discovery may return a non-canonical path on macOS (`/var/...` vs the
    // `/private/var/...` the canonicalized request resolves to): compare the
    // canonical forms of both sides.
    if repos.iter().any(|(_, path)| {
        path == &canonical || path.canonicalize().is_ok_and(|path| path == canonical)
    }) {
        return Ok(canonical);
    }
    Err(anyhow::Error::new(
        braid_proto::error_codes::CodedError::new(
            braid_proto::error_codes::ErrorCode::InvalidRepoPath,
            format!("repo_path {repo_path} is not one of the discovered repositories"),
        ),
    ))
}

/// M66 T3: validates a `repo.add` candidate — it must exist, canonicalize
/// and be a non-bare repository (`gix::discover`, the same validation the
/// discovery engine applies). Returns the canonical path and display name.
///
/// Blocking (gix work); the caller runs it inside `spawn_blocking` (INV-01).
///
/// # Errors
///
/// Returns a coded error (`E3001`) when the path is missing, not a
/// directory, a bare repository, or not a valid git repository.
pub fn validate_pinnable_repo(repo_path: &Path) -> Result<(PathBuf, String)> {
    let coded = |detail: String| {
        anyhow::Error::new(braid_proto::error_codes::CodedError::new(
            braid_proto::error_codes::ErrorCode::InvalidRepoPath,
            detail,
        ))
    };
    let candidate = Path::new(repo_path);
    if candidate.as_os_str().is_empty() {
        return Err(coded("repo.add path must not be empty".to_string()));
    }
    let canonical = candidate
        .canonicalize()
        .map_err(|err| coded(format!("repo.add path does not exist ({err})")))?;
    if !canonical.is_dir() {
        return Err(coded("repo.add path is not a directory".to_string()));
    }
    match gix::discover(&canonical) {
        Err(err) => Err(coded(format!(
            "repo.add path is not a valid git repository ({err})"
        ))),
        Ok(repo) if repo.is_bare() => Err(coded(
            "repo.add path is a bare repository (bare repos are not tracked)".to_string(),
        )),
        Ok(_) => {
            let name = canonical
                .file_name()
                .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned());
            Ok((canonical, name))
        }
    }
}

/// Opens a validated repository path in the favorite editor or the terminal
/// (H-006: the path must canonicalize to a discovered repo before launch).
/// Shared by the v1 dispatch and the v2 `repo.open` handler (M7 §8 shim).
pub(crate) async fn open_validated_target(
    registry: &RegistryHandle,
    repo_path: &str,
    as_editor: bool,
) -> Result<()> {
    let (config, scanner) = registry.validation_deps().await?;
    let path = repo_path.to_string();
    let canonical =
        tokio::task::spawn_blocking(move || validate_repo_path(&config, &scanner, &path))
            .await
            .map_err(|err| anyhow!("validation task failed: {err}"))??;
    registry.open_target(canonical, as_editor).await
}

/// Handles one decoded IPC message against the registry actor and returns
/// the response message.
///
/// # Errors
///
/// Returns an error when the underlying command (dashboard build, config save,
/// editor open) fails. The server layer converts this into an `error` reply
/// and keeps the connection open (H-020).
pub async fn dispatch_ipc_message(
    msg: IpcMessage,
    registry: &RegistryHandle,
) -> Result<IpcMessage> {
    match msg {
        IpcMessage::NotifyTabFocused {
            browser,
            profile_id,
            window_id,
            tab_id,
        } => {
            registry
                .notify_focused(browser, profile_id, window_id, tab_id)
                .await;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::SyncTabs {
            tabs, profile_id, ..
        } => {
            registry.sync_tabs(tabs, profile_id).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::GetDashboard => {
            // M11 T3: serve the published snapshot (O(1) Arc load, bounded
            // catch-up wait) instead of recomposing per request.
            let snapshot = registry.dashboard_snapshot().await?;
            Ok(IpcMessage::DashboardResponse {
                projects: snapshot.as_ref().clone(),
            })
        }
        IpcMessage::FocusTarget {
            browser,
            profile_id,
            window_id,
            tab_id,
        } => {
            let (learned, projects) = assemble_offlock(registry).await?;
            registry
                .focus_target(browser, profile_id, window_id, tab_id, learned, projects)
                .await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::OpenEditor { repo_path } => {
            open_validated_target(registry, &repo_path, true).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::OpenTerminal { repo_path } => {
            open_validated_target(registry, &repo_path, false).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::ToggleRepoMute {
            repo_name,
            duration_ms,
        } => {
            registry.toggle_mute(repo_name, duration_ms).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::JumpNextAlert => {
            let (learned, projects) = assemble_offlock(registry).await?;
            if !learned.is_empty() {
                registry.learn_matches(learned);
            }
            registry.jump_next_alert(projects).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::CycleProject { repo_name } => {
            let (learned, projects) = assemble_offlock(registry).await?;
            if !learned.is_empty() {
                registry.learn_matches(learned);
            }
            let (owner, window_title) = registry.platform.windows.frontmost_app_and_window();
            registry
                .cycle_project(
                    repo_name,
                    projects,
                    Frontmost {
                        owner,
                        window_title,
                    },
                )
                .await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::UpdateConfig { .. } | IpcMessage::SetReposRoot { .. } => {
            dispatch_config_msg(msg, registry).await
        }
        // M91 T4 ("Quit completely"): the graceful drain the signal path
        // also drives. The registry actor emits the quit effect, the
        // executor flips the shutdown watch and the production
        // graceful-shutdown loop finishes the drain (persist → socket
        // removal). The ack goes out before the drain, so the client never
        // waits on the teardown.
        IpcMessage::QuitDaemon => {
            registry.quit_daemon().await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::TabClosed { .. } | IpcMessage::BrowserRestarted { .. } => {
            dispatch_lifecycle_msg(msg, registry).await
        }
        IpcMessage::CaptureReport {
            browser: _,
            profile_id: _,
            outcomes,
        } => {
            // M132 T4 (`docs/milestones/M132.md`): the capture report rides
            // the observability seam. The payload is size-bounded before any
            // recording (INV-10) — an oversized or over-long-field batch is
            // the coded `E3004` validation error, and the connection stays
            // open (H-020).
            if braid_proto::capture_outcomes_payload_excess(&outcomes) > 0
                || outcomes
                    .iter()
                    .any(|outcome| !braid_proto::capture_outcome_fields_bounded(outcome))
            {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::ParamsInvalid,
                        format!(
                            "capture_report carries {} outcomes or a field beyond the bounded schema (max {} outcomes, {} chars per field)",
                            outcomes.len(),
                            braid_proto::MAX_CAPTURE_OUTCOMES,
                            braid_proto::MAX_CAPTURE_FIELD_LEN
                        ),
                    ),
                ));
            }
            registry.capture_report(outcomes).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::DeliverContextReport {
            browser: _,
            profile_id: _,
            outcome,
        } => {
            // M146 (`docs/milestones/M146.md`): the composer-delivery
            // receipt rides the observability seam. The payload is
            // size-bounded before any recording (INV-10) — an oversized
            // field is the coded `E3004` validation error, and the
            // connection stays open (H-020).
            if !braid_proto::deliver_context_outcome_fields_bounded(&outcome) {
                return Err(anyhow::Error::new(
                    braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::ParamsInvalid,
                        format!(
                            "deliver_context_report carries a field beyond the bounded schema (max {} chars per field)",
                            braid_proto::MAX_DELIVER_REPORT_FIELD_LEN
                        ),
                    ),
                ));
            }
            registry.deliver_context_report(outcome).await?;
            Ok(IpcMessage::Ack)
        }
        _ => Ok(IpcMessage::Ack),
    }
}

/// M13 lifecycle signals (tab closed / browser restarted): the daemon-side
/// eviction and epoch handling shared by v1 and v2 peers.
async fn dispatch_lifecycle_msg(msg: IpcMessage, registry: &RegistryHandle) -> Result<IpcMessage> {
    match msg {
        // M13 T1: immediate eviction on tab close (no TTL wait).
        IpcMessage::TabClosed {
            browser,
            profile_id,
            window_id,
            tab_id,
        } => {
            registry
                .tab_closed(browser, profile_id, window_id, tab_id)
                .await;
        }
        // M13 A3: browser restart bumps the session epoch (per profile, M46).
        IpcMessage::BrowserRestarted {
            browser,
            profile_id,
        } => {
            registry.browser_restarted(browser, profile_id).await;
        }
        _ => {}
    }
    Ok(IpcMessage::Ack)
}

/// H-026 pipeline over the registry actor: cheap input snapshot, blocking
/// assembly in `spawn_blocking`, match write-back. Returns the learned
/// tab→repo matches alongside the projects so focus decisions can learn.
async fn assemble_offlock(
    registry: &RegistryHandle,
) -> Result<(
    Vec<crate::state::RepoMatch>,
    Vec<braid_model::ProjectWorkspace>,
)> {
    let inputs = registry.dashboard_inputs().await?;
    let (projects, learned) =
        tokio::task::spawn_blocking(move || assemble_dashboard(inputs)).await??;
    Ok((learned, projects))
}

/// M14-era config mutations over IPC: ``update_config`` and H-054's
/// `set_repos_root` (the daemon persists through the effects executor).
async fn dispatch_config_msg(msg: IpcMessage, registry: &RegistryHandle) -> Result<IpcMessage> {
    match msg {
        IpcMessage::UpdateConfig {
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
            paused,
            spotlight_indexing,
        } => {
            // The v1 shim carries no sound keys (M114: the settings window
            // writes them over the v2 `config.set` seam).
            registry
                .update_config(crate::commands::ConfigUpdate {
                    auto_download_zip,
                    favorite_editor,
                    notify_when_focused,
                    paused,
                    spotlight_indexing,
                    ..crate::commands::ConfigUpdate::default()
                })
                .await?;
        }
        // H-054: the Raycast empty state can point the daemon at a new
        // repositories root without hand-editing config.toml.
        IpcMessage::SetReposRoot { root_dir } => {
            registry.set_repos_root(root_dir).await?;
        }
        _ => {}
    }
    Ok(IpcMessage::Ack)
}

#[cfg(test)]
mod tests {
    use super::validate_repo_path;
    use crate::catalogue::{RepoDiscovery, discover_pairs};
    use braid_model::BraidConfig;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn deps_with_repo_root(root: &Path) -> (BraidConfig, RepoDiscovery) {
        let mut cfg = BraidConfig::default();
        cfg.repos.root_dir = root.to_string_lossy().into_owned();
        (cfg, Arc::new(discover_pairs) as RepoDiscovery)
    }

    fn temp_root(tag: &str) -> anyhow::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("braid-m0-h006-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir); // best-effort filesystem hygiene; failure is non-fatal.
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// H-006: `open_editor`/`open_terminal` must reject `-`-prefixed values
    /// (argument injection) before any path resolution happens.
    #[test]
    fn repo_path_validation_rejects_option_injection() -> anyhow::Result<()> {
        let dir = temp_root("opt")?;
        let (cfg, scanner) = deps_with_repo_root(&dir);
        let rejected = match validate_repo_path(&cfg, &scanner, "-evil-flag") {
            Err(err) => format!("{err:#}"),
            Ok(_) => String::new(),
        };
        assert!(
            rejected.contains("E3001"),
            "coded error expected: {rejected}"
        );
        fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    /// H-006: only canonicalized members of the discovered repo set pass.
    #[test]
    fn repo_path_validation_requires_discovered_repo() -> anyhow::Result<()> {
        // M66 T1: discovery validates `.git` via `gix::discover`, so the
        // fixture uses a real `git init` repository.
        let dir = temp_root("disc")?;
        let real = dir.join("real");
        fs::create_dir_all(&real)?;
        let init = std::process::Command::new("git")
            .args(["init", "-b", "main"])
            .current_dir(&real)
            .output()?;
        assert!(init.status.success(), "git init fixture failed");
        fs::create_dir_all(dir.join("outside"))?;
        let (cfg, scanner) = deps_with_repo_root(&dir);

        let ok = validate_repo_path(&cfg, &scanner, &dir.join("real").to_string_lossy());
        assert!(ok.is_ok(), "discovered repo must validate");

        let outside = validate_repo_path(&cfg, &scanner, &dir.join("outside").to_string_lossy());
        assert!(outside.is_err(), "non-repo path must be rejected");

        let missing = validate_repo_path(&cfg, &scanner, "/nonexistent/repo-path-h006");
        assert!(missing.is_err(), "missing paths must be rejected");

        // A symlink or `..` escape resolves against the canonical set.
        #[cfg(unix)]
        if std::os::unix::fs::symlink(dir.join("real"), dir.join("alias")).is_ok() {
            let alias = validate_repo_path(&cfg, &scanner, &dir.join("alias").to_string_lossy());
            assert!(
                alias.is_ok(),
                "symlink to a discovered repo canonicalizes into the set"
            );
        }
        fs::remove_dir_all(&dir).ok();
        Ok(())
    }
}
