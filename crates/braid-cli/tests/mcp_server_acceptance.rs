//! M196 — MCP server (`docs/milestones/M196.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M196 T1** — "`braid mcp` stdio (and local HTTP-over-UDS bridge)
//!   implementing tools (`list_workspaces`, `get_session_status`,
//!   `build_context_pack`, `list_artifacts`, `focus_workspace`) and
//!   resources; read-only by default."
//!   (see `a1_standard_clients_list_and_call_tools`,
//!   `t1_stdio_transport_serves_a_full_transcript`,
//!   `t1_http_over_uds_bridge_serves_post`, `t1_resources_list_and_read`)
//! - **M196 A1** — "Standard MCP clients can list and call tools;
//!   write-capable tools require explicit user enablement."
//!   (see `a1_standard_clients_list_and_call_tools`,
//!   `a1_write_tool_requires_explicit_enablement`)
//! - **M196 A2** — "Every call is audited and visible in the UI."
//!   (see `a2_every_call_is_audited`)
//! - **M196 T2** — "Permission model: per-client allowlists, per-tool
//!   consent prompts, audit log; rate limits."
//!   (see `t2_per_client_allowlist`, `t2_rate_limit`,
//!   `a1_write_tool_requires_explicit_enablement`, `a2_every_call_is_audited`)
//!
//! The tools run against the [`FakeBackend`] (deterministic, no daemon)
//! and, for the registry-backed tools, against an in-process daemon built
//! on the [`FakePlatform`](braid_platform::FakePlatform) — the M24
//! deterministic-test-infrastructure pattern this suite shares with
//! `cli_acceptance.rs`.

use anyhow::Result;
use braid_cli::mcp_server::{
    ArtifactSummary, ClientSession, McpBackend, McpServer, McpServerConfig, McpToolError,
    SessionStatusSummary, WorkspaceSummary,
};
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The five plan-named tools (T1) as the server advertises them.
const PLAN_TOOLS: [&str; 5] = [
    "list_workspaces",
    "get_session_status",
    "build_context_pack",
    "list_artifacts",
    "focus_workspace",
];

/// A deterministic backend: two workspaces, one session, one artifact, a
/// fixed pack text. `focus_calls` records write invocations so the
/// enablement test can prove the tool only runs when allowed.
#[derive(Default)]
struct FakeBackend {
    focus_calls: Mutex<Vec<String>>,
}

impl McpBackend for FakeBackend {
    fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, McpToolError> {
        Ok(vec![
            WorkspaceSummary {
                repo_name: "context-braid".to_string(),
                repo_path: "/code/context-braid".to_string(),
                git_branch: "main".to_string(),
                dirty_files: 2,
                sessions: 1,
            },
            WorkspaceSummary {
                repo_name: "side-project".to_string(),
                repo_path: "/code/side-project".to_string(),
                git_branch: "develop".to_string(),
                dirty_files: 0,
                sessions: 0,
            },
        ])
    }

    fn get_session_status(&self, session_ref: &str) -> Result<SessionStatusSummary, McpToolError> {
        if session_ref == "context-braid" {
            Ok(SessionStatusSummary {
                repo_name: "context-braid".to_string(),
                tab_ref: "chromium:1:10".to_string(),
                title: "refactor: braid the context".to_string(),
                url: "https://chat.example.com/c/1".to_string(),
                status: "working".to_string(),
                updated_at_ms: 1_760_000_000_000,
                is_focused: true,
            })
        } else {
            Err(McpToolError::new(
                "not_found",
                format!("no session matches {session_ref:?}"),
            ))
        }
    }

    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError> {
        Ok(format!(
            "# Context pack: {repo_name}\n\n- `src/lib.rs` (key file)\n"
        ))
    }

    fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactSummary>, McpToolError> {
        if limit == 0 {
            return Err(McpToolError::new(
                "invalid_params",
                "limit must be positive",
            ));
        }
        Ok(vec![ArtifactSummary {
            id: "sha256-abc123".to_string(),
            kind: "archive".to_string(),
            source: "chat.example.com".to_string(),
            size_bytes: 2048,
            created_at_ms: 1_760_000_000_000,
        }])
    }

    fn focus_workspace(&self, repo_name: &str) -> Result<(), McpToolError> {
        self.focus_calls
            .lock()
            .map(|mut guard| guard.push(repo_name.to_string()))
            .map_err(|_| McpToolError::new("internal", "focus log poisoned"))?;
        Ok(())
    }

