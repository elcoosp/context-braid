//! Focus/cycle/jump/config command logic: the pure decision state machines
//! (M10 T2) and their application to the registry state.
//!
//! M10 splits the old blocking handlers in two: `decide_*` functions are pure
//! over an assembled dashboard snapshot (no I/O, no clock, no platform calls)
//! and `apply_*` functions mutate the registry actor's `DaemonState` and
//! return the [`Effect`] the effects executor performs. The blocking
//! dashboard assembly runs off the actor via the H-026 pipeline
//! (`dashboard_offlock`).

use crate::actors::effects::Effect;
use crate::state::DaemonState;
use anyhow::Result;
use braid_model::{AgentStatus, ProjectWorkspace};
use braid_platform::resolve_editor_spec;
use braid_store::WriteOp;

/// The pure focus decision produced by the `decide_*` machines and applied by
/// [`apply_focus_decision`] (M10 T2).
#[derive(Debug, Clone)]
pub struct FocusDecision {
    /// Repository the focus moves into (sets `active_repo`).
    pub repo: String,
    /// New cycle cursor (`cycle_cursor` semantics preserved from M0).
    pub cursor: usize,
    /// The tab to focus.
    pub tab: braid_model::TabContextPayload,
}

/// The frontmost window context the I/O layer captures for the cycle
/// decision (the pure machine never calls the platform).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmost {
    pub owner: String,
    pub window_title: String,
}

/// Pure focus decision (M10 T2): finds the requested tab in the assembled
/// dashboard and computes the cursor. Mirrors the M0 `handle_focus_target`
/// search exactly.
#[must_use]
pub fn decide_focus_target(
    projects: &[ProjectWorkspace],
    browser: &str,
    window_id: i64,
    tab_id: i64,
) -> Option<FocusDecision> {
    for p in projects {
        if let Some(position) = p
            .tabs
            .iter()
            .position(|t| t.browser == browser && t.window_id == window_id && t.tab_id == tab_id)
        {
            return Some(FocusDecision {
                repo: p.repo_name.clone(),
                cursor: position + 1,
                tab: p.tabs[position].clone(),
            });
        }
    }
    None
}

/// Pure jump decision (M10 T2): the first unmuted project whose first
/// attention/complete tab needs the user. Mirrors the M0
/// `handle_jump_next_alert` search exactly.
#[must_use]
pub fn decide_jump_alert(projects: &[ProjectWorkspace]) -> Option<FocusDecision> {
    projects
        .iter()
        .filter(|p| p.muted_until_ms == 0)
        .find_map(|p| {
            p.tabs.iter().find_map(|t| {
                if matches!(
                    t.status,
                    AgentStatus::NeedsAttention | AgentStatus::Completed
                ) {
                    Some(FocusDecision {
                        repo: p.repo_name.clone(),
                        cursor: 0,
                        tab: t.clone(),
                    })
                } else {
                    None
                }
            })
        })
}

