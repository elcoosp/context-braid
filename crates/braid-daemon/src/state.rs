//! Daemon session state, the dashboard builder and the H-026 off-lock
//! refresh pipeline.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-3): bounded per-tab maps with
//! pruning alongside the 180 s expiry (H-021), blocking dashboard work run
//! outside the state write lock from an input snapshot (H-026) and a
//! window-scoped tab→repo history key (H-061).
//!
//! M13 (`docs/milestones/M13.md`): the per-tab maps are replaced by bounded
//! TTL/LRU caches keyed by the stable [`session::TabKey`] (T1), durable
//! families (mutes, bindings, notification dedup) mirror into the
//! [`braid_store::BraidStore`] behind the effects executor (T2) and the
//! per-browser `session_epoch` detaches reused tab ids after a restart
//! (A3).

use anyhow::Result;
use braid_git::discovery::{DiscoveredRepo, RepoRoot};
use braid_model::{
    AgentStatus, BraidConfig, MatchContext, MatchDecision, ProjectWorkspace, RepoIntel,
    RepoRecency, TabContextPayload, TabMatchDetail, match_tab_v2,
};
use braid_platform::{PlatformHandles, resolve_editor_spec};
use braid_store::{BindingKey, BraidStore, RepoBinding, WriteOp};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

use crate::session::{
    AlertDedup, BindingCache, DEDUP_RETENTION_MS, DEFAULT_PROFILE, TAB_TTL_MS, TabKey,
    TabSessionCache,
};

pub use crate::catalogue::RepoDiscovery;

/// One learned tab→repo match from a dashboard assembly pass.
pub type RepoMatch = (String, i64, i64, String);

/// Hard cap for the peer audit ring (M9 T2, INV-13: bounded audit trail).
pub const PEER_AUDIT_CAP: usize = 256;

/// Settings key holding the per-browser session epochs as a JSON map
/// (`browser|profile → epoch`), persisted on every bump (M13 A3).
pub const BROWSER_EPOCHS_KEY: &str = "browser_epochs";

/// Peer audit record (M9 T2, INV-10): every IPC connection attempt is
/// recorded with the peer's credentials, the best-effort executable path and
/// the admission decision, so a compromised peer is traceable after the fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerAudit {
    /// Peer pid when the platform exposes it (`SO_PEERCRED` on Linux,
    /// `LOCAL_PEERPID` on macOS).
    pub pid: Option<u32>,
    /// Peer uid when the kernel reported peer credentials; `None` means the
    /// check itself was unavailable (and the peer was refused, fail-closed).
    pub uid: Option<u32>,
    /// Best-effort executable path of the peer process (M9 T2 audit).
    pub executable: Option<String>,
    /// Whether the connection was admitted by the M9 admission predicate.
    pub admitted: bool,
    /// Epoch-ms timestamp from the daemon clock.
    pub at_ms: u64,
}

pub struct DaemonState {
    /// M64: the live terminal-editor tab ids booked by `terminal_editors`.
    pub terminal_editor_pids: std::collections::BTreeSet<i64>,
    /// M64: booked tab id → editor registry id (for tab-close bookkeeping).
    pub terminal_editor_browsers: std::collections::HashMap<i64, String>,

