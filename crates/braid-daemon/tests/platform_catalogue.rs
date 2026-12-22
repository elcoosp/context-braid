//! M96 — Settings window (`docs/milestones/M96.md`), slice 2's catalogue
//! read for the Agents & Sites, Browsers and Editors & Terminals panes.
//!
//! Acceptance criterion pinned here, quoting `docs/milestones/M96.md`:
//! > **T2.** Repositories: roots, depth, ignore, discovered repos preview;
//! > Agents: per-platform enable/disable with permission status;
//! > Notifications: policies (M110) preview; Privacy: data inventory and
//! > toggles.
//!
//! The panes render identities from the M35 single platform registry (the
//! source of truth): the agent platforms, the browsers and the terminal
//! catalogue with the M57 focus drivers. `platforms.catalogue` serves that
//! registry over the protocol — with the same installed probe the editor
//! catalogue (M59 T2) answers — so the panes bind to the registry instead of
//! a hard-coded list. The M45 per-site consent states live in the browser
//! extension's storage (the M45 completion notes: "the daemon stores no
//! per-browser enabled-platform set"), so the daemon serves none: the
//! catalogue is the honest daemon-side half of the pane (INV-15). The test
//! drives the REAL seam — a spawned daemon behind a real `AF_UNIX` protocol
//! v2 server, request lines on the socket.

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// The plan line this slice pins (M96 T2): the agents pane over the
/// registry catalogue with the permission/consent status model.
const M96_T2: &str = "Agents: per-platform enable/disable with permission status";

struct Rig {
    sock: PathBuf,
    _dir: tempfile::TempDir,
}

/// Starts the daemon on a scratch socket — the slice-1 rig.
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m96-catalogue-{tag}-"))
        .tempdir()?;
    let mut config = BraidConfig::default();
    config.repos.root_dir = dir.path().to_string_lossy().into_owned();
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let sock = dir.path().join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig {
                heartbeat_ms: braid_daemon::protocol_v2::HEARTBEAT_MS,
                user_config_path: None,
            },
        )
        .await;
    });
    Ok(Rig { sock, _dir: dir })
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn request(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let stream = reader.get_mut();
    stream
        .write_all(
            json!({
                "v": 2,
                "id": id,
                "kind": "request",
                "method": method,
                "params": params,
            })
            .to_string()
            .as_bytes(),
        )
        .await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// T2: `platforms.catalogue` answers the three registry catalogues — the
/// agent platforms (the M35 source of truth), the browsers and the terminal
/// catalogue with focus drivers — each row carrying the identity the panes
/// render and the installed probe the editor catalogue already answers.
#[tokio::test]
async fn catalogue_serves_agents_browsers_and_terminals() -> anyhow::Result<()> {
    let rig = spawn("catalogue").await?;
    let mut reader = connect(&rig.sock).await?;
    let open = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    assert_eq!(open["kind"], "response", "session.open answers: {open}");

    let reply = request(&mut reader, "c1", "platforms.catalogue", json!({})).await?;
    assert_eq!(reply["kind"], "response", "the catalogue answers: {reply}");
    let result = reply["result"].as_object().expect("result object");

    // Agents: the M35 registry's agent platforms with their adapter ids.
    let agents = result["agents"].as_array().expect("agents array");
    let agent_ids: Vec<&str> = agents.iter().filter_map(|a| a["id"].as_str()).collect();
    assert!(
        agent_ids.contains(&"zai"),
        "the registry's agent platforms ride the catalogue: {agent_ids:?}"
    );
    for agent in agents {
        assert!(agent["label"].is_string(), "label rides: {agent}");
    }
    assert!(
        agents.iter().any(|a| a["adapter"].is_null()),
        "raycast-only platforms carry no adapter id: {agents:?}"
    );

    // Browsers: the registry identities plus the installed probe.
    let browsers = result["browsers"].as_array().expect("browsers array");
    let browser_ids: Vec<&str> = browsers.iter().filter_map(|b| b["id"].as_str()).collect();
    assert!(
        browser_ids.contains(&"chrome"),
        "the registry's browsers ride the catalogue: {browser_ids:?}"
    );
    for browser in browsers {
        assert!(
            browser["installed"].is_boolean(),
            "the installed probe answers per browser: {browser}"
        );
    }

    // Terminals: the M57 catalogue with the focus driver ids the M57/M64
    // seams consume, plus the same installed probe.
    let terminals = result["terminals"].as_array().expect("terminals array");
    let terminal_ids: Vec<&str> = terminals.iter().filter_map(|t| t["id"].as_str()).collect();
    assert!(
        terminal_ids.contains(&"terminal-app"),
        "the registry's terminals ride the catalogue: {terminal_ids:?}"
    );
    for terminal in terminals {
        assert!(
            terminal["kind"].is_string(),
            "the kind (emulator/editor/multiplexer) rides: {terminal}"
        );
        assert!(
            terminal["installed"].is_boolean(),
            "the installed probe answers per terminal: {terminal}"
        );
    }
    Ok(())
}

/// T2: the catalogue is a pure read — a second answer is identical, so the
/// panes can refresh freely without write side effects.
#[tokio::test]
async fn catalogue_reads_are_stable() -> anyhow::Result<()> {
    let rig = spawn("stable").await?;
    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let first = request(&mut reader, "c2", "platforms.catalogue", json!({})).await?;
    let second = request(&mut reader, "c3", "platforms.catalogue", json!({})).await?;
    assert_eq!(
        first["result"], second["result"],
        "the registry catalogue is deterministic"
    );
    Ok(())
}

/// The pinned plan line (M96 T2) is the one this slice's seam serves —
/// kept in one place so the PR body and the test cannot drift apart.
#[test]
fn the_pinned_plan_line_is_t2() {
    let plan = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/milestones/M96.md"
    ))
    .expect("the milestone file ships with the repo");
    assert!(
        plan.contains(M96_T2),
        "the milestone file must still carry the pinned T2 line"
    );
}