/// Pure cycle decision (M10 T2): mirrors the M0 `process_cycle_project`
/// selection (editor-frontmost title match, browser active-tab fallback,
/// cursor advance with the H-022 empty-tab guard).
#[must_use]
pub fn decide_cycle_target(
    projects: &[ProjectWorkspace],
    frontmost: &Frontmost,
    editor_favorite: &str,
    active_repo: &Option<String>,
    last_focused: &Option<(String, i64, i64)>,
    cycle_cursor: usize,
    requested: Option<String>,
) -> Option<FocusDecision> {
    let editor_spec = resolve_editor_spec(editor_favorite);
    let owner_low = frontmost.owner.to_lowercase();
    let is_editor_front = owner_low.contains(&editor_spec.label.to_lowercase())
        || owner_low.contains(&editor_spec.cli_app.to_lowercase());

    let win_lower = frontmost.window_title.to_lowercase();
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
        last_focused.as_ref().and_then(|(b, w, tid)| {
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

    let target_repo = requested
        .or(by_editor_title)
        .or(by_browser_active_tab)
        .or_else(|| active_repo.clone());

    let proj = target_repo
        .as_deref()
        .and_then(|r| projects.iter().find(|p| p.repo_name == r))
        .or_else(|| projects.first())?;

    // M0 semantics: entering a different repo resets the cycle cursor.
    let cursor = if active_repo.as_deref() == Some(proj.repo_name.as_str()) {
        cycle_cursor
    } else {
        0
    };
    let len = proj.tabs.len();
    // H-022: guard the modulo/latently-divide-by-zero path explicitly — an
    // empty tab list must never panic, even if upstream filters change.
    if len == 0 {
        return None;
    }
    let mut idx = cursor % len;
    let candidate = &proj.tabs[idx];
    let candidate_is_editor = matches!(
        candidate.browser.as_str(),
        "zed" | "cursor" | "vscode" | "windsurf" | "neovim" | "editor"
    );
    if len > 1 && is_editor_front && candidate_is_editor {
        idx = (idx + 1) % len;
    } else if len > 1
        && !is_editor_front
        && !candidate_is_editor
        && let Some((fb, fw, ftid)) = last_focused
        && candidate.browser.eq_ignore_ascii_case(fb)
        && candidate.window_id == *fw
        && candidate.tab_id == *ftid
    {
        idx = (idx + 1) % len;
    }
    Some(FocusDecision {
        repo: proj.repo_name.clone(),
        cursor: (idx + 1) % len,
        tab: proj.tabs[idx].clone(),
    })
}

/// Applies a pure focus decision to the registry state and returns the effect
/// for the effects executor (M10 T2/T4: the I/O lives outside the actor).
/// `profile_id` is the profile the originating request targets (M46 T2); the
/// pushed browser command carries it so only that profile's host reacts.
pub fn apply_focus_decision(
    st: &mut DaemonState,
    decision: &FocusDecision,
    profile_id: &str,
) -> Effect {
    st.active_repo = Some(decision.repo.clone());
    st.cycle_cursor = decision.cursor;
    let tab = &decision.tab;
    st.last_focused_tab = Some((tab.browser.clone(), tab.window_id, tab.tab_id));
    if let Some(tty) = &tab.tty {
        // M57 T1 (`docs/milestones/M57.md`): terminal-backed sessions (CLI
        // agents, terminal editors) carry their controlling tty — the jump
        // routes through the configured terminal's driver instead of AX
        // title matching.
        return Effect::TerminalFocus {
            terminal: st.config.terminals.default.clone(),
            tty: Some(tty.clone()),
            pid: None,
            reply: None,
        };
    }
    if braid_platform::editor::is_editor_browser(&tab.browser) {
        Effect::FocusEditor {
            favorite: st.config.editor.favorite.clone(),
            title: tab.title.clone(),
        }
    } else {
        Effect::FocusBrowser {
            browser: tab.browser.clone(),
            profile_id: profile_id.to_string(),
            window_id: tab.window_id,
            tab_id: tab.tab_id,
        }
    }
}

/// Pure config mutation (M10 T2): validates and applies an IPC
/// `update_config` payload and reports the keys that actually changed.
/// Persisting is the effects executor's job (M0 H-025/H-016 semantics kept:
/// every accepted field marks the config changed; the `sync_config`
/// broadcast for `auto_download_zip` is emitted by the caller).
///
/// # Errors
///
/// Returns a coded error (`E3003`) when `favorite_editor` or `terminal` is
/// empty or unknown.
pub fn apply_update_config(
    st: &mut DaemonState,
    auto_download_zip: Option<bool>,
    favorite_editor: Option<String>,
    notify_when_focused: Option<bool>,
    terminal: Option<String>,
) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    if let Some(nf) = notify_when_focused
        && st.config.notifications.notify_when_focused != nf
    {
        st.config.notifications.notify_when_focused = nf;
        changed.push("notify_when_focused".to_string());
    }
    if let Some(auto_dl) = auto_download_zip
        && st.config.auto_download_zip != auto_dl
    {
        st.config.auto_download_zip = auto_dl;
        changed.push("auto_download_zip".to_string());
    }
    if let Some(editor) = favorite_editor {
        let trimmed = editor.trim().to_string();
        // M59 A1/T2 (`docs/milestones/M59.md`): the favorite validates
        // against the registry *and* the user-defined editors; unknown ids
        // are rejected with the coded `E3003` (REQ-049) that lists the
        // supported set, never silently accepted.
        if let Err(reason) =
            braid_platform::editor::resolve_editor_choice(&trimmed, &st.config.editor.custom)
        {
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                    reason,
                ),
            ));
        }
        if st.config.editor.favorite != trimmed {
            st.config.editor.favorite = trimmed;
            changed.push("favorite_editor".to_string());
        }
    }
    if let Some(terminal) = terminal {
        let trimmed = terminal.trim().to_string();
        // M57 T4 (`docs/milestones/M57.md`): the preferred terminal
        // validates against the terminal registry; unknown ids are rejected
        // with the same coded `E3003` as the editor favorite — never a
        // silent fallback.
        if let Err(reason) = braid_platform::terminal::resolve_terminal(&trimmed) {
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::InvalidConfigValue,
                    reason,
                ),
            ));
        }
        if st.config.terminals.default != trimmed {
            st.config.terminals.default = trimmed;
            changed.push("terminals.default".to_string());
        }
    }
    Ok(changed)
}

