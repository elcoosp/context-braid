//! Mechanical M1 A3 split: `dashboard.subscribe` / `dashboard.unsubscribe`
//! routing moved verbatim out of `protocol_v2/mod.rs` so both files stay
//! under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). As a child module it keeps
//! access to the parent's private helpers (`params`, `result_envelope`,
//! `response_envelope`) without any visibility changes.

use super::{
    RouteOutcome, V2Conn, V2Error, V2Session, dashboard_offlock, params, response_envelope,
    result_envelope,
};
use braid_proto::v2::{
    DashboardSubscribeParams, DashboardSubscribeResult, DashboardUnsubscribeParams,
};
use serde_json::Value;
use std::sync::Arc;

/// `dashboard.subscribe` / `dashboard.unsubscribe` (M8 T1): the per-
/// connection subscription registry lives on the session, so connection close
/// drops every task (REQ-036).
pub(super) async fn route_subscription_method(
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
            let projects = dashboard_offlock(&conn.registry)
                .await
                .map_err(V2Error::from)?;
            // M72 A3: the uniform session summaries ride the snapshot.
            let sessions = conn.registry.sessions_snapshot().await.unwrap_or_default();
            Some(braid_proto::v2::DashboardPayload { projects, sessions })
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
            session: conn.session.clone(),
            peer_uid: conn.peer_uid,
            peer_executable: conn.peer_executable.clone(),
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
                snapshot,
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
