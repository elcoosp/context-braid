//! Focus/cycle/jump/update commands operating on the daemon state.

use crate::state::DaemonState;
use anyhow::Result;
use braid_model::AgentStatus;
use braid_platform::resolve_editor_spec;

/// Cycles focus to the next tab of the target project (IPC `cycle_project`).
///
/// # Errors
///
/// Returns an error when the dashboard build fails.
pub fn process_cycle_project(st: &mut DaemonState, repo_name: Option<String>) -> Result<()> {
    let projects = st.build_dashboard()?;
    let (front_owner, front_win_title) = st.platform.windows.frontmost_app_and_window();
    let editor_spec = resolve_editor_spec(&st.config.editor.favorite);
    let owner_low = front_owner.to_lowercase();
    let is_editor_front = owner_low.contains(&editor_spec.label.to_lowercase())
        || owner_low.contains(&editor_spec.cli_app.to_lowercase());

    let win_lower = front_win_title.to_lowercase();
    let by_editor_title = if is_editor_front && !win_lower.is_empty() {
        projects
            .iter()
            .filter(|p| {
                let rn = p.repo_name.to_lowercase();
                rn.len() >= 2 && win_lower.contains(&rn)
            })
            .max_by_key(|p| p.repo_name.len())
            .map(|p| p.repo_name.clone())
    } else {
        None
    };

    let by_browser_active_tab = if is_editor_front {
        None
    } else {
        st.last_focused_tab.as_ref().and_then(|(b, w, tid)| {
            projects
                .iter()
                .find(|p| {
                    p.tabs.iter().any(|t| {
                        t.browser.eq_ignore_ascii_case(b) && t.window_id == *w && t.tab_id == *tid
                    })
                })
                .map(|p| p.repo_name.clone())
        })
    };

    let target_repo = repo_name
        .or(by_editor_title)
        .or(by_browser_active_tab)
        .or_else(|| st.active_repo.clone());

    let proj = target_repo
        .as_deref()
        .and_then(|r| projects.iter().find(|p| p.repo_name == r))
        .or_else(|| projects.first());

    if let Some(p) = proj {
        if st.active_repo.as_deref() != Some(&p.repo_name) {
            st.active_repo = Some(p.repo_name.clone());
            st.cycle_cursor = 0;
        }
        let len = p.tabs.len();
        // H-022: guard the modulo/latently-divide-by-zero path explicitly —
        // an empty tab list must never panic, even if upstream filters change.
        if len == 0 {
            return Ok(());
        }
        let mut idx = st.cycle_cursor % len;
        let candidate = &p.tabs[idx];
        let candidate_is_editor = matches!(
            candidate.browser.as_str(),
            "zed" | "cursor" | "vscode" | "windsurf" | "neovim" | "editor"
        );
        if len > 1 && is_editor_front && candidate_is_editor {
            idx = (idx + 1) % len;
        } else if len > 1
            && !is_editor_front
            && !candidate_is_editor
            && let Some((fb, fw, ftid)) = &st.last_focused_tab
            && candidate.browser.eq_ignore_ascii_case(fb)
            && candidate.window_id == *fw
            && candidate.tab_id == *ftid
        {
            idx = (idx + 1) % len;
        }
        st.cycle_cursor = (idx + 1) % len;
        let target = p.tabs[idx].clone();
        st.focus_tab(&target);
    }
    Ok(())
}

/// Focuses the exact browser tab given by an IPC `focus_target` message.
///
/// # Errors
///
/// Returns an error when the dashboard build fails.
pub fn handle_focus_target(
    st: &mut DaemonState,
    browser: &str,
    window_id: i64,
    tab_id: i64,
) -> Result<()> {
    let projects = st.build_dashboard()?;
    for p in &projects {
        if let Some(t) = p
            .tabs
            .iter()
            .find(|t| t.browser == browser && t.window_id == window_id && t.tab_id == tab_id)
        {
            st.active_repo = Some(p.repo_name.clone());
            if let Some(pos) = p.tabs.iter().position(|x| {
                x.browser == browser && x.window_id == window_id && x.tab_id == tab_id
            }) {
                st.cycle_cursor = pos + 1;
            }
            st.focus_tab(t);
            break;
        }
    }
    Ok(())
}

