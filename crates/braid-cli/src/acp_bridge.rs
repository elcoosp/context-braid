//! The ACP bridge (M58 T1, `docs/milestones/M58.md`,
//! `docs/adr/0011-editor-companion-asp-acp.md`): a minimal Agent Client
//! Protocol (ACP) client-bridge. It spawns an ACP-speaking agent over
//! stdio (newline-delimited JSON-RPC), drives one prompt turn, translates
//! the agent's session updates onto the ASP state grammar
//! (`asp.report`), and answers the two editor-agent request kinds it can
//! serve without ever granting the agent anything:
//!
//! - `session/request_permission` is answered with a **rejection** (the
//!   first `reject` option the agent offered) and surfaced as
//!   `NeedsAttention` — the bridge never auto-approves (INV-11/INV-12).
//! - `fs/*` / `terminal/*` requests are answered with a JSON-RPC error —
//!   the bridge is a headless reporter, not a filesystem proxy.
//!
//! The mapping is pure ([`handle_message`]); the runtime loop only wires
//! stdio and the daemon socket (INV-01: no blocking work off a runtime).

use crate::query::DaemonClient;
use braid_proto::v2::{AspReportParams, AspReportResult, AspState};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// What one inbound ACP line asks the bridge to do (pure; one line never
/// produces contradictory actions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeAction {
    /// A result carried the ACP session id — remember it for reports.
    SessionId(String),
    /// Report one ASP state for the ACP session (the cockpit's M58 A2
    /// working indicator).
    Report { session_id: String, state: AspState },
    /// Write this JSON-RPC line back to the agent (permission rejection or
    /// an error answer).
    Reply(String),
    /// The session is addressable — send the `session/prompt` request.
    Prompt { session_id: String },
    /// The prompt response arrived — the turn is over.
    StopTurn,
}

/// Maps one ACP `session/update` variant onto the ASP grammar
/// (`docs/adr/0011-editor-companion-asp-acp.md` §mapping): everything the
/// agent emits during a turn is *Working*; the turn's outcome arrives
/// through the prompt response ([`map_stop_reason`]). `None` for variants
/// that carry no state signal (`availableCommands`, `currentModeUpdate`).
#[must_use]
pub fn map_session_update(variant: &str) -> Option<AspState> {
    match variant {
        "agent_message_chunk"
        | "agent_thought_chunk"
        | "tool_call"
        | "tool_call_update"
        | "plan" => Some(AspState::Working),
        _ => None,
    }
}

/// Maps the ACP prompt stop reason onto the ASP grammar: `end_turn` is the
/// happy *Completed*; a refusal or a budget stop needs the user;
/// user-driven cancellation is honestly *Idle* — never a fabricated
/// success (INV-15).
#[must_use]
pub fn map_stop_reason(stop: &str) -> AspState {
    match stop {
        "end_turn" => AspState::Completed,
        "refusal" | "max_tokens" | "max_turn_requests" => AspState::NeedsAttention,
        _ => AspState::Idle,
    }
}

/// Builds the JSON-RPC error answer for an editor-side request the bridge
/// does not serve (`fs/*`, `terminal/*`): the agent sees a clean
/// method-not-found instead of a hang.
#[must_use]
pub fn rpc_error_answer(line: &str, message: &str) -> Option<String> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg.get("id")?;
    Some(
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": message },
        })
        .to_string(),
    )
}

/// Builds the permission rejection answer (M58 T1 guardrail): the first
/// option whose kind starts with `reject` is chosen so the agent learns
/// *why*; without one, a bare `reject_once`. The bridge never auto-approves
/// (INV-12).
#[must_use]
pub fn reject_permission_answer(line: &str) -> Option<String> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg.get("id")?;
    let options = msg
        .pointer("/params/options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let reject_id = options.iter().find_map(|option| {
        let kind = option.get("kind").and_then(Value::as_str)?;
        kind.starts_with("reject")
            .then(|| option.get("optionId").cloned())
            .flatten()
    });
    let outcome = reject_id.map_or_else(
        || serde_json::json!({ "outcome": "reject_once" }),
        |option_id| serde_json::json!({ "outcome": "reject_once", "optionId": option_id }),
    );
    Some(
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "outcome": outcome },
        })
        .to_string(),
    )
}

