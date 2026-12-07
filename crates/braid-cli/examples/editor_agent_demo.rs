//! The M58 editor-agent demo (`docs/milestones/M58.md`): the two new seams
//! end to end, offline and deterministic —
//!
//! 1. **ACP bridge mapping (T1)** — a scripted Agent Client Protocol
//!    conversation (the lines a real editor-embedded agent emits) is
//!    translated onto `asp.report` states through
//!    [`braid_cli::acp_bridge::handle_message`].
//! 2. **Accessibility-title fallback (T3)** — the window titles the
//!    favorite editor exposes when *no* companion is installed are mapped
//!    onto the cockpit status grammar through
//!    [`braid_daemon::editor_agents`].
//!
//! Run it: `cargo run -p braid-cli --example editor_agent_demo`

use braid_cli::acp_bridge::{handle_message, map_session_update, map_stop_reason};
use braid_daemon::editor_agents::{agent_status_from_title, editor_fallback};
use braid_platform::EditorWindowDetails;
use std::path::PathBuf;

fn main() {
    println!("== M58 T1: an ACP session mapped onto asp.report ==");
    let conversation = [
        // The bridge outbound (what `braid agent acp-bridge` writes):
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}"#,
        // The agent answers with the session id, then streams a turn:
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"acp-sess-9"}}"#,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-9","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"patching…"}}}}"#,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-9","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit main.rs"}}}"#,
        // The agent asks for permission — the bridge rejects, never allows:
        r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"acp-sess-9","options":[{"optionId":"deny","kind":"reject_once","name":"Reject"}]}}"#,
        // The turn ends:
        r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
    ];
    let mut session = None;
    for line in conversation {
        for action in handle_message(&mut session, line) {
            println!("  {action:?}");
        }
    }
    println!(
        "  (update variants map as: {:?} → Working; stop reasons end_turn/refusal → {:?}/{:?})",
        ["agent_message_chunk", "tool_call", "plan"],
        map_stop_reason("end_turn"),
        map_stop_reason("refusal")
    );
    println!(
        "  (a tool_call_update maps to {:?} — the cockpit's working indicator, M58 A2)",
        map_session_update("tool_call_update")
    );

    println!();
    println!("== M58 T3: Accessibility-title fallback (no companion installed) ==");
    let windows = vec![
        EditorWindowDetails {
            repo_path: PathBuf::from("/repos/alpha"),
            title: "⏺ Cursor Agent — alpha".to_string(),
        },
        EditorWindowDetails {
            repo_path: PathBuf::from("/repos/beta"),
            title: "⚠ Copilot Chat — permission requested — beta".to_string(),
        },
        EditorWindowDetails {
            repo_path: PathBuf::from("/repos/gamma"),
            title: "main.rs — gamma — Cursor".to_string(),
        },
    ];
    for window in &windows {
        let fallback = editor_fallback(&windows, &window.repo_path);
        println!(
            "  {:<14} present={:?} status={:?} (title → {:?})",
            window.repo_path.display(),
            fallback.present,
            fallback.status,
            agent_status_from_title(&window.title)
        );
    }
}
