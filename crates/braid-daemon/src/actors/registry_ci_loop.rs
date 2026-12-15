//! The M182 registry arm (`docs/milestones/M182.md`): the `ci_loop.*`
//! message processing — status, bind, confirm, stop, resume. Mechanical
//! M1 A3 split: one theme per file, the same convention as
//! `registry_projects.rs` / `registry_sessions.rs`; the public paths stay
//! through `actors/registry.rs`.
//!
//! The confirm's delivery transport (A1: "inserted into the mock agent
//! composer after confirmation") is the [`CollectingComposerSink`] plus
//! the §7 command push: the sink accepts the pack (the loop's contract),
//! and the arm pushes one `browser_command` with the `deliver_context`
//! action to the bound target — the M146 seam's daemon trigger (the
//! extension's worker/content half performs the composer insertion,
//! `composer_delivery.ts`). A bind without a routable tab identity skips
//! the push and answers `no_push_target` (INV-15: honest state, never a
//! fabricated push).

use crate::actors::registry::RegistryMsg;
use crate::ci_loop::ComposerSink;
use crate::ci_loop_service::{CiLoopConfirmError, CiLoopTarget};
use crate::state::DaemonState;
use braid_proto::v2::CiLoopStatusResult;
use tokio::sync::mpsc;

/// The bounded bind-target map cap (INV-13) — mirrors the service's
/// pending-proposal cap; past it the map resets (the worst case is a
/// re-bind, never a lost loop).
const TARGETS_CAP: usize = 256;

/// The daemon's confirm sink (A1): records the pack the loop delivered so
/// the arm can push it to the bound target. `last_insert_ok` is true once
/// a pack was accepted — the [`ComposerSink`] contract the engine's
/// metrics ledger reads.
pub(crate) struct CollectingComposerSink {
    /// The `(session_id, pack_json)` pairs confirmed this pass, oldest
    /// first.
    packs: Vec<(String, String)>,
}

impl CollectingComposerSink {
    pub(crate) fn new() -> Self {
        Self { packs: Vec::new() }
    }

    /// Takes the collected packs (the push input).
    pub(crate) fn take(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.packs)
    }
}

impl ComposerSink for CollectingComposerSink {
    fn insert_pack(&mut self, session_id: &str, context: &braid_model::ci_loop::CiFailureContext) {
        // The pack rides the push as compact JSON (the context the M146
        // half inserts into the composer; INV-11: data, never executed).
        let pack = serde_json::json!({
            "branch": context.branch,
            "head_sha": context.head_sha,
            "failing_checks": context.failing_checks,
            "diff_excerpt": context.diff_excerpt,
            "error_excerpt": context.error_excerpt,
        });
        self.packs.push((session_id.to_string(), pack.to_string()));
    }

    fn last_insert_ok(&self) -> bool {
        !self.packs.is_empty()
    }
}

/// Builds the §7 `deliver_context` command envelope for one confirmed
/// pack (the same JSON shape the focus commands ride; the pack text is an
/// additive field the shim forwards verbatim).
pub(crate) fn deliver_context_command(
    target: &CiLoopTarget,
    session_id: &str,
    pack_json: &str,
) -> serde_json::Value {
    serde_json::json!({
        "type": "browser_command",
        "browser": target.browser,
        "profile_id": target.profile_id,
        "commands": [{
            "action": "deliver_context",
            "profile_id": target.profile_id,
            "window_id": target.window_id,
            "tab_id": target.tab_id,
            "session_id": session_id,
            "text": pack_json,
        }]
    })
}

