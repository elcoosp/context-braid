//! The registry actor (M10 T1/T2, `docs/milestones/M10.md`): the daemon's
//! session/tab/policy state moves out of the shared `RwLock` into one
//! supervised actor that owns [`DaemonState`] exclusively, driven by typed
//! messages ([`RegistryMsg`]) over a restartable mailbox, with every I/O
//! side effect emitted as an [`Effect`] for the separate effects executor
//! task. The blocking dashboard assembly stays off the actor through the
//! H-026 pipeline (`dashboard_offlock`, see [`crate::actors::daemon`]).
//!
//! Crash safety (M10 A2): the mailbox and the actor state both live behind
//! `Arc`s owned by the supervisor's monitor, so killing the actor task loses
//! neither queued messages nor state — the monitor restarts the actor
//! against the same queue and client connections never notice beyond a
//! short pause.

use crate::actors::effects::Effect;
use crate::actors::registry_asp::send_store_batch;
use crate::actors::supervisor::shutdown_signal;
use crate::commands::{
    apply_focus_decision, apply_repo_pin, apply_repo_unpin, apply_update_config,
    decide_cycle_target, decide_focus_target, decide_jump_alert, editor_catalogue,
    handle_toggle_repo_mute,
};
use crate::state::{DaemonState, DashboardInputs, PeerAudit, RepoDiscovery, RepoMatch};
use anyhow::Result;
use braid_git::discovery::{DiscoveredRepo, RepoRoot};
use braid_model::{BraidConfig, ProjectWorkspace, TabContextPayload};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tracing::debug;

/// Outcome of an actor-processed `tab.sync` (the H-062 idempotency split).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabSyncOutcome {
    pub accepted: u32,
    pub deduplicated: u32,
}

/// The configuration fields the read path reports (`config.get` / v1 shim
/// availability). `protocol_v1_shim` is internal (REQ-039), the rest map to
/// the wire `ConfigGetResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigView {
    pub auto_download_zip: bool,
    pub favorite_editor: String,
    pub notify_when_focused: bool,
    pub min_working_ms: u64,
    pub protocol_v1_shim: bool,
    /// The editor catalogue for the settings UIs (M59 T2): registry
    /// entries plus the user-defined editors, each with the installed flag
    /// the platform probe answers.
    pub editors: Vec<braid_proto::v2::EditorCatalogEntry>,
}

