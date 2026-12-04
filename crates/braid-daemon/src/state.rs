//! Daemon session state and the dashboard builder.

use anyhow::Result;
use braid_git::git_repo_stats;
use braid_model::{
    AgentStatus, BraidConfig, ProjectWorkspace, TabContextPayload, match_tab_to_repo, scan_repos,
};
use braid_platform::{PlatformHandles, resolve_editor_spec};
use std::collections::{HashMap, HashSet};
use tokio::sync::broadcast;

pub struct DaemonState {
    pub config: BraidConfig,
    pub platform: PlatformHandles,
    pub tabs: HashMap<(String, i64, i64), (TabContextPayload, u64)>,
    pub tab_repo_history: HashMap<(String, i64), String>,
    pub active_repo: Option<String>,
    pub last_focused_tab: Option<(String, i64, i64)>,
    pub cycle_cursor: usize,
    pub notified_alerts: HashSet<(String, i64, i64, u8, u64)>,
    pub working_since: HashMap<(String, i64, i64), u64>,
    pub confirmed_working: HashSet<(String, i64, i64)>,
    pub muted_until_ms: HashMap<String, u64>,
    pub seen_tabs: HashSet<(String, i64, i64)>,
    pub push_tx: broadcast::Sender<String>,
    pub last_menubar_sig: (usize, usize, usize, usize),
}

impl DaemonState {
    /// Builds daemon state over the given platform capability bundle.
    #[must_use]
    pub fn new(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
    ) -> Self {
        Self {
            config,
            platform,
            tabs: HashMap::new(),
            tab_repo_history: HashMap::new(),
            active_repo: None,
            last_focused_tab: None,
            cycle_cursor: 0,
            notified_alerts: HashSet::new(),
            working_since: HashMap::new(),
            confirmed_working: HashSet::new(),
            muted_until_ms: HashMap::new(),
            seen_tabs: HashSet::new(),
            push_tx,
            last_menubar_sig: (0, 0, 0, 0),
        }
    }

    /// Builds the alert-sorted workspace dashboard from live tabs, repos and
    /// git metadata.
    ///
    /// # Errors
    ///
    /// Returns an error when the repositories root cannot be scanned.
    pub fn build_dashboard(&mut self) -> Result<Vec<ProjectWorkspace>> {
        let cutoff = self.platform.clock.now_millis().saturating_sub(180_000);
        self.tabs.retain(|_, (_, ts)| *ts >= cutoff);

        let root = self.config.resolved_repos_root();
        let repos = scan_repos(&root, &self.config.repos.ignore)?;
        let editor_spec = resolve_editor_spec(&self.config.editor.favorite);
        let editor_wins = self
            .platform
            .windows
            .list_editor_windows(&root, &self.config.editor.favorite);

        let mut grouped: HashMap<String, Vec<TabContextPayload>> = HashMap::new();
        for (tab, _) in self.tabs.values() {
            if let Some(repo) = match_tab_to_repo(tab, &repos, &self.tab_repo_history) {
                self.tab_repo_history
                    .insert((tab.browser.clone(), tab.tab_id), repo.clone());
                grouped.entry(repo).or_default().push(tab.clone());
            }
        }

        let mut projects: Vec<ProjectWorkspace> = repos
            .into_iter()
            .filter_map(|(repo_name, repo_path)| {
                let mut tabs = grouped.remove(&repo_name).unwrap_or_default();
                tabs.sort_by(|a, b| {
                    a.browser
                        .cmp(&b.browser)
                        .then(a.window_id.cmp(&b.window_id))
                        .then(a.tab_id.cmp(&b.tab_id))
                });

                let has_editor = editor_wins
                    .iter()
                    .any(|w| w == &repo_path || w.starts_with(&repo_path));
                if tabs.is_empty() && !has_editor {
                    return None;
                }
                if has_editor {
                    tabs.insert(
                        0,
                        TabContextPayload {
                            browser: editor_spec.id.into(),
                            window_id: 0,
                            tab_id: 0,
                            opener_tab_id: None,
                            incognito: false,
                            url: format!("file://{}", repo_path.display()),
                            title: format!("{} — {}", editor_spec.label, repo_name),
                            context_snippet: repo_name.clone(),
                            status: AgentStatus::Idle,
                            is_focused: false,
                            window_bounds: None,
                            updated_at_ms: 0,
                        },
                    );
                }

                let has_alert = tabs.iter().any(|t| {
                    matches!(
                        t.status,
                        AgentStatus::NeedsAttention | AgentStatus::Completed
                    )
                });
                let git_meta = git_repo_stats(&repo_path);
                let muted_until = self
                    .muted_until_ms
                    .get(&repo_name)
                    .copied()
                    .filter(|&until| until > self.platform.clock.now_millis())
                    .unwrap_or(0);
                Some(ProjectWorkspace {
                    repo_name,
                    repo_path: repo_path.to_string_lossy().into_owned(),
                    git_branch: git_meta.branch,
                    dirty_files: git_meta.dirty,
                    favorite_editor: editor_spec.id.into(),
                    last_commit_sha: git_meta.commit_sha,
                    last_commit_msg: git_meta.commit_msg,
                    last_commit_ts: git_meta.commit_ts,
                    commit_sparkline: git_meta.sparkline,
                    sparkline_png_path: git_meta.sparkline_png_path,
                    repo_url: git_meta.repo_url,
                    recent_prs: git_meta.recent_prs,
                    main_ci_status: git_meta.main_ci_status,
                    tabs,
                    has_alert: has_alert && muted_until == 0,
                    muted_until_ms: muted_until,
                })
            })
            .collect();

        projects.sort_by(|a, b| {
            b.has_alert
                .cmp(&a.has_alert)
                .then_with(|| a.repo_name.cmp(&b.repo_name))
        });
        Ok(projects)
    }

    pub fn focus_tab(&mut self, tab: &TabContextPayload) {
        let is_editor = matches!(
            tab.browser.as_str(),
            "zed" | "cursor" | "vscode" | "windsurf" | "neovim" | "editor"
        );
        let receivers = self.push_tx.receiver_count();
        tracing::info!(
            is_editor = is_editor,
            browser = %tab.browser,
            window_id = tab.window_id,
            tab_id = tab.tab_id,
            title = %tab.title,
            host_receivers = receivers,
            "CYCLE_E2E_FOCUS_TAB_ENTER"
        );
        if is_editor {
            self.platform
                .activator
                .focus_specific_editor_window(&self.config.editor.favorite, &tab.title);
            tracing::info!("CYCLE_E2E_FOCUS_EDITOR_DONE");
        } else {
            self.platform.activator.activate_browser_app(&tab.browser);
            let cmd = serde_json::json!({
                "type": "browser_command",
                "commands": [{
                    "action": "focus_tab",
                    "window_id": tab.window_id,
                    "tab_id": tab.tab_id,
                }]
            });
            if let Ok(json) = serde_json::to_string(&cmd) {
                let sent = self.push_tx.send(json.clone());
                tracing::info!(sent = ?sent, payload = %json, "CYCLE_E2E_PUSH_BROWSER_CMD");
            }
        }
        self.last_focused_tab = Some((tab.browser.clone(), tab.window_id, tab.tab_id));
    }
}
