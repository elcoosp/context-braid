//! M92 — Menu bar app (`docs/milestones/M92.md`), T3's honest read-back.
//!
//! Pins the roadmap acceptance surface verbatim:
//!
//! > **T3.** Subscribe to dashboard deltas; update icon within 100 ms of
//! > state change; respect Reduce Motion and menu bar auto-hide.
//!
//! The menu bar derives its `paused` icon state from the daemon (INV-15:
//! "honest state — the UI never guesses silently"), and the registry's
//! `ConfigView.paused` (M91 T4) must therefore ride `config.get` as an
//! additive, optional field. A v1 `update_config` flip (the seam M91
//! documented for the toggle) is visible to the next `config.get` reader —
//! a v0.2 client that ignores the unknown field keeps working.

use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn scratch(tag: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m92-{tag}-"))
        .tempdir()?;
    Ok((dir.path().to_path_buf(), dir))
}

struct Rig {
    sock: PathBuf,
    _root: tempfile::TempDir,
}

/// Starts the daemon (actor system + protocol v2 server with the v1 shim)
/// on a scratch socket — the same rig the M59 editor-registry tests use.
async fn spawn(tag: &str) -> anyhow::Result<Rig> {
    let fake = Arc::new(FakePlatform::new());
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let mut config = BraidConfig::default();
    let (root, dir_keep) = scratch(tag)?;
    config.repos.root_dir = root.to_string_lossy().into_owned();
    let daemon = braid_daemon::Daemon::start(config, tx, fake.handles()).await?;
    let sock = dir_keep.path().join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    let served = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve_with_session_config(
            listener,
            served,
            braid_daemon::SessionConfig::default(),
        )
        .await;
    });
    Ok(Rig {
        sock,
        _root: dir_keep,
    })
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

/// One raw v1 shim line on its own connection (§8: the first line decides
/// the protocol) — the exact seam `braid daemon quit` uses (M91 T4).
async fn send_v1_line(sock: &Path, line: &str) -> anyhow::Result<String> {
    let stream = UnixStream::connect(sock).await?;
    let (read_half, mut write_half) = stream.into_split();
    write_half.write_all(line.as_bytes()).await?;
    write_half.write_all(b"\n").await?;
    write_half.flush().await?;
    let mut reader = BufReader::new(read_half);
    let mut reply = String::new();
    reader.read_line(&mut reply).await?;
    if reply.trim().is_empty() {
        anyhow::bail!("the v1 shim closed the connection before answering");
    }
    Ok(reply)
}

/// M92 T3 + INV-15: `config.get` carries the paused flag, and a v1
/// `update_config` pause is visible to the next reader — the menu bar
/// renders the daemon's state, never a local guess.
#[tokio::test]
async fn config_get_reports_the_paused_flag_honestly() -> anyhow::Result<()> {
    let rig = spawn("paused-read").await?;

    // The unpaused baseline: the field is present (new daemon) and false.
    let mut reader = connect(&rig.sock).await?;
    let _ = request(
        &mut reader,
        "h0",
        "session.open",
        json!({"role": "app", "accept": ["v2"]}),
    )
    .await?;
    let reply = request(&mut reader, "c1", "config.get", json!({})).await?;
    assert_eq!(reply["kind"], "response", "{reply}");
    assert_eq!(
        reply["result"]["paused"],
        json!(false),
        "the fresh daemon reports paused=false: {reply}"
    );

    // The M91 pause toggle rides the v1 shim (schema-frozen write side).
    let ack = send_v1_line(&rig.sock, "{\"type\":\"update_config\",\"paused\":true}").await?;
    assert!(
        ack.contains("\"ack\""),
        "the pause toggle is acknowledged: {ack}"
    );

    // The next config.get reader sees the honest flipped state.
    let reply = request(&mut reader, "c2", "config.get", json!({})).await?;
    assert_eq!(
        reply["result"]["paused"],
        json!(true),
        "the pause flip is visible on the read side: {reply}"
    );
    Ok(())
}
