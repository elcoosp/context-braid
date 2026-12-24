//! The M72 session message arms (mechanical split from
//! `actors/registry.rs` to keep the source-file budget;
//! `docs/milestones/M72.md`): the process-signal derivation (T1), the
//! `session.list/get/archive` lifecycle (T4) and the snapshot seam the
//! dashboard refresh actor consumes (A3).

use crate::actors::effects::Effect;
use crate::actors::registry::RegistryMsg;
use crate::state::DaemonState;
use braid_proto::v2::SessionSummary;
use tokio::sync::mpsc;

/// Maps the registry summary onto the wire DTO (A3: the uniform shape).
#[must_use]
pub fn session_summary_dto(summary: &crate::agent_sessions::SessionSummary) -> SessionSummary {
    SessionSummary {
        id: summary.id.clone(),
        kind: summary.kind,
        agent_id: summary.agent_id.clone(),
        profile: summary.profile.clone(),
        conversation_id: summary.conversation_id.clone(),
        repo: summary.repo.clone(),
        title: summary.title.clone(),
        started_at_ms: summary.started_at_ms,
        last_activity_ms: summary.last_activity_ms,
        status: summary.status,
        turn_count: u32::try_from(summary.turn_count).unwrap_or(u32::MAX),
        artifact_count: summary.artifact_count,
        archived: summary.archived,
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

/// The M72 `RegistryMsg::Session*` arms: the process-signal derivation,
/// the lifecycle reads/mutations and the snapshot pull.
pub(crate) async fn process_session_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<Effect>,
) {
    match msg {
        RegistryMsg::SessionProcessObserved {
            agent_id,
            pid,
            repo,
            title,
            at_ms,
        } => {
            // M72 T1: the process-signal derivation — one CLI session per
            // agent process run; the repo hint (git root of the cwd) binds
            // it like an ASP location hint.
            let repo_hint = repo
                .as_deref()
                .map(|path| path.to_string_lossy().into_owned());
            if let Some(record) = st.session_registry.observe_cli_process(
                &agent_id,
                pid,
                repo_hint.as_deref(),
                title.as_deref(),
                at_ms,
            ) {
                match crate::agent_sessions::session_upsert_op(record) {
                    Ok(op) => send_store_batch(st, effects, vec![op]).await,
                    Err(err) => tracing::warn!("cli session mirror op failed: {err}"),
                }
            }
        }
        RegistryMsg::SessionList {
            kind,
            status,
            reply,
        } => {
            let sessions: Vec<SessionSummary> = st
                .session_registry
                .list(kind.as_deref(), status.as_deref())
                .iter()
                .map(session_summary_dto)
                .collect();
            let _ = reply.send(Ok(sessions));
        }
        RegistryMsg::SessionGet { id, reply } => {
            let session = st
                .session_registry
                .summary(&id)
                .as_ref()
                .map(session_summary_dto);
            let _ = reply.send(Ok(session));
        }
        RegistryMsg::SessionArchive { id, reply } => {
            let now = st.platform.clock.now_millis();
            let archived = st.session_registry.archive(&id, now);
            if archived {
                // M115 T1 (`docs/milestones/M115.md`): the session-end
                // trigger — the archived session's live banners withdraw
                // (`session_end` reason).
                crate::notification_lifecycle::withdraw_for_session(st, &id);
                // M116 T1 (`docs/milestones/M116.md`): the same event
                // auto-resolves the session's live attention items — the
                // session ended, the queue entries are done.
                let ops = crate::attention_inbox::resolve_for_session(st, &id, now);
                send_store_batch(st, effects, ops).await;
                if let Some(op) = st.session_registry.summary_mut(&id).and_then(|record| {
                    let cloned = record.clone();
                    crate::agent_sessions::session_upsert_op(&cloned).ok()
                }) {
                    // The archived record persists through the mirror (T4):
                    // the model document round-trips with the terminal state.
                    send_store_batch(st, effects, vec![op]).await;
                }
            }
            let _ = reply.send(Ok(archived));
        }
        RegistryMsg::SessionTimeline { id, limit, reply } => {
            // M95 T1 (`docs/milestones/M95.md`): the bounded timeline —
            // the completed ring (newest last, the record's order) paged
            // from the tail, plus the in-flight turn. Unknown ids answer
            // empty honestly (INV-15), never a fabricated history.
            let timeline = match st.session_registry.record(&id) {
                None => braid_proto::v2::SessionTimelineResult {
                    turns: Vec::new(),
                    open_turn: None,
                    ring_cap: u32::try_from(braid_model::session_identity::SESSION_TURNS_CAP)
                        .unwrap_or(u32::MAX),
                },
                Some(record) => {
                    let cap = usize::try_from(
                        limit.unwrap_or(
                            u32::try_from(braid_model::session_identity::SESSION_TURNS_CAP)
                                .unwrap_or(u32::MAX),
                        ),
                    )
                    .unwrap_or(braid_model::session_identity::SESSION_TURNS_CAP)
                    .min(braid_model::session_identity::SESSION_TURNS_CAP);
                    let turns: Vec<braid_proto::v2::TimelineTurnDto> = record
                        .turns
                        .iter()
                        .rev()
                        .take(cap)
                        .rev()
                        .map(|turn| braid_proto::v2::TimelineTurnDto {
                            turn_id: turn.turn_id.clone(),
                            at_ms: turn.at_ms,
                            duration_ms: turn.duration_ms,
                            status: "completed".to_string(),
                        })
                        .collect();
                    let open_turn =
                        record
                            .open_turn
                            .as_ref()
                            .map(|turn| braid_proto::v2::TimelineTurnDto {
                                turn_id: turn.turn_id.clone(),
                                at_ms: turn.at_ms,
                                duration_ms: turn.duration_ms,
                                status: "working".to_string(),
                            });
                    braid_proto::v2::SessionTimelineResult {
                        turns,
                        open_turn,
                        ring_cap: u32::try_from(braid_model::session_identity::SESSION_TURNS_CAP)
                            .unwrap_or(u32::MAX),
                    }
                }
            };
            let _ = reply.send(Ok(timeline));
        }
        RegistryMsg::SessionsSnapshot { reply } => {
            let sessions: Vec<SessionSummary> = st
                .session_registry
                .list(None, None)
                .iter()
                .map(session_summary_dto)
                .collect();
            let _ = reply.send(sessions);
        }
        // Unreachable: `process_msg` routes exactly these variants here.
        _ => {}
    }
}
