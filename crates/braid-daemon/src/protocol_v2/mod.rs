//! Protocol v2 server core (`docs/milestones/M7.md` T1/T3): the envelope
//! router keyed by method with typed handlers, the error-to-envelope mapper,
//! the `session.open` handshake, the codec-level decoder and the v1
//! compatibility shim ([`shim`]).
//!
//! Contracts come from the M5 spec (`docs/protocol/v2.md`): the REQ-xxx ids
//! cited in doc comments are its §10 conformance checklist — the M7 test
//! oracle. Everything here is transport-agnostic: `server::serve_v2` owns the
//! per-connection framing (newline-delimited JSON, REQ-041 frame limit).

mod decode;
// M96 slice 3: the `V2Error` plumbing moved verbatim to `error.rs` (the M1
// A3 source-file budget) — the paths are unchanged via the re-export.
mod error;
#[path = "learning.rs"]
mod learning;
mod methods;
// M97 (`docs/milestones/M97.md`): the permissions family's routing and
// handler — the center's one read, an own-file family router like the M96
// `settings_router.rs` split so the M1 A3 source budget holds.
mod permissions_router;
// M98 (`docs/milestones/M98.md`): the shortcuts family's routing and
// handlers — the pane's describe read and its per-binding set write, an
// own-file family router like the M96 `settings_router.rs` split so the
// M1 A3 source budget holds.
mod settings_router;
mod shim;
mod shortcuts_router;
mod subscription_routing;

pub(crate) use error::V2Error;

pub use decode::{DecodedRequest, decode_request};
pub use shim::{is_known_v1_type, looks_like_v1, map_v1_to_v2, map_v2_reply_to_v1};
pub(crate) use shim::{push_payload_to_event, warn_push_lag};

use crate::actors::daemon::RegistryHandle;
use crate::codec::MAX_LINE_BYTES;
use crate::dispatch::dispatch_ipc_message;
use crate::snapshot::dashboard_offlock;
use anyhow::Result;
use braid_proto::v2::{
    ClientRole, DashboardPayload, Envelope, EnvelopeKind, NotificationsFocusParams,
    ReceiptsSeenParams, RepoMuteParams, RepoOpenParams, RepoOpenTarget, RepoSetRootParams,
    SessionCapabilities, SnoozeParams, SoundPreviewParams, TabFocusParams, TabSyncParams,
    TerminalFocusParams, ZipFetchParams,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use subscription_routing::route_subscription_method;
use tokio::sync::Mutex;
use tracing::debug;

/// Heartbeat interval for v2 sessions (REQ-015); tests shrink it through
/// [`SessionConfig`].
pub const HEARTBEAT_MS: u64 = 15_000;

pub mod codes;

// M96 slice 3: the `V2Error` plumbing moved verbatim to `error.rs` (the
// M1 A3 source-file budget) — the paths are unchanged via the re-export.

/// Per-connection session configuration (test seam: shrink the heartbeat;
/// M96: pin the user config file the `config.describe` read names, instead
/// of the environment-resolved default the watcher uses).
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub heartbeat_ms: u64,
    /// The user config file the settings reads describe; `None` falls back
    /// to the same environment-resolved path the config watcher watches.
    pub user_config_path: Option<std::path::PathBuf>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            heartbeat_ms: HEARTBEAT_MS,
            user_config_path: None,
        }
    }
}

/// M46 T2: the push identity a connection declares via `tab.sync` (§7, A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PushIdentity {
    pub browser: String,
    pub profile_id: String,
}

/// Per-connection v2 session state: handshake (REQ-014), role (REQ-012),
/// the push identity declared via `tab.sync` (§7/M46) and subscriptions.
pub(crate) struct V2Session {
    pub open: bool,
    pub role: Option<ClientRole>,
    /// Push identity declared by the latest `tab.sync` (§7 REQ-035, M46 A1).
    pub identity: Arc<Mutex<Option<PushIdentity>>>,
    /// M111 T1: whether this connection subscribed to `notify.deliver`
    /// pushes (the authenticated app channel). Shared with the push pump;
    /// flipped by `notify.subscribe`, dropped on connection close (REQ-036).
    pub notify_delivery: Arc<AtomicBool>,
    /// Live dashboard subscriptions (M8): id → task handle, dropped/aborted
    /// on unsubscribe and on connection close (REQ-036).
    pub subs: Arc<Mutex<std::collections::HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// Subscription id counter (unique per connection, REQ-002 style).
    pub sub_counter: u64,
}

