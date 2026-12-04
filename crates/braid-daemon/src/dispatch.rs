//! IPC message dispatch: maps every `IpcMessage` variant to its handler.
//!
//! M0 hardening (`docs/milestones/M0.md`): `open_editor`/`open_terminal`
//! reject paths outside the discovered repositories (H-006, coded errors),
//! dashboard requests run their blocking work off the state write lock
//! (H-026) and `set_repos_root` backs the new empty-state action (H-054).

use crate::commands::{
    handle_focus_target, handle_jump_next_alert, handle_set_repos_root, handle_toggle_repo_mute,
    handle_update_config, process_cycle_project,
};
use crate::menubar::maybe_refresh_raycast_menubar;
use crate::state::DaemonState;
use crate::sync::process_sync_tabs;
use anyhow::{Context, Result, anyhow};
use braid_proto::IpcMessage;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
/// Validates a client-supplied repository path (H-006): it must canonicalize
/// to one of the discovered repositories. Returns the canonical path.
///
/// # Errors
///
/// Returns a coded error (`E3001`) when the path escapes the discovered repo
/// set, cannot be canonicalized, or is not a directory.
pub fn validate_repo_path(st: &DaemonState, repo_path: &str) -> Result<PathBuf> {
    let candidate = Path::new(repo_path);
    if candidate.as_os_str().is_empty() || repo_path.starts_with('-') {
        return Err(anyhow!("E3001: invalid repo_path argument"));
    }
    let canonical = candidate
        .canonicalize()
        .with_context(|| format!("E3001: repo_path {repo_path} does not exist"))?;
    if !canonical.is_dir() {
        return Err(anyhow!("E3001: repo_path {repo_path} is not a directory"));
    }
    let root = st.config.resolved_repos_root();
    let repos = (st.scanner)(&root, &st.config.repos.ignore)?;
    if repos.iter().any(|(_, path)| path == &canonical) {
        return Ok(canonical);
    }
    Err(anyhow!(
        "E3001: repo_path {repo_path} is not one of the discovered repositories"
    ))
}

/// Opens a validated repository path in the favorite editor or the terminal
/// (H-006: the path must canonicalize to a discovered repo before launch).
/// Shared by the v1 dispatch and the v2 `repo.open` handler (M7 §8 shim).
pub(crate) async fn open_validated_target(
    state: &Arc<RwLock<DaemonState>>,
    repo_path: &str,
    as_editor: bool,
) -> Result<()> {
    let canonical = {
        let st = state.read().await;
        validate_repo_path(&st, repo_path)?
    };
    if as_editor {
        let fav = state.read().await.config.editor.favorite.clone();
        state
            .read()
            .await
            .platform
            .activator
            .open_in_favorite_editor(&fav, &canonical)?;
    } else {
        state
            .read()
            .await
            .platform
            .activator
            .open_in_terminal(&canonical.to_string_lossy());
    }
    Ok(())
}

