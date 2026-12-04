//! Transport-security demo (M9, `docs/milestones/M9.md`): boots the daemon
//! server with the fake platform on a throwaway Unix socket and walks one
//! client per role through the capability matrix — what `extension`,
//! `raycast` and `plugin` sessions may and may not call — plus the bounded
//! peer audit ring the accept path records for every connection.
//!
//! Run with: `cargo run -p braid-daemon --example transport_security_demo`

use braid_daemon::{Daemon, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Sends one request and returns the reply envelope.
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
        "id": format!("sec-{}", next_id),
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

/// Opens a session with `role` and prints one verdict line per probe method.
async fn demo_role(
    sock: &std::path::Path,
    role: &str,
    probes: &[(&str, Value)],
) -> anyhow::Result<()> {
    let stream = UnixStream::connect(sock).await?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut next_id = 0u64;
    let caps = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({"role": role, "accept": ["v2"]}),
    )
    .await?;
    let granted = caps["result"]["features"]
        .as_array()
        .map_or_else(String::new, |f| {
            f.iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
    println!("role {role:>9}: session open (features: {granted})");
    for (method, params) in probes {
        let reply = request(
            &mut writer,
            &mut lines,
            &mut next_id,
            method,
            params.clone(),
        )
        .await?;
        match reply["kind"].as_str() {
            Some("response") => println!("             {method:<22} allowed"),
            _ => println!(
                "             {method:<22} denied ({})",
                reply["error"]["message"]
                    .as_str()
                    .unwrap_or("unknown error")
            ),
        }
    }
    // Graceful close (§5).
    let _ = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.close",
        json!({}),
    )
    .await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m9-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let sock = dir.join("braid.sock");

    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(16);
    let daemon = Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await?;
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(serve_with_session_config(
        listener,
        daemon.registry.clone(),
        braid_daemon::SessionConfig::default(),
    ));
    println!("daemon (fake platform) listening on {}", sock.display());

    // The M9 matrix in action: one session per role, probed with the methods
    // that distinguish the scopes.
    demo_role(
        &sock,
        "extension",
        &[
            ("tab.sync", json!({"browser": "brave", "tabs": []})),
            (
                "tab.notify_focused",
                json!({"browser": "brave", "window_id": 1, "tab_id": 7}),
            ),
            ("dashboard.get", json!({})),
            (
                "repo.open",
                json!({"repo_path": "/tmp", "target": "editor"}),
            ),
        ],
    )
    .await?;
    demo_role(
        &sock,
        "raycast",
        &[
            ("dashboard.get", json!({})),
            (
                "repo.open",
                json!({"repo_path": "/tmp", "target": "editor"}),
            ),
            ("config.set", json!({"auto_download_zip": false})),
        ],
    )
    .await?;
    demo_role(
        &sock,
        "plugin",
        &[
            ("dashboard.get", json!({})),
            ("config.set", json!({"auto_download_zip": false})),
        ],
    )
    .await?;

    // The accept path audited every connection (M9 T2).
    let ring = daemon.registry.peer_audit_ring().await?;
    println!("\npeer audit ring ({} entries):", ring.len());
    for entry in &ring {
        println!(
            "  admitted={} uid={:?} pid={:?} exe={:?} at={}",
            entry.admitted, entry.uid, entry.pid, entry.executable, entry.at_ms
        );
    }

    println!("demo complete");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