/// Processes one inbound ACP line (pure). Unknown lines are ignored — the
/// bridge is tolerant of agent chatter it does not understand.
#[must_use]
pub fn handle_message(session: &mut Option<String>, line: &str) -> Vec<BridgeAction> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    if let Some(method) = msg.get("method").and_then(Value::as_str) {
        return match method {
            "session/update" => session_update_actions(session, &msg),
            "session/request_permission" => permission_actions(session, &msg),
            other if other.starts_with("fs/") || other.starts_with("terminal/") => {
                rpc_error_answer(
                    line,
                    "the ContextBraid bridge does not proxy editor filesystem or terminal access",
                )
                .map_or_else(Vec::new, |reply| vec![BridgeAction::Reply(reply)])
            }
            _ => Vec::new(),
        };
    }
    // Responses: `session/new` answers with the session id, the
    // `session/prompt` answer carries the stop reason (the turn outcome).
    if let Some(id) = msg.pointer("/result/sessionId").and_then(Value::as_str) {
        *session = Some(id.to_string());
        return vec![
            BridgeAction::SessionId(id.to_string()),
            BridgeAction::Prompt {
                session_id: id.to_string(),
            },
        ];
    }
    if let Some(stop) = msg.pointer("/result/stopReason").and_then(Value::as_str) {
        let session_id = session.clone().unwrap_or_default();
        return vec![
            BridgeAction::Report {
                session_id,
                state: map_stop_reason(stop),
            },
            BridgeAction::StopTurn,
        ];
    }
    Vec::new()
}

/// The `session/update` arm: map the variant, report under the id the
/// update carries (falling back to the tracked session id).
fn session_update_actions(session: &mut Option<String>, msg: &Value) -> Vec<BridgeAction> {
    let Some(variant) = msg
        .pointer("/params/update/sessionUpdate")
        .and_then(Value::as_str)
    else {
        return Vec::new();
    };
    let Some(state) = map_session_update(variant) else {
        return Vec::new();
    };
    let session_id = msg
        .pointer("/params/sessionId")
        .and_then(Value::as_str)
        .or(session.as_deref())
        .unwrap_or_default()
        .to_string();
    if session.is_none() && !session_id.is_empty() {
        *session = Some(session_id.clone());
    }
    vec![BridgeAction::Report { session_id, state }]
}

/// The permission arm: surface the attention need and answer with the
/// rejection — the agent is never granted anything by the bridge (INV-12).
fn permission_actions(session: &mut Option<String>, msg: &Value) -> Vec<BridgeAction> {
    let session_id = msg
        .pointer("/params/sessionId")
        .and_then(Value::as_str)
        .or(session.as_deref())
        .unwrap_or_default()
        .to_string();
    if session.is_none() && !session_id.is_empty() {
        *session = Some(session_id.clone());
    }
    let mut actions = Vec::new();
    if !session_id.is_empty() {
        actions.push(BridgeAction::Report {
            session_id: session_id.clone(),
            state: AspState::NeedsAttention,
        });
    }
    if let Some(reply) = reject_permission_answer(&msg.to_string()) {
        actions.push(BridgeAction::Reply(reply));
    }
    actions
}

/// One bridge invocation's outcome: how many reports reached the daemon
/// and which ACP session the turn drove.
#[derive(Debug, Clone, Default)]
pub struct BridgeTurns {
    /// Successful `asp.report` deliveries (best-effort: a daemon that is
    /// absent or refusing never breaks the agent, the M55 T4 posture).
    pub reports: usize,
    /// The ACP session id the turn drove, when the agent answered.
    pub session_id: Option<String>,
}

/// The bridge invocation knobs (`braid agent acp-bridge`).
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    /// The agent id the reports carry (e.g. `claude-code-acp`).
    pub agent_id: String,
    /// The repository hint the reports carry.
    pub repo: Option<String>,
    /// The working-directory hint the reports carry.
    pub cwd: Option<String>,
    /// The daemon socket the reports ride.
    pub socket: PathBuf,
    /// The ACP agent command (argv) to spawn.
    pub command: Vec<String>,
}

