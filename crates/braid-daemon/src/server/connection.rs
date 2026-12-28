//! Per-connection serving (M7 wire modes + M9 peer admission + M10 registry
//! wiring): one task per accepted Unix-socket client. The first line decides
//! the wire mode (§8 of `docs/protocol/v2.md`) — a legacy `type`-tagged
//! message selects the v1 shim, anything else is served by the protocol v2
//! envelope router. Both modes share the bounded codec ([`crate::codec`]) and
//! the never-close error policy (H-020).
//!
//! M9 (`docs/milestones/M9.md`): every accepted connection is peer-audited
//! and foreign (or unverifiable) peers are refused with `E2001` before any
//! protocol byte is read.
//!
//! M10 (`docs/milestones/M10.md`): handlers talk to the registry actor
//! through [`RegistryHandle`] — no shared state lock anywhere in the serving
//! path.

use crate::actors::daemon::RegistryHandle;
use crate::codec::{
    LineTooLong, payload_is_notify_delivery, payload_targets_profile, read_line_bounded,
    send_error_reply,
};
use crate::dispatch::dispatch_ipc_message;
use crate::protocol_v2::PushIdentity;
use crate::protocol_v2::{self, RouteOutcome, SessionConfig, V2Conn, V2Session};
use crate::state::PeerAudit;
use anyhow::Result;
use braid_proto::IpcMessage;
use braid_proto::v2::Envelope;
use serde_json::Value;
use std::os::unix::io::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// M15 T2 ("span ids per request"): monotonically increasing request ids —
/// every served IPC request gets a `request` span, so each of its log lines
/// carries an attributable `span=request#id` (M15 formatter contract).
static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// One `request` span per served IPC request.
fn next_request_span() -> tracing::Span {
    let id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    tracing::info_span!("request", request_id = id)
}
use tokio::io::{AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::Instrument as _;
use tracing::{debug, error, warn};

/// Serves one accepted client connection until it closes (test seam).
pub(crate) async fn handle_client(
    mut stream: UnixStream,
    registry: RegistryHandle,
    session_config: SessionConfig,
) -> Result<()> {
    // M9 T2 (extends H-003): verify peer credentials on every accepted
    // connection, record the audit entry (pid, uid, executable path) and
    // refuse foreign — or unverifiable — peers with the spec's `E2001` reply
    // before any protocol byte is read. Fail-closed: a peer whose uid cannot
    // be proven to equal the euid never reaches a wire mode.
    let cred = stream.peer_cred().ok();
    let peer_uid = cred.as_ref().map(tokio::net::unix::UCred::uid);
    let pid = braid_platform::unix::peer_pid(stream.as_raw_fd());
    let executable = braid_platform::unix::peer_executable_path(pid)
        .map(|path| path.to_string_lossy().into_owned());
    let admitted = matches!(
        crate::scopes::decide_admission(peer_uid, braid_platform::unix::process_uid()),
        crate::scopes::Admission::Allow
    );
    let at_ms = registry.clock.now_millis();
    registry.record_peer_audit(PeerAudit {
        pid,
        uid: peer_uid,
        executable,
        admitted,
        at_ms,
    });
    if !admitted {
        warn!(
            uid = ?peer_uid,
            pid = ?pid,
            "refused IPC connection: peer credential mismatch (E2001)"
        );
        let refusal = crate::scopes::peer_refusal_line();
        let _ = stream.write_all(refusal.as_bytes()).await;
        let _ = stream.write_all(b"\n").await;
        let _ = stream.flush().await;
        return Ok(());
    }
    let (reader, writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    // M54 T3: the audited peer uid rides the connection so per-peer budgets
    // (ASP rate limiting) key on the admission-verified identity.
    let peer_uid = cred.as_ref().map(tokio::net::unix::UCred::uid);
    // §8: the first line decides the wire mode. An over-long first line has
    // no detectable mode — serve the legacy default so existing v0.2.0
    // clients see the M0 error shape.
    let first = read_line_bounded(&mut lines).await;
    match first {
        Ok(Some(line)) if protocol_v2::looks_like_v1(&line) => {
            // REQ-039: the shim can be disabled by configuration. A registry
            // outage keeps the shim available (fail open for compatibility).
            let shim_disabled = registry
                .config_view()
                .await
                .is_ok_and(|view| !view.protocol_v1_shim);
            serve_v1_shim(Some(line), lines, writer, registry, shim_disabled, peer_uid).await
        }
        Ok(Some(line)) => serve_v2(line, lines, writer, registry, session_config, peer_uid).await,
        Ok(None) => Ok(()),
        Err(LineTooLong { discarded }) => {
            warn!("dropped oversized IPC line ({discarded} bytes discarded)");
            let mut writer = writer;
            send_error_reply(&mut writer, 1001, "line exceeds the 1 MiB limit").await;
            serve_v1_shim(None, lines, writer, registry, false, peer_uid).await
        }
    }
}

/// Serves one connection in the legacy v1 wire mode (the M7 shim, §8): every
/// catalogued legacy `type` is accepted; those with a v2 counterpart are
/// served by that method internally, unknown types answer an explicit
/// `E3002` (REQ-010 shim clause) and `subscribe_host` upgrades to the push
/// subscription loop.
async fn serve_v1_shim(
    first: Option<String>,
    mut lines: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut writer: tokio::net::unix::OwnedWriteHalf,
    registry: RegistryHandle,
    shim_disabled: bool,
    peer_uid: Option<u32>,
) -> Result<()> {
    let mut conn = V2Conn {
        registry: registry.clone(),
        // Shim connections emit no events; a throwaway channel keeps the
        // V2Conn shape uniform.
        out_tx: {
            let (tx, _rx) = mpsc::channel::<Envelope>(8);
            tx
        },
        event_counter: Arc::new(AtomicU64::new(0)),
        heartbeat_misses: Arc::new(AtomicUsize::new(0)),
        clock: Arc::clone(&registry.clock),
        session: SessionConfig::default(),
        peer_uid,
    };
    let mut pending = first;
    loop {
        let line = match pending.take() {
            Some(line) => line,
            None => match read_line_bounded(&mut lines).await {
                Ok(Some(line)) => line,
                Ok(None) => return Ok(()),
                Err(LineTooLong { discarded }) => {
                    warn!("dropped oversized IPC line ({discarded} bytes discarded)");
                    send_error_reply(&mut writer, 1001, "line exceeds the 1 MiB limit").await;
                    continue;
                }
            },
        };
        if shim_disabled {
            // REQ-039: an explicitly disabled shim refuses legacy messages.
            send_error_reply(
                &mut writer,
                3002,
                "the v1 compatibility shim is disabled (daemon.protocol_v1_shim = false)",
            )
            .await;
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            // H-020: answer malformed input, keep the connection open.
            send_error_reply(&mut writer, 1002, "malformed JSON request").await;
            continue;
        };
        match parsed.get("type").and_then(Value::as_str) {
            None => {
                send_error_reply(&mut writer, 1002, "malformed JSON request").await;
            }
            Some(tag) if !protocol_v2::is_known_v1_type(tag) => {
                // REQ-010 (§8): unknown legacy types are explicit errors.
                send_error_reply(
                    &mut writer,
                    3002,
                    &format!("unknown v1 message type '{tag}'"),
                )
                .await;
            }
            Some(_) => {
                let Ok(msg) = serde_json::from_str::<IpcMessage>(&line) else {
                    send_error_reply(&mut writer, 1002, "malformed JSON request").await;
                    continue;
                };
                if let IpcMessage::SubscribeHost {
                    browser,
                    profile_id,
                } = msg
                {
                    serve_subscription(&browser, &profile_id, &mut lines, &mut writer, &registry)
                        .await;
                    return Ok(());
                }
                serve_v1_message(&msg, &mut conn, &mut writer).await?;
            }
        }
    }
}

/// Serves one shimmed v1 message: through the v2 router when a catalogue
/// counterpart exists (§8 mapping), through the legacy dispatch otherwise.
/// Returns when the connection loop should read the next line.
async fn serve_v1_message(
    msg: &IpcMessage,
    conn: &mut V2Conn,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
) -> Result<()> {
    // M15 T2: the span wraps exactly one request's serving work.
    async move {
        match protocol_v2::map_v1_to_v2(msg) {
            // §8 mapping: served by the corresponding v2 method.
            Some((method, params)) => {
                let mut session = V2Session {
                    open: true,
                    // M9 T3: the v1 wire mode predates roles; both legacy clients
                    // (Raycast direct, host-forwarded extension traffic) share the
                    // pre-role "local controller" surface, so shim sessions route
                    // under the `cli` role. Extension-specific scoping arrives
                    // with the extension's v2 adoption (M51); until then the
                    // host shim's own allow-list (H-011) bounds browser traffic.
                    role: Some(braid_proto::v2::ClientRole::Cli),
                    ..V2Session::default()
                };
                match protocol_v2::route_request(1, "v1", &method, &params, &mut session, conn)
                    .await
                {
                    RouteOutcome::Reply(reply) => {
                        if let Some(legacy) = protocol_v2::map_v2_reply_to_v1(&method, &reply) {
                            write_legacy(writer, &legacy).await;
                        } else {
                            error!("shim reply mapping failed for {method}");
                            send_error_reply(writer, 1003, "response serialization failed").await;
                        }
                    }
                    // `session.close` is not reachable from the shim.
                    RouteOutcome::Close(reply) => {
                        if let Some(legacy) = protocol_v2::map_v2_reply_to_v1(&method, &reply) {
                            write_legacy(writer, &legacy).await;
                        }
                    }
                }
            }
            // No v2 counterpart: the legacy handler serves it.
            None => match dispatch_ipc_message(msg.clone(), &conn.registry).await {
                Ok(response) => write_legacy(writer, &response).await,
                Err(e) => {
                    // H-020: a handler error must not close the client connection.
                    error!("IPC handler failed: {e:#}");
                    send_error_reply(writer, 4000, &format!("{e:#}")).await;
                }
            },
        }
    }
    .instrument(next_request_span())
    .await;
    Ok(())
}

async fn write_legacy(writer: &mut tokio::net::unix::OwnedWriteHalf, msg: &IpcMessage) {
    match serde_json::to_string(msg) {
        Ok(line) => crate::codec::write_line(writer, &line).await,
        Err(err) => {
            error!("response serialization failed: {err}");
        }
    }
}

/// Serves one connection in the protocol v2 wire mode (M7 T1): a writer task
/// owns the socket half, a heartbeat task emits `session.heartbeat` events
/// (REQ-015), a push pump converts daemon broadcasts into §7 events, and the
/// router answers one envelope per request without ever closing on handler
/// errors.
async fn serve_v2(
    first_line: String,
    mut lines: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
    registry: RegistryHandle,
    session_config: SessionConfig,
    peer_uid: Option<u32>,
) -> Result<()> {
    let (out_tx, out_rx) = mpsc::channel::<Envelope>(128);
    let writer_task = tokio::spawn(write_envelope_stream(writer, out_rx));
    let mut conn = V2Conn {
        registry: registry.clone(),
        out_tx: out_tx.clone(),
        event_counter: Arc::new(AtomicU64::new(0)),
        heartbeat_misses: Arc::new(AtomicUsize::new(0)),
        clock: Arc::clone(&registry.clock),
        session: session_config.clone(),
        peer_uid,
    };
    let mut session = V2Session::default();

    // REQ-015 heartbeat and the §7 push pump run as sibling tasks feeding the
    // same outbound channel; both are aborted when the loop below exits.
    let heartbeat_task = spawn_heartbeat(&conn, out_tx.clone(), session_config.clone());
    let pump_task = spawn_push_pump(
        &conn,
        Arc::clone(&session.identity),
        Arc::clone(&session.notify_delivery),
    );

    let mut pending = Some(first_line);
    loop {
        let line = match pending.take() {
            Some(line) => line,
            None => match read_line_bounded(&mut lines).await {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(LineTooLong { discarded }) => {
                    warn!("dropped oversized IPC line ({discarded} bytes discarded)");
                    let reply =
                        protocol_v2::error_envelope(2, "", 1001, "line exceeds the 1 MiB limit");
                    let _ = out_tx.send(reply).await;
                    continue;
                }
            },
        };
        let (v, id, method, params) = match protocol_v2::decode_request(&line) {
            Ok(Some(parts)) => parts,
            Ok(None) => continue,
            Err(reply) => {
                let _ = out_tx.send(*reply).await;
                continue;
            }
        };
        // M15 T2: the span wraps exactly one envelope's routing work; a
        // `session.close` outcome (false) breaks the serve loop.
        let keep_serving = async {
            match protocol_v2::route_request(v, &id, &method, &params, &mut session, &mut conn)
                .await
            {
                RouteOutcome::Reply(reply) => {
                    let _ = out_tx.send(reply).await;
                    true
                }
                // §5: session.close flushes pending events before the socket drops.
                RouteOutcome::Close(reply) => {
                    let _ = out_tx.send(reply).await;
                    false
                }
            }
        }
        .instrument(next_request_span())
        .await;
        if !keep_serving {
            break;
        }
    }
    // REQ-036: closing the connection drops all its subscriptions.
    let was_subscribed = !session.subs.lock().await.is_empty();
    for (_id, handle) in session.subs.lock().await.drain() {
        handle.abort();
    }
    // M165 T1: a persistent client losing its subscribed connection starts
    // the reconnect clock; its next handshake records the duration.
    if was_subscribed && let Some(role) = session.role {
        crate::slo::RECONNECTS.note_drop(role, std::time::Instant::now());
    }
    // M111 T1: the notification-delivery subscription dies with the
    // connection (REQ-036) — the fallback accounting drops the subscriber so
    // the helper resumes when no app is left.
    if session.notify_delivery.swap(false, Ordering::AcqRel) {
        registry.notify_app_clients.fetch_sub(1, Ordering::AcqRel);
    }
    // Stop the heartbeat and the push pump, then drain the writer so pending
    // events (and the close reply) reach the socket.
    heartbeat_task.abort();
    pump_task.abort();
    drop(out_tx);
    drop(conn);
    let _ = writer_task.await;
    Ok(())
}

/// REQ-015: session heartbeats every `heartbeat_ms`; `session.ping` resets
/// the miss counter. Two consecutive misses drop subscriptions (M8).
fn spawn_heartbeat(
    conn: &V2Conn,
    out_tx: mpsc::Sender<Envelope>,
    session_config: SessionConfig,
) -> JoinHandle<()> {
    // Read the knob before the move (the spawned task outlives the
    // parameter; disjoint field capture would copy it, but the struct
    // move below consumes the whole config).
    let interval_ms = session_config.heartbeat_ms.max(1);
    let hb_conn = V2Conn {
        registry: conn.registry.clone(),
        out_tx,
        event_counter: Arc::clone(&conn.event_counter),
        heartbeat_misses: Arc::clone(&conn.heartbeat_misses),
        clock: Arc::clone(&conn.clock),
        session: session_config,
        peer_uid: conn.peer_uid,
    };
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let mut timer = tokio::time::interval(std::time::Duration::from_millis(interval_ms));
        timer.tick().await; // the first tick completes immediately
        loop {
            timer.tick().await;
            hb_conn.heartbeat_misses.fetch_add(1, Ordering::Relaxed);
            let uptime_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let env = protocol_v2::event_envelope(
                &hb_conn,
                "session.heartbeat",
                serde_json::json!({"uptime_ms": uptime_ms}),
            );
            if hb_conn.out_tx.send(env).await.is_err() {
                return;
            }
        }
    })
}