/// Pure repos-root mutation (M10 T2): validates and applies an IPC
/// `set_repos_root` payload (M0 H-054). Persisting is the effects executor's
/// job; the dashboard-version bump wakes subscribers.
///
/// # Errors
///
/// Returns a coded error (`E3002`) when the root is empty.
pub fn apply_set_repos_root(st: &mut DaemonState, root_dir: &str) -> Result<()> {
    let trimmed = root_dir.trim().to_string();
    if trimmed.is_empty() {
        return Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::UnknownMethod,
                "root_dir must not be empty",
            ),
        ));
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
    // M8: a new repositories root changes the discovered set entirely.
    st.mark_dashboard_changed();
    tracing::info!(root = %expanded.display(), "repos root updated via set_repos_root");
    Ok(())
}

/// Pins a repository into the catalogue (M66 T3, `docs/milestones/M66.md`):
/// deduplicates against the configured pins; the path arrives validated and
/// canonicalized from the handler layer (`validate_pinnable_repo`).
pub fn apply_repo_pin(st: &mut DaemonState, path: &str) {
    if !st.config.repos.pinned.iter().any(|p| p == path) {
        st.config.repos.pinned.push(path.to_string());
        tracing::info!(path = %path, "repository pinned via repo.add");
    }
    // A1 immediacy: the next assembly sees the repo without a restart.
    st.mark_dashboard_changed();
}

/// Unpins a repository (M66 T3): returns whether a pin was removed so the
/// caller can answer `repo.remove` honestly and skip the persist effect.
pub fn apply_repo_unpin(st: &mut DaemonState, path: &str) -> bool {
    let before = st.config.repos.pinned.len();
    st.config.repos.pinned.retain(|p| p != path);
    let removed = st.config.repos.pinned.len() != before;
    if removed {
        tracing::info!(path = %path, "repository unpinned via repo.remove");
        st.mark_dashboard_changed();
    }
    removed
}

/// Toggles (or re-arms) the 30-minute mute window for `repo_name` (pure
/// registry mutation; the dashboard-version bump lives here too) and returns
/// the durable mirror ops (M13 T2: mutes survive a daemon restart).
pub fn handle_toggle_repo_mute(
    st: &mut DaemonState,
    repo_name: &str,
    duration_ms: u64,
) -> Vec<WriteOp> {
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
    st.mute_ops(repo_name, now)
}

/// The editor catalogue the settings UIs consume (M59 T2,
/// `docs/milestones/M59.md`): the registry editors plus the user-defined
/// `[editors.custom]` ones, each with the installed flag the platform
/// probe answers — bundle ids through the `LaunchServices` probe, CLI names
/// through the search-path probe. Called from the registry actor's
/// `ConfigView` arm; the probe is a fast capability query (the same class
/// as the AX preflight), not blocking I/O.
#[must_use]
pub fn editor_catalogue(st: &DaemonState) -> Vec<braid_proto::v2::EditorCatalogEntry> {
    let probe = st.platform.apps.as_ref();
    let mut catalogue = Vec::new();
    for entry in braid_platform::platform_registry::EDITORS {
        let installed = match entry.bundle_id {
            Some(bundle) => !probe.installed_apps(&[bundle]).is_empty(),
            None => !probe.executables_on_path(entry.cli_names).is_empty(),
        };
        catalogue.push(braid_proto::v2::EditorCatalogEntry {
            id: entry.id.to_string(),
            label: entry.display_name.to_string(),
            installed,
            custom: false,
        });
    }
    for editor in &st.config.editor.custom {
        let program = editor.command.first().map_or("", String::as_str);
        let installed = if program.contains('/') {
            std::path::Path::new(program).is_file()
        } else {
            !probe.executables_on_path(&[program]).is_empty()
        };
        catalogue.push(braid_proto::v2::EditorCatalogEntry {
            id: editor.id.clone(),
            label: editor.label.clone(),
            installed,
            custom: true,
        });
    }
    catalogue
}