    pub config: BraidConfig,
    /// Explicit config file override (tests); `None` uses the standard path.
    pub config_path: Option<PathBuf>,
    pub platform: PlatformHandles,
    /// Injectable discovery used by dashboard builds (H-026/M66 seam).
    pub discovery: RepoDiscovery,
    /// Last-known repository catalogue (M66 T2): refreshed by `repo.list`,
    /// the pin mutations and the root watcher; mirrored into the store.
    pub catalogue: Vec<DiscoveredRepo>,
    /// Live tab payloads with their last-seen timestamps (180 s TTL).
    pub tabs: HashMap<TabKey, (TabContextPayload, u64)>,
    /// Bounded TTL/LRU session cache (M13 T1): first-seen, working window,
    /// confirmation flag and turn epoch per [`TabKey`].
    pub sessions: TabSessionCache,
    /// Bounded notification dedup set (M13 T2/A2), mirrored into the store.
    pub alert_dedup: AlertDedup,
    /// Bounded binding mirror (M13 T2), persisted through the store.
    pub bindings: BindingCache,
    /// Per-browser session epochs (`browser|profile → epoch`); bumped on
    /// detected browser restarts (M13 A3).
    pub browser_epochs: HashMap<(String, String), u64>,
    /// Repo → mute window end (epoch-ms); persisted through the store (T2).
    pub muted_until_ms: HashMap<String, u64>,
    /// Repo → last receipts visit (epoch-ms); persisted through the store
    /// (M77 T3: the "since last visit" receipts highlight).
    pub receipts_last_visit: HashMap<String, u64>,
    /// Optional durable store (M13 T2): production wires the SQLite store,
    /// tests run store-less or with the in-memory store.
    pub store: Option<Arc<dyn BraidStore>>,
    pub active_repo: Option<String>,
    pub last_focused_tab: Option<(String, i64, i64)>,
    pub cycle_cursor: usize,
    pub push_tx: broadcast::Sender<String>,
    pub last_menubar_sig: (usize, usize, usize, usize, usize),
    /// Bounded peer audit ring (M9 T2): the most recent `PEER_AUDIT_CAP`
    /// connection attempts, oldest dropped first (INV-13).
    pub peer_audit: std::collections::VecDeque<PeerAudit>,
    /// Bounded turn-event channel (M40 T3): the sync path publishes
    /// `turn.started/turn.completed` here for later analytics (M185).
    pub turn_events: crate::turn::TurnEventsHandle,
    /// ASP session registry (M54, `docs/milestones/M54.md`): bounded
    /// reporter budgets and TTL'd sessions feeding the tab pipeline.
    pub asp: crate::asp::AspRegistry,
    /// Monotonic dashboard version (M8 T1): every mutation that can change
    /// the dashboard payload bumps it; `dashboard.subscribe` tasks coalesce
    /// on it instead of polling (M8 A1: zero polling wakeups). Shared with
    /// the registry handle so subscribers can watch without touching the
    /// actor (M10).
    pub dashboard_changes: Arc<watch::Sender<u64>>,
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
            terminal_editor_pids: std::collections::BTreeSet::new(),
            terminal_editor_browsers: std::collections::HashMap::new(),
            config,
            config_path,
            platform,
            discovery: Arc::new(crate::catalogue::discover_pairs),
            catalogue: Vec::new(),
            tabs: HashMap::new(),
            sessions: TabSessionCache::new(),
            alert_dedup: AlertDedup::new(),
            bindings: BindingCache::new(),
            browser_epochs: HashMap::new(),
            muted_until_ms: HashMap::new(),
            receipts_last_visit: HashMap::new(),
            store: None,
            active_repo: None,
            last_focused_tab: None,
            cycle_cursor: 0,
            push_tx,
            last_menubar_sig: (0, 0, 0, 0, 0),
            peer_audit: std::collections::VecDeque::with_capacity(PEER_AUDIT_CAP),
            turn_events: crate::turn::TurnEventsHandle::default(),
            asp: crate::asp::AspRegistry::new(),
            dashboard_changes: Arc::new(watch::Sender::new(0)),
        }
    }

    /// Current session epoch of one browser (0 before the first bump).
    #[must_use]
    pub fn browser_epoch(&self, browser: &str) -> u64 {
        self.browser_epoch_in(browser, DEFAULT_PROFILE)
    }

    /// Current session epoch of one `(browser, profile)` identity (M46 A3).
    #[must_use]
    pub fn browser_epoch_in(&self, browser: &str, profile: &str) -> u64 {
        self.browser_epochs
            .get(&(browser.to_string(), profile.to_string()))
            .copied()
            .unwrap_or(0)
    }

    /// Bumps the browser's session epoch, drops its in-memory bookkeeping and
    /// returns the durable ops for the purge (M13 A3: tab-id reuse after a
    /// restart cannot inherit a stale binding).
    pub fn bump_browser_epoch(&mut self, browser: &str) -> Vec<WriteOp> {
        self.bump_browser_epoch_in(browser, DEFAULT_PROFILE)
    }

    /// Profile-scoped [`DaemonState::bump_browser_epoch`] (M46 T2/A3): only
    /// the restarted identity forgets its sessions, tabs and bindings.
    pub fn bump_browser_epoch_in(&mut self, browser: &str, profile: &str) -> Vec<WriteOp> {
        let key = (browser.to_string(), profile.to_string());
        let next = self.browser_epochs.entry(key).or_insert(0);
        *next = next.saturating_add(1);
        self.sessions.evict_browser_profile(browser, profile);
        self.bindings.evict_browser_profile(browser, profile);
        self.tabs
            .retain(|tab_key, _| !(tab_key.browser == browser && tab_key.profile == profile));
        vec![WriteOp::ForgetBrowserBindings {
            browser: browser.to_string(),
            profile: profile.to_string(),
            before_epoch: *next,
        }]
    }

    /// Records one connection attempt in the bounded audit ring (M9 T2):
    /// entries beyond [`PEER_AUDIT_CAP`] are dropped oldest-first (INV-13).
    pub fn record_peer_audit(&mut self, audit: PeerAudit) {
        while self.peer_audit.len() >= PEER_AUDIT_CAP {
            self.peer_audit.pop_front();
        }
        self.peer_audit.push_back(audit);
    }

    /// Snapshot of the audit ring, oldest first (M9 T2 test/operator seam).
    #[must_use]
    pub fn peer_audit_ring(&self) -> Vec<PeerAudit> {
        self.peer_audit.iter().cloned().collect()
    }

    /// Bumps the dashboard version (M8): subscription tasks wake on this and
    /// rebuild/diff off the state lock. Cheap and non-blocking.
    pub fn mark_dashboard_changed(&self) {
        let next = self.dashboard_changes.borrow().wrapping_add(1);
        let _ = self.dashboard_changes.send(next); // best-effort: the receiver may be gone.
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

    /// Evicts expired/bounded state (H-021, M13 T1): tabs older than the TTL
    /// plus their session and binding entries, the dedup set expired past its
    /// retention window, dropped mutes and ASP sessions whose heartbeats
    /// stopped (M54 T3 — the store stays flat even when no further report
    /// would trigger the lazy sweep; their durable binding ops ride the next
    /// report's batch).
    pub fn prune_stale(&mut self) {
        let now = self.platform.clock.now_millis();
        let cutoff = now.saturating_sub(TAB_TTL_MS);
        self.tabs.retain(|_, (_, ts)| *ts >= cutoff);
        self.sessions.expire(now, TAB_TTL_MS);
        self.alert_dedup.expire(now, DEDUP_RETENTION_MS);
        self.muted_until_ms.retain(|_, until| *until > now);
        for (agent, session_id) in self.asp.sweep(now) {
            let key = crate::session::TabKey::new(
                &agent,
                0,
                crate::asp::stable_tab_id(&session_id),
                self.browser_epoch(&agent),
            );
            self.sessions.evict(&key);
            self.tabs.remove(&key);
            self.bindings.evict(&key);
        }
    }

    /// Rehydrates the durable families from the store (M13 T2): mute
    /// windows, tab→repo bindings, notification dedup ids and the per-browser
    /// session epochs. Called once at daemon start before actors serve.
    ///
    /// # Errors
    ///
    /// Returns an error when a store read fails; the daemon then starts with
    /// empty durable state (the caller decides whether that is fatal).
    pub fn rehydrate_from_store(&mut self, store: &dyn BraidStore) -> Result<()> {
        let now = self.platform.clock.now_millis();
        for (repo, until_ms) in store.active_mutes(now)? {
            self.muted_until_ms.insert(repo, until_ms);
        }
        if let Some(raw) = store.get_setting(crate::receipts::RECEIPTS_LAST_VISIT_KEY)? {
            self.receipts_last_visit = crate::receipts::parse_visits(&raw);
        }
        for binding in store.recent_bindings(crate::session::BINDINGS_CAP)? {
            self.bindings.learn(
                TabKey {
                    browser: binding.key.browser,
                    profile: binding.key.profile,
                    window_id: binding.key.window_id,
                    tab_id: binding.key.tab_id,
                    session_epoch: binding.key.session_epoch,
                },
                binding.repo,
                binding.updated_ms,
            );
        }
        for notification in store.recent_notifications(crate::session::ALERTS_CAP)? {
            self.alert_dedup
                .insert(notification.dedup_key, notification.at_ms);
        }
        if let Some(raw) = store.get_setting(BROWSER_EPOCHS_KEY)? {
            let epochs: HashMap<String, u64> = serde_json::from_str(&raw)
                .map_err(|err| anyhow::anyhow!("parsing persisted browser epochs: {err}"))?;
            for (browser_profile, epoch) in epochs {
                let mut parts = browser_profile.split('|');
                let browser = parts.next().unwrap_or_default().to_string();
                let profile = parts.next().unwrap_or(DEFAULT_PROFILE).to_string();
                self.browser_epochs.insert((browser, profile), epoch);
            }
        }
        // M66 T2: catalogue rehydration lives in [`crate::catalogue`].
        crate::catalogue::rehydrate_catalogue(self, store)?;
        // Startup maintenance (INV-13): the durable tables age with the same
        // retention the in-memory mirrors use.
        store.prune_notifications(DEDUP_RETENTION_MS, now)?;
        store.prune_bindings(30 * 24 * 60 * 60 * 1000, now)?;
        Ok(())
    }
}