impl Default for V2Session {
    fn default() -> Self {
        Self {
            open: false,
            role: None,
            identity: Arc::new(Mutex::new(None)),
            notify_delivery: Arc::new(AtomicBool::new(false)),
            subs: Arc::new(Mutex::new(std::collections::HashMap::new())),
            sub_counter: 0,
        }
    }
}

/// Everything a request handler needs besides the parsed params. M10: the
/// registry handle replaces the shared state lock — handlers talk to the
/// registry actor and never hold a state lock.
pub(crate) struct V2Conn {
    pub registry: RegistryHandle,
    /// Outbound event channel to the connection writer (M8 subscriptions
    /// push `dashboard.updated` events through it; drop-oldest via `try_send`).
    pub out_tx: tokio::sync::mpsc::Sender<Envelope>,
    /// Unique event-id counter per connection (REQ-002: event ids are unique).
    pub event_counter: Arc<AtomicU64>,
    /// Consecutive unanswered session heartbeats (REQ-015); `session.ping`
    /// resets it. Subscription tasks observe it to drop stale subscriptions.
    pub heartbeat_misses: Arc<AtomicUsize>,
    /// Server clock for event timestamps (REQ-009) and `session.ping`.
    pub clock: Arc<dyn braid_platform::Clock>,
    pub session: SessionConfig,
    /// The peer uid the M9 admission audit verified on this connection (M54
    /// T3: the ASP rate budgets are keyed by it; `None` for the v1 shim's
    /// synthetic sessions, which never reach ASP methods).
    pub peer_uid: Option<u32>,
    /// The admitted peer's executable path (M9 T2 audit), used to bind a
    /// v2 client's declared role to its process identity when it is a known
    /// binary (`braid-host` → extension, `ContextBraid` → app, `braid` →
    /// cli, Raycast → raycast). `None` when the platform cannot report it.
    pub peer_executable: Option<String>,
}

/// What the router wants the connection loop to do next.
pub(crate) enum RouteOutcome {
    /// Send the envelope and keep reading.
    Reply(Envelope),
    /// Send the envelope and close the connection gracefully
    /// (`session.close` flushes pending events first, §5).
    Close(Envelope),
}

/// Builds a successful response envelope echoing `v` and `id`
/// (REQ-001/REQ-002/REQ-006).
#[must_use]
pub fn response_envelope(v: u16, id: &str, result: Value) -> Envelope {
    Envelope {
        v,
        id: id.to_string(),
        kind: EnvelopeKind::Response,
        method: None,
        event: None,
        params: None,
        result: Some(result),
        error: None,
        data: None,
        ts: None,
    }
}

/// Builds a failed response envelope: `error{code,message}` plus the M29
/// registry title/remedy/doc for the code (REQ-007), correlation preserved
/// (REQ-002).
#[must_use]
pub fn error_envelope(v: u16, id: &str, code: u16, message: &str) -> Envelope {
    Envelope {
        v,
        id: id.to_string(),
        kind: EnvelopeKind::Error,
        method: None,
        event: None,
        params: None,
        result: None,
        error: Some(braid_proto::error_codes::protocol_error_from_code(
            code, message,
        )),
        data: None,
        ts: None,
    }
}

/// Builds a server-initiated event envelope with a unique id and epoch-ms `ts`
/// (REQ-002/REQ-009). Event payloads ride the dedicated `data` field
/// (`docs/protocol/v2.md` §6/§7 examples); responses use `result` (REQ-006).
#[must_use]
pub(crate) fn event_envelope(conn: &V2Conn, event: &str, data: Value) -> Envelope {
    let id = format!("e{}", conn.event_counter.fetch_add(1, Ordering::Relaxed));
    Envelope {
        v: 2,
        id,
        kind: EnvelopeKind::Event,
        method: None,
        event: Some(event.to_string()),
        params: None,
        result: None,
        error: None,
        ts: Some(conn.clock.now_millis()),
        data: Some(data),
    }
}

/// Deserializes typed params, rejecting violations before any side effect
/// (REQ-022) with `E3004`.
pub(crate) fn params<T: DeserializeOwned>(raw: &Value) -> Result<T, V2Error> {
    serde_json::from_value(raw.clone())
        .map_err(|e| V2Error::new(codes::PARAMS_INVALID, format!("params: {e}")))
}

