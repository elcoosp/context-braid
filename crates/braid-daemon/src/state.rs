//! Daemon session state, the dashboard builder and the H-026 off-lock
//! refresh pipeline.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-3): bounded per-tab maps with
//! pruning alongside the 180 s expiry (H-021), blocking dashboard work run
//! outside the state write lock from an input snapshot (H-026) and a
//! window-scoped tab→repo history key (H-061).

use anyhow::Result;
use braid_git::git_repo_stats;
use braid_model::{
    AgentStatus, BraidConfig, ProjectWorkspace, TabContextPayload, match_tab_to_repo, scan_repos,
};
use braid_platform::{PlatformHandles, resolve_editor_spec};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

/// Injectable repository scanner (H-026 test seam): production uses
/// [`scan_repos`]; tests substitute slow or scripted scanners to prove that
/// blocking work never runs under the state write lock.
pub type RepoScanner =
    Arc<dyn Fn(&Path, &[String]) -> Result<Vec<(String, PathBuf)>> + Send + Sync>;

/// Stable alert id components: `(tab key, turn epoch, kind)` (H-047).
pub type AlertKey = ((String, i64, i64), u64, u8);

/// One learned tab→repo match from a dashboard assembly pass.
pub type RepoMatch = (String, i64, i64, String);

/// How long a tab entry survives without a fresh `sync_tabs` (INV-13: every
/// map has a cap and an eviction policy).
const TAB_TTL_MS: u64 = 180_000;
/// Hard cap for the tab→repo history map (H-021).
const HISTORY_CAP: usize = 1_024;
/// Hard cap for the per-tab alert dedup map (H-021).
const ALERTS_CAP: usize = 4_096;

pub struct DaemonState {
    pub config: BraidConfig,
    /// Explicit config file override (tests); `None` uses the standard path.
    pub config_path: Option<PathBuf>,
    pub platform: PlatformHandles,
    /// Injectable scanner used by dashboard builds (H-026 seam).
    pub scanner: RepoScanner,
    pub tabs: HashMap<(String, i64, i64), (TabContextPayload, u64)>,
    /// Window-scoped inheritance key (H-061): `(browser, window_id, tab_id)`.
    pub tab_repo_history: HashMap<(String, i64, i64), String>,
    pub active_repo: Option<String>,
    pub last_focused_tab: Option<(String, i64, i64)>,
    pub cycle_cursor: usize,
    /// Alert dedup keyed by `(tab, turn epoch, kind)` — H-047/H-071: stable
    /// ids per `(tab, turn, kind)` so a title change never re-notifies within
    /// the same turn; the value is the insert timestamp for pruning (H-021).
    pub notified_alerts: HashMap<AlertKey, u64>,
    pub working_since: HashMap<(String, i64, i64), u64>,
    pub confirmed_working: HashSet<(String, i64, i64)>,
    /// Number of confirmed turn completions per tab (H-071 turn-scoped ids).
    pub turn_epoch: HashMap<(String, i64, i64), u64>,
    pub muted_until_ms: HashMap<String, u64>,
    pub seen_tabs: HashSet<(String, i64, i64)>,
    pub push_tx: broadcast::Sender<String>,
    pub last_menubar_sig: (usize, usize, usize, usize),
    /// Monotonic dashboard version (M8 T1): every mutation that can change
    /// the dashboard payload bumps it; `dashboard.subscribe` tasks coalesce
    /// on it instead of polling (M8 A1: zero polling wakeups).
    pub dashboard_changes: watch::Sender<u64>,
}

impl DaemonState {
    /// Builds daemon state over the given platform capability bundle.
    #[must_use]
    pub fn new(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
    ) -> Self {
        Self::with_config_path(config, push_tx, platform, None)
    }

    /// Like [`new`](Self::new) but pins the configuration file path (tests).
    #[must_use]
    pub fn with_config_path(
        config: BraidConfig,
        push_tx: broadcast::Sender<String>,
        platform: PlatformHandles,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self {
            config,
            config_path,
            platform,
            scanner: Arc::new(scan_repos),
            tabs: HashMap::new(),
            tab_repo_history: HashMap::new(),
            active_repo: None,
            last_focused_tab: None,
            cycle_cursor: 0,
            notified_alerts: HashMap::new(),
            working_since: HashMap::new(),
            confirmed_working: HashSet::new(),
            turn_epoch: HashMap::new(),
            muted_until_ms: HashMap::new(),
            seen_tabs: HashSet::new(),
            push_tx,
            last_menubar_sig: (0, 0, 0, 0),
            dashboard_changes: watch::Sender::new(0),
        }
    }

