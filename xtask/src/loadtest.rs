//! `xtask loadtest` — the M27 T1 end-to-end load generator
//! (`docs/milestones/M27.md`): drives the real daemon stack (actors, v2
//! protocol, snapshot store) over a Unix socket with N concurrent clients
//! and records the ROADMAP §6 latencies plus process RSS to a metrics JSON
//! the `budgets --check` gate consumes.
//!
//! Run: `cargo run -p xtask -- loadtest [--clients 8] [--ops 200]
//! [--out perf/last-loadtest.json]`. The written file carries the runner
//! class so budgets stay comparable across runs (M27 T3).

use anyhow::{Context, Result, bail};
use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_model::TabContextPayload;
use braid_platform::FakePlatform;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

use crate::budgets::Metrics;

/// One client's measured op latency in microseconds.
type LatencyUs = f64;

/// Reads the process RSS in MiB from `/proc/self/status` (Linux), `0.0`
/// elsewhere — the loadtest runs on the same runner class the budgets were
/// recorded for, so the number is comparable (M27 A3).
fn process_rss_mib() -> f64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let fields = rest.split_whitespace().collect::<Vec<_>>();
            if !fields.is_empty() && fields.get(1).copied() == Some("kB") {
                return fields[0].parse::<f64>().map_or(0.0, |kib| kib / 1024.0);
            }
        }
    }
    0.0
}

/// Nearest-rank percentile of a sorted sample (0.0 for an empty sample).
fn percentile(sorted: &[LatencyUs], num: u64, den: u64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    // rank = ceil(num/den * len), integer math (no float truncation lints).
    let len = sorted.len();
    let rank = usize::try_from((num * u64::try_from(len).unwrap_or(u64::MAX)).div_ceil(den))
        .unwrap_or(len)
        .clamp(1, len);
    sorted[rank - 1] / 1000.0 // µs → ms
}

