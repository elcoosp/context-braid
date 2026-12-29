//! The per-connection heartbeat and push-pump tasks (M8/M111).
//!
//! Split from `connection.rs` for the M1 A3 source-file budget.

use crate::protocol_v2::PushIdentity;
use crate::protocol_v2::{self, SessionConfig, V2Conn};
use braid_proto::v2::Envelope;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

/// REQ-015: session heartbeats every `heartbeat_ms`; `session.ping` resets
/// the miss counter. Two consecutive misses drop subscriptions (M8).
pub(super) fn spawn_heartbeat(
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
        peer_executable: conn.peer_executable.clone(),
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
pub(super) fn spawn_push_pump(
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
        peer_executable: conn.peer_executable.clone(),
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