/// Serializes a typed result into a successful response envelope.
pub(crate) fn result_envelope<T: serde::Serialize>(
    v: u16,
    id: &str,
    result: &T,
) -> Result<RouteOutcome, V2Error> {
    let value = serde_json::to_value(result)
        .map_err(|e| V2Error::new(codes::HANDLER_FAILED, e.to_string()))?;
    Ok(RouteOutcome::Reply(response_envelope(v, id, value)))
}

/// The negotiated capabilities (REQ-013 + M7 T3 daemon version/server time).
/// M23 T1 (`docs/milestones/M23.md`): `compatibility` carries the computed
/// verdict when the client declared a component identity; `None` keeps the
/// pre-M23 wire shape for identity-free clients.
#[must_use]
pub fn capabilities(
    config: &SessionConfig,
    clock: &dyn braid_platform::Clock,
    compatibility: Option<braid_proto::v2::CompatibilityVerdict>,
) -> SessionCapabilities {
    SessionCapabilities {
        protocol: "v2".to_string(),
        heartbeat_ms: config.heartbeat_ms,
        max_frame: u32::try_from(MAX_LINE_BYTES).unwrap_or(u32::MAX),
        events: vec![
            "dashboard.updated".to_string(),
            "tab.focus".to_string(),
            "config.changed".to_string(),
            // M111 T1: the app channel's delivery push (subscribed via
            // `notify.subscribe`).
            "notify.deliver".to_string(),
            // M115 T1 (`docs/milestones/M115.md`): the lifecycle manager's
            // withdrawal push (same subscription, same authenticated
            // channel).
            "notify.withdraw".to_string(),
            // M116 T1 (`docs/milestones/M116.md`): the attention inbox's
            // badge-count push (same subscription, same authenticated
            // channel).
            "inbox.changed".to_string(),
            "session.heartbeat".to_string(),
        ],
        features: {
            let mut features = vec![
                "focus.routing".to_string(),
                "zip.drop".to_string(),
                "dashboard.subscription".to_string(),
                // M111 T1: the authenticated app delivery channel is served
                // (`notify.subscribe` → `notify.deliver`; the helper stays
                // the no-app fallback).
                "notify.delivery".to_string(),
                // M54 T2: the Agent Status Protocol is served; the versioned
                // flag matches docs/asp.md §9.
                "asp.v1".to_string(),
            ];
            // M18 T2 (INV-15): crash-loop safe mode is visible in the
            // negotiated capabilities.
            if crate::crash::safe_mode_summary() {
                features.push("safe_mode".to_string());
            }
            features
        },
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
        server_time_ms: clock.now_millis(),
        compatibility,
    }
}

/// Routes one decoded v2 request to its typed handler.
///
/// Handler failures become coded error envelopes; the connection loop keeps
/// serving (M0 H-020, REQ-011).
pub(crate) async fn route_request(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    session: &mut V2Session,
    conn: &mut V2Conn,
) -> RouteOutcome {
    // REQ-014 (§9 `2002`): the handshake must be the first v2 request.
    if !session.open && method != "session.open" {
        return RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::HANDSHAKE_MISSING,
            "handshake missing: session.open must be the first v2 request",
        ));
    }
    // M18 T2 (minimal IPC): in crash-loop safe mode only protocol-level,
    // status-read and diagnostic methods are served; sensing, actions,
    // subscriptions and config writes are refused with `E4004`.
    if crate::crash::safe_mode_gate_blocks(method) {
        return RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::SAFE_MODE,
            &format!(
                "the daemon is in safe mode after repeated crashes — only diagnostics and status reads are served; run `braid doctor` (E{})",
                codes::SAFE_MODE
            ),
        ));
    }
    // M9 T3: capability scopes per role — the matrix gates every catalogue
    // method for every role (REQ-012 generalized; protocol-level `session.*`
    // and unknown methods are scope-free so `E3002` keeps its meaning).
    if !crate::scopes::role_allows(session.role, method) {
        let role = session.role.map_or_else(
            || "unknown".to_string(),
            |r| format!("{r:?}").to_lowercase(),
        );
        return RouteOutcome::Reply(error_envelope(
            v,
            id,
            codes::ROLE_FORBIDDEN,
            &format!("method '{method}' is not allowed for the {role} role (E2003)"),
        ));
    }
    // M17 T1: per-method IPC latency. Only catalogue methods are timed, so a
    // client-invented method string can never become a metric label (M17 A3).
    let timed = crate::scopes::is_catalogue_method(method);
    let started = std::time::Instant::now();
    let outcome = match route_method(v, id, method, raw_params, session, conn).await {
        Ok(outcome) => outcome,
        Err(err) => RouteOutcome::Reply(error_envelope(v, id, err.code, &err.message)),
    };
    if timed {
        let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
        crate::metrics::record_duration_ms(
            crate::metrics::IPC_LATENCY_MS,
            &[("method", method)],
            elapsed_ms,
        );
    }
    outcome
}