fn synthetic_tab(client: usize, op: usize) -> TabContextPayload {
    TabContextPayload {
        browser: "loadtest".into(),
        window_id: i64::try_from(client % 8).unwrap_or(0),
        tab_id: i64::try_from(client * 1000 + op % 1000).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/task-{}", op % 64),
        title: format!("repo-{}: implement feature", op % 25),
        context_snippet: format!("Path: /repos/repo-{} — applied diff", op % 25),
        status: braid_model::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Runs one client: `ops` alternating `dashboard.get` / `tab.sync` requests
/// against the daemon socket, returning the per-method latency samples.
async fn drive_client(
    sock: &Path,
    client: usize,
    ops: usize,
) -> Result<(Vec<LatencyUs>, Vec<LatencyUs>)> {
    let stream = UnixStream::connect(sock).await.context("client connect")?;
    let mut reader = BufReader::new(stream);
    let mut dashboard: Vec<LatencyUs> = Vec::with_capacity(ops);
    let mut sync: Vec<LatencyUs> = Vec::with_capacity(ops);

    let handshake = serde_json::json!({
        "v": 2, "id": "handshake", "kind": "request",
        "method": "session.open",
        "params": {"role": "cli", "accept": ["v2"]}
    });
    send_request(&mut reader, &handshake).await?;
    read_reply(&mut reader).await?;

    for op in 0..ops {
        if op % 2 == 0 {
            let request = serde_json::json!({
                "v": 2, "id": format!("d-{client}-{op}"), "kind": "request",
                "method": "dashboard.get", "params": {}
            });
            let started = Instant::now();
            send_request(&mut reader, &request).await?;
            let _reply = read_reply(&mut reader).await?;
            dashboard.push(started.elapsed().as_secs_f64() * 1_000_000.0);
        } else {
            let request = serde_json::json!({
                "v": 2, "id": format!("t-{client}-{op}"), "kind": "request",
                "method": "tab.sync",
                "params": {
                    "browser": "loadtest",
                    "tabs": [synthetic_tab(client, op)]
                }
            });
            let started = Instant::now();
            send_request(&mut reader, &request).await?;
            let _reply = read_reply(&mut reader).await?;
            sync.push(started.elapsed().as_secs_f64() * 1_000_000.0);
        }
    }
    Ok((dashboard, sync))
}

async fn send_request(
    reader: &mut BufReader<UnixStream>,
    envelope: &serde_json::Value,
) -> Result<()> {
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

/// Reads one reply line; any push event in between is drained (the loadtest
/// subscribes to nothing, so this is just reply framing).
async fn read_reply(reader: &mut BufReader<UnixStream>) -> Result<String> {
    let mut line = String::new();
    loop {
        let bytes = reader.read_line(&mut line).await?;
        if bytes == 0 {
            bail!("daemon closed the connection mid-loadtest");
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            line.clear();
            continue;
        }
        let envelope: serde_json::Value =
            serde_json::from_str(trimmed).with_context(|| format!("parsing reply: {trimmed}"))?;
        if envelope.get("kind").and_then(serde_json::Value::as_str) == Some("error") {
            bail!("daemon replied with an error envelope: {trimmed}");
        }
        if envelope.get("kind").and_then(serde_json::Value::as_str) == Some("response") {
            return Ok(trimmed.to_string());
        }
        // An event (e.g. dashboard.updated) — keep reading for the reply.
        line.clear();
    }
}

/// Runs the loadtest and writes the metrics file. Returns the same metrics
/// for immediate reporting.
///
/// # Errors
///
/// Fails when the daemon stack cannot start or a client sees an error.
pub async fn run_loadtest(clients: usize, ops: usize, out: &Path) -> Result<Metrics> {
    if clients == 0 || ops == 0 {
        bail!("--clients and --ops must be positive");
    }
    let dir = tempfile::tempdir().context("temp dir for the loadtest socket")?;
    let sock: PathBuf = dir.path().join("loadtest.sock");
    let listener = UnixListener::bind(&sock).context("bind loadtest socket")?;
    let (push_tx, _) = broadcast::channel(1024);
    let daemon = Daemon::start(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
    )
    .await
    .context("start daemon")?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        // The serving task ends with the daemon; its error is the shutdown path.
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });

    let started = Instant::now();
    let mut handles = Vec::with_capacity(clients);
    for client in 0..clients {
        let sock = sock.clone();
        handles.push(tokio::spawn(async move {
            drive_client(&sock, client, ops).await
        }));
    }
    let mut dashboard: Vec<LatencyUs> = Vec::new();
    let mut sync: Vec<LatencyUs> = Vec::new();
    for handle in handles {
        let (d, s) = handle
            .await
            .map_err(|e| anyhow::anyhow!("client task failed: {e}"))??;
        dashboard.extend(d);
        sync.extend(s);
    }
    let elapsed = started.elapsed();

    dashboard.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sync.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rss_mib = process_rss_mib();
    let total_ops = dashboard.len() + sync.len();
    let metrics = Metrics {
        metrics: [
            (
                "dashboard_get_p99_ms".to_string(),
                percentile(&dashboard, 99, 100),
            ),
            (
                "sync_tabs_ack_p99_ms".to_string(),
                percentile(&sync, 99, 100),
            ),
            ("daemon_rss_mb".to_string(), rss_mib),
        ]
        .into_iter()
        .collect(),
        runner: Some(runner_class()),
    };
    let out_path = if out.is_absolute() {
        out.to_path_buf()
    } else {
        std::env::current_dir()?.join(out)
    };
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let report = serde_json::json!({
        "metrics": metrics.metrics,
        "runner": metrics.runner,
        "clients": clients,
        "ops_per_client": ops,
        "total_ops": total_ops,
        "elapsed_s": elapsed.as_secs_f64(),
        "ops_per_s": f64::from(u32::try_from(total_ops).unwrap_or(u32::MAX)) / elapsed.as_secs_f64(),
        "dashboard_p50_ms": percentile(&dashboard, 1, 2),
        "dashboard_p90_ms": percentile(&dashboard, 9, 10),
        "dashboard_p99_ms": percentile(&dashboard, 99, 100),
        "sync_p50_ms": percentile(&sync, 1, 2),
        "sync_p90_ms": percentile(&sync, 9, 10),
        "sync_p99_ms": percentile(&sync, 99, 100),
        "recorded_for": "M27 A3 (docs/milestones/M27.md): v0.5 baseline"
    });
    std::fs::write(&out_path, serde_json::to_string_pretty(&report)?)?;
    println!(
        "loadtest: {total_ops} ops in {elapsed:.1?} ({:.0} ops/s) → {}",
        report["ops_per_s"],
        out_path.display()
    );
    println!(
        "dashboard.get p50/p90/p99 = {:.3}/{:.3}/{:.3} ms · tab.sync p50/p90/p99 = {:.3}/{:.3}/{:.3} ms · RSS = {rss_mib:.1} MiB",
        report["dashboard_p50_ms"],
        report["dashboard_p90_ms"],
        report["dashboard_p99_ms"],
        report["sync_p50_ms"],
        report["sync_p90_ms"],
        report["sync_p99_ms"],
    );
    Ok(metrics)
}

/// The pinned runner class (M27 T3: budgets are per runner class).
#[must_use]
pub fn runner_class() -> String {
    "linux-x86_64-sandbox".to_string()
}

/// CLI entry: `cargo run -p xtask -- loadtest [clients] [ops] [out]`.
///
/// # Errors
///
/// Propagates the loadtest failure.
pub fn run_loadtest_cli(args: &[String]) -> Result<()> {
    let mut clients = 8usize;
    let mut ops = 200usize;
    let mut out = PathBuf::from("perf/last-loadtest.json");
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--clients" => {
                clients = rest
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("--clients needs a number")?;
            }
            "--ops" => {
                ops = rest
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("--ops needs a number")?;
            }
            "--out" => {
                out = PathBuf::from(rest.next().context("--out needs a path")?);
            }
            other => bail!("unknown loadtest flag `{other}` (supported: --clients, --ops, --out)"),
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;
    let metrics = runtime.block_on(run_loadtest(clients, ops, &out))?;
    println!("recorded: {:?}", metrics.metrics.iter().collect::<Vec<_>>());
    Ok(())
}
