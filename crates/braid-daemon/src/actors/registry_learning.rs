//! The M70 corrections + local-learning message arms (mechanical split
//! from `actors/registry.rs` to keep the source-file budget;
//! `docs/milestones/M70.md`). The actor owns the live correction layer
//! and the learned-alias table; mutations emit the durable mirror batch
//! (the `registry_projects.rs` shape) and the reply answers only after
//! the state change.

use crate::actors::effects::Effect;
use crate::actors::registry::RegistryMsg;
use crate::commands::{
    apply_alias_remove, apply_correction, apply_correction_remove, apply_learning_import,
    apply_learning_reset, learning_export,
};
use crate::state::DaemonState;
use tokio::sync::mpsc;

/// The M70 `RegistryMsg::Correction*` / `RegistryMsg::Learning*` arms:
/// validated mutations, the inspectable settings reads and the local
/// export/import (A3: no network type in the surface).
pub(crate) async fn process_learning_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::CorrectionSet {
            platform,
            conversation_id,
            action,
            reply,
        } => match apply_correction(st, &platform, &conversation_id, action) {
            Ok((_correction, ops)) => {
                let learned_aliases = u32::try_from(
                    ops.iter()
                        .filter(|op| matches!(op, braid_store::WriteOp::RememberAlias { .. }))
                        .count(),
                )
                .unwrap_or(u32::MAX);
                send_store_batch(st, effects, ops).await;
                let _ = reply.send(Ok(braid_proto::v2::LearningCorrectResult {
                    applied: true,
                    learned_aliases,
                }));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        RegistryMsg::CorrectionRemove {
            platform,
            conversation_id,
            reply,
        } => match apply_correction_remove(st, &platform, &conversation_id) {
            Ok((removed, ops)) => {
                send_store_batch(st, effects, ops).await;
                let _ = reply.send(Ok(braid_proto::v2::LearningUnpinResult { removed }));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        RegistryMsg::LearningList { reply } => {
            let _ = reply.send(Ok(braid_proto::v2::LearningListResult {
                corrections: st.corrections.iter().cloned().collect(),
                aliases: st.learned_aliases.entries().cloned().collect(),
            }));
        }
        RegistryMsg::LearningAliasRemove { alias, reply } => match apply_alias_remove(st, &alias) {
            Ok((removed, ops)) => {
                send_store_batch(st, effects, ops).await;
                let _ = reply.send(Ok(braid_proto::v2::LearningAliasRemoveResult { removed }));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        RegistryMsg::LearningReset { reply } => {
            let (corrections, aliases, ops) = apply_learning_reset(st);
            send_store_batch(st, effects, ops).await;
            let _ = reply.send(Ok(braid_proto::v2::LearningResetResult {
                corrections_cleared: u32::try_from(corrections).unwrap_or(u32::MAX),
                aliases_cleared: u32::try_from(aliases).unwrap_or(u32::MAX),
            }));
        }
        RegistryMsg::LearningExport { reply } => {
            let _ = reply.send(Ok(learning_export(st)));
        }
        RegistryMsg::LearningImport { document, reply } => {
            match apply_learning_import(st, &document) {
                Ok((corrections, aliases, projects)) => {
                    let _ = reply.send(Ok(braid_proto::v2::LearningImportResult {
                        corrections: u32::try_from(corrections).unwrap_or(u32::MAX),
                        aliases: u32::try_from(aliases).unwrap_or(u32::MAX),
                        projects: u32::try_from(projects).unwrap_or(u32::MAX),
                    }));
                }
                Err(err) => {
                    let _ = reply.send(Err(err));
                }
            }
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}

/// Emits the durable mirror ops as one fire-and-forget store batch (the
/// `registry_projects.rs` helper shape; INV-01 keeps the actor I/O-free).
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
