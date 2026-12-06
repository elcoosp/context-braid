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
use crate::actors::supervisor::shutdown_signal;
use crate::commands::{
    apply_focus_decision, apply_set_repos_root, apply_update_config, decide_cycle_target,
    decide_focus_target, decide_jump_alert, handle_toggle_repo_mute,
};
use crate::state::{DaemonState, DashboardInputs, PeerAudit, RepoMatch, RepoScanner};
use anyhow::Result;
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
}

/// Typed messages driving the registry actor. Every variant carries its own
/// reply channel; handler errors travel as `Err(String)` so the connection
/// layer keeps serving (M0 H-020).
pub enum RegistryMsg {
    NotifyFocused {
        browser: String,
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    SyncTabs {
        tabs: Vec<TabContextPayload>,
        reply: oneshot::Sender<Result<TabSyncOutcome, String>>,
    },
    FocusTab {
        tab: TabContextPayload,
        reply: oneshot::Sender<()>,
    },
    FocusTarget {
        browser: String,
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
    UpdateConfig {
        auto_download_zip: Option<bool>,
        favorite_editor: Option<String>,
        notify_when_focused: Option<bool>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    SetReposRoot {
        root_dir: String,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    ConfigView {
        reply: oneshot::Sender<ConfigView>,
    },
    DashboardInputs {
        reply: oneshot::Sender<DashboardInputs>,
    },
    LearnMatches {
        matches: Vec<RepoMatch>,
    },
    ValidationDeps {
        reply: oneshot::Sender<(BraidConfig, RepoScanner)>,
    },
    OpenTarget {
        canonical: PathBuf,
        as_editor: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetScanner {
        scanner: RepoScanner,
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
        window_id: i64,
        tab_id: i64,
        reply: oneshot::Sender<()>,
    },
    /// M13 A3: the browser restarted — bump its session epoch.
    BrowserRestarted {
        browser: String,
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
            window_id,
            tab_id,
            reply,
        } => {
            st.last_focused_tab = Some((browser.clone(), window_id, tab_id));
            let epoch = st.browser_epoch(&browser);
            if let Some(repo) = st
                .bindings
                .lookup(&crate::session::TabKey::new(
                    &browser, window_id, tab_id, epoch,
                ))
                .map(str::to_string)
                && st.active_repo.as_deref() != Some(&repo)
            {
                st.active_repo = Some(repo);
                st.cycle_cursor = 0;
            }
            let _ = reply.send(());
        }
        RegistryMsg::SyncTabs { tabs, reply } => {
            // H-062 / INV-14: payloads already stored verbatim are counted
            // as deduplicated and NOT re-accepted — a byte-identical replay
            // never duplicates the user-visible artifact count.
            let deduplicated = tabs
                .iter()
                .filter(|t| {
                    let key = crate::session::TabKey::new(
                        &t.browser,
                        t.window_id,
                        t.tab_id,
                        st.browser_epoch(&t.browser),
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
            let ops = crate::sync::process_sync_tabs(st, tabs);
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

/// Emits the M13 durable mirror ops as one fire-and-forget store batch (no
/// actor-side blocking, INV-01); a no-op when the batch or the store is
/// absent.
async fn send_store_batch(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    ops: Vec<braid_store::WriteOp>,
) {
    if ops.is_empty() || st.store.is_none() {
        return;
    }
    let _ = effects.send(Effect::StoreBatch { ops }).await;
}

/// Focus-decision message group (M10 T2): explicit focus, dashboard-driven
/// focus targets, cycle and jump — the pure `decide_*` machines apply
/// through `apply_focus_decision` and emit the focus effect.
async fn process_focus_msg(st: &mut DaemonState, msg: RegistryMsg, effects: &mpsc::Sender<Effect>) {
    match msg {
        RegistryMsg::FocusTab { tab, reply } => {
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
                    window_id: tab.window_id,
                    tab_id: tab.tab_id,
                }
            };
            let _ = effects.send(effect).await;
            let _ = reply.send(());
        }
        RegistryMsg::FocusTarget {
            browser,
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
                let effect = apply_focus_decision(st, &decision);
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
                let effect = apply_focus_decision(st, &decision);
                let _ = effects.send(effect).await;
            }
            let _ = reply.send(Ok(()));
        }
        RegistryMsg::JumpNextAlert { projects, reply } => {
            if let Some(decision) = decide_jump_alert(&projects) {
                let effect = apply_focus_decision(st, &decision);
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
            reply,
        } => match apply_update_config(st, auto_download_zip, favorite_editor, notify_when_focused)
        {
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
                            config: st.config.clone(),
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
            match apply_set_repos_root(st, &root_dir) {
                Ok(()) => {
                    let _ = effects
                        .send(Effect::PersistConfig {
                            config: st.config.clone(),
                            path: st.config_path.clone(),
                            keys: Vec::new(),
                            reply,
                        })
                        .await;
                }
                Err(err) => {
                    let _ = reply.send(Err(format!("{err:#}")));
                }
            }
        }
        RegistryMsg::ConfigView { reply } => {
            let _ = reply.send(ConfigView {
                auto_download_zip: st.config.auto_download_zip,
                favorite_editor: st.config.editor.favorite.clone(),
                notify_when_focused: st.config.notifications.notify_when_focused,
                min_working_ms: st.config.notifications.min_working_ms,
                protocol_v1_shim: st.config.daemon.protocol_v1_shim,
            });
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Admin/seam message group: off-actor pipeline inputs, scanner and audit
/// seams, and the shutdown persist.
async fn process_admin_msg(st: &mut DaemonState, msg: RegistryMsg, effects: &mpsc::Sender<Effect>) {
    match msg {
        RegistryMsg::DashboardInputs { reply } => {
            let _ = reply.send(st.dashboard_inputs());
        }
        RegistryMsg::LearnMatches { matches } => {
            let ops = st.learn_repo_matches(&matches, st.platform.clock.now_millis());
            send_store_batch(st, effects, ops).await;
        }
        RegistryMsg::ValidationDeps { reply } => {
            let _ = reply.send((st.config.clone(), Arc::clone(&st.scanner)));
        }
        RegistryMsg::OpenTarget {
            canonical,
            as_editor,
            reply,
        } => {
            let effect = if as_editor {
                Effect::OpenEditor {
                    favorite: st.config.editor.favorite.clone(),
                    path: canonical,
                    reply,
                }
            } else {
                Effect::OpenTerminal {
                    path: canonical,
                    reply,
                }
            };
            let _ = effects.send(effect).await;
        }
        RegistryMsg::SetScanner { scanner } => {
            st.scanner = scanner;
        }
        RegistryMsg::RecordPeerAudit { audit } => {
            st.record_peer_audit(audit);
        }
        RegistryMsg::PeerAuditRing { reply } => {
            let _ = reply.send(st.peer_audit_ring());
        }
        RegistryMsg::PersistNow { reply } => {
            let _ = effects
                .send(Effect::PersistConfig {
                    config: st.config.clone(),
                    path: st.config_path.clone(),
                    keys: Vec::new(),
                    reply,
                })
                .await;
        }
        RegistryMsg::TabClosed {
            browser,
            window_id,
            tab_id,
            reply,
        } => {
            let ops = crate::sync::process_tab_closed(st, &browser, window_id, tab_id);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(());
        }
        RegistryMsg::BrowserRestarted { browser, reply } => {
            let mut ops = st.bump_browser_epoch(&browser);
            ops.push(st.browser_epochs_op());
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(());
        }
        RegistryMsg::FlushStore { reply } => {
            let _ = effects.send(Effect::StoreFlush { reply }).await;
        }
        RegistryMsg::ApplyReloadedConfig { config, reply } => {
            // M14 T3/A2: deduplicate self-writes, apply, wake subscribers.
            let changed = st.config != config;
            if changed {
                st.config = config;
                st.mark_dashboard_changed();
                let event = serde_json::json!({ "type": "config.changed" });
                if let Ok(json) = serde_json::to_string(&event) {
                    let _ = effects.send(Effect::PushJson(json)).await;
                }
            }
            let _ = reply.send(changed);
        }
        RegistryMsg::AspReport {
            params,
            repo,
            uid,
            reply,
        } => {
            process_asp_report(st, params, repo, uid, effects, reply).await;
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Applies one `asp.report` (M54 T2): the ASP registry validates and books
/// the session, expired sessions' tabs are closed, and the synthesized tab
/// flows through the same sync pipeline browser tabs use — dashboard
/// visibility, menu-bar refresh and exactly-once notifications (M54 A1,
/// INV-14) with no duplicated policy code.
async fn process_asp_report(
    st: &mut DaemonState,
    params: braid_proto::v2::AspReportParams,
    repo: Option<PathBuf>,
    uid: Option<u32>,
    effects: &mpsc::Sender<Effect>,
    reply: oneshot::Sender<Result<braid_proto::v2::AspReportResult, String>>,
) {
    let now = st.platform.clock.now_millis();
    let url = params.url.clone();
    match st
        .asp
        .apply_report(&params, repo.as_deref(), url.as_deref(), uid, now)
    {
        Ok(applied) => {
            let mut ops: Vec<braid_store::WriteOp> = Vec::new();
            // Sessions the lazy sweep expired leave the cockpit (T3).
            for (agent, session_id) in &applied.expired {
                let tab_ops = crate::sync::process_tab_closed(
                    st,
                    agent,
                    0,
                    crate::asp::stable_tab_id(session_id),
                );
                ops.extend(tab_ops);
            }
            // The resolved repo anchors the binding before the first
            // dashboard build sees the tab (the assembly re-learns it later).
            if let Some(repo_name) = &applied.repo_name {
                let learn = vec![crate::asp::asp_repo_match(
                    &params.agent,
                    &params.session_id,
                    repo_name,
                )];
                ops.extend(st.learn_repo_matches(&learn, now));
            }
            ops.extend(crate::sync::process_report_tabs(st, vec![applied.tab]));
            crate::menubar::maybe_refresh_raycast_menubar(st);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(applied.result));
        }
        Err(rejection) => {
            let _ = reply.send(Err(rejection.to_wire_string()));
        }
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
        | RegistryMsg::ConfigView { .. } => process_config_msg(st, msg, effects).await,
        RegistryMsg::DashboardInputs { .. }
        | RegistryMsg::LearnMatches { .. }
        | RegistryMsg::ValidationDeps { .. }
        | RegistryMsg::OpenTarget { .. }
        | RegistryMsg::SetScanner { .. }
        | RegistryMsg::RecordPeerAudit { .. }
        | RegistryMsg::PeerAuditRing { .. }
        | RegistryMsg::PersistNow { .. }
        | RegistryMsg::TabClosed { .. }
        | RegistryMsg::BrowserRestarted { .. }
        | RegistryMsg::FlushStore { .. }
        | RegistryMsg::ApplyReloadedConfig { .. }
        | RegistryMsg::AspReport { .. } => process_admin_msg(st, msg, effects).await,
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