impl DaemonState {
    /// Cheap input snapshot taken under the lock (H-026): cloning tab payloads
    /// and config is O(tabs) allocations, no OS, git or network work.
    #[must_use]
    pub fn dashboard_inputs(&self) -> DashboardInputs {
        DashboardInputs {
            config: self.config.clone(),
            repos_root: self.config.resolved_repos_root(),
            tabs: self.tabs.values().map(|(t, _)| t.clone()).collect(),
            history: self.bindings.flat_map(),
            // M69 T1: the decay bump ages against the same clock read the
            // snapshot used, so the assembly stays deterministic per pass.
            recency: RepoRecency {
                now_ms: self.platform.clock.now_millis(),
                last_activity_ms: self.bindings.repo_activity(),
            },
            editor_favorite: self.config.editor.favorite.clone(),
            muted_until_ms: self.muted_until_ms.clone(),
            receipts_last_visit: self.receipts_last_visit.clone(),
            now_millis: self.platform.clock.now_millis(),
            platform: self.platform.clone(),
            roots: crate::catalogue::config_roots(&self.config),
            pinned: self.config.resolved_pinned(),
            discovery: Arc::clone(&self.discovery),
        }
    }

    /// Records the tab→repo matches learned by a dashboard assembly pass
    /// back into the shared state (short actor hold, H-026/M10) and returns
    /// the durable mirror ops (M13 T2) for the effects executor.
    pub fn learn_repo_matches(&mut self, matches: &[RepoMatch], now_ms: u64) -> Vec<WriteOp> {
        let mut ops = Vec::with_capacity(matches.len());
        for (browser, window_id, tab_id, repo) in matches {
            let key = TabKey::new(browser, *window_id, *tab_id, self.browser_epoch(browser));
            self.bindings.learn(key.clone(), repo.clone(), now_ms);
            ops.push(WriteOp::RememberBinding {
                binding: RepoBinding {
                    key: key.to_binding_key(),
                    repo: repo.clone(),
                    updated_ms: now_ms,
                },
            });
        }
        ops
    }