    fn read_resource(&self, uri: &str) -> Result<String, McpToolError> {
        match uri {
            "braid://workspaces" => Ok(r#"{"repos":["context-braid","side-project"]}"#.to_string()),
            _ => Err(McpToolError::new(
                "not_found",
                format!("unknown resource: {uri}"),
            )),
        }
    }
}

/// Parses one JSON-RPC reply line into a `serde_json::Value`.
fn parse_reply(line: &str) -> Result<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(line)
        .map_err(|err| anyhow::anyhow!("reply is not JSON ({err}): {line}"))?;
    Ok(value)
}

/// The `result` of a successful reply.
fn result_of(reply: &serde_json::Value) -> Result<&serde_json::Value> {
    reply
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("reply carries no result: {reply}"))
}

/// The `id` of a reply.
fn id_of(reply: &serde_json::Value) -> Result<i64> {
    reply
        .get("id")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| anyhow::anyhow!("reply carries no numeric id: {reply}"))
}

/// Builds a `tools/call` request body for `tool`.
fn call_request(id: i64, tool: &str, arguments: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{arguments}}}}}"#
    )
}

/// A handshake request announcing `client_name`.
fn initialize_request(id: i64, client_name: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"{client_name}","version":"1.0"}}}}}}"#
    )
}

/// A server wired to the fake backend with default (read-only) policy.
fn read_only_server() -> McpServer<FakeBackend> {
    McpServer::new(FakeBackend::default(), McpServerConfig::default())
}