/// Handles one decoded IPC message against the shared daemon state and returns
/// the response message.
///
/// # Errors
///
/// Returns an error when the underlying command (dashboard build, config save,
/// editor open) fails. The server layer converts this into an `error` reply
/// and keeps the connection open (H-020).
pub async fn dispatch_ipc_message(
    msg: IpcMessage,
    state: &Arc<RwLock<DaemonState>>,
) -> Result<IpcMessage> {
    match msg {
        IpcMessage::NotifyTabFocused {
            browser,
            window_id,
            tab_id,
        } => {
            let mut st = state.write().await;
            st.last_focused_tab = Some((browser.clone(), window_id, tab_id));
            if let Some(repo) = st
                .tab_repo_history
                .get(&(browser, window_id, tab_id))
                .cloned()
                && st.active_repo.as_deref() != Some(&repo)
            {
                st.active_repo = Some(repo);
                st.cycle_cursor = 0;
            }
            Ok(IpcMessage::Ack)
        }
        IpcMessage::SyncTabs { tabs, .. } => {
            let mut st = state.write().await;
            process_sync_tabs(&mut st, tabs);
            maybe_refresh_raycast_menubar(&mut st);
            Ok(IpcMessage::Ack)
        }
        IpcMessage::GetDashboard => Ok(IpcMessage::DashboardResponse {
            projects: crate::state::dashboard_offlock(state).await?,
        }),
        IpcMessage::FocusTarget {
            browser,
            window_id,
            tab_id,
        } => {
            let mut st = state.write().await;
            handle_focus_target(&mut st, &browser, window_id, tab_id)?;
            maybe_refresh_raycast_menubar(&mut st);
            Ok(IpcMessage::Ack)
        }
        IpcMessage::OpenEditor { repo_path } => {
            open_validated_target(state, &repo_path, true).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::OpenTerminal { repo_path } => {
            open_validated_target(state, &repo_path, false).await?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::ToggleRepoMute {
            repo_name,
            duration_ms,
        } => {
            let mut st = state.write().await;
            handle_toggle_repo_mute(&mut st, &repo_name, duration_ms);
            maybe_refresh_raycast_menubar(&mut st);
            Ok(IpcMessage::Ack)
        }
        IpcMessage::JumpNextAlert => {
            let mut st = state.write().await;
            handle_jump_next_alert(&mut st)?;
            maybe_refresh_raycast_menubar(&mut st);
            Ok(IpcMessage::Ack)
        }
        IpcMessage::CycleProject { repo_name } => {
            process_cycle_project(&mut *state.write().await, repo_name)?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::UpdateConfig {
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
        } => {
            handle_update_config(
                &mut *state.write().await,
                auto_download_zip,
                favorite_editor,
                notify_when_focused,
            )?;
            Ok(IpcMessage::Ack)
        }
        // H-054: the Raycast empty state can point the daemon at a new
        // repositories root without hand-editing config.toml.
        IpcMessage::SetReposRoot { root_dir } => {
            handle_set_repos_root(&mut *state.write().await, &root_dir)?;
            Ok(IpcMessage::Ack)
        }
        _ => Ok(IpcMessage::Ack),
    }
}

#[cfg(test)]
mod tests {
    use super::validate_repo_path;
    use crate::state::DaemonState;
    use braid_model::BraidConfig;
    use braid_platform::FakePlatform;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use tokio::sync::{RwLock, broadcast};

    fn state_with_repo_root(root: &Path) -> Arc<RwLock<DaemonState>> {
        let mut cfg = BraidConfig::default();
        cfg.repos.root_dir = root.to_string_lossy().into_owned();
        let (tx, _) = broadcast::channel(4);
        Arc::new(RwLock::new(DaemonState::new(
            cfg,
            tx,
            FakePlatform::new().handles(),
        )))
    }

    fn temp_root(tag: &str) -> anyhow::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("braid-m0-h006-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// H-006: `open_editor`/`open_terminal` must reject `-`-prefixed values
    /// (argument injection) before any path resolution happens.
    #[tokio::test]
    async fn repo_path_validation_rejects_option_injection() -> anyhow::Result<()> {
        let dir = temp_root("opt")?;
        let st = state_with_repo_root(&dir);
        let guard = st.read().await;
        let rejected = match validate_repo_path(&guard, "-evil-flag") {
            Err(err) => format!("{err:#}"),
            Ok(_) => String::new(),
        };
        assert!(
            rejected.contains("E3001"),
            "coded error expected: {rejected}"
        );
        drop(guard);
        fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    /// H-006: only canonicalized members of the discovered repo set pass.
    #[tokio::test]
    async fn repo_path_validation_requires_discovered_repo() -> anyhow::Result<()> {
        let dir = temp_root("disc")?;
        fs::create_dir_all(dir.join("real/.git"))?;
        fs::create_dir_all(dir.join("outside"))?;
        let st = state_with_repo_root(&dir);
        let guard = st.read().await;

        let ok = validate_repo_path(&guard, &dir.join("real").to_string_lossy());
        assert!(ok.is_ok(), "discovered repo must validate");

        let outside = validate_repo_path(&guard, &dir.join("outside").to_string_lossy());
        assert!(outside.is_err(), "non-repo path must be rejected");

        let missing = validate_repo_path(&guard, "/nonexistent/repo-path-h006");
        assert!(missing.is_err(), "missing paths must be rejected");

        // A symlink or `..` escape resolves against the canonical set.
        #[cfg(unix)]
        if std::os::unix::fs::symlink(dir.join("real"), dir.join("alias")).is_ok() {
            let alias = validate_repo_path(&guard, &dir.join("alias").to_string_lossy());
            assert!(
                alias.is_ok(),
                "symlink to a discovered repo canonicalizes into the set"
            );
        }
        drop(guard);
        fs::remove_dir_all(&dir).ok();
        Ok(())
    }
}
