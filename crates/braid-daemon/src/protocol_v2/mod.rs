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
mod methods;
mod shim;

pub use decode::{DecodedRequest, decode_request};
pub use shim::{is_known_v1_type, looks_like_v1, map_v1_to_v2, map_v2_reply_to_v1};
pub(crate) use shim::{push_payload_to_event, warn_push_lag};

use crate::actors::daemon::RegistryHandle;
use crate::codec::MAX_LINE_BYTES;
use crate::dispatch::dispatch_ipc_message;
use crate::snapshot::dashboard_offlock;
use anyhow::Result;
use braid_proto::v2::{
    ClientRole, ConfigGetResult, DashboardPayload, DashboardSubscribeParams,
    DashboardSubscribeResult, DashboardUnsubscribeParams, Envelope, EnvelopeKind, RepoOpenParams,
    RepoOpenTarget, RepoSetRootParams, SessionCapabilities, SessionOpenParams, SessionPingResult,
    TabFocusParams,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::sync::Mutex;

/// Heartbeat interval for v2 sessions (REQ-015); tests shrink it through
/// [`SessionConfig`].
pub const HEARTBEAT_MS: u64 = 15_000;

/// Error codes from the M5 registry (`docs/protocol/v2.md` §9). M29 T1:
/// the constants derive from the generated `braid_proto::error_codes`
/// taxonomy (`schema/error_codes.yaml` is the single source of truth);
/// codes are never reused, new codes append within their class (REQ-046).
pub mod codes {
    use braid_proto::error_codes::ErrorCode;

    /// Line exceeds the 1 MiB frame limit.
    pub const FRAME_LIMIT: u16 = ErrorCode::FrameLimitExceeded.code();
    /// Malformed JSON.
    pub const MALFORMED_JSON: u16 = ErrorCode::MalformedJson.code();
    /// Native-messaging frame limit exceeded.
    pub const NATIVE_FRAME_LIMIT: u16 = ErrorCode::NativeMessagingFrameLimitExceeded.code();
    /// Unknown envelope kind.
    pub const UNKNOWN_KIND: u16 = ErrorCode::UnknownEnvelopeKind.code();
    /// Peer credential mismatch (M9 T2: foreign or unverifiable uid).
    pub const PEER_CREDENTIAL: u16 = ErrorCode::PeerCredentialMismatch.code();
    /// Handshake missing (`session.open` not first).
    pub const HANDSHAKE_MISSING: u16 = ErrorCode::HandshakeMissing.code();
    /// Method not allowed for the session role.
    pub const ROLE_FORBIDDEN: u16 = ErrorCode::RoleForbidden.code();
    /// Protocol version unsupported.
    pub const VERSION_UNSUPPORTED: u16 = ErrorCode::VersionUnsupported.code();
    /// Invalid or undiscovered repo path.
    pub const REPO_PATH_INVALID: u16 = ErrorCode::InvalidRepoPath.code();
    /// Unknown method or empty required field.
    pub const UNKNOWN_METHOD: u16 = ErrorCode::UnknownMethod.code();
    /// Invalid config value.
    pub const CONFIG_INVALID: u16 = ErrorCode::InvalidConfigValue.code();
    /// Params schema violation.
    pub const PARAMS_INVALID: u16 = ErrorCode::ParamsInvalid.code();
    /// Envelope field type mismatch.
    pub const FIELD_MISMATCH: u16 = ErrorCode::FieldMismatch.code();
    /// Handler failed (generic, M0 behavior).
    pub const HANDLER_FAILED: u16 = ErrorCode::HandlerFailed.code();
    /// Dashboard build failed.
    pub const DASHBOARD_BUILD: u16 = ErrorCode::DashboardBuildFailed.code();
    /// Singleton/state conflict.
    pub const STATE_CONFLICT: u16 = ErrorCode::StateConflict.code();
    /// Subscription unknown / not found.
    pub const SUBSCRIPTION_UNKNOWN: u16 = ErrorCode::SubscriptionUnknown.code();
    /// M18 T2: the daemon is in crash-loop safe mode (no sensors, minimal
    /// IPC) — only protocol-level, status-read and diagnostic methods are
    /// served.
    pub const SAFE_MODE: u16 = ErrorCode::SafeMode.code();
}

/// Typed routing error: a coded `ProtocolError` so the mapper can build the
/// correlated error envelope (REQ-002/REQ-007).
#[derive(Debug)]
pub(crate) struct V2Error {
    pub code: u16,
    pub message: String,
}

impl V2Error {
    pub(crate) fn new(code: u16, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<anyhow::Error> for V2Error {
    fn from(err: anyhow::Error) -> Self {
        // M29 T3: typed `CodedError`s carry their registry code directly
        // (REQ-046: no unknown codes); existing M0 handlers encode their
        // registry code as an `Ennnn:` message prefix; anything else maps
        // to the generic `4000` handler failure (M0 behavior — the
        // connection never closes on an error).
        if let Some(coded) = err.downcast_ref::<braid_proto::error_codes::CodedError>() {
            return V2Error::new(coded.code.code(), coded.message.clone());
        }
        code_from_anyhow(&err).map_or_else(
            || V2Error::new(codes::HANDLER_FAILED, format!("{err:#}")),
            |(code, message)| V2Error { code, message },
        )
    }
}

/// Extracts an `Ennnn` registry code from an anyhow error message.
fn code_from_anyhow(err: &anyhow::Error) -> Option<(u16, String)> {
    let msg = err.to_string();
    let rest = msg.strip_prefix('E')?;
    let digits = rest.get(0..4)?;
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let code = digits.parse::<u16>().ok()?;
    let message = rest
        .get(4..)
        .map_or_else(String::new, |tail| tail.trim_start().to_string());
    let message = if message.is_empty() {
        format!("handler reported code E{code}")
    } else {
        message
    };
    Some((code, message))
}

/// Per-connection session configuration (test seam: shrink the heartbeat).
#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub heartbeat_ms: u64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            heartbeat_ms: HEARTBEAT_MS,
        }
    }
}

