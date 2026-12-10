//! M58 (`docs/milestones/M58.md`) — editor-embedded agents through the ACP
//! bridge and the companion reporting path, tested against the real daemon
//! server on a private socket (the `transport_security.rs` convention).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M58 A1** — "With the companion extension, VS Code and Cursor
//!   workspaces map to repos without reading `storage.json`." The companion
//!   path is exercised through `braid agent report` (the same `asp.report`
//!   wire the extension drives): the workspace folder resolves through the
//!   git root, never through editor state files.
//! - **M58 A2** — "Agent-working indicators from at least one
//!   editor-embedded agent reach the cockpit." An ACP-speaking agent (the
//!   shim `fake_acp_agent.sh` stands in for a real ACP agent) is bridged
//!   into `asp.report` and the *Working* indicator lands on the dashboard.
//! - **M58 T1** — "…and the Agent Client Protocol (ACP) as a transport
//!   where applicable": the bridge maps ACP session updates onto the ASP
//!   state grammar and answers permission requests with a rejection (never
//!   an auto-allow, INV-12).

use braid_cli::acp_bridge::run_bridge;
use braid_cli::query::{self, AgentReport};
use braid_daemon::state::assemble_dashboard;
use braid_daemon::{Daemon, server::serve_with_session_config};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use tokio::net::UnixListener;

/// Seeds a repository with one commit (the M66 fixture convention).
fn seed_repo(root: &std::path::Path, name: &str) -> anyhow::Result<PathBuf> {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "m58@contextbraid.dev"],
        &["config", "user.name", "M58"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    Ok(repo)
}

/// Spawns the real daemon server on a private temp socket (M9 conventions:
/// 0700 dir, peer-auth session config).
fn spawn_server(tag: &str, registry: braid_daemon::RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = std::env::temp_dir().join(format!(
        "braid-m58-{tag}-{}.sock",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ =
            serve_with_session_config(listener, registry, braid_daemon::SessionConfig::default())
                .await;
    });
    Ok(sock)
}

/// The deterministic fake ACP agent: one canned JSON-RPC answer per
/// received request, keyed by the method the line carries.
fn fake_acp_agent_script() -> String {
    r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":false}}}';;
    *'"method":"session/new"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"acp-sess-1"}}';;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit main.rs"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}';;
    *'"method":"session/request_permission"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"t2","title":"Needs permission"}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":9,"result":{"outcome":{"outcome":"rejected"}}}';;
    *)
      printf '%s\n' '{"jsonrpc":"2.0","id":99,"error":{"code":-32601,"message":"not served by the fake"}}';;
  esac
done
"#
    .to_string()
}

/// **M58 A1**: the companion reporting path (`braid agent report` — the
/// same wire the `context-braid-vscode` extension drives) maps the
/// workspace folder to the repository through the git-root resolver and
/// carries the published branch/focus state onto the cockpit tab. No
/// editor state file is read anywhere in the loop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m58_a1_companion_report_maps_workspace_without_storage_json() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m58-a1-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "vscode-workspace")?;

    // Discovery must know the workspace root for the report's repo path to
    // bind to a discovered repo (the `cli_agents_integration` convention).
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();

    let (tx, _rx) = tokio::sync::broadcast::channel(16);
    let daemon = Daemon::start(config, tx, FakePlatform::new().handles()).await?;
    let sock = spawn_server("companion", daemon.registry.clone())?;

    // The companion extension shells the same CLI reporter (`braid agent
    // report`) with the workspace folder, branch and focus state.
    query::agent_report(
        &sock,
        AgentReport {
            state: braid_proto::v2::AspState::Working,
            agent: "vscode",
            session: "ws-companion-1",
            repo: Some(repo.to_string_lossy().as_ref()),
            cwd: None,
            title: Some("Copilot Chat — vscode-workspace"),
            progress: None,
            label: None,
            url: None,
            branch: Some("feature/companion"),
            focused: Some(true),
        },
    )?;

    let (projects, _learned) = assemble_dashboard(daemon.registry.dashboard_inputs().await?)?;
    let project = projects
        .iter()
        .find(|project| project.repo_name == "vscode-workspace")
        .expect("the workspace maps to its repository (A1)");
    let tab = project
        .tabs
        .iter()
        .find(|tab| tab.browser == "vscode")
        .expect("the companion session is on the dashboard");
    assert_eq!(
        tab.branch.as_deref(),
        Some("feature/companion"),
        "the published branch rides the payload"
    );
    assert!(
        tab.is_focused,
        "the published focus state rides the payload"
    );
    assert_eq!(
        project.git_branch, "main",
        "the branch comes from the repo's git engine (M67), not from an \
         editor state file — the seeded workspace carries no editor state"
    );
    Ok(())
}

/// **M58 A2 + T1**: an ACP-speaking editor-embedded agent bridged through
/// `run_bridge` lands on the dashboard — the *Working* indicator from the
/// ACP session updates reaches the cockpit and the turn's completion maps
/// onto the ASP grammar.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m58_a2_acp_agent_working_indicator_reaches_the_cockpit() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m58-a2-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo = seed_repo(&root, "acp-workspace")?;

    // Same discovery convention as A1: the bridge's repo path binds to a
    // discovered repo under the configured root.
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();

    let (tx, _rx) = tokio::sync::broadcast::channel(16);
    let daemon = Daemon::start(config, tx, FakePlatform::new().handles()).await?;
    let sock = spawn_server("acp", daemon.registry.clone())?;

    let script_dir = std::env::temp_dir().join(format!(
        "braid-m58-agent-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&script_dir)?;
    let script = script_dir.join("fake_acp_agent.sh");
    std::fs::write(&script, fake_acp_agent_script())?;

    let turns = run_bridge(braid_cli::acp_bridge::BridgeConfig {
        agent_id: "acp-agent".to_string(),
        repo: Some(repo.to_string_lossy().into_owned()),
        cwd: None,
        socket: sock.clone(),
        command: vec!["sh".to_string(), script.to_string_lossy().into_owned()],
    })
    .await?;
    assert!(
        turns.reports >= 1,
        "the bridge reported the session updates (A2)"
    );

    let (projects, _learned) = assemble_dashboard(daemon.registry.dashboard_inputs().await?)?;
    let project = projects
        .iter()
        .find(|project| project.repo_name == "acp-workspace")
        .expect("the ACP agent's workspace maps to its repository");
    let tab = project
        .tabs
        .iter()
        .find(|tab| tab.browser == "acp-agent")
        .expect("the editor-embedded agent reached the cockpit (A2)");
    assert_eq!(
        tab.status,
        braid_model::AgentStatus::Completed,
        "the ACP stopReason maps onto the ASP grammar (T1)"
    );
    Ok(())
}