/// Routes the five M182 `ci_loop.*` messages (the registry dispatch's
/// arm). Every reply carries `Result<_, String>` so the connection layer
/// keeps serving (M0 H-020).
pub(crate) async fn process_ci_loop_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    effects: &mpsc::Sender<crate::actors::effects::Effect>,
) {
    match msg {
        RegistryMsg::CiLoopStatus { branch, reply } => {
            let now = st.platform.clock.now_millis();
            let status = st.ci_loop.status(&branch, now);
            let _ = reply.send(Ok(CiLoopStatusResult {
                branch: status.branch,
                decision: crate::ci_loop_service::decision_wire(&status.decision).to_string(),
                attempts: status.attempts,
                cooldown_remaining_ms: status.cooldown_remaining_ms,
                proposed: status.proposed,
                session_id: status.session_id,
                preview: status.preview,
            }));
        }
        RegistryMsg::CiLoopBind { params, reply } => {
            if !params.fields_bounded() {
                let _ = reply.send(Err(
                    "E3004: ci_loop.bind params exceed the field budgets".into()
                ));
                return;
            }
            st.ci_loop.bind(&params.branch, &params.session_id);
            let target = CiLoopTarget {
                session_id: params.session_id.clone(),
                browser: params.browser.clone(),
                profile_id: params.profile_id.clone(),
                window_id: params.window_id,
                tab_id: params.tab_id,
            };
            if st.ci_loop_targets.len() > TARGETS_CAP {
                st.ci_loop_targets.clear(); // INV-13: bounded, deterministic reset
            }
            st.ci_loop_targets.insert(params.branch.clone(), target);
            let _ = reply.send(Ok(()));
        }
        RegistryMsg::CiLoopConfirm { branch, reply } => {
            let now = st.platform.clock.now_millis();
            let mut sink = CollectingComposerSink::new();
            match st.ci_loop.confirm(&branch, &mut sink, now) {
                Ok(outcome) => {
                    // Push every confirmed pack to its bound target (the
                    // §7 `deliver_context` command); a bind without a
                    // routable tab identity answers `no_push_target`
                    // honestly instead of fabricating a push.
                    let mut note = String::new();
                    let packs = sink.take();
                    for (session_id, pack_json) in &packs {
                        let Some(target) = st.ci_loop_targets.get(&branch) else {
                            note = "no_push_target".to_string();
                            continue;
                        };
                        if !target.routable() {
                            note = "no_push_target".to_string();
                            continue;
                        }
                        let json = deliver_context_command(target, session_id, pack_json);
                        if let Ok(line) = serde_json::to_string(&json) {
                            let _ = effects
                                .send(crate::actors::effects::Effect::PushJson(line))
                                .await;
                            note.clear();
                        }
                    }
                    let _ = reply.send(Ok(braid_proto::v2::CiLoopConfirmResult {
                        delivered: outcome.delivered,
                        branch: outcome.branch,
                        session_id: outcome.session_id,
                        attempt: outcome.attempt,
                        note,
                    }));
                }
                Err(CiLoopConfirmError::NoPendingProposal) => {
                    // INV-15: an honest coded error, never a fabricated
                    // delivery (the E3xxx validation family: no pending
                    // proposal is a client-side state mismatch).
                    let _ = reply.send(Err(
                        "E3004: no pending ci_loop proposal for this branch".into()
                    ));
                }
            }
        }
        RegistryMsg::CiLoopStop { branch, reply } => {
            st.ci_loop.stop(&branch);
            let _ = reply.send(Ok(()));
        }
        RegistryMsg::CiLoopResume { branch, reply } => {
            st.ci_loop.resume(&branch);
            let _ = reply.send(Ok(()));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The push envelope carries the routing identity and the pack text
    /// (the §7 command shape; the shim forwards it verbatim).
    #[test]
    fn deliver_context_command_carries_target_and_pack() {
        let target = CiLoopTarget {
            session_id: "session:s1@claude".to_string(),
            browser: "brave".to_string(),
            profile_id: "default".to_string(),
            window_id: 301,
            tab_id: 402,
        };
        let command =
            deliver_context_command(&target, "session:s1@claude", "{\"branch\":\"feat/x\"}");
        assert_eq!(command["type"], "browser_command");
        assert_eq!(command["browser"], "brave");
        assert_eq!(command["commands"][0]["action"], "deliver_context");
        assert_eq!(command["commands"][0]["window_id"], 301);
        assert_eq!(command["commands"][0]["tab_id"], 402);
        assert_eq!(command["commands"][0]["session_id"], "session:s1@claude");
        assert_eq!(command["commands"][0]["text"], "{\"branch\":\"feat/x\"}");
    }

    /// The sink records the pack JSON with the session identity and
    /// reports honest acceptance (the A1 contract the metrics read).
    #[test]
    fn collecting_sink_records_the_pack() {
        let mut sink = CollectingComposerSink::new();
        assert!(!sink.last_insert_ok(), "empty sink refused nothing yet");
        let context = braid_model::ci_loop::CiFailureContext::new(
            "feat/x",
            "abc123",
            vec![braid_model::ci_loop::FailedCheck::new(
                "tests",
                "https://ci/1",
            )],
            "",
            "",
        );
        sink.insert_pack("session:s1@claude", &context);
        assert!(sink.last_insert_ok(), "the pack was accepted");
        let packs = sink.take();
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].0, "session:s1@claude");
        assert!(packs[0].1.contains("feat/x"));
    }
}