    /// Bumps the dashboard version (M8): subscription tasks wake on this and
    /// rebuild/diff off the state lock. Cheap and non-blocking.
    pub fn mark_dashboard_changed(&self) {
        let next = self.dashboard_changes.borrow().wrapping_add(1);
        let _ = self.dashboard_changes.send(next);
    }

    /// Saves the daemon configuration to the pinned path when set, otherwise
    /// to the standard location.
    ///
    /// # Errors
    ///
    /// Returns an error when serialization or the atomic write fails.
    pub fn save_config(&self) -> Result<()> {
        match &self.config_path {
            Some(path) => self.config.save_to(path),
            None => self.config.save(),
        }
    }

    /// Evicts expired/bounded state (H-021): tabs older than the TTL plus the
    /// per-tab maps pruned to match, alert dedup capped, history capped and
    /// expired mutes dropped.
    pub fn prune_stale(&mut self) {
        let now = self.platform.clock.now_millis();
        let cutoff = now.saturating_sub(TAB_TTL_MS);
        let mut dropped: HashSet<(String, i64, i64)> = HashSet::new();
        self.tabs.retain(|key, (_, ts)| {
            if *ts < cutoff {
                dropped.insert(key.clone());
                false
            } else {
                true
            }
        });
        if !dropped.is_empty() {
            for key in &dropped {
                self.working_since.remove(key);
                self.confirmed_working.remove(key);
                self.seen_tabs.remove(key);
                self.turn_epoch.remove(key);
            }
            self.notified_alerts
                .retain(|(tab, _, _), _| !dropped.contains(tab));
            self.tab_repo_history
                .retain(|(b, w, tid), _| !dropped.contains(&(b.clone(), *w, *tid)));
        }
        self.muted_until_ms.retain(|_, until| *until > now);
        // Hard caps: drop arbitrary oldest entries beyond the bound (INV-13).
        while self.notified_alerts.len() > ALERTS_CAP {
            let first = self.notified_alerts.keys().next().cloned();
            match first {
                Some(key) => {
                    self.notified_alerts.remove(&key);
                }
                None => break,
            }
        }
        while self.tab_repo_history.len() > HISTORY_CAP {
            let first = self.tab_repo_history.keys().next().cloned();
            match first {
                Some(key) => {
                    self.tab_repo_history.remove(&key);
                }
                None => break,
            }
        }
    }

    /// Cheap input snapshot taken under the lock (H-026): cloning tab payloads
    /// and config is O(tabs) allocations, no OS, git or network work.
    #[must_use]
    pub fn dashboard_inputs(&self) -> DashboardInputs {
        DashboardInputs {
            config: self.config.clone(),
            repos_root: self.config.resolved_repos_root(),
            tabs: self.tabs.values().map(|(t, _)| t.clone()).collect(),
            history: self.tab_repo_history.clone(),
            editor_favorite: self.config.editor.favorite.clone(),
            muted_until_ms: self.muted_until_ms.clone(),
            now_millis: self.platform.clock.now_millis(),
            platform: self.platform.clone(),
            scanner: Arc::clone(&self.scanner),
        }
    }

    /// Builds the alert-sorted workspace dashboard (in-lock variant kept for
    /// the focus/cycle/jump command paths, which run on user action rather
    /// than per poll). The poll path uses
    /// [`dashboard_offlock`](dashboard_offlock).
    ///
    /// # Errors
    ///
    /// Returns an error when the repositories root cannot be scanned.
    pub fn build_dashboard(&mut self) -> Result<Vec<ProjectWorkspace>> {
        self.prune_stale();
        let (projects, learned) = assemble_dashboard(self.dashboard_inputs())?;
        self.learn_repo_matches(&learned);
        Ok(projects)
    }

    /// Records the tab→repo matches learned by a dashboard build back into
    /// the shared state (short write-lock hold, H-026).
    pub fn learn_repo_matches(&mut self, matches: &[RepoMatch]) {
        for (browser, window_id, tab_id, repo) in matches {
            self.tab_repo_history
                .insert((browser.clone(), *window_id, *tab_id), repo.clone());
        }
        while self.tab_repo_history.len() > HISTORY_CAP {
            let first = self.tab_repo_history.keys().next().cloned();
            match first {
                Some(key) => {
                    self.tab_repo_history.remove(&key);
                }
                None => break,
            }
        }
    }