/// Per-connection v2 session state: handshake progress (REQ-014), the
/// declared role (REQ-012), the browser declared via `tab.sync` (§7 routing
/// registry) and the M8 dashboard subscriptions of this connection.
pub(crate) struct V2Session {
    pub open: bool,
    pub role: Option<ClientRole>,
    /// Browser declared by the latest `tab.sync` on this connection; shared
    /// with the push pump so `tab.focus` events route per §7 (REQ-035).
    pub browser: Arc<Mutex<Option<String>>>,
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
            browser: Arc::new(Mutex::new(None)),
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
#[must_use]
pub fn capabilities(
    config: SessionConfig,
    clock: &dyn braid_platform::Clock,
) -> SessionCapabilities {
    SessionCapabilities {
        protocol: "v2".to_string(),
        heartbeat_ms: config.heartbeat_ms,
        max_frame: u32::try_from(MAX_LINE_BYTES).unwrap_or(u32::MAX),
        events: vec![
            "dashboard.updated".to_string(),
            "tab.focus".to_string(),
            "config.changed".to_string(),
            "session.heartbeat".to_string(),
        ],
        features: {
            let mut features = vec![
                "focus.routing".to_string(),
                "zip.drop".to_string(),
                "dashboard.subscription".to_string(),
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
        "session.open" => route_session_open(v, id, raw_params, session, conn),
        "session.ping" => route_session_ping(v, id, conn),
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
        "dashboard.get" => {
            // M11 T3: serve the published snapshot (O(1) Arc load, bounded
            // catch-up wait) instead of recomposing per request.
            let snapshot = crate::snapshot::dashboard_snapshot(&conn.registry)
                .await
                .map_err(V2Error::from)?;
            let payload = DashboardPayload {
                projects: snapshot.as_ref().clone(),
            };
            result_envelope(v, id, &payload)
        }
        "tab.sync" => {
            let p: TabSyncParams = params(raw_params)?;
            let result = methods::handle_tab_sync(&conn.registry, &p).await?;
            *session.browser.lock().await = Some(p.browser);
            result_envelope(v, id, &result)
        }
        "tab.focus" | "tab.notify_focused" => {
            let p: TabFocusParams = params(raw_params)?;
            // Both focus methods share the M0 handler shape; the routing
            // difference lives in the push pump (§7), not the state update.
            let legacy = if method == "tab.focus" {
                braid_proto::IpcMessage::FocusTarget {
                    browser: p.browser,
                    window_id: p.window_id,
                    tab_id: p.tab_id,
                }
            } else {
                braid_proto::IpcMessage::NotifyTabFocused {
                    browser: p.browser,
                    window_id: p.window_id,
                    tab_id: p.tab_id,
                }
            };
            dispatch_ipc_message(legacy, &conn.registry)
                .await
                .map_err(V2Error::from)?;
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
        "repo.set_root" => {
            let p: RepoSetRootParams = params(raw_params)?;
            conn.registry
                .set_repos_root(p.root_dir)
                .await
                .map_err(V2Error::from)?;
            Ok(RouteOutcome::Reply(response_envelope(v, id, Value::Null)))
        }
        "config.get" => {
            let view = conn.registry.config_view().await.map_err(V2Error::from)?;
            let result = ConfigGetResult {
                auto_download_zip: view.auto_download_zip,
                favorite_editor: view.favorite_editor,
                notify_when_focused: view.notify_when_focused,
                min_working_ms: view.min_working_ms,
            };
            result_envelope(v, id, &result)
        }
        "config.set" => {
            let p: ConfigSetParams = params(raw_params)?;
            let result = methods::handle_config_set(&conn.registry, &p).await?;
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
        // M54 T2 (`docs/milestones/M54.md`): the Agent Status Protocol
        // report — one method, one session upsert, peer-uid rate budgets
        // (`docs/asp.md` §5/§6).
        "asp.report" => route_asp_report(v, id, raw_params, conn).await,
        // Anything else is rejected instead of silently acked (REQ-010).
        other => Err(V2Error::new(
            codes::UNKNOWN_METHOD,
            format!("unknown method '{other}' (see docs/protocol/v2.md §5)"),
        )),
    }
}

/// The `asp.report` arm (M54 T2): bounds → location hint → registry upsert,
/// one session per peer-uid budget.
async fn route_asp_report(
    v: u16,
    id: &str,
    raw_params: &Value,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    let p: braid_proto::v2::AspReportParams = params(raw_params)?;
    let repo = resolve_repo_hint(&p)?;
    let result = conn
        .registry
        .asp_report(p, repo, conn.peer_uid)
        .await
        .map_err(V2Error::from)?;
    result_envelope(v, id, &result)
}

/// Resolves the report's optional location hint (M54 T1): an explicit `repo`
/// wins, else `cwd` resolves through the nearest git root (the M53 resolver
/// seam, `docs/milestones/M53.md`). Bad paths are `E3004` rejections before
/// any side effect (REQ-022); the resolution itself stays out of the actor
/// (INV-01) — the registry receives a ready repo path.
fn resolve_repo_hint(
    params: &braid_proto::v2::AspReportParams,
) -> Result<Option<std::path::PathBuf>, V2Error> {
    let hint = params.repo.as_ref().or(params.cwd.as_ref());
    let Some(raw) = hint else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(raw);
    if !path.is_dir() {
        return Err(V2Error::new(
            codes::PARAMS_INVALID,
            format!("asp.report: the location hint '{raw}' is not an existing directory"),
        ));
    }
    if params.repo.is_some() {
        return Ok(Some(path));
    }
    Ok(braid_model::discovery::git_root_containing(&path))
}

/// `session.open` (§4): negotiation + role registration (REQ-012/REQ-013).
fn route_session_open(
    v: u16,
    id: &str,
    raw_params: &Value,
    session: &mut V2Session,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    let p: SessionOpenParams = params(raw_params)?;
    if !p.accept.is_empty() && !p.accept.iter().any(|a| a == "v2") {
        return Err(V2Error::new(
            codes::VERSION_UNSUPPORTED,
            "client does not accept protocol v2",
        ));
    }
    session.open = true;
    session.role = Some(p.role);
    result_envelope(v, id, &capabilities(conn.session, conn.clock.as_ref()))
}

/// `session.ping` (REQ-015/REQ-023): idempotent heartbeat answer.
fn route_session_ping(v: u16, id: &str, conn: &V2Conn) -> Result<RouteOutcome, V2Error> {
    conn.heartbeat_misses.store(0, Ordering::Relaxed);
    let result = SessionPingResult {
        server_time_ms: conn.clock.now_millis(),
    };
    result_envelope(v, id, &result)
}

/// `dashboard.subscribe` / `dashboard.unsubscribe` (M8 T1): the per-
/// connection subscription registry lives on the session, so connection close
/// drops every task (REQ-036).
async fn route_subscription_method(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &Value,
    session: &mut V2Session,
    conn: &V2Conn,
) -> Result<RouteOutcome, V2Error> {
    if method == "dashboard.subscribe" {
        let p: DashboardSubscribeParams = params(raw_params)?;
        session.sub_counter = session.sub_counter.saturating_add(1);
        let sub_id = format!("d{}", session.sub_counter);
        let include_snapshot = p.include_snapshot.unwrap_or(false);
        let snapshot = if include_snapshot {
            Some(
                dashboard_offlock(&conn.registry)
                    .await
                    .map_err(V2Error::from)?,
            )
        } else {
            None
        };
        let changes = conn.registry.dashboard_changes.subscribe();
        let task_conn = V2Conn {
            registry: conn.registry.clone(),
            out_tx: conn.out_tx.clone(),
            event_counter: Arc::clone(&conn.event_counter),
            heartbeat_misses: Arc::clone(&conn.heartbeat_misses),
            clock: Arc::clone(&conn.clock),
            session: conn.session,
            peer_uid: conn.peer_uid,
        };
        let handle = tokio::spawn(crate::subscription::run_dashboard_subscription(
            task_conn,
            conn.out_tx.clone(),
            changes,
        ));
        session.subs.lock().await.insert(sub_id.clone(), handle);
        result_envelope(
            v,
            id,
            &DashboardSubscribeResult {
                subscription_id: sub_id,
                snapshot: snapshot.map(|projects| DashboardPayload { projects }),
            },
        )
    } else {
        let p: DashboardUnsubscribeParams = params(raw_params)?;
        if let Some(handle) = session.subs.lock().await.remove(&p.subscription_id) {
            handle.abort();
        }
        Ok(RouteOutcome::Reply(response_envelope(v, id, Value::Null)))
    }
}

use braid_proto::v2::{ConfigSetParams, RepoMuteParams, TabSyncParams};