#[cfg(test)]
mod tests {
    use super::{Frontmost, decide_cycle_target, decide_focus_target, decide_jump_alert};
    use braid_model::ProjectWorkspace;

    fn project(name: &str, tabs: Vec<braid_model::TabContextPayload>) -> ProjectWorkspace {
        ProjectWorkspace {
            repo_name: name.to_string(),
            repo_path: format!("/repos/{name}"),
            git_branch: "main".to_string(),
            dirty_files: 0,
            favorite_editor: "zed".into(),
            last_commit_sha: String::new(),
            last_commit_msg: String::new(),
            last_commit_ts: 0,
            commit_sparkline: Vec::new(),
            sparkline_png_path: String::new(),
            repo_url: String::new(),
            recent_prs: Vec::new(),
            main_ci_status: String::new(),
            tabs,
            has_alert: false,
            muted_until_ms: 0,
            worktree_of: None,
            worktree_branch: None,
            branch_ci: None,
            pull_request: None,
            receipts_stale: false,
            forge_capabilities: None,
            child_repos: Vec::new(),
            forge_freshness: Vec::new(),
            match_details: Vec::new(),
        }
    }

    fn tab(browser: &str, tab_id: i64) -> braid_model::TabContextPayload {
        braid_model::TabContextPayload {
            browser: browser.into(),
            window_id: 1,
            tab_id,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.z.ai".into(),
            title: "t".into(),
            context_snippet: String::new(),
            status: braid_model::AgentStatus::Idle,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 1,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
        }
    }

    /// M10 T2: the focus decision finds the tab and pins the M0 cursor
    /// semantics (position + 1).
    #[test]
    fn focus_decision_matches_the_m0_search() -> anyhow::Result<()> {
        let projects = vec![project("alpha", vec![tab("brave", 1), tab("brave", 2)])];
        let decision = decide_focus_target(&projects, "brave", 1, 2)
            .ok_or_else(|| anyhow::anyhow!("tab must be found"))?;
        assert_eq!(decision.repo, "alpha");
        assert_eq!(decision.cursor, 2);
        assert_eq!(decision.tab.tab_id, 2);
        assert!(decide_focus_target(&projects, "brave", 9, 9).is_none());
        Ok(())
    }

    /// M10 T2: the jump decision mirrors the M0 alert search.
    #[test]
    fn jump_decision_picks_the_first_unmuted_alert() -> anyhow::Result<()> {
        let mut attention = tab("brave", 1);
        attention.status = braid_model::AgentStatus::NeedsAttention;
        let mut muted = project("muted", vec![tab("chrome", 2)]);
        muted.muted_until_ms = 9_999;
        let projects = vec![muted, project("open", vec![attention])];
        let decision =
            decide_jump_alert(&projects).ok_or_else(|| anyhow::anyhow!("alert must be found"))?;
        assert_eq!(decision.repo, "open");
        let quiet = vec![project("quiet", vec![tab("brave", 1)])];
        assert!(decide_jump_alert(&quiet).is_none());
        Ok(())
    }

    /// M10 T2: the cycle decision mirrors the M0 selection and cursor
    /// advance, including the H-022 empty-tab guard.
    #[test]
    fn cycle_decision_matches_the_m0_selection() -> anyhow::Result<()> {
        let projects = vec![project("alpha", vec![tab("brave", 1), tab("chrome", 2)])];
        let frontmost = Frontmost {
            owner: "Brave".into(),
            window_title: "alpha — chat".into(),
        };
        let decision = decide_cycle_target(
            &projects,
            &frontmost,
            "zed",
            &None,
            &None,
            0,
            Some("alpha".into()),
        )
        .ok_or_else(|| anyhow::anyhow!("cycle must pick a tab"))?;
        assert_eq!(decision.repo, "alpha");
        assert_eq!(decision.cursor, 1);
        // Empty tab list never panics (H-022).
        let empty = vec![project("hollow", Vec::new())];
        assert!(
            decide_cycle_target(
                &empty,
                &frontmost,
                "zed",
                &None,
                &None,
                0,
                Some("hollow".into())
            )
            .is_none()
        );
        Ok(())
    }
}
