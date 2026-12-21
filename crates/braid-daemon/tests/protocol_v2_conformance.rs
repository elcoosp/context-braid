//! M7 conformance tests — protocol v2 server implementation and v1 shim ! (`docs/milestones/M7.md`). ! ! Test oracle: the numbered requirements (REQ-xxx) of the M5 spec, §10 of ! `docs/protocol/v2.md`. Milestone acceptance criteria pinned here: ! - **M7 A2** — "Malformed input yields an `error` envelope and the !   connection stays usable." (see `malformed_input_yields_error_envelope…`) ! - **M7 A3** — "Legacy Raycast build (v0.2.0) can still fetch the dashboard !   through the shim." (see `legacy_v1_client_fetches_dashboard_through_shim`) ! ! Each test name/doc cites the REQ ids it exercises so reviewers can verify ! plan-fidelity against `docs/protocol/v2.md` §10.

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m7-v2-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn state_with() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    spawn_server_with(tag, registry, SessionConfig::default())
}

fn spawn_server_with(
    tag: &str,
    registry: RegistryHandle,
    config: SessionConfig,
) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, config).await;
    });
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn send_line(reader: &mut BufReader<UnixStream>, line: &str) -> anyhow::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(line.as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn send_json(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
    send_line(reader, &envelope.to_string()).await
}

async fn read_line(reader: &mut BufReader<UnixStream>) -> anyhow::Result<String> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(line)
}

/// Reads the next line and parses it as JSON; empty reads fail loudly.
async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let line = read_line(reader).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// REQ-013 handshake parameters.
fn session_open(id: &str) -> Value {
    json!({
        "v": 2,
        "id": id,
        "kind": "request",
        "method": "session.open",
        "params": {"role": "raycast", "client_version": "0.4.0", "accept": ["v2"]}
    })
}

/// Performs the REQ-014/REQ-013 handshake and returns the capabilities result.
async fn handshake(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    send_json(reader, &session_open("h0")).await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

fn dashboard_get(id: &str) -> Value {
    json!({"v": 2, "id": id, "kind": "request", "method": "dashboard.get", "params": {}})
}

/// REQ-001/REQ-002/REQ-013 (M7 T3 `hello` handshake): `session.open` returns the negotiated capabilities — `protocol`, `heartbeat_ms`, `max_frame`, `events`, features — and the response echoes the request's `v` and correlation `id`.
#[tokio::test]
async fn session_open_returns_capabilities_and_echoes_correlation() -> anyhow::Result<()> {
    let sock = spawn_server("handshake", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    send_json(&mut reader, &session_open("a1")).await?;
    let reply = read_json(&mut reader).await?;

    assert_eq!(reply["v"], 2, "REQ-001: response echoes protocol version");
    assert_eq!(reply["id"], "a1", "REQ-002: response carries request id");
    assert_eq!(reply["kind"], "response", "REQ-003: response kind");
    let caps = &reply["result"];
    assert_eq!(caps["protocol"], "v2", "REQ-013: protocol");
    assert!(caps["heartbeat_ms"].is_u64(), "REQ-013: heartbeat_ms");
    assert_eq!(caps["max_frame"], 1_048_576u64, "REQ-013: max_frame 1 MiB");
    assert!(
        caps["events"].as_array().is_some_and(|e| !e.is_empty()),
        "REQ-013: concrete events list"
    );
    assert!(
        caps["features"].as_array().is_some_and(|f| !f.is_empty()),
        "REQ-013: granted features"
    );
    // M7 T3: the handshake also reports the daemon version and server time.
    assert!(
        caps["daemon_version"].is_string(),
        "M7 T3: daemon version in handshake"
    );
    assert!(
        caps["server_time_ms"].is_u64(),
        "M7 T3: server time in handshake"
    );
    Ok(())
}

/// REQ-004/REQ-005/REQ-006/REQ-020/REQ-021: a catalogued request receives
/// exactly one response carrying the request's id and a `result`.
#[tokio::test]
async fn dashboard_get_answers_one_correlated_response() -> anyhow::Result<()> {
    let sock = spawn_server("dashget", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(&mut reader, &dashboard_get("d7")).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["id"], "d7", "REQ-002: correlation id echoed");
    assert_eq!(reply["kind"], "response", "REQ-006: successful response");
    assert!(
        reply["result"]["projects"].is_array(),
        "REQ-006: dashboard.get result carries projects: {reply}"
    );
    // REQ-020: exactly one response — nothing else is queued behind it.
    let quiet = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        read_line(&mut reader),
    )
    .await;
    assert!(quiet.is_err(), "REQ-020: exactly one response per request");
    Ok(())
}

/// M7 A2 + REQ-011: malformed input yields an `error` envelope and the
/// connection stays usable — the very next request still gets a response.
#[tokio::test]
async fn malformed_input_yields_error_envelope_and_connection_stays_usable() -> anyhow::Result<()> {
    let sock = spawn_server("malformed", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_line(&mut reader, "this is not json").await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "error", "M7 A2: error envelope kind");
    assert_eq!(
        reply["error"]["code"], 1002,
        "REQ-011: E1002 for malformed JSON"
    );
    assert!(
        reply["error"]["message"].is_string(),
        "REQ-047: technical message present"
    );

    // The connection stays usable (M7 A2).
    send_json(&mut reader, &dashboard_get("after")).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "M7 A2: connection still usable");
    Ok(())
}