/// Typed messages driving the registry actor. Every variant carries its own
/// reply channel; handler errors travel as `Err(String)` so the connection
/// layer keeps serving (M0 H-020).
pub enum RegistryMsg {
    NotifyFocused {
        browser: String,
        /// M46 T1: the profile that observed the focus.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    SyncTabs {
        tabs: Vec<TabContextPayload>,
        /// M46 T1: the profile the burst belongs to (session keys, A3).
        profile: String,
        reply: oneshot::Sender<Result<TabSyncOutcome, String>>,
    },
    FocusTab {
        tab: TabContextPayload,
        /// M46 T1: the profile the focus command targets.
        profile: String,
        reply: oneshot::Sender<()>,
    },
    FocusTarget {
        browser: String,
        /// M46 T1: the profile the focus command targets.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        learned: Vec<RepoMatch>,
        projects: Vec<ProjectWorkspace>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    CycleProject {
        repo_name: Option<String>,
        projects: Vec<ProjectWorkspace>,
        frontmost: crate::commands::Frontmost,
        reply: oneshot::Sender<Result<(), String>>,
    },
    JumpNextAlert {
        projects: Vec<ProjectWorkspace>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    ToggleMute {
        repo_name: String,
        duration_ms: u64,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    /// M77 T3 (`docs/milestones/M77.md`): the user has seen the
    /// repository's merged receipts — the "since last visit" marker.
    ReceiptsSeen {
        repo: String,
        reply: oneshot::Sender<Result<braid_proto::v2::ReceiptsSeenResult, String>>,
    },
    UpdateConfig {
        auto_download_zip: Option<bool>,
        favorite_editor: Option<String>,
        notify_when_focused: Option<bool>,
        /// M57 T4: the preferred terminal id, validated through the
        /// terminal registry (unknown ids are `E3003`).
        terminal: Option<String>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    SetReposRoot {
        root_dir: String,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    ConfigView {
        reply: oneshot::Sender<ConfigView>,
    },
    /// M66 T3 (`docs/milestones/M66.md`): pin a validated repository into
    /// the catalogue (config mutation, persisted via the executor).
    RepoPin {
        path: String,
        name: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M66 T3: unpin a repository; `Ok(false)` when it was not pinned.
    RepoUnpin {
        path: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M66 T3: read the current catalogue.
    CatalogueView {
        reply: oneshot::Sender<Vec<DiscoveredRepo>>,
    },
    /// M66 T2: replace the catalogue (watcher / `repo.list` refresh) and
    /// persist the durable mirror when it changed.
    RecordCatalogue {
        repos: Vec<DiscoveredRepo>,
        reply: oneshot::Sender<bool>,
    },
    /// M66 watcher input: the expanded roots and pinned paths.
    DiscoveryInputs {
        reply: oneshot::Sender<(Vec<RepoRoot>, Vec<PathBuf>)>,
    },
    DashboardInputs {
        reply: oneshot::Sender<DashboardInputs>,
    },
    LearnMatches {
        matches: Vec<RepoMatch>,
    },
    ValidationDeps {
        reply: oneshot::Sender<(BraidConfig, RepoDiscovery)>,
    },
    OpenTarget {
        canonical: PathBuf,
        as_editor: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M57 T1/T2 (`docs/milestones/M57.md`): focus a terminal-backed
    /// session through the configured terminal's driver. The spawns run on
    /// the effects executor (INV-01); the reply carries the honest-state
    /// [`braid_platform::terminal::FocusReport`].
    FocusTerminal {
        tty: Option<String>,
        pid: Option<u32>,
        reply: oneshot::Sender<Result<braid_platform::terminal::FocusReport, String>>,
    },
    SetScanner {
        discovery: RepoDiscovery,
    },
    RecordPeerAudit {
        audit: PeerAudit,
    },
    PeerAuditRing {
        reply: oneshot::Sender<Vec<PeerAudit>>,
    },
    PersistNow {
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// M13 T1: one tab closed — evict its session, payload and binding.
    TabClosed {
        browser: String,
        /// M46 T1: the profile that owns the closed tab.
        profile_id: String,
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    /// M13 A3: the browser restarted — bump its session epoch. M46 T1: the
    /// epoch is per `(browser, profile)`; siblings restart independently.
    BrowserRestarted {
        browser: String,
        /// M46 T1: the restarted profile.
        profile_id: String,
        reply: oneshot::Sender<()>,
    },
    /// M13 T2 test/operator seam: barrier that completes after every queued
    /// store batch has been applied by the effects executor.
    FlushStore {
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M14 T3: a reloaded layered configuration; applied only when it
    /// differs from the live config (self-write detection) and announced on
    /// the push channel (`config.changed`).
    ApplyReloadedConfig {
        config: BraidConfig,
        reply: oneshot::Sender<bool>,
    },
    /// M54 T2 (`docs/milestones/M54.md`): one `asp.report` — the connection
    /// layer already audited the peer (M9 T2) and resolved the optional
    /// location hint; the actor applies the report through the ASP registry
    /// and feeds the synthesized tab into the sync pipeline.
    AspReport {
        params: braid_proto::v2::AspReportParams,
        repo: Option<PathBuf>,
        uid: Option<u32>,
        reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
    },
    /// M71 T2 (`docs/milestones/M71.md`): upsert one validated project
    /// group (create or edit) — the actor owns the directory; the mirror
    /// batch rides the effects executor (T4).
    ProjectSet {
        group: braid_model::ProjectGroup,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M71 T2: remove one project group; `Ok(false)` when unknown.
    ProjectRemove {
        name: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M71 A1: the project mute cascade — arms (or clears, `0`) every
    /// member repo's window and reports the per-member results.
    ProjectMute {
        name: String,
        duration_ms: u64,
        reply: oneshot::Sender<Result<braid_proto::v2::ProjectMuteResult, String>>,
    },
    /// M71 T2: list the groups, sorted by name.
    ProjectList {
        reply: oneshot::Sender<Result<Vec<braid_model::ProjectGroup>, String>>,
    },
    /// M71 T1: the deterministic group suggestions over the catalogue.
    ProjectSuggest {
        reply: oneshot::Sender<Result<Vec<braid_model::ProjectGroup>, String>>,
    },
    /// M72 T1 (`docs/milestones/M72.md`): one agent process event forwarded
    /// from the M53 detector — the CLI-session derivation input.
    SessionProcessObserved {
        agent_id: String,
        pid: u32,
        repo: Option<PathBuf>,
        title: Option<String>,
        at_ms: u64,
    },
    /// M72 T4: the session list (optional kind/status filters).
    SessionList {
        kind: Option<String>,
        status: Option<String>,
        reply: oneshot::Sender<Result<Vec<braid_proto::v2::SessionSummary>, String>>,
    },
    /// M72 T4: one session by id (honest absence).
    SessionGet {
        id: String,
        reply: oneshot::Sender<Result<Option<braid_proto::v2::SessionSummary>, String>>,
    },
    /// M72 T4: the user-archive lifecycle action.
    SessionArchive {
        id: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// M72 A3: the snapshot actor pulls the uniform summaries.
    SessionsSnapshot {
        reply: oneshot::Sender<Vec<braid_proto::v2::SessionSummary>>,
    },
}

/// Pure registry/session message group (M10 T2): tab uploads, focus
/// decisions and alert jumps. Each handler runs the same code the M0
/// dispatch ran, now against the actor-owned state (behaviour parity).
/// Durable mirror ops (M13 T2) travel to the effects executor as
/// [`Effect::StoreBatch`] (fire-and-forget; INV-01 keeps the actor I/O-free).
async fn process_session_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::NotifyFocused {
            browser,
            profile_id,
            window_id,
            tab_id,
            reply,
        } => {
            st.last_focused_tab = Some((browser.clone(), window_id, tab_id));
            let epoch = st.browser_epoch_in(&browser, &profile_id);
            if let Some(repo) = st
                .bindings
                .lookup(&crate::session::TabKey::with_profile(
                    &browser,
                    &profile_id,
                    window_id,
                    tab_id,
                    epoch,
                ))
                .map(str::to_string)
                && st.active_repo.as_deref() != Some(&repo)
            {
                st.active_repo = Some(repo);
                st.cycle_cursor = 0;
            }
            let _ = reply.send(());
        }
        RegistryMsg::SyncTabs {
            tabs,
            profile,
            reply,
        } => {
            // H-062 / INV-14: payloads already stored verbatim are counted
            // as deduplicated and NOT re-accepted — a byte-identical replay
            // never duplicates the user-visible artifact count.
            let deduplicated = tabs
                .iter()
                .filter(|t| {
                    let key = crate::session::TabKey::with_profile(
                        &t.browser,
                        &profile,
                        t.window_id,
                        t.tab_id,
                        st.browser_epoch_in(&t.browser, &profile),
                    );
                    st.tabs.get(&key).is_some_and(|(stored, _)| {
                        match (serde_json::to_string(stored), serde_json::to_string(*t)) {
                            (Ok(a), Ok(b)) => a == b,
                            _ => false,
                        }
                    })
                })
                .count();
            let total = u32::try_from(tabs.len()).unwrap_or(u32::MAX);
            let accepted = total - u32::try_from(deduplicated).unwrap_or(u32::MAX);
            let ops = crate::sync::process_sync_tabs(st, tabs, &profile);
            crate::menubar::maybe_refresh_raycast_menubar(st);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(TabSyncOutcome {
                accepted,
                deduplicated: u32::try_from(deduplicated).unwrap_or(u32::MAX),
            }));
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// focus targets, cycle and jump — the pure `decide_*` machines apply
/// through `apply_focus_decision` and emit the focus effect.
async fn process_focus_msg(st: &mut DaemonState, msg: RegistryMsg, effects: &mpsc::Sender<Effect>) {
    match msg {
        RegistryMsg::FocusTab {
            tab,
            profile,
            reply,
        } => {
            // M0 `focus_tab` semantics: the pure part (last-focused bookkeeping
            // and the editor/browser split) stays in the actor; the platform
            // activation and push travel as an effect.
            st.last_focused_tab = Some((tab.browser.clone(), tab.window_id, tab.tab_id));
            let effect = if braid_platform::editor::is_editor_browser(&tab.browser) {
                Effect::FocusEditor {
                    favorite: st.config.editor.favorite.clone(),
                    title: tab.title.clone(),
                }
            } else {
                Effect::FocusBrowser {
                    browser: tab.browser.clone(),
                    profile_id: profile,
                    window_id: tab.window_id,
                    tab_id: tab.tab_id,
                }
            };
            let _ = effects.send(effect).await;
            let _ = reply.send(());
        }
        RegistryMsg::FocusTarget {
            browser,
            profile_id,
            window_id,
            tab_id,
            learned,
            projects,
            reply,
        } => {
            if !learned.is_empty() {
                let ops = st.learn_repo_matches(&learned, st.platform.clock.now_millis());
                send_store_batch(st, effects, ops).await;
            }
            if let Some(decision) = decide_focus_target(&projects, &browser, window_id, tab_id) {
                let effect = apply_focus_decision(st, &decision, &profile_id);
                let _ = effects.send(effect).await;
            }
            let _ = reply.send(Ok(()));
        }
        RegistryMsg::CycleProject {
            repo_name,
            projects,
            frontmost,
            reply,
        } => {
            if let Some(decision) = decide_cycle_target(
                &projects,
                &frontmost,
                &st.config.editor.favorite,
                &st.active_repo,
                &st.last_focused_tab,
                st.cycle_cursor,
                repo_name,
            ) {
                let effect = apply_focus_decision(st, &decision, braid_proto::DEFAULT_PROFILE_ID);
                let _ = effects.send(effect).await;
            }
            let _ = reply.send(Ok(()));
        }
        RegistryMsg::JumpNextAlert { projects, reply } => {
            if let Some(decision) = decide_jump_alert(&projects) {
                let effect = apply_focus_decision(st, &decision, braid_proto::DEFAULT_PROFILE_ID);
                let _ = effects.send(effect).await;
            }
            let _ = reply.send(Ok(()));
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Config/policy message group (M10 T2): mute windows, configuration
/// mutations (persisted via the effects executor) and the read view.
async fn process_config_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::ToggleMute {
            repo_name,
            duration_ms,
            reply,
        } => {
            let ops = handle_toggle_repo_mute(st, &repo_name, duration_ms);
            let now = st.platform.clock.now_millis();
            let muted = st
                .muted_until_ms
                .get(&repo_name)
                .copied()
                .filter(|&until| until > now)
                .unwrap_or(0);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(muted));
        }
        RegistryMsg::UpdateConfig {
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
            terminal,
            reply,
        } => match apply_update_config(
            st,
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
            terminal,
        ) {
            Ok(changed) => {
                // H-016: the auto-download flip broadcasts the legacy
                // `sync_config` payload so subscribers update instantly.
                if changed.iter().any(|key| key == "auto_download_zip") {
                    let cfg_msg = serde_json::json!({
                        "type": "sync_config",
                        "auto_download_zip": st.config.auto_download_zip,
                    });
                    if let Ok(json) = serde_json::to_string(&cfg_msg) {
                        let _ = effects.send(Effect::PushJson(json)).await;
                    }
                }
                if changed.is_empty() {
                    let _ = reply.send(Ok(changed));
                } else {
                    // The executor persists, then answers the caller.
                    let _ = effects
                        .send(Effect::PersistConfig {
                            config: Box::new(st.config.clone()),
                            path: st.config_path.clone(),
                            keys: changed,
                            reply,
                        })
                        .await;
                }
            }
            Err(err) => {
                let _ = reply.send(Err(format!("{err:#}")));
            }
        },
        RegistryMsg::SetReposRoot { root_dir, reply } => {
            crate::actors::registry_asp::set_repos_root_arm(st, effects, &root_dir, reply).await;
        }
        RegistryMsg::RepoPin {
            path,
            name: _,
            reply,
        } => {
            apply_repo_pin(st, &path);
            st.mark_dashboard_changed();
            crate::actors::registry_asp::persist_and_forward(st, effects, reply, |()| Ok(())).await;
        }
        RegistryMsg::RepoUnpin { path, reply } => {
            let removed = apply_repo_unpin(st, &path);
            if removed {
                st.mark_dashboard_changed();
                crate::actors::registry_asp::persist_and_forward(st, effects, reply, |()| {
                    Ok(removed)
                })
                .await;
            } else {
                let _ = reply.send(Ok(false));
            }
        }
        RegistryMsg::ConfigView { reply } => {
            let _ = reply.send(ConfigView {
                auto_download_zip: st.config.auto_download_zip,
                favorite_editor: st.config.editor.favorite.clone(),
                notify_when_focused: st.config.notifications.notify_when_focused,
                min_working_ms: st.config.notifications.min_working_ms,
                protocol_v1_shim: st.config.daemon.protocol_v1_shim,
                editors: editor_catalogue(st),
            });
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Dispatches one message to its group handler (pure state machines +
/// effect emission; no blocking work, INV-01).
async fn process_msg(st: &mut DaemonState, msg: RegistryMsg, effects: &mpsc::Sender<Effect>) {
    match msg {
        RegistryMsg::NotifyFocused { .. } | RegistryMsg::SyncTabs { .. } => {
            process_session_msg(st, msg, effects).await;
        }
        RegistryMsg::FocusTab { .. }
        | RegistryMsg::FocusTarget { .. }
        | RegistryMsg::CycleProject { .. }
        | RegistryMsg::JumpNextAlert { .. } => process_focus_msg(st, msg, effects).await,
        RegistryMsg::ToggleMute { .. }
        | RegistryMsg::UpdateConfig { .. }
        | RegistryMsg::SetReposRoot { .. }
        | RegistryMsg::RepoPin { .. }
        | RegistryMsg::RepoUnpin { .. }
        | RegistryMsg::ConfigView { .. } => process_config_msg(st, msg, effects).await,
        RegistryMsg::DashboardInputs { .. }
        | RegistryMsg::LearnMatches { .. }
        | RegistryMsg::ValidationDeps { .. }
        | RegistryMsg::OpenTarget { .. }
        | RegistryMsg::FocusTerminal { .. }
        | RegistryMsg::SetScanner { .. }
        | RegistryMsg::RecordPeerAudit { .. }
        | RegistryMsg::PeerAuditRing { .. }
        | RegistryMsg::PersistNow { .. }
        | RegistryMsg::TabClosed { .. }
        | RegistryMsg::BrowserRestarted { .. }
        | RegistryMsg::FlushStore { .. }
        | RegistryMsg::ApplyReloadedConfig { .. }
        | RegistryMsg::AspReport { .. }
        | RegistryMsg::ReceiptsSeen { .. }
        | RegistryMsg::CatalogueView { .. }
        | RegistryMsg::RecordCatalogue { .. }
        | RegistryMsg::DiscoveryInputs { .. } => {
            crate::actors::registry_asp::process_admin_msg(st, msg, effects).await;
        }
        RegistryMsg::ProjectSet { .. }
        | RegistryMsg::ProjectRemove { .. }
        | RegistryMsg::ProjectMute { .. }
        | RegistryMsg::ProjectList { .. }
        | RegistryMsg::ProjectSuggest { .. } => {
            crate::actors::registry_projects::process_project_msg(st, msg, effects).await;
        }
        RegistryMsg::SessionProcessObserved { .. }
        | RegistryMsg::SessionList { .. }
        | RegistryMsg::SessionGet { .. }
        | RegistryMsg::SessionArchive { .. }
        | RegistryMsg::SessionsSnapshot { .. } => {
            crate::actors::registry_sessions::process_session_msg(st, msg, effects).await;
        }
    }
}

/// The registry actor loop (M10 T1/T2): owns [`DaemonState`] exclusively for
/// its lifetime, drains the shared mailbox, emits effects. Exits cleanly on
/// the shutdown signal or a closed mailbox; crashes restart via the
/// supervisor with state and mailbox intact.
pub(crate) async fn registry_actor(
    state: Arc<Mutex<DaemonState>>,
    mailbox: Arc<Mutex<mpsc::UnboundedReceiver<RegistryMsg>>>,
    effects: mpsc::Sender<Effect>,
    shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let mut st = state.lock().await;
    let mut shutdown = shutdown;
    loop {
        let msg = tokio::select! {
            () = shutdown_signal(&mut shutdown) => {
                debug!("registry actor draining on shutdown");
                return Ok(());
            }
            msg = async { mailbox.lock().await.recv().await } => match msg {
                Some(msg) => msg,
                None => return Ok(()),
            },
        };
        process_msg(&mut st, msg, &effects).await;
    }
}
