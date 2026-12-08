//! The M71 project-group message arms (mechanical split from
//! `actors/registry.rs` to keep the source-file budget;
//! `docs/milestones/M71.md`). The actor owns the directory exclusively;
//! mutations emit the durable mirror batch (T4) and the reply answers
//! only after the state change (the `ToggleMute` semantics).

use crate::actors::effects::Effect;
use crate::actors::registry::RegistryMsg;
use crate::commands::{apply_project_remove, apply_project_set, handle_project_mute};
use crate::state::DaemonState;
use braid_model::ProjectGroup;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// The M71 `RegistryMsg::Project*` arms: validated mutations, the mute
/// cascade (A1) and the deterministic reads (T2).
pub(crate) async fn process_project_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::ProjectSet { group, reply } => match apply_project_set(st, group) {
            Ok(ops) => {
                send_store_batch(st, effects, ops).await;
                let _ = reply.send(Ok(()));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        RegistryMsg::ProjectRemove { name, reply } => {
            let (removed, ops) = apply_project_remove(st, &name);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(removed));
        }
        RegistryMsg::ProjectMute {
            name,
            duration_ms,
            reply,
        } => match handle_project_mute(st, &name, duration_ms) {
            Ok((rows, ops)) => {
                send_store_batch(st, effects, ops).await;
                let _ = reply.send(Ok(braid_proto::v2::ProjectMuteResult { muted: rows }));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        RegistryMsg::ProjectList { reply } => {
            let _ = reply.send(Ok(st
                .project_directory
                .iter()
                .cloned()
                .collect::<Vec<ProjectGroup>>()));
        }
        RegistryMsg::ProjectSuggest { reply } => {
            let _ = reply.send(Ok(crate::commands::suggest_projects(st)));
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Emits the durable mirror ops as one fire-and-forget store batch (the
/// `registry_asp.rs` helper shape; INV-01 keeps the actor I/O-free).
async fn send_store_batch(
    st: &DaemonState,
    effects: &mpsc::Sender<Effect>,
    ops: Vec<braid_store::WriteOp>,
) {
    if ops.is_empty() || st.store.is_none() {
        return;
    }
    let _ = effects.send(Effect::StoreBatch { ops }).await; // fire-and-forget: failures log in the executor.
}
