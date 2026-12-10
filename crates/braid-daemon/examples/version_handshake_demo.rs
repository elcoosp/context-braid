//! Version-handshake demo (`docs/milestones/M23.md`): boots the daemon
//! server with the fake platform on a throwaway Unix socket and drives a
//! scripted v2 client through `session.open` with every M23 identity shape —
//! an in-window client (`ok`), a too-old client (`upgrade_client`), a
//! v1-capped client (`degraded(features)`), a pre-M23 client (no verdict) —
//! then evaluates the negotiated daemon client-side the way a new Raycast
//! would against an old daemon (`upgrade_daemon` → the "Update the daemon"
//! call-to-action).
//!
//! Run with: `cargo run -p braid-daemon --example version_handshake_demo`

use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use braid_proto::v2::{CompatMatrix, EvaluatorIdentity, PeerIdentity, evaluate_compatibility};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Prints one wire exchange with a stable direction marker.
fn trace(direction: &str, envelope: &Value) {
    println!(
        "{direction} {}",
        serde_json::to_string(envelope).unwrap_or_default()
    );
}

/// Sends one request and reads the correlated reply.
async fn request(
    writer: &mut OwnedWriteHalf,
    lines: &mut BufReader<OwnedReadHalf>,
    next_id: &mut u64,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    *next_id += 1;
    let envelope = json!({
        "v": 2,
        "id": format!("m23-{}", next_id),
        "kind": "request",
        "method": method,
        "params": params,
    });
    trace("→", &envelope);
    writer.write_all(envelope.to_string().as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await?;
    let mut line = String::new();
    lines.read_line(&mut line).await?;
    let reply: Value = serde_json::from_str(line.trim())?;
    trace("←", &reply);
    Ok(reply)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m23-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let sock = demo_daemon(&dir).await?;
    demo_wire(&sock).await?;
    demo_client_side()?;
    println!("demo complete; socket closed");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Boots the fake-platform daemon on a throwaway socket; returns the path.
async fn demo_daemon(dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    let sock = dir.join("braid.sock");
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(16);
    let daemon = Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await?;
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(serve_with_session_config(
        listener,
        daemon.registry.clone(),
        SessionConfig::default(),
    ));
    println!(
        "daemon (fake platform, {}) listening on {} — embedded matrix release {}",
        env!("CARGO_PKG_VERSION"),
        sock.display(),
        CompatMatrix::embedded().release
    );
    Ok(sock)
}

/// The wire half: `session.open` with every M23 identity shape.
async fn demo_wire(sock: &std::path::Path) -> anyhow::Result<()> {
    let stream = UnixStream::connect(sock).await?;
    let (reader, writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut writer = writer;
    let mut next_id = 0u64;

    println!("— M23 T1: handshake verdicts per identity shape —");

    // 1. In-window client: the daemon answers `ok`.
    let reply = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({
            "role": "raycast",
            "client_version": env!("CARGO_PKG_VERSION"),
            "component": "raycast",
            "protocol_min": "v2",
            "protocol_max": "v2",
            "accept": ["v2"]
        }),
    )
    .await?;
    println!("verdict: {}\n", reply["result"]["compatibility"]);

    // 2. Too-old client: the daemon answers `upgrade_client`.
    let reply = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({
            "role": "extension",
            "client_version": "0.1.0",
            "component": "extension",
            "protocol_min": "v2",
            "protocol_max": "v2",
            "accept": ["v2"]
        }),
    )
    .await?;
    println!("verdict: {}\n", reply["result"]["compatibility"]);

    // 3. v1-capped client: still served (shim surface), features named.
    let reply = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({
            "role": "raycast",
            "client_version": "0.2.0",
            "component": "raycast",
            "protocol_min": "v1",
            "protocol_max": "v1",
            "accept": ["v2"]
        }),
    )
    .await?;
    println!("verdict: {}\n", reply["result"]["compatibility"]);

    // 4. Pre-M23 client: no identity, no verdict object (M7 shape kept).
    let reply = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({"role": "cli", "client_version": "0.2.0", "accept": ["v2"]}),
    )
    .await?;
    println!(
        "verdict: {} (pre-M23 client keeps the M7 capabilities shape)\n",
        reply["result"]["compatibility"]
    );
    Ok(())
}

/// The client half (M23 A1): a new component evaluates the daemon it
/// negotiated against the matrix *it* ships — the raw material of the T3
/// "Update X" call-to-action.
fn demo_client_side() -> anyhow::Result<()> {
    println!("— M23 A1 (client side): new raycast vs old daemon —");
    // The 0.3.0 Raycast's matrix: daemon support starts at its own release.
    let raycast_matrix = CompatMatrix {
        schema: 1,
        release: "0.3.0".to_string(),
        protocol_majors: vec!["v1".to_string(), "v2".to_string()],
        compat: vec![braid_proto::v2::ComponentCompat {
            component: braid_proto::v2::DAEMON_COMPONENT.to_string(),
            min: "0.3.0".to_string(),
            max: None,
        }],
    };
    let verdict = evaluate_compatibility(
        &EvaluatorIdentity {
            component: "raycast".to_string(),
            version: "0.3.0".to_string(),
            protocol_majors: vec!["v2".to_string()],
        },
        &PeerIdentity {
            component: braid_proto::v2::DAEMON_COMPONENT.to_string(),
            version: Some("0.2.0".to_string()),
            protocol_min: None,
            protocol_max: None,
        },
        &raycast_matrix,
    );
    println!(
        "verdict: {:?} — CTA: \"Update the daemon\" ({})",
        verdict.status, verdict.reason
    );
    Ok(())
}
