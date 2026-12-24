//! The v1 compatibility shim (`docs/protocol/v2.md` §8, M7 T3): legacy
//! `type`-tagged messages are detected per connection, served by their v2
//! catalogue counterpart where one exists, and unknown types become explicit
//! coded errors instead of silent acks (REQ-010 shim clause).

use crate::protocol_v2::{V2Conn, event_envelope};
use braid_proto::IpcMessage;
use braid_proto::v2::{Envelope, EnvelopeKind};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::warn;

/// The legacy v1 `type` values the shim serves (REQ-040, §8).
const KNOWN_V1_TYPES: &[&str] = &[
    "sync_tabs",
    "get_dashboard",
    "subscribe_host",
    "notify_tab_focused",
    "focus_target",
    "open_editor",
    "open_terminal",
    "jump_next_alert",
    "toggle_repo_mute",
    "cycle_project",
    "update_config",
    "set_repos_root",
    // M91 T4 ("Quit completely"): the graceful-drain request the app's
    // BraidLaunch service and `braid daemon quit` send after unregistering
    // the login item.
    "quit_daemon",
    "browser_command",
    "ack",
];

/// Whether `tag` is a catalogued legacy v1 type (REQ-040). Unknown types are
/// answered with an explicit `E3002` instead of a silent ack (REQ-010).
#[must_use]
pub fn is_known_v1_type(tag: &str) -> bool {
    KNOWN_V1_TYPES.contains(&tag)
}

/// Whether the first line selects the v1 shim (§8: the first line decides).
#[must_use]
pub fn looks_like_v1(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| v.get("type").cloned())
        .is_some()
}

/// Legacy `IpcMessage` variants with a direct v2 catalogue counterpart are
/// served by that v2 method internally (§8 mapping); the rest fall back to
/// the legacy dispatch. Returns the v2 `(method, params)` pair.
#[must_use]
pub fn map_v1_to_v2(msg: &IpcMessage) -> Option<(String, Value)> {
    match msg {
        IpcMessage::SyncTabs {
            browser,
            profile_id,
            tabs,
        } => Some((
            "tab.sync".to_string(),
            json!({"browser": browser, "profile_id": profile_id, "tabs": tabs}),
        )),
        IpcMessage::GetDashboard => Some(("dashboard.get".to_string(), json!({}))),
        IpcMessage::NotifyTabFocused {
            browser,
            profile_id,
            window_id,
            tab_id,
        } => Some((
            "tab.notify_focused".to_string(),
            json!({"browser": browser, "profile_id": profile_id, "window_id": window_id, "tab_id": tab_id}),
        )),
        IpcMessage::FocusTarget {
            browser,
            profile_id,
            window_id,
            tab_id,
        } => Some((
            "tab.focus".to_string(),
            json!({"browser": browser, "profile_id": profile_id, "window_id": window_id, "tab_id": tab_id}),
        )),
        IpcMessage::OpenEditor { repo_path } => Some((
            "repo.open".to_string(),
            json!({"repo_path": repo_path, "target": "editor"}),
        )),
        IpcMessage::OpenTerminal { repo_path } => Some((
            "repo.open".to_string(),
            json!({"repo_path": repo_path, "target": "terminal"}),
        )),
        IpcMessage::ToggleRepoMute {
            repo_name,
            duration_ms,
        } => Some((
            "repo.mute".to_string(),
            json!({"repo_name": repo_name, "duration_ms": duration_ms}),
        )),
        // M91: the `paused` flag rides only the v1 handler (the v2
        // `config.set` schema stays frozen per M6/M23). A payload that
        // names the flag therefore keeps the legacy route — mapping it to
        // `config.set` would silently drop the flip.
        IpcMessage::UpdateConfig {
            paused: Some(_), ..
        } => None,
        IpcMessage::UpdateConfig {
            auto_download_zip,
            favorite_editor,
            notify_when_focused,
            spotlight_indexing,
            ..
        } => Some((
            "config.set".to_string(),
            json!({
                "auto_download_zip": auto_download_zip,
                "favorite_editor": favorite_editor,
                "notify_when_focused": notify_when_focused,
                "spotlight_indexing": spotlight_indexing,
            }),
        )),
        IpcMessage::SetReposRoot { root_dir } => {
            Some(("repo.set_root".to_string(), json!({"root_dir": root_dir})))
        }
        // jump_next_alert / cycle_project / browser_command / subscribe_host /
        // ack have no v2 catalogue method: they keep the legacy handlers.
        _ => None,
    }
}