/// Drives one ACP turn against `config.command` (M58 T1): spawn →
/// initialize → session/new → prompt → translate updates → answer
/// requests → stop on the prompt response. The agent is never left with
/// unanswered JSON-RPC requests, and its failure never fails the caller's
/// process — the bridge returns what it observed.
///
/// # Errors
///
/// Returns an error only when the agent cannot be spawned or its stdio
/// breaks; protocol-level refusals end the turn honestly.
pub async fn run_bridge(config: BridgeConfig) -> anyhow::Result<BridgeTurns> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn write_line(stdin: &mut tokio::process::ChildStdin, line: &str) -> std::io::Result<()> {
        stdin.write_all(format!("{line}\n").as_bytes()).await
    }

    let Some(exe) = config.command.first() else {
        anyhow::bail!("acp-bridge needs an agent command to spawn");
    };
    let mut child = tokio::process::Command::new(exe)
        .args(config.command.iter().skip(1))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("the agent closed stdin before the turn"))?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("the agent closed stdout before the turn"))?,
    );

    let mut session: Option<String> = None;
    let mut turns = BridgeTurns::default();
    write_line(&mut stdin, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}"#).await?;
    write_line(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":null,"mcpServers":[]}}"#,
    )
    .await?;

    let mut line = String::new();
    loop {
        line.clear();
        // A thinking agent may stay silent for minutes — the bridge waits
        // for lines or end-of-stream, never kills a live turn.
        let read = stdout.read_line(&mut line).await?;
        if read == 0 {
            break; // the agent exited
        }
        let mut stopped = false;
        for action in handle_message(&mut session, line.trim_end()) {
            match action {
                BridgeAction::SessionId(id) => turns.session_id = Some(id),
                BridgeAction::Prompt { session_id } => {
                    let request = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "session/prompt",
                        "params": {
                            "sessionId": session_id,
                            "prompt": [
                                { "type": "text", "text": "ContextBraid bridge turn" }
                            ],
                        },
                    });
                    write_line(&mut stdin, &request.to_string()).await?;
                }
                BridgeAction::Report { session_id, state } => {
                    if report_to_daemon(&config, &session_id, state) {
                        turns.reports += 1;
                    }
                }
                BridgeAction::Reply(reply) => write_line(&mut stdin, &reply).await?,
                BridgeAction::StopTurn => {
                    stopped = true;
                }
            }
        }
        if stopped {
            // One turn per invocation: end the agent's stdin stream so the
            // process sees an orderly end-of-input and exits. tokio's
            // `AsyncWrite::shutdown` only flushes a `ChildStdin` — the pipe
            // stays open — so the EOF the agent waits for needs the drop.
            drop(stdin);
            break;
        }
    }
    // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
    let _ = child.wait().await;
    Ok(turns)
}

/// Delivers one report to the daemon (best-effort, M55 T4 posture: an
/// absent or refusing daemon is a silent skip — the agent never notices).
fn report_to_daemon(config: &BridgeConfig, session_id: &str, state: AspState) -> bool {
    if session_id.is_empty() {
        return false;
    }
    let params = AspReportParams {
        state,
        agent: config.agent_id.clone(),
        session_id: session_id.to_string(),
        repo: config.repo.clone(),
        cwd: config.cwd.clone(),
        title: None,
        progress: None,
        url: None,
        branch: None,
        focused: None,
    };
    deliver(&config.socket, &params).is_some()
}