/// Whether a reply's result is the MCP tool-error shape.
fn is_tool_error(parsed: &serde_json::Value) -> bool {
    parsed
        .get("result")
        .and_then(|result| result.get("isError"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// M196 A1 — "Standard MCP clients can list and call tools; write-capable
/// tools require explicit user enablement." The protocol half: a standard
/// initialize → tools/list → tools/call conversation over one connection
/// returns the plan's five tools and tool-shaped results.
#[test]
fn a1_standard_clients_list_and_call_tools() -> Result<()> {
    let server = read_only_server();
    let mut session = ClientSession::new();

    // The handshake replies with the server info and the negotiated version.
    let reply = server
        .handle_message(&initialize_request(1, "reference-client"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("initialize must reply"))?;
    assert_eq!(id_of(&parse_reply(&reply)?)?, 1);
    let handshake = parse_reply(&reply)?;
    let result = result_of(&handshake)?;
    assert_eq!(
        result
            .get("protocolVersion")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("handshake carries no protocolVersion"))?,
        "2024-11-05",
        "the server negotiates the client's supported protocol version"
    );
    assert!(
        result
            .get("serverInfo")
            .and_then(|info| info.get("name"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|name| name.contains("context-braid")),
        "serverInfo.name identifies the server"
    );

    // tools/list advertises exactly the plan's five tools (T1).
    let reply = server
        .handle_message(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/list must reply"))?;
    let tools = result_of(&parse_reply(&reply)?)?
        .get("tools")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("tools/list carries no tools array"))?
        .clone();
    let mut names: Vec<String> = tools
        .iter()
        .filter_map(|tool| {
            tool.get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .collect();
    names.sort();
    let mut plan = PLAN_TOOLS;
    plan.sort_unstable();
    assert_eq!(names, plan, "the five plan-named tools (T1)");
    for tool in &tools {
        assert!(
            tool.get("inputSchema")
                .is_some_and(serde_json::Value::is_object),
            "every tool declares an input schema: {tool}"
        );
        assert!(
            tool.get("description")
                .and_then(serde_json::Value::as_str)
                .is_some(),
            "every tool carries a description: {tool}"
        );
    }

    // tools/call list_workspaces returns a text content block with the
    // workspace payload.
    let reply = server
        .handle_message(&call_request(3, "list_workspaces", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let parsed = parse_reply(&reply)?;
    assert_eq!(id_of(&parsed)?, 3);
    let content = result_of(&parsed)?
        .get("content")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("tools/call carries no content array"))?;
    assert!(
        content.iter().any(|block| {
            block.get("type").and_then(serde_json::Value::as_str) == Some("text")
                && block
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|text| text.contains("context-braid"))
        }),
        "the workspace payload rides a text content block: {content:?}"
    );
    assert!(!is_tool_error(&parsed), "a successful call is not an error");
    Ok(())
}

/// M196 A1 — the enablement half: `focus_workspace` (the write-capable
/// tool) is denied by default and runs only after explicit user
/// enablement (`allow_write`), the stdio form of the T2 per-tool consent.
#[test]
fn a1_write_tool_requires_explicit_enablement() -> Result<()> {
    // Read-only by default: after a clean handshake the write tool answers
    // with an error result and the backend never sees the call.
    let server = read_only_server();
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(1, "reference-client"), &mut session);
    let reply = server
        .handle_message(
            &call_request(7, "focus_workspace", r#"{"repo":"side-project"}"#),
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let parsed = parse_reply(&reply)?;
    assert!(
        is_tool_error(&parsed),
        "the write tool is denied while read-only (A1): {parsed}"
    );
    assert_eq!(
        server.backend().focus_call_count(),
        0,
        "a denied write never reaches the backend"
    );

    // Explicit enablement lets it through.
    let enabled = McpServer::new(
        FakeBackend::default(),
        McpServerConfig {
            allow_write: true,
            ..McpServerConfig::default()
        },
    );
    let mut session = ClientSession::new();
    enabled.handle_message(&initialize_request(2, "reference-client"), &mut session);
    let reply = enabled
        .handle_message(
            &call_request(8, "focus_workspace", r#"{"repo":"side-project"}"#),
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    assert!(
        !is_tool_error(&parse_reply(&reply)?),
        "an enabled write tool succeeds"
    );
    assert_eq!(
        enabled.backend().focus_call_count(),
        1,
        "the write ran exactly once"
    );
    Ok(())
}

/// M196 A2 — "Every call is audited and visible in the UI." Every request
/// (allowed or denied) appends one JSONL audit record carrying the client,
/// method, tool and decision.
#[test]
fn a2_every_call_is_audited() -> Result<()> {
    let root = temp_root("audit")?;
    let audit_path = root.join("mcp-audit.jsonl");
    let server = McpServer::new(
        FakeBackend::default(),
        McpServerConfig {
            audit_path: Some(audit_path.clone()),
            ..McpServerConfig::default()
        },
    );
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(1, "audited-client"), &mut session);
    server.handle_message(&call_request(2, "list_workspaces", "{}"), &mut session);
    server.handle_message(
        &call_request(3, "focus_workspace", r#"{"repo":"x"}"#),
        &mut session,
    );
    server.handle_message(
        r#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"braid://workspaces"}}"#,
        &mut session,
    );

    let log = std::fs::read_to_string(&audit_path)
        .map_err(|err| anyhow::anyhow!("audit log missing ({}): {err}", audit_path.display()))?;
    let records: Vec<serde_json::Value> = log
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()
        .map_err(|err| anyhow::anyhow!("audit log is not JSONL: {err}"))?;
    assert_eq!(
        records.len(),
        4,
        "every call produced exactly one audit record"
    );
    for record in &records {
        assert!(
            record
                .get("ts_ms")
                .and_then(serde_json::Value::as_u64)
                .is_some(),
            "each record carries a timestamp: {record}"
        );
        assert!(
            record
                .get("client")
                .and_then(serde_json::Value::as_str)
                .is_some(),
            "each record names the client: {record}"
        );
        assert!(
            record
                .get("decision")
                .and_then(serde_json::Value::as_str)
                .is_some(),
            "each record carries the decision: {record}"
        );
    }
    let denied = records
        .iter()
        .find(|record| {
            record.get("tool").and_then(serde_json::Value::as_str) == Some("focus_workspace")
        })
        .ok_or_else(|| anyhow::anyhow!("the denied write call was not audited"))?;
    assert_eq!(
        denied.get("decision").and_then(serde_json::Value::as_str),
        Some("denied"),
        "denied calls are audited too (A2)"
    );
    Ok(())
}

/// M196 T2 — per-client allowlists: a client outside the configured
/// allowlist is rejected at initialize and every later call is refused.
#[test]
fn t2_per_client_allowlist() -> Result<()> {
    let server = McpServer::new(
        FakeBackend::default(),
        McpServerConfig {
            allowed_clients: vec!["claude-desktop".to_string()],
            ..McpServerConfig::default()
        },
    );
    let mut session = ClientSession::new();
    let reply = server
        .handle_message(&initialize_request(1, "unknown-agent"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("initialize must reply"))?;
    let parsed = parse_reply(&reply)?;
    assert!(
        parsed.get("error").is_some(),
        "an unlisted client is rejected at initialize: {parsed}"
    );
    let reply = server
        .handle_message(&call_request(2, "list_workspaces", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    assert!(
        parse_reply(&reply)?.get("error").is_some(),
        "a rejected client's calls are refused"
    );

    // A listed client proceeds normally.
    let mut session = ClientSession::new();
    let reply = server
        .handle_message(&initialize_request(3, "claude-desktop"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("initialize must reply"))?;
    assert!(
        parse_reply(&reply)?.get("result").is_some(),
        "a listed client is accepted"
    );
    let reply = server
        .handle_message(&call_request(4, "list_workspaces", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    assert!(
        parse_reply(&reply)?.get("result").is_some(),
        "a listed client's call succeeds"
    );
    Ok(())
}

/// M196 T2 — rate limits: beyond the configured per-minute budget the
/// server answers with a JSON-RPC server error instead of running the tool.
#[test]
fn t2_rate_limit() -> Result<()> {
    let server = McpServer::new(
        FakeBackend::default(),
        McpServerConfig {
            rate_limit_per_minute: Some(2),
            ..McpServerConfig::default()
        },
    );
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(0, "reference-client"), &mut session);
    for id in 1..=2 {
        let reply = server
            .handle_message(&call_request(id, "list_workspaces", "{}"), &mut session)
            .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
        assert!(
            parse_reply(&reply)?.get("result").is_some(),
            "calls inside the budget succeed (id {id})"
        );
    }
    let reply = server
        .handle_message(&call_request(3, "list_workspaces", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let parsed = parse_reply(&reply)?;
    let error = parsed
        .get("error")
        .ok_or_else(|| anyhow::anyhow!("the over-budget call must be an error: {parsed}"))?;
    assert_eq!(
        error.get("code").and_then(serde_json::Value::as_i64),
        Some(-32000),
        "rate limiting uses the server error code -32000"
    );
    Ok(())
}

/// M196 T1/T3 — protocol conformance details a reference client relies
/// on: notifications stay silent, `ping` answers, malformed JSON is a
/// `-32700` parse error, unknown methods are `-32601`, and unknown tools
/// answer as tool errors (never a panic).
#[test]
fn t3_protocol_conformance() -> Result<()> {
    let server = read_only_server();
    let mut session = ClientSession::new();

    assert!(
        server
            .handle_message(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &mut session,
            )
            .is_none(),
        "notifications produce no reply"
    );
    let reply = server
        .handle_message(r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#, &mut session)
        .ok_or_else(|| anyhow::anyhow!("ping must reply"))?;
    assert!(
        parse_reply(&reply)?.get("result").is_some(),
        "ping answers with an empty result"
    );

    let reply = server
        .handle_message("not json at all", &mut session)
        .ok_or_else(|| anyhow::anyhow!("a parse error must still reply"))?;
    assert_eq!(
        parse_reply(&reply)?
            .get("error")
            .and_then(|err| err.get("code"))
            .and_then(serde_json::Value::as_i64),
        Some(-32700),
        "malformed JSON is the -32700 parse error"
    );

    let reply = server
        .handle_message(
            r#"{"jsonrpc":"2.0","id":6,"method":"bogus/method"}"#,
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("unknown methods must reply"))?;
    assert_eq!(
        parse_reply(&reply)?
            .get("error")
            .and_then(|err| err.get("code"))
            .and_then(serde_json::Value::as_i64),
        Some(-32601),
        "unknown methods are the -32601 method-not-found error"
    );

    let reply = server
        .handle_message(&call_request(7, "no_such_tool", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("unknown tools must reply"))?;
    assert!(
        is_tool_error(&parse_reply(&reply)?),
        "an unknown tool is a tool-level error, not a crash"
    );

    // An uninitialized session may not call tools (the handshake precedes
    // every call per the MCP lifecycle).
    let mut fresh = ClientSession::new();
    let reply = server
        .handle_message(&call_request(8, "list_workspaces", "{}"), &mut fresh)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    assert!(
        is_tool_error(&parse_reply(&reply)?),
        "calls before initialize are refused"
    );
    Ok(())
}

/// M196 T1 — resources: `resources/list` carries the fixed catalogue and
/// `resources/read` returns the backend payload for a known URI.
#[test]
fn t1_resources_list_and_read() -> Result<()> {
    let server = read_only_server();
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(1, "reference-client"), &mut session);

    let reply = server
        .handle_message(
            r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#,
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("resources/list must reply"))?;
    let resources = result_of(&parse_reply(&reply)?)?
        .get("resources")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("resources/list carries no resources array"))?
        .clone();
    assert!(
        resources.iter().any(|res| {
            res.get("uri").and_then(serde_json::Value::as_str) == Some("braid://workspaces")
        }),
        "the workspaces resource is listed: {resources:?}"
    );

    let reply = server
        .handle_message(
            r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"braid://workspaces"}}"#,
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("resources/read must reply"))?;
    let parsed = parse_reply(&reply)?;
    let contents = result_of(&parsed)?
        .get("contents")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("resources/read carries no contents: {parsed}"))?;
    assert!(
        contents.iter().any(|block| {
            block.get("uri").and_then(serde_json::Value::as_str) == Some("braid://workspaces")
                && block
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|text| text.contains("context-braid"))
        }),
        "the resource payload rides a text contents block: {contents:?}"
    );
    Ok(())
}

/// M196 T1 — the registry-backed tools through the real daemon-backed
/// backend: `list_workspaces` and `get_session_status` surface the live
/// dashboard (in-process daemon on the [`FakePlatform`], no macOS).
#[test]
fn t1_daemon_backed_registry_tools() -> Result<()> {
    let (rt, sock, _root) = spawn_daemon_with_repo("mcp-daemon-backend")?;
    let mut client = braid_cli::query::DaemonClient::connect(&sock)?;
    client.tab_sync("chromium", vec![one_tab()])?;
    let mut deadline = 100;
    while deadline > 0 {
        if client
            .dashboard()?
            .projects
            .iter()
            .any(|project| project.repo_name == "braid-mcp-demo")
        {
            break;
        }
        deadline -= 1;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let backend = braid_cli::mcp_server::DaemonMcpBackend::connect(&sock);
    let server = McpServer::new(backend, McpServerConfig::default());
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(1, "reference-client"), &mut session);

    let reply = server
        .handle_message(&call_request(2, "list_workspaces", "{}"), &mut session)
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let text = first_text(&parse_reply(&reply)?)?;
    assert!(
        text.contains("braid-mcp-demo"),
        "the live dashboard rides the list_workspaces result: {text}"
    );

    let reply = server
        .handle_message(
            &call_request(3, "get_session_status", r#"{"session":"braid-mcp-demo"}"#),
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let text = first_text(&parse_reply(&reply)?)?;
    assert!(
        text.contains("working"),
        "the seeded session's status rides get_session_status: {text}"
    );
    drop(rt);
    Ok(())
}

/// M196 T1 — the stdio transport serves a full transcript: requests in,
/// one compact JSON-RPC reply per request, nothing for notifications.
#[test]
fn t1_stdio_transport_serves_a_full_transcript() -> Result<()> {
    let server = read_only_server();
    let transcript = format!(
        "{}\n{}\n{}\n{}\n",
        initialize_request(1, "reference-client"),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        call_request(3, "list_workspaces", "{}"),
    );
    let reader = BufReader::new(transcript.as_bytes());
    let mut sink = TranscriptSink {
        inner: std::io::Cursor::new(Vec::new()),
    };
    server.serve(reader, &mut sink)?;
    let text = String::from_utf8(sink.inner.into_inner())
        .map_err(|err| anyhow::anyhow!("stdio replies are not UTF-8: {err}"))?;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        3,
        "one reply per request, none for the notification: {text:?}"
    );
    for line in &lines {
        let parsed = parse_reply(line)?;
        assert_eq!(
            parsed.get("jsonrpc").and_then(serde_json::Value::as_str),
            Some("2.0"),
            "every reply is JSON-RPC 2.0: {line}"
        );
    }
    Ok(())
}

/// M196 T1 — the local HTTP-over-UDS bridge: a POST with a JSON-RPC body
/// gets a `200` JSON reply on the same handler; other methods are `405`.
#[test]
fn t1_http_over_uds_bridge_serves_post() -> Result<()> {
    use std::io::{Read as _, Write as _};
    let root = temp_root("uds-http")?;
    let sock_path = root.join("mcp.http.sock");
    let server = Arc::new(read_only_server());
    let listener = std::os::unix::net::UnixListener::bind(&sock_path)
        .map_err(|err| anyhow::anyhow!("bind {}: {err}", sock_path.display()))?;
    let _serve_handle = std::thread::spawn({
        let server = server.clone();
        move || braid_cli::mcp_server::serve_http_over_uds(&listener, &server)
    });

    // The client side: a local stream connection speaking one HTTP request.
    let mut stream = std::os::unix::net::UnixStream::connect(&sock_path)
        .map_err(|err| anyhow::anyhow!("connect {}: {err}", sock_path.display()))?;
    let body = initialize_request(11, "reference-client");
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: braid\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the bridge answers POST /mcp with 200: {response}"
    );
    let payload = response
        .split("\r\n\r\n")
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("the reply carries no body: {response}"))?;
    assert!(
        parse_reply(payload)?.get("result").is_some(),
        "the bridge body is a JSON-RPC reply: {payload}"
    );

    // A non-POST request is rejected without touching the handler.
    let mut stream = std::os::unix::net::UnixStream::connect(&sock_path)
        .map_err(|err| anyhow::anyhow!("connect: {err}"))?;
    stream.write_all(b"GET /mcp HTTP/1.1\r\nHost: braid\r\n\r\n")?;
    stream.flush()?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    assert!(
        response.starts_with("HTTP/1.1 405"),
        "GET is rejected with 405: {response}"
    );
    Ok(())
}

/// M196 T1 — the remaining plan-named tools through the fake backend:
/// `get_session_status`, `build_context_pack`, `list_artifacts`.
#[test]
fn t1_context_pack_and_artifact_tools() -> Result<()> {
    let server = read_only_server();
    let mut session = ClientSession::new();
    server.handle_message(&initialize_request(1, "reference-client"), &mut session);

    let reply = server
        .handle_message(
            &call_request(2, "build_context_pack", r#"{"repo":"context-braid"}"#),
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let text = first_text(&parse_reply(&reply)?)?;
    assert!(
        text.contains("# Context pack: context-braid"),
        "the pack text rides the content block: {text}"
    );

    let reply = server
        .handle_message(
            &call_request(3, "list_artifacts", r#"{"limit":5}"#),
            &mut session,
        )
        .ok_or_else(|| anyhow::anyhow!("tools/call must reply"))?;
    let text = first_text(&parse_reply(&reply)?)?;
    assert!(
        text.contains("sha256-abc123"),
        "the artifact summary rides the content block: {text}"
    );
    Ok(())
}

/// The first text content block of a tools/call reply.
fn first_text(parsed: &serde_json::Value) -> Result<String> {
    let result = parsed
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("reply carries no result: {parsed}"))?;
    assert!(!is_tool_error(parsed), "the call succeeded: {parsed}");
    result
        .get("content")
        .and_then(serde_json::Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("no text content block: {parsed}"))
}

/// The fake backend's write-call log, for the enablement assertions.
impl FakeBackend {
    fn focus_call_count(&self) -> usize {
        self.focus_calls.lock().map_or(0, |guard| guard.len())
    }
}

/// A `Vec<u8>` writer wrapper so the stdio test can collect replies.
struct TranscriptSink {
    inner: std::io::Cursor<Vec<u8>>,
}

impl std::io::Write for TranscriptSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// A fresh temp root for audit/uds fixtures.
fn temp_root(tag: &str) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "braid-m196-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// One tracked tab for the demo repo, through the daemon's own `tab.sync`.
fn one_tab() -> braid_model::domain::TabContextPayload {
    braid_model::domain::TabContextPayload {
        browser: "chromium".to_string(),
        window_id: 1,
        tab_id: 10,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com/c/braid-mcp-demo".to_string(),
        title: "braid-mcp-demo session".to_string(),
        context_snippet: String::new(),
        status: braid_model::domain::AgentStatus::Working,
        is_focused: true,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: Some("main".to_string()),
        conversation_id: None,
        remote_host: None,
    }
}

/// An in-process daemon with one seeded repository, the
/// `cli_acceptance.rs` pattern: the caller keeps the runtime alive for the
/// whole test. Returns `(runtime, socket, temp root)`.
fn spawn_daemon_with_repo(tag: &str) -> Result<(tokio::runtime::Runtime, PathBuf, PathBuf)> {
    let root = temp_root(tag)?;
    let repos_root = root.join("Repos");
    let repo = repos_root.join("braid-mcp-demo");
    std::fs::create_dir_all(&repo)?;
    gix::init(&repo)?;
    let mut config = braid_model::BraidConfig::default();
    let sock = root.join("braid.sock");
    config.daemon.socket_path = sock.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon = braid_daemon::Daemon::start(
            config,
            push_tx,
            braid_platform::FakePlatform::new().handles(),
        )
        .await?;
        let listener = tokio::net::UnixListener::bind(&sock)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;
    for _ in 0..200 {
        if sock.exists() {
            return Ok((rt, sock, root));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    anyhow::bail!("daemon socket never appeared at {}", sock.display());
}
