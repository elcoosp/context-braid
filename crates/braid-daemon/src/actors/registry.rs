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
pub use crate::actors::registry_msg::RegistryMsg;
pub use crate::actors::registry_msg::{CaptureReportSummary, DeliverReportSummary};
use crate::actors::supervisor::shutdown_signal;
use crate::commands::{
    apply_focus_decision, apply_repo_pin, apply_repo_unpin, apply_root_options,
    apply_sound_preview, apply_update_config, decide_cycle_target, decide_focus_target,
    decide_jump_alert, handle_snooze_repo, handle_toggle_repo_mute,
};
use crate::state::DaemonState;
use anyhow::Result;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, watch};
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
    /// M100 T3 (`docs/milestones/M100.md`): the Spotlight donation gate
    /// the app's indexer binds to.
    pub spotlight_indexing: bool,
    pub favorite_editor: String,
    pub notify_when_focused: bool,
    /// M91 T4: the "Pause `ContextBraid`" flag, so the menu bar (M92) can
    /// show the honest state instead of guessing (INV-15).
    pub paused: bool,
    pub min_working_ms: u64,
    pub protocol_v1_shim: bool,
    /// The editor catalogue for the settings UIs (M59 T2): registry
    /// entries plus the user-defined editors, each with the installed flag
    /// the platform probe answers.
    pub editors: Vec<braid_proto::v2::EditorCatalogEntry>,
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound pipeline's live
    /// values the settings pane binds to (the default choice, the per-kind
    /// overrides and the rapid-repeat window).
    pub sound_default: String,
    pub sound_per_kind: std::collections::BTreeMap<String, String>,
    pub sound_rate_limit_ms: u64,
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
            // M115 T1/A1 (`docs/milestones/M115.md`): the focus trigger —
            // the tab's delivered banners withdraw in the same handler
            // pass (no polling), so the `notify.withdraw` push reaches the
            // app within the 500 ms budget.
            crate::notification_lifecycle::withdraw_for_tab(st, &browser, window_id, tab_id);
            // M116 T1 (`docs/milestones/M116.md`): the same focus event
            // auto-resolves the tab's live attention items ("auto-resolve
            // on user focus") — the mirror rides the effects executor like
            // every durable family.
            let ops = crate::attention_inbox::resolve_for_tab(
                st,
                &browser,
                window_id,
                tab_id,
                st.platform.clock.now_millis(),
            );
            send_store_batch(st, effects, ops).await;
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
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(TabSyncOutcome {
                accepted,
                deduplicated: u32::try_from(deduplicated).unwrap_or(u32::MAX),
            }));
        }
        RegistryMsg::CaptureReport { outcomes, reply } => {
            // M132 T4: record every outcome in the bounded ledger (INV-13)
            // and answer with the summary counts. The tracing fields carry
            // the idempotency key + reason so the capture pipeline is
            // observable in the daemon logs (M15 conventions).
            let mut captured = 0u32;
            let mut skipped = 0u32;
            for outcome in &outcomes {
                match outcome.status {
                    braid_proto::CaptureStatus::Captured => {
                        captured = captured.saturating_add(1);
                    }
                    braid_proto::CaptureStatus::Skipped => {
                        skipped = skipped.saturating_add(1);
                    }
                }
                debug!(
                    target: "capture",
                    platform = %outcome.platform,
                    conversation = %outcome.conversation_id,
                    artifact = %outcome.artifact_id,
                    status = ?outcome.status,
                    reason = ?outcome.reason,
                    "artifact capture outcome"
                );
                st.record_capture_event(outcome.clone());
            }
            let recorded = u32::try_from(outcomes.len()).unwrap_or(u32::MAX);
            let _ = reply.send(Ok(CaptureReportSummary {
                recorded,
                captured,
                skipped,
            }));
        }
        RegistryMsg::DeliverContextReport { outcome, reply } => {
            // M146: record the receipt in the bounded deliver ledger
            // (INV-13) and answer with the summary counts. The tracing
            // fields carry the session/tab/kind so the composer-delivery
            // push is observable in the daemon logs (M15 conventions).
            let delivered = matches!(outcome.kind, braid_proto::DeliverOutcomeKind::Delivered);
            debug!(
                target: "deliver",
                session = %outcome.session_id,
                tab = outcome.tab_id,
                kind = ?outcome.kind,
                reason = ?outcome.reason,
                "composer delivery outcome"
            );
            st.record_deliver_event(outcome);
            let _ = reply.send(Ok(DeliverReportSummary {
                recorded: 1,
                delivered: u32::from(delivered),
                degraded: u32::from(!delivered),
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
                let _ = reply.send(Ok(()));
            } else {
                // M113 T3/A1: a stale notification's tab is gone — the
                // click fails with the coded `E4006` state error instead
                // of silently acking, so the app can toast honestly (the
                // `Ennnn:` prefix maps onto the registry code).
                let _ = reply.send(Err(
                    "E4006: the notification's tab no longer exists; dismiss it and \
                     re-check the session in the cockpit"
                        .to_string(),
                ));
            }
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
            // M116 T3/A2 (`docs/milestones/M116.md`): "Jump-next-alert uses
            // inbox ordering rather than scanning tabs" — the pure machine
            // walks the queue in the same shared order `inbox.list`
            // displays, marks the presented item `seen` (A2's consume step)
            // and falls back to the legacy tab scan only when the queue has
            // no targetable item (alerts the policy suppressed never
            // entered it — the M0 semantics keep serving those).
            let now = st.platform.clock.now_millis();
            let decision = crate::attention_inbox::jump_target(st, &projects, &st.last_focused_tab);
            if let Some((decision, id)) = decision {
                if let Some(op) = crate::attention_inbox::mark_seen(st, &id, now) {
                    send_store_batch(st, effects, vec![op]).await;
                }
                let effect = apply_focus_decision(st, &decision, braid_proto::DEFAULT_PROFILE_ID);
                let _ = effects.send(effect).await;
            } else if let Some(decision) = decide_jump_alert(&projects) {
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
            // M115 T1 (`docs/milestones/M115.md`): the mute trigger — every
            // live banner for the repo (its alerts and its digest summary)
            // withdraws with the `mute` reason.
            crate::notification_lifecycle::withdraw_for_repo(st, &repo_name);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(muted));
        }
        RegistryMsg::Snooze {
            repo_name,
            preset,
            reply,
        } => {
            // M113 T2: arm-or-extend — the notification snooze buttons'
            // handler (INV-14: a snooze click never un-silences).
            let ops = handle_snooze_repo(st, &repo_name, preset);
            let now = st.platform.clock.now_millis();
            let snoozed = st
                .muted_until_ms
                .get(&repo_name)
                .copied()
                .filter(|&until| until > now)
                .unwrap_or(0);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(snoozed));
        }
        RegistryMsg::UpdateConfig { update, reply } => match apply_update_config(st, &update) {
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
        // M114 T2 (`docs/milestones/M114.md`): the settings window's sound
        // preview — the applier builds the stamped payload, the banner
        // routes through the production notifier (the app channel first,
        // the helper fallback), and the resolved sound rides the reply.
        // A preview never records into the T2 rate window (user-initiated).
        RegistryMsg::SoundPreview { kind, reply } => match apply_sound_preview(st, kind) {
            Ok((payload, sound)) => {
                st.platform.notifier.notify(&payload);
                let result = braid_proto::v2::SoundPreviewResult {
                    kind: kind.as_str().to_string(),
                    sound,
                };
                let _ = reply.send(Ok(result));
            }
            Err(err) => {
                let _ = reply.send(Err(format!("{err:#}")));
            }
        },
        // M91 T4 ("Quit completely"): enqueue the quit effect — the
        // executor flips the shutdown watch; the production graceful loop
        // drains. The reply fires now (the ack must not wait on teardown).
        RegistryMsg::QuitDaemon { reply } => {
            let _ = effects.send(Effect::QuitDaemon).await;
            let _ = reply.send(Ok(()));
        }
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
        // M96 T2 slice 2 (`docs/milestones/M96.md`: "Repositories: roots,
        // depth, ignore"): the per-root write seam. The pure applier
        // validates against the configured roots and reports the changed
        // keys; an empty change list skips the persist effect (the same
        // honesty `repo.remove` answers with), a real one persists through
        // the executor and answers the caller.
        RegistryMsg::RootOptionsSet {
            root,
            depth,
            ignore,
            path,
            reply,
        } => match apply_root_options(st, &root, depth, &ignore) {
            Ok(changed) if changed.is_empty() => {
                let _ = reply.send(Ok(changed));
            }
            Ok(changed) => {
                crate::actors::registry_asp::persist_root_options(
                    st, effects, path, reply, changed,
                )
                .await;
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        // The M96 catalogue reads and M97's probe run are pure reads over
        // the actor state — arms moved verbatim to `registry_reads.rs`
        // (the M1 A3 budget split convention).
        RegistryMsg::PlatformCatalogue { reply } => {
            crate::actors::registry_reads::platform_catalogue_arm(st, reply);
        }
        RegistryMsg::PermissionsProbe { reply } => {
            crate::actors::registry_reads::permissions_probe_arm(st, reply);
        }
        // M96 slice 3 (`docs/milestones/M96.md` T4): the document write
        // seam `config.import`/`config.reset` land on — the handler layer
        // already parsed and validated the document; the actor persists it
        // verbatim through the executor and applies the projection the way
        // the M14 reload does (live, no restart — A2).
        RegistryMsg::ConfigDocument {
            config,
            document,
            path,
            reply,
        } => {
            crate::actors::registry_config::config_document_arm(
                st, effects, *config, document, path, reply,
            )
            .await;
        }
        RegistryMsg::NotifyPolicies { reply } => {
            crate::actors::registry_reads::notify_policies_arm(st, reply);
        }
        RegistryMsg::ConfigView { reply } => {
            crate::actors::registry_reads::config_view_arm(st, reply);
        }
        RegistryMsg::CaptureSummary { reply } => {
            // M132 T4: aggregate counters over the bounded ledger.
            let (captured, skipped) =
                st.capture_events
                    .iter()
                    .fold((0u32, 0u32), |(cap, skip), event| match event.status {
                        braid_proto::CaptureStatus::Captured => (cap.saturating_add(1), skip),
                        braid_proto::CaptureStatus::Skipped => (cap, skip.saturating_add(1)),
                    });
            let _ = reply.send(CaptureReportSummary {
                recorded: u32::try_from(st.capture_events.len()).unwrap_or(u32::MAX),
                captured,
                skipped,
            });
        }
        RegistryMsg::CaptureEventRing { reply } => {
            let _ = reply.send(st.capture_event_ring());
        }
        RegistryMsg::DeliverContextSummary { reply } => {
            // M146: aggregate counters over the bounded ledger.
            let (delivered, degraded) =
                st.deliver_events
                    .iter()
                    .fold((0u32, 0u32), |(delivered, degraded), event| {
                        match event.kind {
                            braid_proto::DeliverOutcomeKind::Delivered => {
                                (delivered.saturating_add(1), degraded)
                            }
                            _ => (delivered, degraded.saturating_add(1)),
                        }
                    });
            let _ = reply.send(DeliverReportSummary {
                recorded: u32::try_from(st.deliver_events.len()).unwrap_or(u32::MAX),
                delivered,
                degraded,
            });
        }
        RegistryMsg::DeliverEventRing { reply } => {
            let _ = reply.send(st.deliver_event_ring());
        }
        // M116 T2 (`docs/milestones/M116.md`): the attention inbox's read
        // and triage arms — the honest snapshot, the E ack and the S
        // snooze, each persisting through the executor (A1: the resolved
        // state survives restarts).
        RegistryMsg::InboxList { reply } => {
            let _ = reply.send(Ok(crate::attention_inbox::list(st)));
        }
        RegistryMsg::InboxAck { id, reply } => {
            let now = st.platform.clock.now_millis();
            let (resolved, op) = crate::attention_inbox::ack(st, &id, now);
            send_store_batch(st, effects, op.into_iter().collect()).await;
            let _ = reply.send(Ok(braid_proto::v2::InboxAckResult { resolved }));
        }
        RegistryMsg::InboxSnooze { id, preset, reply } => {
            let now = st.platform.clock.now_millis();
            let (bound, op) = crate::attention_inbox::snooze_item(st, &id, preset, now);
            send_store_batch(st, effects, op.into_iter().collect()).await;
            match bound {
                Some(snoozed_until_ms) => {
                    let _ = reply.send(Ok(braid_proto::v2::InboxSnoozeResult { snoozed_until_ms }));
                }
                None => {
                    let _ = reply.send(Err(format!(
                        "E3004: no live attention item matches id '{id}'"
                    )));
                }
            }
        }
        RegistryMsg::ApplyFocusMode {
            mode,
            active,
            reply,
        } => {
            // M117 A1: the overlay switch is pure in-memory state on the
            // actor — one message, no persistence (a restart clears it and
            // the next Focus activation re-applies), no I/O off the actor.
            match crate::focus_mode::apply(st, &mode, active) {
                Ok(result) => {
                    let _ = reply.send(Ok(result));
                }
                Err(err) => {
                    let _ = reply.send(Err(format!("{err:#}")));
                }
            }
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Dispatches one message to its group handler (pure state machines +
/// effect emission; no blocking work, INV-01).
async fn process_msg(st: &mut DaemonState, msg: RegistryMsg, effects: &mpsc::Sender<Effect>) {
    match msg {
        RegistryMsg::NotifyFocused { .. }
        | RegistryMsg::SyncTabs { .. }
        | RegistryMsg::CaptureReport { .. }
        | RegistryMsg::DeliverContextReport { .. } => {
            process_session_msg(st, msg, effects).await;
        }
        RegistryMsg::FocusTab { .. }
        | RegistryMsg::FocusTarget { .. }
        | RegistryMsg::CycleProject { .. }
        | RegistryMsg::JumpNextAlert { .. } => process_focus_msg(st, msg, effects).await,
        RegistryMsg::ToggleMute { .. }
        | RegistryMsg::Snooze { .. }
        | RegistryMsg::UpdateConfig { .. }
        | RegistryMsg::SoundPreview { .. }
        | RegistryMsg::QuitDaemon { .. }
        | RegistryMsg::SetReposRoot { .. }
        | RegistryMsg::RepoPin { .. }
        | RegistryMsg::RepoUnpin { .. }
        | RegistryMsg::RootOptionsSet { .. }
        | RegistryMsg::ConfigDocument { .. }
        | RegistryMsg::PlatformCatalogue { .. }
        | RegistryMsg::PermissionsProbe { .. }
        | RegistryMsg::NotifyPolicies { .. }
        | RegistryMsg::ConfigView { .. }
        | RegistryMsg::CaptureSummary { .. }
        | RegistryMsg::CaptureEventRing { .. }
        | RegistryMsg::DeliverContextSummary { .. }
        | RegistryMsg::DeliverEventRing { .. }
        | RegistryMsg::InboxList { .. }
        | RegistryMsg::InboxAck { .. }
        | RegistryMsg::InboxSnooze { .. }
        | RegistryMsg::ApplyFocusMode { .. } => process_config_msg(st, msg, effects).await,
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
        | RegistryMsg::AspRemoteReport { .. }
        | RegistryMsg::ApplyRemoteHosts { .. }
        | RegistryMsg::ApplyMatchEmbeddingPolicy { .. }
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
        | RegistryMsg::SessionTimeline { .. }
        | RegistryMsg::SessionArchive { .. }
        | RegistryMsg::SessionsSnapshot { .. } => {
            crate::actors::registry_sessions::process_session_msg(st, msg, effects).await;
        }
        RegistryMsg::CorrectionSet { .. }
        | RegistryMsg::CorrectionRemove { .. }
        | RegistryMsg::LearningList { .. }
        | RegistryMsg::LearningAliasRemove { .. }
        | RegistryMsg::LearningReset { .. }
        | RegistryMsg::LearningExport { .. }
        | RegistryMsg::LearningImport { .. } => {
            crate::actors::registry_learning::process_learning_msg(st, msg, effects).await;
        }
        // M182 (`docs/milestones/M182.md`): the `ci_loop.*` surface —
        // status, bind, confirm (the §7 `deliver_context` push), stop,
        // resume — routed in one place like the other groups.
        RegistryMsg::CiLoopStatus { .. }
        | RegistryMsg::CiLoopBind { .. }
        | RegistryMsg::CiLoopConfirm { .. }
        | RegistryMsg::CiLoopStop { .. }
        | RegistryMsg::CiLoopResume { .. } => {
            crate::actors::registry_ci_loop::process_ci_loop_msg(st, msg, effects).await;
        }
        // M184 (`docs/milestones/M184.md`): the prompt-hook report folds
        // through the command tracker (A2) on its own arm.
        RegistryMsg::ShellReport { .. } => {
            crate::actors::registry_shell::process_shell_msg(st, msg, effects);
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
