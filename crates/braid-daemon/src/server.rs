//! Unix-socket server: bounded line-delimited JSON protocol, host push
//! subscriptions with browser-scoped routing and the singleton daemon lock.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-1/WP-2): everything lives in the
//! private 0700 run directory (H-003/H-005), lines are capped at 1 MiB
//! (H-007), malformed input gets a typed error reply and never closes the
//! connection (H-020), broadcast lag is recovered instead of terminating the
//! subscription (H-018), and pushed commands are routed only to the
//! subscriber that declared the matching browser (H-019).
//!
//! M7 (`docs/milestones/M7.md`): the first line decides the wire mode (§8 of
//! `docs/protocol/v2.md`) — a legacy `type`-tagged message selects the v1
//! shim, anything else is served by the protocol v2 envelope router in
//! [`protocol_v2`]. Both modes share the bounded codec ([`codec`]) and the
//! never-close error policy.

use crate::codec::{LineTooLong, payload_targets_browser, read_line_bounded, send_error_reply};
use crate::dispatch::dispatch_ipc_message;
use crate::protocol_v2::{self, RouteOutcome, SessionConfig, V2Conn, V2Session};
use crate::state::DaemonState;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_proto::IpcMessage;
use braid_proto::v2::Envelope;
use serde_json::Value;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{RwLock, broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

async fn handle_client(
    stream: UnixStream,
    state: Arc<RwLock<DaemonState>>,
    session_config: SessionConfig,
) -> Result<()> {
    // H-003: refuse connections from other local users before reading.
    if let Ok(cred) = stream.peer_cred()
        && !braid_platform::unix::peer_uid_is_self(cred.uid())
    {
        warn!("refused IPC connection from foreign uid {}", cred.uid());
        return Ok(());
    }
    let (reader, writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    // §8: the first line decides the wire mode. An over-long first line has
    // no detectable mode — serve the legacy default so existing v0.2.0
    // clients see the M0 error shape.
    let first = read_line_bounded(&mut lines).await;
    match first {
        Ok(Some(line)) if protocol_v2::looks_like_v1(&line) => {
            // REQ-039: the shim can be disabled by configuration.
            let shim_disabled = !state.read().await.config.daemon.protocol_v1_shim;
            serve_v1_shim(Some(line), lines, writer, state, shim_disabled).await
        }
        Ok(Some(line)) => serve_v2(line, lines, writer, state, session_config).await,
        Ok(None) => Ok(()),
        Err(LineTooLong { discarded }) => {
            warn!("dropped oversized IPC line ({discarded} bytes discarded)");
            let mut writer = writer;
            send_error_reply(&mut writer, 1001, "line exceeds the 1 MiB limit").await;
            serve_v1_shim(None, lines, writer, state, false).await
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
    state: Arc<RwLock<DaemonState>>,
    shim_disabled: bool,
) -> Result<()> {
    let clock = {
        let st = state.read().await;
        st.platform.clock.clone()
    };
    let mut conn = V2Conn {
        state: Arc::clone(&state),
        // Shim connections emit no events; a throwaway channel keeps the
        // V2Conn shape uniform.
        out_tx: {
            let (tx, _rx) = mpsc::channel::<Envelope>(8);
            tx
        },
        event_counter: Arc::new(AtomicU64::new(0)),
        heartbeat_misses: Arc::new(AtomicUsize::new(0)),
        clock,
        session: SessionConfig::default(),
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
                if let IpcMessage::SubscribeHost { browser } = msg {
                    serve_subscription(&browser, &mut writer, &state).await;
                    return Ok(());
                }
                serve_v1_message(&msg, &state, &mut conn, &mut writer).await?;
            }
        }
    }
}

/// Serves one shimmed v1 message: through the v2 router when a catalogue
/// counterpart exists (§8 mapping), through the legacy dispatch otherwise.
/// Returns when the connection loop should read the next line.
async fn serve_v1_message(
    msg: &IpcMessage,
    state: &Arc<RwLock<DaemonState>>,
    conn: &mut V2Conn,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
) -> Result<()> {
    match protocol_v2::map_v1_to_v2(msg) {
        // §8 mapping: served by the corresponding v2 method.
        Some((method, params)) => {
            let mut session = V2Session {
                open: true,
                ..V2Session::default()
            };
            match protocol_v2::route_request(1, "v1", &method, &params, &mut session, conn).await {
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
        None => match dispatch_ipc_message(msg.clone(), state).await {
            Ok(response) => write_legacy(writer, &response).await,
            Err(e) => {
                // H-020: a handler error must not close the client connection.
                error!("IPC handler failed: {e:#}");
                send_error_reply(writer, 4000, &format!("{e:#}")).await;
            }
        },
    }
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
    state: Arc<RwLock<DaemonState>>,
    session_config: SessionConfig,
) -> Result<()> {
    let (out_tx, out_rx) = mpsc::channel::<Envelope>(128);
    let writer_task = tokio::spawn(write_envelope_stream(writer, out_rx));
    let mut conn = V2Conn {
        state: Arc::clone(&state),
        out_tx: out_tx.clone(),
        event_counter: Arc::new(AtomicU64::new(0)),
        heartbeat_misses: Arc::new(AtomicUsize::new(0)),
        clock: {
            let st = state.read().await;
            st.platform.clock.clone()
        },
        session: session_config,
    };
    let mut session = V2Session::default();

    // REQ-015 heartbeat and the §7 push pump run as sibling tasks feeding the
    // same outbound channel; both are aborted when the loop below exits.
    let heartbeat_task = spawn_heartbeat(&conn, out_tx.clone(), session_config);
    let pump_task = spawn_push_pump(&conn, Arc::clone(&session.browser)).await;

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
        match protocol_v2::route_request(v, &id, &method, &params, &mut session, &mut conn).await {
            RouteOutcome::Reply(reply) => {
                let _ = out_tx.send(reply).await;
            }
            // §5: session.close flushes pending events before the socket drops.
            RouteOutcome::Close(reply) => {
                let _ = out_tx.send(reply).await;
                break;
            }
        }
    }
    // REQ-036: closing the connection drops all its subscriptions.
    for (_id, handle) in session.subs.lock().await.drain() {
        handle.abort();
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
    let hb_conn = V2Conn {
        state: Arc::clone(&conn.state),
        out_tx,
        event_counter: Arc::clone(&conn.event_counter),
        heartbeat_misses: Arc::clone(&conn.heartbeat_misses),
        clock: Arc::clone(&conn.clock),
        session: session_config,
    };
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let interval_ms = session_config.heartbeat_ms.max(1);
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

/// §7 push pump: daemon broadcasts become `tab.focus` / `config.changed`
/// events for this connection, routed by the browser declared via
/// `tab.sync` (REQ-035, H-019). Lag is recovered, never fatal (REQ-034).
async fn spawn_push_pump(
    conn: &V2Conn,
    browser_guard: Arc<tokio::sync::Mutex<Option<String>>>,
) -> JoinHandle<()> {
    let push_rx = {
        let st = conn.state.read().await;
        st.push_tx.subscribe()
    };
    let pump_conn = V2Conn {
        state: Arc::clone(&conn.state),
        out_tx: conn.out_tx.clone(),
        event_counter: Arc::clone(&conn.event_counter),
        heartbeat_misses: Arc::clone(&conn.heartbeat_misses),
        clock: Arc::clone(&conn.clock),
        session: conn.session,
    };
    tokio::spawn(async move {
        let mut rx = push_rx;
        loop {
            match rx.recv().await {
                Ok(payload) => {
                    if let Some(env) =
                        protocol_v2::push_payload_to_event(&payload, &browser_guard, &pump_conn)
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

/// Push-subscription loop for one host connection (H-018/H-019).
async fn serve_subscription(
    browser: &str,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    state: &Arc<RwLock<DaemonState>>,
) {
    let (mut rx, auto_dl) = {
        let st = state.read().await;
        (st.push_tx.subscribe(), st.config.auto_download_zip)
    };
    let cfg_msg = serde_json::json!({ "type": "sync_config", "auto_download_zip": auto_dl });
    if let Ok(cfg_line) = serde_json::to_string(&cfg_msg) {
        crate::codec::write_line(writer, &cfg_line).await;
    }
    loop {
        match rx.recv().await {
            Ok(payload) => {
                // H-019: a payload for another browser is skipped, never
                // fatal for the subscription.
                if !payload_targets_browser(&payload, browser) {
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
}

fn prepare_socket_path(sock_path: &Path) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            // H-003: the run directory is private to the user (0700).
            let _ = fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn leave_migration_symlink(sock_path: &Path) {
    // H-003: old clients connect to `/tmp/braid.sock`; leave a best-effort
    // symlink there for one release. Never overwrite an existing file.
    let legacy = Path::new("/tmp/braid.sock");
    if !legacy.exists()
        && let Err(err) = std::os::unix::fs::symlink(sock_path, legacy)
    {
        debug!("could not leave /tmp/braid.sock migration symlink: {err}");
    }
}

/// Serves IPC clients on an already-bound listener (test seam for
/// `run_daemon`; the H-020 accept resilience lives here).
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve(listener: UnixListener, state: Arc<RwLock<DaemonState>>) -> Result<()> {
    serve_with_session_config(listener, state, SessionConfig::default()).await
}

/// Like [`serve`] but with an explicit [`SessionConfig`] (test seam: shrink
/// the heartbeat interval for REQ-015 conformance tests).
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve_with_session_config(
    listener: UnixListener,
    state: Arc<RwLock<DaemonState>>,
    session_config: SessionConfig,
) -> Result<()> {
    // H-020: accept errors (EMFILE, ECONNABORTED, …) log and back off instead
    // of terminating the daemon.
    let mut backoff_ms: u64 = 50;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                backoff_ms = 50;
                let st = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Err(e) = handle_client(stream, st, session_config).await {
                        error!("client loop failed: {e:#}");
                    }
                });
            }
            Err(err) => {
                error!("accept failed: {err}; retrying in {backoff_ms}ms");
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(2_000);
            }
        }
    }
}

/// Runs the daemon accept loop until the process is killed.
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon() -> Result<()> {
    // H-005: the singleton lock moves out of world-readable /tmp.
    let lock_path: PathBuf = std::env::var("CONTEXT_BRAID_LOCK_FILE").map_or_else(
        |_| braid_model::default_run_dir().join("braid.daemon.lock"),
        PathBuf::from,
    );
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let Some(_daemon_lock) = braid_platform::try_singleton_lock(Path::new(&lock_path))? else {
        info!("another braid daemon is already active — stopping this duplicate");
        return Ok(());
    };

    tracing_subscriber::fmt::init();
    let config = BraidConfig::load_or_default()?;
    let sock_path = PathBuf::from(&config.daemon.socket_path);
    prepare_socket_path(&sock_path)?;
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;
    #[cfg(unix)]
    {
        // H-003: the socket itself is 0600 — owner read/write only.
        let _ = fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        leave_migration_symlink(&sock_path);
    }
    let (push_tx, _) = broadcast::channel(64);
    info!("braid daemon ready on {}", sock_path.display());
    let state = Arc::new(RwLock::new(DaemonState::new(
        config,
        push_tx,
        braid_platform::default_handles(),
    )));
    serve(listener, state).await
}
