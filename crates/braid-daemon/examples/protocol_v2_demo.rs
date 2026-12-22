//! Protocol v2 demo (`docs/milestones/M7.md`): boots the daemon server with
//! the fake platform on a throwaway Unix socket and drives a scripted v2
//! client through the wire — handshake, dashboard fetch, tab sync, focus
//! routing, config round trip, heartbeat answer and graceful close.
//!
//! Run with: `cargo run -p braid-daemon --example protocol_v2_demo`

use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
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
        "id": format!("demo-{}", next_id),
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

/// Reads the next pushed event (heartbeat, tab.focus, config.changed) if it
/// arrives within two seconds and traces it.
async fn trace_next_event(lines: &mut BufReader<OwnedReadHalf>) {
    let mut line = String::new();
    if tokio::time::timeout(
        std::time::Duration::from_secs(2),
        lines.read_line(&mut line),
    )
    .await
    .is_ok()
        && let Ok(event) = serde_json::from_str::<Value>(line.trim())
    {
        println!(
            "⇇ event {}",
            serde_json::to_string(&event).unwrap_or_default()
        );
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m7-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let sock = demo_daemon(&dir).await?;
    demo_client(&sock, &dir.to_string_lossy()).await?;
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
    // The M7 session config seam keeps the demo heartbeat visible at 2 s;
    // the M96 session pins the demo user config so the slice-2 write seam
    // persists into the throwaway dir, never the operator's real file.
    tokio::spawn(serve_with_session_config(
        listener,
        daemon.registry.clone(),
        SessionConfig {
            heartbeat_ms: 2_000,
            user_config_path: Some(dir.join("config.toml")),
        },
    ));
    println!("daemon (fake platform) listening on {}", sock.display());
    Ok(sock)
}

/// The scripted v2 client walk-through. `root_dir` is the configured
/// discovery root the slice-2 write seam targets.
async fn demo_client(sock: &std::path::Path, root_dir: &str) -> anyhow::Result<()> {
    let stream = UnixStream::connect(sock).await?;
    let (reader, writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut writer = writer;
    let mut next_id = 0u64;

    // 1. Handshake (REQ-013 + M7 T3: daemon version + server time).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        json!({"role": "raycast", "client_version": "demo", "accept": ["v2"]}),
    )
    .await?;

    // 2. Dashboard snapshot (H-026 off-lock pipeline).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "dashboard.get",
        json!({}),
    )
    .await?;

    // 3. Idempotent tab snapshot upload (H-062 semantics).
    let tab = json!({
        "browser": "brave",
        "window_id": 1,
        "tab_id": 7,
        "url": "https://chat.z.ai",
        "title": "Refactor the export path",
        "context_snippet": "",
        "status": "needs_attention",
        "is_focused": false,
        "incognito": false,
        "updated_at_ms": 1,
        "opener_tab_id": null,
        "window_bounds": null
    });
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "tab.sync",
        json!({"browser": "brave", "tabs": [tab]}),
    )
    .await?;

    // 4. Focus the synced tab: the router updates state and the push pump
    // routes the tab.focus event back to this connection's browser (§7).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "tab.focus",
        json!({"browser": "brave", "window_id": 1, "tab_id": 7}),
    )
    .await?;
    trace_next_event(&mut lines).await;

    // 5. Config round trip (H-025 validation lives behind config.set).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "config.set",
        json!({"auto_download_zip": true, "favorite_editor": "zed"}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "config.get",
        json!({}),
    )
    .await?;

    // 5b. The M96 slice-2 settings surfaces: the layered describe, the
    // per-root depth/ignore write seam (M96 T2: "Repositories: roots,
    // depth, ignore"), the M35 platform catalogue and the M110 policy
    // preview. The demo session pins the throwaway user config, so the
    // write lands in the demo dir, never the operator's real file.
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "config.describe",
        json!({}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "config.root_options.set",
        json!({"depth": 2, "ignore": ["target"], "root": root_dir}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "platforms.catalogue",
        json!({}),
    )
    .await?;
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "notifications.policies",
        json!({}),
    )
    .await?;

    // 6. Heartbeat answer (REQ-015/REQ-023).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.ping",
        json!({}),
    )
    .await?;

    // 7. Unknown methods are rejected, never acked (REQ-010).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "definitely.not_a_method",
        json!({}),
    )
    .await?;

    // 8. Graceful close: pending events flush before the socket drops (§5).
    request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.close",
        json!({}),
    )
    .await?;
    Ok(())
}
