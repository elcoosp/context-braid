//! Mechanical M1 A3 split: the ASP report handler and the durable store
//! batch emitter moved verbatim out of `actors/registry.rs` so both files
//! stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). Public paths are unchanged:
//! `registry.rs` imports these helpers from here.

use crate::actors::effects::Effect;
use crate::state::DaemonState;
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

/// Emits the M13 durable mirror ops as one fire-and-forget store batch (no
/// actor-side blocking, INV-01); a no-op when the batch or the store is
/// absent.
pub(crate) async fn send_store_batch(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    ops: Vec<braid_store::WriteOp>,
) {
    if ops.is_empty() || st.store.is_none() {
        return;
    }
    let _ = effects.send(Effect::StoreBatch { ops }).await;
}

/// Applies one `asp.report` (M54 T2): the ASP registry validates and books
/// the session, expired sessions' tabs are closed, and the synthesized tab
/// flows through the same sync pipeline browser tabs use — dashboard
/// visibility, menu-bar refresh and exactly-once notifications (M54 A1,
/// INV-14) with no duplicated policy code.
pub(crate) async fn process_asp_report(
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