/// Converts a v2 reply envelope back into the legacy reply shape the v0.2.0
/// client expects (§8: legacy `ack` / `dashboard_response` replies).
#[must_use]
pub fn map_v2_reply_to_v1(method: &str, reply: &Envelope) -> Option<IpcMessage> {
    if reply.kind == EnvelopeKind::Error
        && let Some(err) = &reply.error
    {
        return Some(IpcMessage::Error {
            code: err.code,
            message: err.message.clone(),
        });
    }
    match method {
        "dashboard.get" => {
            let projects = reply
                .result
                .as_ref()
                .and_then(|r| r.get("projects").cloned())
                .and_then(|p| serde_json::from_value(p).ok())?;
            Some(IpcMessage::DashboardResponse { projects })
        }
        // Every other mapped method replies `ack` in v1.
        _ => Some(IpcMessage::Ack),
    }
}

/// Converts one legacy broadcast payload into a v2 event envelope for this
/// connection (§7): `browser_command` becomes `tab.focus`; `sync_config`
/// becomes `config.changed`; the M111 `notify_deliver` push becomes
/// `notify.deliver` — but only for connections that subscribed via
/// `notify.subscribe` (the authenticated app channel; REQ-036). Returns
/// `None` when the payload targets another browser, carries no v2
/// counterpart, or names a channel this connection never subscribed to
/// (REQ-035, H-019). `identity_guard` is the connection's declared browser,
/// updated by `tab.sync`; `notify_delivery` is its app-channel flag.
pub(crate) async fn push_payload_to_event(
    payload: &str,
    identity_guard: &Arc<Mutex<Option<super::PushIdentity>>>,
    notify_delivery: &std::sync::atomic::AtomicBool,
    conn: &V2Conn,
) -> Option<Envelope> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let kind = value.get("type").and_then(Value::as_str)?;
    match kind {
        // M111 T1 (`docs/milestones/M111.md`): the routing notifier's push
        // reaches only `notify.subscribe`d connections; everyone else sees
        // nothing at all (the helper fallback covers the un-subscribed
        // delivery path on the notifier side).
        "notify_deliver" => {
            if !notify_delivery.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            Some(event_envelope(
                conn,
                "notify.deliver",
                value.get("payload").cloned().unwrap_or(Value::Null),
            ))
        }
        // M115 T1 (`docs/milestones/M115.md`): the lifecycle manager's
        // withdrawal push rides the same authenticated channel — same
        // subscription gate as the delivery (browser hosts see nothing).
        "notify_withdraw" => {
            if !notify_delivery.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            Some(event_envelope(
                conn,
                "notify.withdraw",
                json!({
                    "identifiers": value.get("identifiers").cloned().unwrap_or(Value::Null),
                    "reason": value.get("reason").cloned().unwrap_or(Value::Null),
                }),
            ))
        }
        // M116 T1 (`docs/milestones/M116.md`): the attention inbox's
        // badge-count push rides the same authenticated channel — same
        // subscription gate (browser hosts see nothing; the list read is
        // the snapshot, the push the delta signal).
        "inbox_changed" => {
            if !notify_delivery.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            Some(event_envelope(
                conn,
                "inbox.changed",
                json!({
                    "counts": value.get("counts").cloned().unwrap_or(Value::Null),
                }),
            ))
        }
        "browser_command" => {
            // §7 + M46 A1: deliver only to the subscriber whose declared
            // (browser, profile) identity matches; `all` keeps the legacy
            // see-everything shape (pinned by the H-019 tests).
            let target = value.get("browser").and_then(Value::as_str)?;
            let payload_profile = value
                .get("profile_id")
                .and_then(Value::as_str)
                .unwrap_or(braid_proto::DEFAULT_PROFILE_ID);
            let declared = identity_guard.lock().await;
            let matches = declared.as_ref().is_some_and(|identity| {
                identity.browser == "all"
                    || (identity.profile_id == payload_profile
                        && target.eq_ignore_ascii_case(&identity.browser))
            });
            if !matches {
                return None;
            }
            Some(event_envelope(
                conn,
                "tab.focus",
                json!({
                    "browser": target,
                    "profile_id": payload_profile,
                    "commands": value.get("commands").cloned().unwrap_or_default()
                }),
            ))
        }
        "sync_config" => Some(event_envelope(
            conn,
            "config.changed",
            json!({
                "keys": ["auto_download_zip"],
                "auto_download_zip": value.get("auto_download_zip").cloned().unwrap_or_default()
            }),
        )),
        _ => None,
    }
}

/// Logs dropped broadcast payloads without failing the pump (REQ-034) and
/// counts them in the M17 `events.dropped` metric (T1).
pub(crate) fn warn_push_lag(skipped: u64) {
    crate::metrics::increment(crate::metrics::DROPPED_EVENTS, &[], skipped);
    warn!("v2 event pump lagged, {skipped} broadcast payloads skipped; continuing");
}
