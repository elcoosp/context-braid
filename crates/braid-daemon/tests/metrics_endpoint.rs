//! M17 metrics endpoint tests — local metrics and internal tracing
//! (`docs/milestones/M17.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M17 T2** — "`braid stats [--watch --json]` and a hidden debug
//!   endpoint `metrics.get`." (see `metrics_get_is_a_hidden_debug_endpoint`)
//! - **M17 A2** — "`braid stats` shows live numbers during the e2e test
//!   run." (see `metrics_get_reports_live_ipc_latency_after_traffic` and
//!   `stats_client_fetches_metrics_over_ipc`)
//! - **M17 A3** — "No metric includes user content." (see
//!   `metrics_catalogue_is_closed_and_label_keys_are_allowlisted`)
//!
//! Each test cites the milestone id it exercises so reviewers can verify
//! plan-fidelity against `docs/milestones/M17.md`.

use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m17-metrics-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn state_with() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

fn spawn_server(tag: &str, registry: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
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

fn request(id: &str, method: &str, role: &str) -> Value {
    json!({
        "v": 2,
        "id": id,
        "kind": "request",
        "method": method,
        "params": {"role": role, "client_version": "0.4.0", "accept": ["v2"]}
    })
}

/// Opens a session with `role` and returns the handshake reply.
async fn open_session(reader: &mut BufReader<UnixStream>, role: &str) -> anyhow::Result<Value> {
    send_json(reader, &request("h0", "session.open", role)).await?;
    read_json(reader).await
}

async fn call(reader: &mut BufReader<UnixStream>, id: &str, method: &str) -> anyhow::Result<Value> {
    send_json(
        reader,
        &json!({"v": 2, "id": id, "kind": "request", "method": method, "params": {}}),
    )
    .await?;
    read_json(reader).await
}

/// M17 T2 — "`braid stats [--watch --json]` and a hidden debug endpoint
/// `metrics.get`." Hidden means: handshake-gated, scope-gated to the
/// operator roles (`cli`/`app`), and refused for sensing/plugin roles with
/// the M9 `E2003`; a session-less call keeps its `E2002`.
#[tokio::test]
async fn metrics_get_is_a_hidden_debug_endpoint() -> anyhow::Result<()> {
    let sock = spawn_server("hidden", state_with().await?)?;

    // Handshake still comes first (REQ-014).
    let mut reader = connect(&sock).await?;
    send_json(
        &mut reader,
        &json!({"v": 2, "id": "a", "kind": "request", "method": "metrics.get", "params": {}}),
    )
    .await?;
    let reply = read_json(&mut reader).await?;
    assert_eq!(reply["error"]["code"], 2002, "no handshake: {reply}");

    // Operator role (cli) is allowed.
    let open = open_session(&mut reader, "cli").await?;
    assert_eq!(open["kind"], "response", "cli handshake: {open}");
    let reply = call(&mut reader, "m1", "metrics.get").await?;
    assert_eq!(
        reply["kind"], "response",
        "cli may call metrics.get: {reply}"
    );
    assert!(
        reply["result"]["metrics"].is_array(),
        "metrics.get returns a metric list: {reply}"
    );

    // Sensing role is refused (M9 T3 matrix, E2003) — the endpoint is
    // operator-facing, not for extensions.
    let mut ext = connect(&sock).await?;
    open_session(&mut ext, "extension").await?;
    let reply = call(&mut ext, "m2", "metrics.get").await?;
    assert_eq!(reply["error"]["code"], 2003, "extension denied: {reply}");

    // Plugin role is refused too (declared read/subscribe set only).
    let mut plugin = connect(&sock).await?;
    open_session(&mut plugin, "plugin").await?;
    let reply = call(&mut plugin, "m3", "metrics.get").await?;
    assert_eq!(reply["error"]["code"], 2003, "plugin denied: {reply}");
    Ok(())
}

/// M17 A2 — "`braid stats` shows live numbers during the e2e test run."
/// After real IPC traffic the registry must report per-method latency
/// samples with count ≥ 1 (the numbers `braid stats` prints).
#[tokio::test]
async fn metrics_get_reports_live_ipc_latency_after_traffic() -> anyhow::Result<()> {
    let sock = spawn_server("live", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;
    // Two dashboard reads produce two timed `dashboard.get` requests.
    let first = call(&mut reader, "d1", "dashboard.get").await?;
    assert_eq!(first["kind"], "response", "traffic: {first}");
    let second = call(&mut reader, "d2", "dashboard.get").await?;
    assert_eq!(second["kind"], "response", "traffic: {second}");

    let reply = call(&mut reader, "m1", "metrics.get").await?;
    let metrics = reply["result"]["metrics"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("metrics.get must return a metrics list"))?;
    let ipc = metrics
        .iter()
        .find(|m| m["name"] == "ipc.latency_ms" && m["labels"]["method"] == "dashboard.get")
        .ok_or_else(|| {
            anyhow::anyhow!("per-method IPC latency metric must exist after traffic (M17 T1)")
        })?;
    assert!(
        ipc["count"].as_u64().unwrap_or(0) >= 2,
        "both requests must be counted: {ipc}"
    );
    Ok(())
}

/// M17 A3 — "No metric includes user content." The wire-visible catalogue is
/// closed: only registry-known metric names and the allowlisted label keys
/// (`method`, `repo`) can appear, so titles/URLs/prompts can never become
/// metric identity over IPC.
#[tokio::test]
async fn metrics_catalogue_is_closed_and_label_keys_are_allowlisted() -> anyhow::Result<()> {
    let sock = spawn_server("closed", state_with().await?)?;
    let mut reader = connect(&sock).await?;
    open_session(&mut reader, "cli").await?;
    let reply = call(&mut reader, "m1", "metrics.get").await?;
    let metrics = reply["result"]["metrics"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("metrics.get must return a metrics list"))?;

    let catalogue: &[&str] = &[
        "ipc.latency_ms",
        "snapshot.rebuild_ms",
        "git.status_ms",
        "ax.call_ms",
        "notify.decision_ms",
        "notify.app_delivery",
        "notify.helper_fallback",
        "daemon.rss_bytes",
        "daemon.open_fds",
        "events.dropped",
        "labels.overflow",
        "metrics.rejected",
    ];
    for sample in metrics {
        let name = sample["name"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("metric sample must carry a name"))?;
        assert!(
            catalogue.contains(&name),
            "metric {name:?} is outside the closed catalogue (M17 A3)"
        );
        if let Some(labels) = sample["labels"].as_object() {
            for key in labels.keys() {
                assert!(
                    key == "method" || key == "repo",
                    "label key {key:?} is outside the allowlist (M17 A3)"
                );
            }
        }
    }
    Ok(())
}

/// M17 A2 — "`braid stats` shows live numbers during the e2e test run."
/// The CLI-side fetch helper (what `braid stats` runs) must work over a real
/// daemon socket and return parsed samples.
#[tokio::test]
async fn stats_client_fetches_metrics_over_ipc() -> anyhow::Result<()> {
    let sock = spawn_server("stats", state_with().await?)?;
    // The helper drives the blocking std client in a background thread so
    // the async test runtime is not blocked on the handshake round trips.
    let sock_for_task = sock.clone();
    let fetched = tokio::task::spawn_blocking(move || {
        braid_daemon::metrics::stats::fetch_metrics(&sock_for_task)
    })
    .await
    .map_err(|err| anyhow::anyhow!("stats client task panicked: {err}"))??;
    assert!(
        !fetched.metrics.is_empty(),
        "a live daemon always exposes at least the process gauges"
    );
    Ok(())
}
