//! M23 — Cross-component version handshake: the daemon side of the wire
//! contract (`docs/milestones/M23.md` T1). The handshake answer carries the
//! computed compatibility verdict so every client can render one actionable
//! "Update X" call-to-action (T3).
//!
//! Milestone acceptance criterion pinned here (quote for plan-fidelity):
//! - **M23 A1** — "A v0.2.0 Raycast against a new daemon works via the shim;
//!   a new Raycast against an old daemon shows an actionable message."
//!   Daemon side: the in-window client gets `ok`, the too-old client gets
//!   `upgrade_client`, and a client that declares no identity (a pre-M23
//!   Raycast) is served exactly as before with no verdict pressure — the
//!   shim path stays untouched (pinned by the M7 A3 conformance test).
//!
//! Each test cites the M23 task it exercises so reviewers can verify
//! plan-fidelity against `docs/milestones/M23.md`.

use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m23-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Boots the daemon registry and serves it on a throwaway Unix socket
/// (same harness as the M7 conformance tests).
async fn spawn_server(tag: &str) -> anyhow::Result<PathBuf> {
    let (tx, _) = broadcast::channel(16);
    let daemon = Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles()).await?;
    let registry = daemon.registry.clone();
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    Ok(BufReader::new(UnixStream::connect(sock).await?))
}

async fn send_json(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

async fn read_json(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// `session.open` with a full M23 identity declaration.
async fn open_session(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    identity: Value,
) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({
            "v": 2,
            "id": id,
            "kind": "request",
            "method": "session.open",
            "params": identity,
        }),
    )
    .await?;
    let reply = read_json(reader).await?;
    assert_eq!(reply["kind"], "response", "handshake must respond: {reply}");
    Ok(reply["result"].clone())
}

/// M23 T1: the handshake result carries the computed verdict — an in-window
/// raycast client is `ok` with no degraded features.
#[tokio::test]
async fn handshake_reports_ok_verdict_for_in_window_client() -> anyhow::Result<()> {
    let sock = spawn_server("ok").await?;
    let mut reader = connect(&sock).await?;
    let caps = open_session(
        &mut reader,
        "m23-ok",
        json!({
            "role": "raycast",
            "client_version": "0.2.0",
            "component": "raycast",
            "protocol_min": "v2",
            "protocol_max": "v2",
            "accept": ["v2"]
        }),
    )
    .await?;
    let verdict = &caps["compatibility"];
    assert!(
        verdict.is_object(),
        "M23 T1: session.open must carry a compatibility verdict: {caps}"
    );
    assert_eq!(verdict["status"], "ok", "in-window client: {verdict}");
    assert!(
        verdict["degraded_features"]
            .as_array()
            .is_none_or(|f| f.is_empty()),
        "an in-window v2 client loses nothing: {verdict}"
    );
    Ok(())
}

/// M23 T1: a client older than the matrix window gets `upgrade_client`.
#[tokio::test]
async fn handshake_reports_upgrade_client_for_too_old_version() -> anyhow::Result<()> {
    let sock = spawn_server("upgrade-client").await?;
    let mut reader = connect(&sock).await?;
    let caps = open_session(
        &mut reader,
        "m23-old",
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
    assert_eq!(
        caps["compatibility"]["status"], "upgrade_client",
        "M23 T1: too-old client is told to upgrade itself: {caps}"
    );
    Ok(())
}

/// M23 T1 `degraded(features)`: a `v1`-capped peer keeps serving (shim
/// surface) and learns exactly which features it cannot carry.
#[tokio::test]
async fn handshake_reports_degraded_features_for_v1_capped_peer() -> anyhow::Result<()> {
    let sock = spawn_server("degraded").await?;
    let mut reader = connect(&sock).await?;
    let caps = open_session(
        &mut reader,
        "m23-degraded",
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
    let verdict = &caps["compatibility"];
    assert_eq!(verdict["status"], "degraded", "M23 T1: {verdict}");
    let degraded = verdict["degraded_features"]
        .as_array()
        .expect("degraded verdict names the features");
    assert!(
        degraded.iter().any(|f| f == "dashboard.subscription"),
        "subscriptions are v2-only: {degraded:?}"
    );
    assert!(
        degraded.iter().any(|f| f == "asp.v1"),
        "ASP is v2-only: {degraded:?}"
    );
    Ok(())
}

/// M23 A1 (daemon half): a pre-M23 client declaring no identity is served
/// exactly as before — no verdict object, no refusal, same capabilities.
#[tokio::test]
async fn pre_m23_client_without_identity_sees_no_verdict() -> anyhow::Result<()> {
    let sock = spawn_server("no-identity").await?;
    let mut reader = connect(&sock).await?;
    let caps = open_session(
        &mut reader,
        "m23-legacy",
        json!({"role": "raycast", "client_version": "0.2.0", "accept": ["v2"]}),
    )
    .await?;
    assert!(
        caps["compatibility"].is_null(),
        "M23 A1: identity-free clients keep the M7 capabilities shape: {caps}"
    );
    assert_eq!(caps["protocol"], "v2", "capabilities unchanged (REQ-013)");
    Ok(())
}

/// M23 T1: a peer whose protocol floor exceeds every major the daemon
/// serves is refused with the registry's `E2004` (version unsupported).
#[tokio::test]
async fn peer_requiring_unknown_major_is_refused_with_e2004() -> anyhow::Result<()> {
    let sock = spawn_server("e2004").await?;
    let mut reader = connect(&sock).await?;
    send_json(
        &mut reader,
        &json!({
            "v": 2,
            "id": "m23-v3",
            "kind": "request",
            "method": "session.open",
            "params": {
                "role": "cli",
                "client_version": "0.2.0",
                "component": "cli",
                "protocol_min": "v3",
                "protocol_max": "v3",
                "accept": ["v2"]
            }
        }),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["kind"], "error", "M23 T1: {reply}");
    assert_eq!(reply["error"]["code"], 2004, "E2004 version unsupported");
    Ok(())
}