async fn route_method(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    session: &mut V2Session,
    conn: &mut V2Conn,
) -> Result<RouteOutcome, V2Error> {
    match method {
        // §4/§5: the handshake returns the negotiated capabilities.
        "session.open" => route_session_open(v, id, raw_params, session, conn).await,
        "session.ping" => route_session_ping(v, id, conn).await,
        "session.close" => {
            // §5: graceful close — the reply is flushed with the pending
            // events before the socket drops (server loop drains the writer).
            Ok(RouteOutcome::Close(response_envelope(v, id, Value::Null)))
        }
        // M8 T1: snapshot + delta streaming (REQ-037), idempotent unsubscribe
        // (REQ-030/REQ-038).
        "dashboard.subscribe" | "dashboard.unsubscribe" => {
            route_subscription_method(v, id, method, raw_params, session, conn).await
        }
        // M111 T1 (`docs/milestones/M111.md`): the authenticated app channel.
        // The app role subscribes and the M110 delivery tail routes through
        // it; the platform helper stays the fallback for the no-app case.
        // Scoped by `scopes::Capability::Deliver` (the M9 matrix), idempotent
        // (a re-subscribe never double-counts) and dropped with the
        // connection (REQ-036).
        "notify.subscribe" => {
            params::<braid_proto::v2::NotifySubscribeParams>(raw_params)?;
            let first = !session.notify_delivery.swap(true, Ordering::AcqRel);
            if first {
                conn.registry
                    .notify_app_clients
                    .fetch_add(1, Ordering::AcqRel);
            }
            debug!(first, "notify.subscribe: app delivery channel subscribed");
            result_envelope(
                v,
                id,
                &braid_proto::v2::NotifySubscribeResult {
                    subscribed: true,
                    event: "notify.deliver".to_string(),
                    // M115 T1 (`docs/milestones/M115.md`): the withdrawal
                    // event name rides the same subscription — the client
                    // opens its removal stream when it sees the field.
                    withdraw_event: "notify.withdraw".to_string(),
                    // M116 T1 (`docs/milestones/M116.md`): the attention
                    // inbox's change event rides the same subscription —
                    // the client opens its badge/list stream when it sees
                    // the field.
                    inbox_event: "inbox.changed".to_string(),
                },
            )
        }
        "dashboard.get" => {
            // M11 T3: serve the published snapshot (O(1) Arc load, bounded
            // catch-up wait) instead of recomposing per request.
            let snapshot = crate::snapshot::dashboard_snapshot(&conn.registry)
                .await
                .map_err(V2Error::from)?;
            // M72 A3: the uniform session summaries ride the snapshot.
            let sessions = conn.registry.sessions_snapshot().await.unwrap_or_default();
            let payload = DashboardPayload {
                projects: snapshot.as_ref().clone(),
                sessions,
            };
            result_envelope(v, id, &payload)
        }
        "tab.sync" => {
            let p: TabSyncParams = params(raw_params)?;
            let result = methods::handle_tab_sync(&conn.registry, &p).await?;
            *session.identity.lock().await = Some(PushIdentity {
                browser: p.browser.clone(),
                profile_id: p.profile_id.clone(),
            });
            result_envelope(v, id, &result)
        }
        "tab.focus" | "tab.notify_focused" => {
            let p: TabFocusParams = params(raw_params)?;
            // Both focus methods share the M0 handler shape; the routing
            // difference lives in the push pump (§7), not the state update.
            let legacy = if method == "tab.focus" {
                braid_proto::IpcMessage::FocusTarget {
                    browser: p.browser,
                    profile_id: p.profile_id,
                    window_id: p.window_id,
                    tab_id: p.tab_id,
                }
            } else {
                braid_proto::IpcMessage::NotifyTabFocused {
                    browser: p.browser,
                    profile_id: p.profile_id,
                    window_id: p.window_id,
                    tab_id: p.tab_id,
                }
            };
            let dispatched = dispatch_ipc_message(legacy, &conn.registry).await;
            // M165 T1: the "successful focus" SLO counts every outcome of
            // the real focus seam (the platform's answer, not the wire's).
            if method == "tab.focus" {
                let outcome = if dispatched.is_ok() {
                    crate::slo::OUTCOME_SUCCEEDED
                } else {
                    crate::slo::OUTCOME_FAILED
                };
                crate::metrics::increment(crate::slo::FOCUS_OUTCOME, &[("outcome", outcome)], 1);
            }
            dispatched.map_err(V2Error::from)?;
            Ok(RouteOutcome::Reply(response_envelope(v, id, Value::Null)))
        }
        "repo.open" => {
            let p: RepoOpenParams = params(raw_params)?;
            crate::dispatch::open_validated_target(
                &conn.registry,
                &p.repo_path,
                p.target == RepoOpenTarget::Editor,
            )
            .await
            .map_err(V2Error::from)?;
            Ok(RouteOutcome::Reply(response_envelope(v, id, Value::Null)))
        }
        "repo.mute" => {
            let p: RepoMuteParams = params(raw_params)?;
            let result = methods::handle_repo_mute(&conn.registry, &p).await?;
            result_envelope(v, id, &result)
        }
        // M113 T2 (`docs/milestones/M113.md`): the snooze arm behind the
        // notification snooze buttons — preset-validated on the wire
        // (an unknown preset is the E3004 params rejection).
        "repo.snooze" => {
            let p: SnoozeParams = params(raw_params)?;
            let result = methods::handle_repo_snooze(&conn.registry, &p).await?;
            result_envelope(v, id, &result)
        }
        // M116 T2 (`docs/milestones/M116.md`): the attention inbox family —
        // the honest list read and the ack/snooze triage actions, routed in
        // one place like the other catalogue groups.
        "inbox.list" | "inbox.ack" | "inbox.snooze" => {
            methods::route_inbox(v, id, method, raw_params, &conn.registry).await
        }
        // M114 T2 (`docs/milestones/M114.md`): the settings window's sound
        // preview — the kind is validated on the wire (an unknown name is
        // the E3004 params rejection) and the daemon resolves + delivers
        // the configured sound through the production notifier.
        "sound.preview" => {
            let p: SoundPreviewParams = params(raw_params)?;
            let result = methods::handle_sound_preview(&conn.registry, &p).await?;
            result_envelope(v, id, &result)
        }
        // M117 A1 (`docs/milestones/M117.md`): the Focus Filter intent's
        // apply/revert — the macOS `SetFocusFilterIntent` performs this
        // when its Focus engages (`active: true`) and on its `deactivate`
        // (`active: false`). Act scope (scopes.rs): the switch changes
        // what the delivery tail will do; the mapped preset lands as a
        // live overlay one actor message ahead of the next decision.
        "notifications.focus" => {
            let p: NotificationsFocusParams = params(raw_params)?;
            let result = conn
                .registry
                .apply_focus_mode(p.mode, p.active)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // M77 T3 (`docs/milestones/M77.md`): the since-last-visit marker.
        "receipts.seen" => {
            let p: ReceiptsSeenParams = params(raw_params)?;
            let result = methods::handle_receipts_seen(&conn.registry, &p).await?;
            result_envelope(v, id, &result)
        }
        "repo.add" | "repo.remove" | "repo.list" => {
            // M66 T3 (`docs/milestones/M66.md`): the repository catalogue
            // methods, routed in one place (see `methods`).
            methods::route_repo_catalogue(v, id, method, raw_params, &conn.registry).await
        }
        // M71 T2/T4 (`docs/milestones/M71.md`): the project methods —
        // create/edit/list/remove, the member-wide mute cascade (A1) and
        // the group suggester, routed in one place like the catalogue.
        "project.set" | "project.remove" | "project.list" | "project.mute" | "project.suggest" => {
            methods::route_project(v, id, method, raw_params, &conn.registry).await
        }
        // M68 T1/T4 (`docs/milestones/M68.md`): worktrees as first-class
        // workspaces — list/create/prune/remove/open, routed in one place
        // like the repository catalogue.
        "worktree.list" | "worktree.create" | "worktree.remove" | "worktree.prune"
        | "worktree.open" => {
            methods::route_worktree(v, id, method, raw_params, &conn.registry).await
        }
        // M70 T1/T2/T3 (`docs/milestones/M70.md`): the corrections +
        // local-learning surface, routed in one place like the catalogue.
        "learning.correct"
        | "learning.unpin"
        | "learning.list"
        | "learning.alias_remove"
        | "learning.reset"
        | "learning.export"
        | "learning.import" => {
            learning::route_learning(v, id, method, raw_params, &conn.registry).await
        }
        "repo.set_root" => {
            let p: RepoSetRootParams = params(raw_params)?;
            conn.registry
                .set_repos_root(p.root_dir)
                .await
                .map_err(V2Error::from)?;
            Ok(RouteOutcome::Reply(response_envelope(v, id, Value::Null)))
        }
        // M96 (`docs/milestones/M96.md`): the settings family — the config
        // group (get/set + the T1 layered describe), the slice-2 write seam
        // and catalogue reads (`config.root_options.set`,
        // `platforms.catalogue`, `notifications.policies`) and the slice-3
        // document seam (`config.export`/`import`/`reset`) — routed in one
        // place (`settings_router`) for the M1 A3 source-file budget.
        "config.get"
        | "config.set"
        | "config.describe"
        | "config.root_options.set"
        | "platforms.catalogue"
        | "notifications.policies"
        | "config.export"
        | "config.import"
        | "config.reset" => {
            settings_router::route_settings(
                v,
                id,
                method,
                raw_params,
                &conn.registry,
                conn.session.user_config_path.as_ref(),
            )
            .await
        }
        // M48 T3 (`docs/milestones/M48.md`): the daemon-assisted artifact
        // fetch — the extension peer re-validated here (consent + registry
        // allow-list) before the M133 DownloadManager pipeline runs.
        "artifact.zip_fetch" => {
            let p: ZipFetchParams = params(raw_params)?;
            let result = methods::handle_zip_fetch(&conn.registry, &p).await?;
            result_envelope(v, id, &result)
        }
        // M132 (`docs/milestones/M132.md`): the `artifact.*` catalogue —
        // the honest reads over the M131 store (`artifact.list`/`get`,
        // Read scope) and the user-action lifecycle move (`artifact.discard`,
        // Act scope). Routed in one place like the other catalogue groups.
        // M139: the inbox UI's preview/path reads and the file actions
        // (open/reveal/export, Act) join the same routed arm.
        "artifact.list" | "artifact.get" | "artifact.apply" | "artifact.discard"
        | "artifact.preview" | "artifact.path" | "artifact.open" | "artifact.reveal"
        | "artifact.export" => {
            crate::artifacts_wire::route_artifacts(v, id, method, raw_params).await
        }
        // M159 (`docs/milestones/M159.md`): the review queue — the triage
        // list and the time-boxed review payload (Read scope) plus the
        // batch decide verbs (Act scope). Routed in one place like the
        // other catalogue groups; the registry supplies the focus/CI
        // snapshot the ordering joins.
        "queue.list" | "queue.view" | "queue.decide" => {
            crate::review_queue_wire::route_review_queue(v, id, method, raw_params, &conn.registry)
                .await
        }
        // M152 (`docs/milestones/M152.md`): the session-notes family —
        // the honest reads over the store (`note.list`/`note.search`,
        // Read scope) and the user actions (`note.put`/`note.delete`/
        // `note.export`/`bookmark.put`/`bookmark.delete`, Act scope).
        // Routed in one place like the other catalogue groups.
        "note.list" | "note.put" | "note.delete" | "note.search" | "note.export"
        | "bookmark.put" | "bookmark.delete" => {
            crate::notes_wire::route_notes(v, id, method, raw_params).await
        }
        // M156 (`docs/milestones/M156.md`): the retention/cleanup family —
        // the storage view's usage read and the cleanup preview (Read
        // scope) and the apply/undo/export user actions (Act scope; the
        // apply carries A1's consent flag, re-checked fail-closed).
        "storage.usage"
        | "storage.cleanup.preview"
        | "storage.cleanup.apply"
        | "storage.undo"
        | "storage.export" => crate::storage_wire::route_storage(v, id, method, raw_params).await,
        // M57 T1/T2 (`docs/milestones/M57.md`): raise the tab/pane hosting a
        // detected session through the configured terminal's driver — the
        // daemon degrades honestly (A2) and answers with the focus report.
        // M209 T2: an SSH-forwarded session addresses by `remote_host` and
        // the daemon resolves the local `ssh <host>` tab from the sweep.
        "terminal.focus" => {
            let p: TerminalFocusParams = params(raw_params)?;
            let result = conn
                .registry
                .focus_terminal(p.tty, p.pid, p.remote_host)
                .await
                .map_err(V2Error::from)?;
            result_envelope(v, id, &result)
        }
        // M17 T2: the hidden debug endpoint — the local in-process registry
        // snapshot (never a network exporter); scope-gated by `scopes` to the
        // operator roles (`cli`/`app`).
        "metrics.get" => {
            let mut result = crate::metrics::global().snapshot();
            result.safe_mode = crate::crash::safe_mode_summary();
            result_envelope(v, id, &result)
        }
        // M83 T3 (`docs/milestones/M83.md`): the diff service — the cached
        // tree-pair diff with file-level pagination, read-scoped like the
        // other catalogue reads.
        "diff.get" => {
            let p: braid_proto::v2::DiffGetParams = params(raw_params)?;
            let result = methods::handle_diff_get(&p).await?;
            result_envelope(v, id, &result)
        }
        // M85 T3 (`docs/milestones/M85.md`): the health report — the
        // badge data source (findings + signals), read-scoped like the
        // other catalogue reads.
        "repo.health" => {
            let p: braid_proto::v2::RepoHealthParams = params(raw_params)?;
            let result = methods::handle_repo_health(&p).await?;
            result_envelope(v, id, &result)
        }
        // M54 T2 (`docs/milestones/M54.md`): the Agent Status Protocol
        // report — one method, one session upsert, peer-uid rate budgets
        // (`docs/asp.md` §5/§6).
        "asp.report" => route_asp_report(v, id, raw_params, conn).await,
        // M72 T4 (`docs/milestones/M72.md`): the session lifecycle methods,
        // routed in one place like the other catalogue groups. M95 T1 adds
        // the turn timeline read.
        "session.list" | "session.get" | "session.timeline" | "session.archive" => {
            methods::route_sessions(v, id, method, raw_params, &conn.registry).await
        }
        // M95 T2 (`docs/milestones/M95.md`): the detail view's
        // "copy context pack" action — the M145 builder over the protocol,
        // read-scoped (the pack is repository content).
        "pack.build" => {
            let p: braid_proto::v2::PackBuildParams = params(raw_params)?;
            let result = crate::pack_wire::handle_pack_build(&p).await?;
            result_envelope(v, id, &result)
        }
        // M182 (`docs/milestones/M182.md`): the CI-failure-to-agent-loop
        // methods — the explain read, the bind, the one confirmation and
        // the stop/resume switch — routed in one place like the other
        // catalogue groups.
        "ci_loop.status" | "ci_loop.bind" | "ci_loop.confirm" | "ci_loop.stop"
        | "ci_loop.resume" => {
            methods::route_ci_loop(v, id, method, raw_params, &conn.registry).await
        }
        // M184 (`docs/milestones/M184.md`): the prompt-hook report — the
        // tracker folds and the honest ack rides back.
        "shell.report" => {
            let p: braid_proto::v2::ShellReportParams = params(raw_params)?;
            let result = conn.registry.shell_report(p).await?;
            result_envelope(v, id, &result)
        }
        // M97 (`docs/milestones/M97.md`): the permissions center's read —
        // routed in one place like the other catalogue groups.
        "permissions.describe" => {
            permissions_router::route_permissions(v, id, method, raw_params, &conn.registry).await
        }
        // M98 (`docs/milestones/M98.md`): the shortcuts family — the
        // pane's honest read and the per-binding write seam, routed in
        // one place like the other catalogue groups (the session-pinned
        // user file rides along, the `route_settings` convention).
        "shortcuts.describe" | "shortcuts.set" => {
            shortcuts_router::route_shortcuts(
                v,
                id,
                method,
                raw_params,
                &conn.registry,
                conn.session.user_config_path.as_ref(),
            )
            .await
        }
        // Anything else is rejected instead of silently acked (REQ-010).
        other => Err(V2Error::new(
            codes::UNKNOWN_METHOD,
            format!("unknown method '{other}' (see docs/protocol/v2.md §5)"),
        )),
    }
}

// Mechanical M1 A3 split: the tail items live in `handshake.rs`; the
// public paths are unchanged via the re-export.
#[path = "handshake.rs"]
mod handshake;
use handshake::{route_asp_report, route_session_open, route_session_ping};