/// One best-effort delivery over a fresh daemon connection (the hook
/// convention — M55 T4: connect failures are a clean skip).
fn deliver(socket: &Path, params: &AspReportParams) -> Option<AspReportResult> {
    let mut client = DaemonClient::connect(socket).ok()?;
    client
        .request::<AspReportParams, AspReportResult>("asp.report", params)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{BridgeAction, handle_message, map_session_update, map_stop_reason};
    use braid_proto::v2::AspState;

    /// The ACP session-update variants the cockpit reads as *Working*.
    #[test]
    fn m58_session_updates_map_to_working() {
        for variant in [
            "agent_message_chunk",
            "agent_thought_chunk",
            "tool_call",
            "tool_call_update",
            "plan",
        ] {
            assert_eq!(
                map_session_update(variant),
                Some(AspState::Working),
                "{variant} is a working signal"
            );
        }
        assert_eq!(map_session_update("availableCommands"), None);
        assert_eq!(map_session_update("currentModeUpdate"), None);
    }

    /// The stop reasons map honestly: `end_turn` completed, budget/refusal
    /// need attention, cancellation stays idle (INV-15).
    #[test]
    fn m58_stop_reasons_map_honestly() {
        assert_eq!(map_stop_reason("end_turn"), AspState::Completed);
        assert_eq!(map_stop_reason("refusal"), AspState::NeedsAttention);
        assert_eq!(map_stop_reason("max_tokens"), AspState::NeedsAttention);
        assert_eq!(map_stop_reason("cancelled"), AspState::Idle);
    }

    /// `session/new` answers with the session id and prompts the turn; a
    /// session update reports *Working* under the id the update carries.
    #[test]
    fn m58_session_new_and_updates_drive_reports() {
        let mut session = None;
        let actions = handle_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"acp-sess-1"}}"#,
        );
        assert_eq!(session.as_deref(), Some("acp-sess-1"));
        assert!(
            actions.contains(&BridgeAction::Prompt {
                session_id: "acp-sess-1".to_string(),
            }),
            "the turn is prompted once the session is known: {actions:?}"
        );

        let actions = handle_message(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit main.rs"}}}"#,
        );
        assert_eq!(
            actions,
            vec![BridgeAction::Report {
                session_id: "acp-sess-1".to_string(),
                state: AspState::Working,
            }],
            "a tool call is the working indicator (A2)"
        );
    }

    /// A permission request is answered with a rejection (never an allow,
    /// INV-12) and surfaced as `NeedsAttention`.
    #[test]
    fn m58_permission_requests_are_rejected_not_allowed() {
        let mut session = Some("acp-sess-1".to_string());
        let actions = handle_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"acp-sess-1","options":[{"optionId":"allow","kind":"allow_once","name":"Allow"},{"optionId":"deny","kind":"reject_once","name":"Reject"}]}}"#,
        );
        assert!(
            actions.contains(&BridgeAction::Report {
                session_id: "acp-sess-1".to_string(),
                state: AspState::NeedsAttention,
            }),
            "the attention need surfaces: {actions:?}"
        );
        let BridgeAction::Reply(reply) = actions
            .iter()
            .find(|action| matches!(action, BridgeAction::Reply(_)))
            .expect("a rejection reply is written")
        else {
            unreachable!();
        };
        assert!(reply.contains("reject_once"), "{reply}");
        assert!(
            reply.contains("deny"),
            "the agent's own reject option id is echoed: {reply}"
        );
        assert!(!reply.contains("allow_once"), "never auto-allow: {reply}");
    }

    /// Filesystem and terminal requests are refused with a JSON-RPC error —
    /// the bridge is not a filesystem proxy (INV-11).
    #[test]
    fn m58_fs_requests_get_method_not_found() {
        let mut session = Some("acp-sess-1".to_string());
        let actions = handle_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":8,"method":"fs/write_text_file","params":{}}"#,
        );
        let BridgeAction::Reply(reply) = &actions[0] else {
            unreachable!("the fs request is answered");
        };
        assert!(reply.contains("-32601"), "{reply}");
        assert!(reply.contains("does not proxy"), "{reply}");
    }

    /// The prompt response ends the turn with the honest state and the
    /// stop action; unknown lines are ignored.
    #[test]
    fn m58_stop_response_ends_the_turn_and_junk_is_ignored() {
        let mut session = Some("acp-sess-1".to_string());
        let actions = handle_message(
            &mut session,
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
        );
        assert_eq!(
            actions[0],
            BridgeAction::Report {
                session_id: "acp-sess-1".to_string(),
                state: AspState::Completed,
            }
        );
        assert_eq!(actions[1], BridgeAction::StopTurn);

        assert_eq!(handle_message(&mut session, "not json"), []);
        assert_eq!(
            handle_message(
                &mut session,
                r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"currentModeUpdate"}}}"#
            ),
            []
        );
    }
}
