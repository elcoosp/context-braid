//! Snapshot refresh pipeline demo (M11, `docs/milestones/M11.md`): boots the
//! daemon bundle with the M11 snapshot actor, syncs a tab and shows that
//! `dashboard.get` is served from the published immutable snapshot — an O(1)
//! `arc-swap` load with structural sharing — instead of recomposing (repo
//! scan + git metadata) per request. Repeated reads reuse the same payload
//! version until the next recomposition publishes changed content (INV-04).
//!
//! Run with: `cargo run -p braid-daemon --example snapshot_refresh_demo`

use braid_daemon::{Daemon, server::serve_with_shutdown};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Sends one v2 request and returns the reply envelope.
async fn request(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    lines: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    next_id: &mut u64,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    *next_id += 1;
    let envelope = json!({
        "v": 2,
        "id": format!("snap-{}", next_id),
        "kind": "request",
        "method": method,
        "params": params,
    });
    writer.write_all(envelope.to_string().as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await?;
    let mut line = String::new();
    lines.read_line(&mut line).await?;
    Ok(serde_json::from_str(line.trim())?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m11-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let repo = dir.join("demo-repo");
    std::fs::create_dir_all(&repo)?;
    gix::init(&repo)?;

    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(64);
    let mut daemon = Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await?;
    let sock = dir.join("braid.sock");
    daemon.with_socket_path(sock.clone());
    let listener = UnixListener::bind(&sock)?;
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(async move {
        let _ = serve_with_shutdown(
            listener,
            registry,
            shutdown,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });

    let stream = UnixStream::connect(&sock).await?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut next_id = 0_u64;

    println!("M11 snapshot refresh demo");
    println!("  socket: {}", sock.display());
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await?;

    let sync = json!({"browser": "brave", "tabs": [{
        "browser": "brave", "window_id": 1, "tab_id": 3,
        "opener_tab_id": null, "incognito": false,
        "url": "https://chat.z.ai/demo-repo/turn",
        "title": "demo-repo — turn",
        "context_snippet": "", "status": "working",
        "is_focused": false, "window_bounds": null, "updated_at_ms": 1,
    }]});
    request(&mut writer, &mut lines, &mut next_id, "tab.sync", sync).await?;

    // Read-your-writes: the pending change is consumed by the refresh actor;
    // the reply names the repo once the snapshot reflects the sync.
    let mut projects_seen = 0_usize;
    for _ in 0..20 {
        let reply = request(
            &mut writer,
            &mut lines,
            &mut next_id,
            "dashboard.get",
            json!({}),
        )
        .await?;
        projects_seen = reply["result"]["projects"].as_array().map_or(0, Vec::len);
        if projects_seen > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let snapshot = daemon.registry.snapshot.load();
    println!(
        "  after tab.sync: {projects_seen} project(s), snapshot version {} (composed at {} ms)",
        snapshot.version, snapshot.computed_at_ms
    );

    // The steady state: repeated reads are O(1) snapshot loads.
    let reads = 1_000_u32;
    let started = Instant::now();
    let mut version_changes = 0_u64;
    let mut last_version = snapshot.version;
    for _ in 0..reads {
        let loaded = daemon.registry.snapshot.load();
        if loaded.version != last_version {
            version_changes += 1;
            last_version = loaded.version;
        }
    }
    let elapsed = started.elapsed();
    println!(
        "  {reads} reads in {elapsed:?} — average {:?} per read (O(1) Arc load); version changed {version_changes} time(s)",
        elapsed / reads
    );

    println!("  graceful shutdown (persists config, drains actors, removes socket)");
    daemon.shutdown().await?;
    println!("  done");
    Ok(())
}