    pub fn focus_tab(&mut self, tab: &TabContextPayload) {
        let is_editor = braid_platform::editor::is_editor_browser(&tab.browser);
        let receivers = self.push_tx.receiver_count();
        tracing::debug!(
            is_editor = is_editor,
            browser = %tab.browser,
            window_id = tab.window_id,
            tab_id = tab.tab_id,
            title = %tab.title,
            host_receivers = receivers,
            "focus_tab enter (H-023: was CYCLE_E2E_FOCUS_TAB_ENTER at info)"
        );
        if is_editor {
            self.platform
                .activator
                .focus_specific_editor_window(&self.config.editor.favorite, &tab.title);
            tracing::debug!("focus_editor done (H-023: was CYCLE_E2E_FOCUS_EDITOR_DONE)");
        } else {
            self.platform.activator.activate_browser_app(&tab.browser);
            // H-019: pushed commands carry their target browser so the socket
            // layer routes them only to matching subscribers.
            let cmd = serde_json::json!({
                "type": "browser_command",
                "browser": tab.browser,
                "commands": [{
                    "action": "focus_tab",
                    "window_id": tab.window_id,
                    "tab_id": tab.tab_id,
                }]
            });
            if let Ok(json) = serde_json::to_string(&cmd) {
                let sent = self.push_tx.send(json.clone());
                tracing::debug!(sent = ?sent, "browser command pushed");
            }
        }
        self.last_focused_tab = Some((tab.browser.clone(), tab.window_id, tab.tab_id));
    }
}

/// Everything `assemble_dashboard` needs, captured under the lock in one cheap
/// clone pass (H-026).
pub struct DashboardInputs {
    pub config: BraidConfig,
    pub repos_root: PathBuf,
    pub tabs: Vec<TabContextPayload>,
    pub history: HashMap<(String, i64, i64), String>,
    pub editor_favorite: String,
    pub muted_until_ms: HashMap<String, u64>,
    pub now_millis: u64,
    pub platform: PlatformHandles,
    pub scanner: RepoScanner,
}

/// Pure, blocking dashboard assembly: scans repos, reads git metadata and
/// groups tabs. Never touches shared mutable state, so it can run inside
/// `spawn_blocking` away from the daemon locks (H-026). Returns the projects
/// plus the tab→repo matches learned during assembly so the caller can write
/// them back with a short lock hold.
///
/// # Errors
///
/// Returns an error when the repositories root cannot be scanned.
pub fn assemble_dashboard(
    inputs: DashboardInputs,
) -> Result<(Vec<ProjectWorkspace>, Vec<RepoMatch>)> {
    let DashboardInputs {
        config,
        repos_root,
        tabs,
        history,
        muted_until_ms,
        now_millis,
        platform,
        scanner,
        ..
    } = inputs;

    let repos = (scanner)(&repos_root, &config.repos.ignore)?;
    let editor_spec = resolve_editor_spec(&config.editor.favorite);
    let editor_wins = platform
        .windows
        .list_editor_windows(&repos_root, &config.editor.favorite);

    let mut grouped: HashMap<String, Vec<TabContextPayload>> = HashMap::new();
    let mut learned: Vec<(String, i64, i64, String)> = Vec::new();
    for tab in &tabs {
        if let Some(repo) = match_tab_to_repo(tab, &repos, &history) {
            learned.push((tab.browser.clone(), tab.window_id, tab.tab_id, repo.clone()));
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
            let muted_until = muted_until_ms
                .get(&repo_name)
                .copied()
                .filter(|&until| until > now_millis)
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
    Ok((projects, learned))
}

/// Poll-path dashboard build (H-026): the expensive scan/git/window work runs
/// in `spawn_blocking` with **no** lock held; only a cheap prune and a short
/// history write touch the state lock.
///
/// # Errors
///
/// Returns an error when the dashboard assembly fails.
pub async fn dashboard_offlock(
    state: &Arc<tokio::sync::RwLock<DaemonState>>,
) -> Result<Vec<ProjectWorkspace>> {
    {
        let mut st = state.write().await;
        st.prune_stale();
    }
    let inputs = {
        let st = state.read().await;
        st.dashboard_inputs()
    };
    let (projects, learned) =
        tokio::task::spawn_blocking(move || assemble_dashboard(inputs)).await??;
    if !learned.is_empty() {
        let mut st = state.write().await;
        st.learn_repo_matches(&learned);
    }
    Ok(projects)
}