    /// Durable op forgetting one tab's binding (`tab.closed` eviction, T1).
    #[must_use]
    pub fn forget_binding_op(key: &TabKey) -> WriteOp {
        WriteOp::ForgetBinding {
            key: BindingKey {
                browser: key.browser.clone(),
                profile: key.profile.clone(),
                window_id: key.window_id,
                tab_id: key.tab_id,
                session_epoch: key.session_epoch,
            },
        }
    }
}

/// Everything `assemble_dashboard` needs, captured under the lock in one cheap
/// clone pass (H-026).
pub struct DashboardInputs {
    pub config: BraidConfig,
    pub repos_root: PathBuf,
    /// Expanded discovery roots (M66 T1).
    pub roots: Vec<RepoRoot>,
    /// Expanded pinned repository paths (M66 T1).
    pub pinned: Vec<PathBuf>,
    pub tabs: Vec<TabContextPayload>,
    pub history: HashMap<(String, i64, i64), String>,
    /// M69 T1: the repository-activity recency the matcher's decay bump
    /// ages against (bindings' newest update per repo, fake-clock-able).
    pub recency: RepoRecency,
    pub editor_favorite: String,
    pub muted_until_ms: HashMap<String, u64>,
    /// M77 T3: repo → last receipts visit (the since-last-visit marker).
    pub receipts_last_visit: HashMap<String, u64>,
    pub now_millis: u64,
    pub platform: PlatformHandles,
    pub discovery: RepoDiscovery,
}