/// Jumps to the first unmuted tab needing attention (IPC `jump_next_alert`).
///
/// # Errors
///
/// Returns an error when the dashboard build fails.
pub fn handle_jump_next_alert(st: &mut DaemonState) -> Result<()> {
    let projects = st.build_dashboard()?;
    if let Some((proj_name, tab)) =
        projects
            .iter()
            .filter(|p| p.muted_until_ms == 0)
            .find_map(|p| {
                p.tabs
                    .iter()
                    .find(|t| {
                        matches!(
                            t.status,
                            AgentStatus::NeedsAttention | AgentStatus::Completed
                        )
                    })
                    .map(|t| (p.repo_name.clone(), t.clone()))
            })
    {
        st.active_repo = Some(proj_name);
        st.focus_tab(&tab);
    }
    Ok(())
}

/// Applies an IPC `update_config` payload, persisting changed settings.
///
/// # Errors
///
/// Returns an error when the configuration cannot be saved or when
/// `favorite_editor` is not a supported editor id (M0 H-025: coded error
/// instead of a silent fallback to Zed).
pub fn handle_update_config(
    st: &mut DaemonState,
    auto_download_zip: Option<bool>,
    favorite_editor: Option<String>,
    notify_when_focused: Option<bool>,
) -> Result<()> {
    let mut changed = false;
    // H-016: every accepted field marks the config changed so the setting is
    // persisted even when no other field changes in the same call.
    if let Some(nf) = notify_when_focused
        && st.config.notifications.notify_when_focused != nf
    {
        st.config.notifications.notify_when_focused = nf;
        changed = true;
    }
    if let Some(auto_dl) = auto_download_zip
        && st.config.auto_download_zip != auto_dl
    {
        st.config.auto_download_zip = auto_dl;
        changed = true;
        let cfg_msg = serde_json::json!({ "type": "sync_config", "auto_download_zip": auto_dl });
        if let Ok(json) = serde_json::to_string(&cfg_msg) {
            let _ = st.push_tx.send(json);
        }
    }
    if let Some(editor) = favorite_editor {
        let trimmed = editor.trim().to_string();
        if trimmed.is_empty() {
            return Err(anyhow::anyhow!("E3003: favorite_editor must not be empty"));
        }
        if !braid_platform::editor::is_known_editor(&trimmed) {
            return Err(anyhow::anyhow!(
                "E3003: unknown favorite_editor '{trimmed}' (supported: zed, cursor, vscode, windsurf, neovim)"
            ));
        }
        if st.config.editor.favorite != trimmed {
            st.config.editor.favorite = trimmed;
            changed = true;
        }
    }
    if changed {
        st.save_config()?;
    }
    Ok(())
}

/// Applies an IPC `set_repos_root` payload (M0 H-054): points the daemon at
/// a new repositories root and persists it.
///
/// # Errors
///
/// Returns a coded error when the root is empty or cannot be saved.
pub fn handle_set_repos_root(st: &mut DaemonState, root_dir: &str) -> Result<()> {
    let trimmed = root_dir.trim().to_string();
    if trimmed.is_empty() {
        return Err(anyhow::anyhow!("E3002: root_dir must not be empty"));
    }
    let expanded = trimmed.strip_prefix("~/").map_or_else(
        || std::path::PathBuf::from(&trimmed),
        |rest| {
            dirs::home_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join(rest)
        },
    );
    st.config.repos.root_dir = trimmed;
    st.save_config()?;
    // M8: a new repositories root changes the discovered set entirely.
    st.mark_dashboard_changed();
    tracing::info!(root = %expanded.display(), "repos root updated via set_repos_root");
    Ok(())
}

/// Toggles (or re-arms) the 30-minute mute window for `repo_name`.
pub fn handle_toggle_repo_mute(st: &mut DaemonState, repo_name: &str, duration_ms: u64) {
    let now = st.platform.clock.now_millis();
    if st
        .muted_until_ms
        .get(repo_name)
        .copied()
        .is_some_and(|until| until > now)
    {
        st.muted_until_ms.remove(repo_name);
    } else {
        st.muted_until_ms
            .insert(repo_name.to_string(), now.saturating_add(duration_ms));
    }
    // M8: mute state feeds `has_alert`, so subscribers must re-diff.
    st.mark_dashboard_changed();
}
