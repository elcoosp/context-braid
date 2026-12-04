//! IPC message dispatch: maps every `IpcMessage` variant to its handler.

use crate::commands::{
    handle_focus_target, handle_jump_next_alert, handle_toggle_repo_mute, handle_update_config,
    process_cycle_project,
};
use crate::menubar::maybe_refresh_raycast_menubar;
use crate::state::DaemonState;
use crate::sync::process_sync_tabs;
use anyhow::Result;
use braid_proto::IpcMessage;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Handles one decoded IPC message against the shared daemon state and returns
/// the response message.
///
/// # Errors
///
/// Returns an error when the underlying command (dashboard build, config save,
/// editor open) fails.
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
            if let Some(repo) = st.tab_repo_history.get(&(browser, tab_id)).cloned()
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
            projects: state.write().await.build_dashboard()?,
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
            let fav = state.read().await.config.editor.favorite.clone();
            state
                .read()
                .await
                .platform
                .activator
                .open_in_favorite_editor(&fav, std::path::Path::new(&repo_path))?;
            Ok(IpcMessage::Ack)
        }
        IpcMessage::OpenTerminal { repo_path } => {
            state
                .read()
                .await
                .platform
                .activator
                .open_in_terminal(&repo_path);
            Ok(IpcMessage::Ack)
        }
        IpcMessage::ToggleRepoMute {
            repo_name,
            duration_ms,
        } => {
            let mut st = state.write().await;
            handle_toggle_repo_mute(&mut st, repo_name, duration_ms);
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
        _ => Ok(IpcMessage::Ack),
    }
}
