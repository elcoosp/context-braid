//! The pure focus/cycle/jump decision machines (M10 T2) and their
//! application. Mechanical M1 A3 split from `commands.rs` (the
//! source-file budget, `docs/milestones/M1.md` A3); public paths are
//! unchanged — `commands.rs` re-exports these items.

use crate::actors::effects::Effect;
use crate::state::DaemonState;
use braid_model::AgentStatus;
use braid_model::ProjectWorkspace;
use braid_platform::resolve_editor_spec;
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

/// M116 T3/A2 pure jump machine (`docs/milestones/M116.md`: "Jump-next-
/// alert uses inbox ordering rather than scanning tabs"): walks the
/// attention queue in the shared inbox order — the same order
/// `inbox.list` displays, so the jump and the list can never disagree —
/// skips parked/unjumpable items, muted projects and the tab the user is
/// already on, and maps the first targetable item to its tab. Returns the
/// consumed item (the caller marks it `seen`, the presented state) with
/// its decision.
#[must_use]
pub fn decide_jump_alert_inbox<'a>(
    items: &'a [braid_model::attention::AttentionItem],
    projects: &[ProjectWorkspace],
    focused: &Option<(String, i64, i64)>,
) -> Option<(&'a braid_model::attention::AttentionItem, FocusDecision)> {
    for item in items {
        if !item.is_jumpable() {
            continue;
        }
        // The tab the queue entry names must still exist on the assembled
        // dashboard (a stale entry for a closed tab is skipped, never
        // fabricated), inside an unmuted project (the legacy skip).
        let Some(project) = projects.iter().find(|p| {
            p.muted_until_ms == 0
                && p.tabs.iter().any(|t| {
                    t.browser == item.browser
                        && t.window_id == item.window_id
                        && t.tab_id == item.tab_id
                })
        }) else {
            continue;
        };
        let already_focused = focused.as_ref().is_some_and(|(browser, window, tab)| {
            browser == &item.browser && *window == item.window_id && *tab == item.tab_id
        });
        if already_focused {
            continue;
        }
        let Some(tab) = project
            .tabs
            .iter()
            .find(|t| {
                t.browser == item.browser
                    && t.window_id == item.window_id
                    && t.tab_id == item.tab_id
            })
            .cloned()
        else {
            continue;
        };
        return Some((
            item,
            FocusDecision {
                repo: project.repo_name.clone(),
                cursor: 0,
                tab,
            },
        ));
    }
    None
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
            remote_host: None,
            reply: None,
        };
    }
    if let Some(host) = &tab.remote_host {
        // M209 T2 (`docs/milestones/M209.md`): an SSH-forwarded session has
        // no local tty — the jump resolves the local `ssh <host>` tab the
        // same sweep-classified way the `terminal.focus` route does (A1's
        // "the correct local terminal"). The executor refuses honestly when
        // no SSH tab matches (INV-15).
        return Effect::TerminalFocus {
            terminal: st.config.terminals.default.clone(),
            tty: None,
            pid: None,
            remote_host: Some(host.clone()),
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
            sparkline_png_path_dark: String::new(),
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
            project: None,
            issue_links: Vec::new(),
            sub_projects: Vec::new(),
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
            remote_host: None,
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