/// M29 A1 (`docs/milestones/M29.md` — Error taxonomy and user-facing error catalogue, ROADMAP.md §7 Phase A, M29 `UX` S): > **A1.** Every user-visible error shows code + remedy; no raw `Error: …` > strings reach UI. Every error envelope carries the registry title, remedy and doc link generated from `schema/error_codes.yaml`.
#[tokio::test]
async fn error_envelopes_carry_registry_remedy_m29_a1() -> anyhow::Result<()> {
    let sock = spawn_server("m29-remedy", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    // Malformed JSON -> E1002 with the full registry payload.
    send_line(&mut reader, "definitely not json").await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 1002, "E1002 for malformed JSON");
    assert_eq!(
        reply["error"]["title"].as_str(),
        Some("Malformed JSON"),
        "M29 A1: registry title on the wire"
    );
    assert!(
        reply["error"]["remedy"]
            .as_str()
            .is_some_and(|r| r.contains("JSON")),
        "M29 A1: remedy present: {reply}"
    );
    assert!(
        reply["error"]["doc"]
            .as_str()
            .is_some_and(|d| d.starts_with("docs/")),
        "M29 A1: doc link present"
    );

    // Unknown method -> E3002 with the registry payload.
    send_json(
        &mut reader,
        &json!({"v": 2, "id": "m29b", "kind": "request", "method": "nope", "params": {}}),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 3002, "E3002 for unknown method");
    assert_eq!(
        reply["error"]["title"].as_str(),
        Some("Unknown method or empty required field"),
        "M29 A1: registry title for E3002"
    );
    assert!(
        reply["error"]["remedy"]
            .as_str()
            .is_some_and(|r| !r.is_empty()),
        "M29 A1: remedy for E3002"
    );
    Ok(())
}

/// REQ-010: unknown methods are rejected with `E3002` — never silently acked.
#[tokio::test]
async fn unknown_method_is_rejected_with_e3002() -> anyhow::Result<()> {
    let sock = spawn_server("unknown-method", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &json!({"v": 2, "id": "u1", "kind": "request", "method": "does.not_exist", "params": {}}),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "error");
    assert_eq!(reply["error"]["code"], 3002, "REQ-010: E3002, got {reply}");

    // REQ-011 sibling behavior: the connection stays usable after rejection.
    send_json(&mut reader, &dashboard_get("u2")).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response");
    Ok(())
}

/// REQ-003: an unknown envelope kind is rejected with `E1004`.
#[tokio::test]
async fn unknown_envelope_kind_is_rejected_with_e1004() -> anyhow::Result<()> {
    let sock = spawn_server("unknown-kind", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &json!({"v": 2, "id": "k1", "kind": "teleport", "method": "dashboard.get"}),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 1004, "REQ-003: E1004, got {reply}");
    Ok(())
}

/// REQ-014 (`docs/protocol/v2.md` §9: `2002` handshake missing): on a v2
/// connection the first request must be `session.open`.
#[tokio::test]
async fn non_handshake_first_request_is_rejected_with_e2002() -> anyhow::Result<()> {
    let sock = spawn_server("handshake-first", state_with().await?)?;
    let mut reader = connect(&sock).await?;

    send_json(&mut reader, &dashboard_get("early")).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 2002, "handshake missing: {reply}");

    // After the rejection the handshake still completes the session.
    let caps = handshake(&mut reader).await?;
    assert_eq!(caps["protocol"], "v2");
    Ok(())
}

/// REQ-041: an over-long line is drained and answered with `E1001`; the same
/// connection keeps serving requests afterwards.
#[tokio::test]
async fn oversized_line_gets_e1001_and_connection_stays_usable() -> anyhow::Result<()> {
    let sock = spawn_server("oversize", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    let oversized = format!("\"x{}\"", "x".repeat(1024 * 1024 + 2));
    send_line(&mut reader, &oversized).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 1001, "REQ-041: E1001, got {reply}");

    send_json(&mut reader, &dashboard_get("post")).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "REQ-041: connection usable");
    Ok(())
}

