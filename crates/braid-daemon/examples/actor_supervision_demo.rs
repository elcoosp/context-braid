//! Actor supervision demo (M10, `docs/milestones/M10.md`): boots the daemon
//! bundle (registry actor + effects executor + watchdog heartbeat under the
//! supervisor), kills the registry actor task mid-connection to show the
//! automatic restart with backoff (A2) — the client connection survives —
//! and then walks the graceful-shutdown path (T3: drain, persist, remove
//! socket).
//!
//! Run with: `cargo run -p braid-daemon --example actor_supervision_demo`

use braid_daemon::{ActorHealth, Daemon, server::serve_with_shutdown};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Sends one v2 request and prints the reply kind.
async fn request(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    lines: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    next_id: &mut u64,
    method: &str,
    params: Value,
) -> anyhow::Result<()> {
    *next_id += 1;
    let envelope = json!({
        "v": 2,
        "id": format!("sup-{}", next_id),
        "kind": "request",
        "method": method,
        "params": params,
    });
    writer.write_all(envelope.to_string().as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await?;
    let mut line = String::new();
    lines.read_line(&mut line).await?;
    let reply: Value = serde_json::from_str(line.trim())?;
    println!(
        "  {method:<14} → {}",
        reply["kind"].as_str().unwrap_or("closed")
    );
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m10-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let sock = dir.join("braid.sock");
    let cfg_path = dir.join("config.toml");

    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(16);
    let mut daemon = Daemon::with_config_path(
        cfg,
        push_tx,
        FakePlatform::new().handles(),
        Some(cfg_path.clone()),
    )
    .await?;
    daemon.with_socket_path(sock.clone());
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(serve_with_shutdown(
        listener,
        registry,
        shutdown,
        braid_daemon::SessionConfig::default(),
    ));
    println!("daemon (fake platform) listening on {}", sock.display());

    // One client connection that must survive the actor kill (A2).
    let stream = UnixStream::connect(&sock).await?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut next_id = 0u64;
    println!("\n[1] client session before the kill:");
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.ping",
        json!({}),
    )
    .await?;

    println!("\n[2] killing the registry actor task (supervisor seam):");
    let health = daemon.actors.registry.health();
    daemon.actors.registry.kill().await;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        match *health.borrow() {
            ActorHealth::Restarting { crashes } => {
                println!("  health: Restarting (crash #{crashes}) — restarting with backoff");
                break;
            }
            ActorHealth::Escalated => anyhow::bail!("unexpected escalation in the demo"),
            _ => {}
        }
    }
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if matches!(*health.borrow(), ActorHealth::Running) {
            println!("  health: Running — actor restarted on the same mailbox");
            break;
        }
    }

    println!("\n[3] the SAME connection keeps working after the restart:");
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.ping",
        json!({}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "dashboard.get",
        json!({}),
    )
    .await?;

    println!("\n[4] graceful shutdown (T3: drain, persist, remove socket):");
    daemon.shutdown().await?;
    println!("  config persisted: {}", cfg_path.exists());
    println!("  socket removed:   {}", !sock.exists());
    println!("demo complete");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