/// Grouped tabs, the learned match triples and the per-tab match
/// explanations (H-026 assembly output; M69 A2 rides the third slot).
pub type TabGroups = (
    HashMap<String, Vec<TabContextPayload>>,
    Vec<(String, i64, i64, String)>,
    HashMap<String, Vec<TabMatchDetail>>,
);

/// Groups the live tab payloads onto their matched repositories (H-026
/// assembly step) and returns the learned match triples alongside the
/// per-tab explanations.
///
/// M69 (`docs/milestones/M69.md` T1/T2): the multi-signal engine decides —
/// the M68 path evidence, the M43 task hints, opener inheritance, branch
/// mentions, recency and the haystack signals all score inside
/// [`braid_model::match_tab_v2`], so every binding carries a confidence
/// and reasons (A2) and symmetric evidence surfaces as ambiguous instead
/// of a guessed bind (A1).
fn group_tabs_by_repo(
    tabs: &[TabContextPayload],
    repos: &[(String, PathBuf)],
    history: &HashMap<(String, i64, i64), String>,
    recency: &RepoRecency,
) -> TabGroups {
    let mut grouped: HashMap<String, Vec<TabContextPayload>> = HashMap::new();
    let mut learned: Vec<(String, i64, i64, String)> = Vec::new();
    let mut details: HashMap<String, Vec<TabMatchDetail>> = HashMap::new();
    // M70 (`docs/milestones/M70.md`) plugs the corrections layer into the
    // context's `user_binding` slot; until then the signal stays `None`.
    let intel = RepoIntel::default();
    let ctx = MatchContext::new(repos, history)
        .recency(recency)
        .intel(&intel);
    for tab in tabs {
        let decision = match_tab_v2(tab, &ctx);
        if let MatchDecision::Bind(outcome) = decision {
            learned.push((
                tab.browser.clone(),
                tab.window_id,
                tab.tab_id,
                outcome.repo.clone(),
            ));
            details
                .entry(outcome.repo.clone())
                .or_default()
                .push(TabMatchDetail {
                    browser: tab.browser.clone(),
                    window_id: tab.window_id,
                    tab_id: tab.tab_id,
                    repo: outcome.repo.clone(),
                    confidence: outcome.confidence,
                    reasons: outcome.reasons,
                });
            grouped.entry(outcome.repo).or_default().push(tab.clone());
        }
    }
    (grouped, learned, details)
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
        roots,
        pinned,
        tabs,
        history,
        recency,
        muted_until_ms,
        receipts_last_visit,
        now_millis,
        platform,
        discovery,
        ..
    } = inputs;

    let repos = (discovery)(&roots, &pinned)?;
    // M68 T1/A1: worktrees are first-class workspaces (INV-13 capped).
    let repos = crate::catalogue::merge_worktrees(repos);
    let editor_spec = resolve_editor_spec(&config.editor.favorite);
    let editor_details = crate::state_timing::timed_list_editor_details(
        platform.windows.as_ref(),
        &repos_root,
        &config.editor.favorite,
    );

    let (mut grouped, learned, mut details) = group_tabs_by_repo(&tabs, &repos, &history, &recency);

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

            // M58 T3 (`docs/milestones/M58.md`): the window titles are the
            // fallback agent signal when no companion reports — the status
            // degrades to `Idle` exactly like the pre-M58 shape otherwise.
            let editor_fallback =
                crate::editor_agents::editor_fallback(&editor_details, &repo_path);
            if tabs.is_empty() && !editor_fallback.present {
                return None;
            }
            if editor_fallback.present {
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
                        status: editor_fallback.status,
                        is_focused: false,
                        window_bounds: None,
                        updated_at_ms: 0,
                        adapter_health: None,
                        task: None,
                        tty: None,
                        branch: None,
                        conversation_id: None,
                    },
                );
            }

            let has_alert = tabs.iter().any(|t| {
                matches!(
                    t.status,
                    AgentStatus::NeedsAttention | AgentStatus::Completed
                )
            });
            let git_meta = crate::state_timing::timed_git_repo_stats(&repo_path, &repo_name);
            let muted_until = muted_until_ms
                .get(&repo_name)
                .copied()
                .filter(|&until| until > now_millis)
                .unwrap_or(0);
            // M75 T3 + M76 T3: the forge-event seam raises the CI-failure
            // and PR-event notifications, deduplicated per event id (INV-14)
            // and silenced while the repository is muted.
            if let Some(ci) = &git_meta.branch_ci {
                crate::repo_alerts::notify_ci_failure(
                    platform.notifier.as_ref(),
                    &repo_name,
                    ci,
                    muted_until,
                );
            }
            if !git_meta.pr_events.is_empty() {
                crate::repo_alerts::notify_pr_events(
                    platform.notifier.as_ref(),
                    &repo_name,
                    &git_meta.pr_events,
                    muted_until,
                );
            }
            // M77 T3: the visit marker read before `repo_name` moves into
            // the payload.
            let last_visit = receipts_last_visit.get(&repo_name).copied().unwrap_or(0);
            // M68 A1: the worktree → parent relation (grouping data).
            let relation = braid_git::worktrees::classify_worktree(&repo_path);
            // M69 A2: the explanations are taken before `repo_name` moves
            // into the payload.
            let match_details = details.remove(&repo_name).unwrap_or_default();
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
                recent_prs: crate::receipts::mark_new_receipts(git_meta.recent_prs, last_visit),
                main_ci_status: git_meta.main_ci_status,
                tabs,
                has_alert: has_alert && muted_until == 0,
                muted_until_ms: muted_until,
                worktree_of: relation.as_ref().map(|p| p.repo_path.display().to_string()),
                worktree_branch: relation.map(|p| p.branch),
                branch_ci: git_meta.branch_ci,
                pull_request: git_meta.pull_request,
                receipts_stale: git_meta.receipts_stale,
                // M79 A1: the forge provider's declared capabilities ride
                // the payload (additive); the UI degrades on absent verbs.
                forge_capabilities: git_meta.forge_capabilities,
                // M87 T2: the parent workspace summarizes its direct child
                // repositories (submodules and nested repos); a child's
                // actions target the child's own path.
                child_repos: git_meta.child_repos,
                // M88 T1: the forge fields' freshness rides the payload —
                // live / stale / unavailable with the reset time (A2).
                forge_freshness: git_meta.forge_freshness,
                // M69 A2: every binding exposes why it matched — the
                // per-tab explanations ride the workspace they bound to.
                match_details,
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