/// M7 A3 + REQ-040: a legacy v0.2.0 client (first line is a `type`-tagged
/// message) can still fetch the dashboard through the shim.
#[tokio::test]
async fn legacy_v1_client_fetches_dashboard_through_shim() -> anyhow::Result<()> {
    let sock = spawn_server("shim-dash", state_with().await?)?;
    let mut reader = connect(&sock).await?;

    send_line(&mut reader, r#"{"type":"get_dashboard"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("\"type\":\"dashboard_response\"") && reply.contains("\"projects\""),
        "M7 A3: legacy dashboard fetch works: {reply}"
    );
    Ok(())
}

/// REQ-040 + REQ-010 (shim clause): an unknown legacy `type` is an explicit `E3002`-coded `{"type":"error"}` reply — never a silent ack, never a generic malformed-JSON answer.
#[tokio::test]
async fn shim_unknown_legacy_type_is_explicit_e3002_error() -> anyhow::Result<()> {
    let sock = spawn_server("shim-unknown", state_with().await?)?;
    let mut reader = connect(&sock).await?;

    send_line(&mut reader, r#"{"type":"definitely_not_a_method"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("\"type\":\"error\"") && reply.contains("3002"),
        "shim unknown type must be an explicit E3002 error: {reply}"
    );

    // The shimmed connection stays usable afterwards (REQ-040 surface).
    send_line(&mut reader, r#"{"type":"get_dashboard"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("dashboard_response"),
        "shim still usable: {reply}"
    );
    Ok(())
}

/// REQ-039: the v1 shim can be disabled by configuration (`daemon.protocol_v1_shim = false`); legacy clients then get an explicit error instead of a served shim session.
#[tokio::test]
async fn shim_disabled_by_config_rejects_legacy_first_line() -> anyhow::Result<()> {
    let dir = temp_dir("shim-off")?;
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    cfg.daemon.protocol_v1_shim = false;
    let (tx, _) = broadcast::channel(4);
    let daemon = Daemon::start(cfg, tx, FakePlatform::new().handles()).await?;
    let sock = spawn_server("shim-disabled", daemon.registry.clone())?;
    let mut reader = connect(&sock).await?;

    send_line(&mut reader, r#"{"type":"get_dashboard"}"#).await?;
    let reply = read_line(&mut reader).await?;
    assert!(
        reply.contains("\"type\":\"error\"") && reply.contains("3002"),
        "REQ-039: disabled shim answers an explicit error: {reply}"
    );
    Ok(())
}

/// REQ-035 (`docs/protocol/v2.md` §7): a v2 connection that declared a browser via `tab.sync` receives `tab.focus` events only for that browser; a connection for another browser stays silent.
#[tokio::test]
async fn tab_focus_events_route_by_declared_browser() -> anyhow::Result<()> {
    let daemon = state_with().await?;
    let sock = spawn_server("focus-route", daemon.clone())?;

    // Connection A declares browser=brave via tab.sync.
    let mut brave = connect(&sock).await?;
    handshake(&mut brave).await?;
    send_json(
        &mut brave,
        &json!({
            "v": 2, "id": "t1", "kind": "request", "method": "tab.sync",
            "params": {"browser": "brave", "tabs": []}
        }),
    )
    .await?;
    let sync_reply = read_json(&mut brave).await?;
    assert_eq!(
        sync_reply["kind"], "response",
        "tab.sync answers: {sync_reply}"
    );

    // Connection B declares browser=chrome.
    let mut chrome = connect(&sock).await?;
    handshake(&mut chrome).await?;
    send_json(
        &mut chrome,
        &json!({
            "v": 2, "id": "t1", "kind": "request", "method": "tab.sync",
            "params": {"browser": "chrome", "tabs": []}
        }),
    )
    .await?;
    let _chrome_ack = read_json(&mut chrome).await?;

    // A focus command for a brave tab is pushed through the daemon state.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    // M10: the focus effect flows registry actor → effects executor → push.
    daemon
        .focus_tab(
            braid_model::TabContextPayload {
                browser: "brave".into(),
                window_id: 3,
                tab_id: 9,
                opener_tab_id: None,
                incognito: false,
                url: "https://chat.z.ai".into(),
                title: "t".into(),
                context_snippet: String::new(),
                status: braid_model::AgentStatus::Idle,
                is_focused: false,
                window_bounds: None,
                updated_at_ms: 1,
                adapter_health: None,
                task: None,
                tty: None,
                branch: None,
                conversation_id: None,
                remote_host: None,
            },
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await;

    let brave_event = tokio::time::timeout(
        std::time::Duration::from_millis(1_500),
        read_json(&mut brave),
    )
    .await
    .map_err(|e| anyhow::anyhow!("REQ-035: brave subscriber must get tab.focus: {e}"))??;
    assert_eq!(brave_event["kind"], "event", "got {brave_event}");
    assert_eq!(brave_event["event"], "tab.focus", "got {brave_event}");
    assert_eq!(brave_event["data"]["browser"], "brave");
    assert_eq!(brave_event["v"], 2, "REQ-001: events carry v");
    assert!(
        brave_event["ts"].is_u64(),
        "REQ-009: events carry epoch-ms ts"
    );

    let chrome_silent = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        read_line(&mut chrome),
    )
    .await;
    assert!(
        chrome_silent.is_err(),
        "REQ-035: chrome subscriber must stay silent"
    );
    Ok(())
}

/// REQ-012 + §4 role check: the `plugin` role is refused `repo.*` mutations
/// with `E2003`.
#[tokio::test]
async fn plugin_role_is_refused_repo_mutations_with_e2003() -> anyhow::Result<()> {
    let sock = spawn_server("plugin-role", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "p0", "kind": "request", "method": "session.open",
            "params": {"role": "plugin", "accept": ["v2"]}
        }),
    )
    .await?;
    let _caps = read_json(&mut reader).await?;

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "p1", "kind": "request", "method": "repo.open",
            "params": {"repo_path": "/tmp/somewhere", "target": "editor"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 2003, "role check: {reply}");
    Ok(())
}

