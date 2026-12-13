//! M196 example (`docs/milestones/M196.md`): a self-contained MCP server
//! demo. It starts an in-process daemon on the deterministic
//! [`FakePlatform`], connects the daemon-backed MCP backend to it and
//! walks a standard MCP client conversation — initialize, tools/list,
//! tools/call (`list_workspaces`, `get_session_status`) and the
//! write-tool denial (A1: read-only by default) — printing each JSON-RPC
//! exchange.
//!
//! Run with `cargo run -p braid-cli --example mcp_server_demo` — no
//! daemon installation, no browser, no macOS required. The same
//! conversation is what a reference MCP client (Claude Desktop, Cursor,
//! …) drives against `braid mcp` (see `docs/mcp.md`).

use braid_cli::mcp_server::{ClientSession, DaemonMcpBackend, McpServer, McpServerConfig};
use braid_model::domain::TabContextPayload;

fn main() -> anyhow::Result<()> {
    // A scratch root keeps the demo hermetic: its own socket, its own
    // repositories directory.
    let root = std::env::temp_dir().join(format!(
        "braid-mcp-demo-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&root)?;
    let repos_root = root.join("Repos");
    let repo_dir = repos_root.join("context-braid");
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;

    let mut config = braid_model::BraidConfig::default();
    let socket = root.join("braid.sock");
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();

    // The in-process daemon (the M24 pattern): the registry refreshes
    // asynchronously, so the demo polls the socket and the dashboard.
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (push_tx, _) = tokio::sync::broadcast::channel(16);
        let daemon = braid_daemon::Daemon::start(
            config,
            push_tx,
            braid_platform::FakePlatform::new().handles(),
        )
        .await?;
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let registry = daemon.registry.clone();
        tokio::spawn(async move {
            let _ = braid_daemon::server::serve(listener, registry).await;
        });
        Ok::<(), anyhow::Error>(())
    })?;
    for _ in 0..200 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // One tracked tab so the registry-backed tools have something to
    // report (the daemon's own idempotent `tab.sync` path).
    let mut client = braid_cli::query::DaemonClient::connect(&socket)?;
    client.tab_sync(
        "chromium",
        vec![TabContextPayload {
            browser: "chromium".to_string(),
            window_id: 1,
            tab_id: 10,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.example.com/c/context-braid".to_string(),
            title: "braid the context".to_string(),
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
        }],
    )?;
    for _ in 0..100 {
        if client
            .dashboard()?
            .projects
            .iter()
            .any(|project| project.repo_name == "context-braid")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // The MCP server over the daemon-backed backend, read-only (the
    // safe default): every reply the reference clients parse.
    let server = McpServer::new(
        DaemonMcpBackend::connect(&socket),
        McpServerConfig::default(),
    );
    let mut session = ClientSession::new();
    let transcript: [(&str, &str); 6] = [
        (
            "initialize",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"reference-client","version":"1.0"}}}"#,
        ),
        (
            "notifications/initialized (no reply)",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        ),
        (
            "tools/list",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ),
        (
            "tools/call list_workspaces",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}"#,
        ),
        (
            "tools/call get_session_status",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_session_status","arguments":{"session":"context-braid"}}}"#,
        ),
        (
            "tools/call focus_workspace (denied — read-only by default, A1)",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"focus_workspace","arguments":{"repo":"context-braid"}}}"#,
        ),
    ];
    for (label, request) in transcript {
        println!("client > {label}\n  {request}");
        match server.handle_message(request, &mut session) {
            Some(reply) => println!("server > {reply}\n"),
            None => println!("server > (no reply — notification)\n"),
        }
    }
    println!(
        "demo root (left in place for inspection): {}",
        root.display()
    );
    Ok(())
}