/// §7 push pump: daemon broadcasts become `tab.focus` / `config.changed` /
/// `notify.deliver` events for this connection, routed by the browser
/// declared via `tab.sync` and the M111 app-channel flag (REQ-035, H-019).
/// Lag is recovered, never fatal (REQ-034).
fn spawn_push_pump(
    conn: &V2Conn,
    identity_guard: Arc<tokio::sync::Mutex<Option<PushIdentity>>>,
    notify_delivery: Arc<std::sync::atomic::AtomicBool>,
) -> JoinHandle<()> {
    let push_rx = conn.registry.push_tx.subscribe();
    let pump_conn = V2Conn {
        registry: conn.registry.clone(),
        out_tx: conn.out_tx.clone(),
        event_counter: Arc::clone(&conn.event_counter),
        heartbeat_misses: Arc::clone(&conn.heartbeat_misses),
        clock: Arc::clone(&conn.clock),
        session: conn.session.clone(),
        peer_uid: conn.peer_uid,
    };
    tokio::spawn(async move {
        let mut rx = push_rx;
        loop {
            match rx.recv().await {
                Ok(payload) => {
                    if let Some(env) = protocol_v2::push_payload_to_event(
                        &payload,
                        &identity_guard,
                        &notify_delivery,
                        &pump_conn,
                    )
                    .await
                        && pump_conn.out_tx.send(env).await.is_err()
                    {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    protocol_v2::warn_push_lag(n);
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return;
                }
            }
        }
    })
}

/// Writer task: serializes envelopes to newline-delimited JSON (ADR 0003) in
/// send order (REQ-033).
async fn write_envelope_stream(
    mut writer: tokio::net::unix::OwnedWriteHalf,
    mut rx: mpsc::Receiver<Envelope>,
) {
    while let Some(env) = rx.recv().await {
        match serde_json::to_string(&env) {
            Ok(line) => {
                if writer.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
                if writer.write_all(b"\n").await.is_err() {
                    return;
                }
                if writer.flush().await.is_err() {
                    return;
                }
            }
            Err(err) => {
                error!("response serialization failed: {err}");
            }
        }
    }
}

/// Push-subscription loop for one host connection (H-018/H-019). M46 T2:
/// the host declares its full `(browser, profile_id)` identity and only
/// payloads inside that scope are delivered; a re-declaration line on the
/// push socket moves the filter to the new identity (M46 T1: the shim
/// learns the extension-declared profile and re-targets its subscription
/// without dropping the connection).
async fn serve_subscription<I>(
    browser: &str,
    profile_id: &str,
    lines: &mut BufReader<I>,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    registry: &RegistryHandle,
) where
    I: AsyncRead + Unpin,
{
    let mut push_rx = registry.push_tx.subscribe();
    let auto_dl = registry
        .config_view()
        .await
        .is_ok_and(|view| view.auto_download_zip);
    let cfg_msg = serde_json::json!({ "type": "sync_config", "auto_download_zip": auto_dl });
    if let Ok(cfg_line) = serde_json::to_string(&cfg_msg) {
        crate::codec::write_line(writer, &cfg_line).await;
    }
    let mut browser = browser.to_string();
    let mut profile_id = profile_id.to_string();
    loop {
        tokio::select! {
            payload = push_rx.recv() => {
                match payload {
                    Ok(payload) => {
                        // M111 T1: the app channel's delivery push never
                        // rides the v1 host subscription — the helper-era
                        // transport never delivered alerts to browser hosts,
                        // and the delivery targets the subscribed v2
                        // connection (REQ-036).
                        if payload_is_notify_delivery(&payload) {
                            continue;
                        }
                        // H-019 + M46 A1: a payload for another browser or another
                        // profile is skipped, never fatal for the subscription.
                        if !payload_targets_profile(&payload, &browser, &profile_id) {
                            continue;
                        }
                        if writer.write_all(payload.as_bytes()).await.is_err() {
                            return;
                        }
                        if writer.write_all(b"\n").await.is_err() {
                            return;
                        }
                        if writer.flush().await.is_err() {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        // H-018: a slow subscriber must not terminate its own
                        // subscription; log and continue with the next snapshot.
                        warn!("push subscriber lagged, {n} messages skipped; continuing");
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        return;
                    }
                }
            }
            declared = read_line_bounded(lines) => {
                // M46 T1: identity re-declaration on the push socket; any
                // other line is ignored (the socket stays write-dominant).
                match declared {
                    Ok(Some(line)) => {
                        if let Ok(IpcMessage::SubscribeHost {
                            browser: next_browser,
                            profile_id: next_profile,
                        }) = serde_json::from_str::<IpcMessage>(&line)
                        {
                            debug!("push subscription re-declared: {next_browser}/{next_profile}");
                            browser = next_browser;
                            profile_id = next_profile;
                        }
                    }
                    Ok(None) => return,
                    Err(LineTooLong { discarded }) => {
                        warn!("push re-declaration too long ({discarded} bytes discarded)");
                    }
                }
            }
        }
    }
}