/// REQ-015 (server half): the daemon emits `session.heartbeat` events on the configured interval; `session.ping` answers with `server_time_ms` (REQ-023: idempotent).
#[tokio::test]
async fn heartbeat_events_arrive_and_session_ping_answers() -> anyhow::Result<()> {
    // REQ-015 seam: a 300 ms heartbeat keeps the test deterministic and fast.
    let registry = state_with().await?;
    let sock = spawn_server_with(
        "heartbeat",
        registry,
        SessionConfig {
            heartbeat_ms: 300,
            user_config_path: None,
        },
    )?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    // The session heartbeat arrives without any client activity.
    let beat = tokio::time::timeout(std::time::Duration::from_millis(2_500), async {
        loop {
            let env = read_json(&mut reader).await?;
            if env["event"] == "session.heartbeat" {
                return Ok::<Value, anyhow::Error>(env);
            }
        }
    })
    .await
    .map_err(|e| anyhow::anyhow!("REQ-015: no session.heartbeat event: {e}"))??;
    assert_eq!(beat["kind"], "event");
    assert!(beat["ts"].is_u64(), "REQ-009: heartbeat carries ts");

    send_json(
        &mut reader,
        &json!({"v": 2, "id": "hb1", "kind": "request", "method": "session.ping", "params": {}}),
    )
    .await?;
    let pong = read_json(&mut reader).await?;
    assert_eq!(pong["id"], "hb1");
    assert!(
        pong["result"]["server_time_ms"].is_u64(),
        "session.ping result: {pong}"
    );

    // REQ-023: session.ping is idempotent.
    send_json(
        &mut reader,
        &json!({"v": 2, "id": "hb2", "kind": "request", "method": "session.ping", "params": {}}),
    )
    .await?;
    let pong2 = read_json(&mut reader).await?;
    assert_eq!(pong2["id"], "hb2");
    Ok(())
}

/// REQ-008: unknown envelope fields are tolerated by the daemon.
#[tokio::test]
async fn unknown_envelope_fields_are_tolerated() -> anyhow::Result<()> {
    let sock = spawn_server("unknown-fields", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    let mut open = session_open("x1");
    open["future_field"] = json!({"whatever": true});
    send_json(&mut reader, &open).await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "REQ-008: tolerated, got {reply}");
    Ok(())
}

/// REQ-022: params are validated before any side effect — a malformed
/// `repo.open` (empty path) fails with `E3001`/`E3004` and mutates nothing.
#[tokio::test]
async fn invalid_params_are_rejected_before_side_effects() -> anyhow::Result<()> {
    let sock = spawn_server("bad-params", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    handshake(&mut reader).await?;

    send_json(
        &mut reader,
        &json!({
            "v": 2, "id": "v1", "kind": "request", "method": "repo.open",
            "params": {"repo_path": "", "target": "editor"}
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    let code = reply["error"]["code"].as_u64().unwrap_or(0);
    assert!(
        code == 3001 || code == 3004,
        "REQ-022: validation error, got {reply}"
    );
    Ok(())
}
