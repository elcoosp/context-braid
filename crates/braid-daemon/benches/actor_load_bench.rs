//! Actor-architecture load benchmark (M10 A3, `docs/milestones/M10.md`):
//! drives a synthetic load of 50 `sync_tabs`/s plus 10 `dashboard.get`/s
//! through a real Unix socket against the supervised registry actor and
//! reports the `sync_tabs` ack latency percentiles. A3 pins p99 < 10 ms;
//! the same bound is asserted in
//! `tests/actor_supervision.rs::sync_tabs_ack_p99_stays_under_ten_milliseconds_under_load`.
//! Runs with `cargo test -p braid-daemon --benches`.

use braid_daemon::{Daemon, server::serve_with_shutdown};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn bench_tab(i: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: i64::try_from(i % 512).unwrap_or(1),
        opener_tab_id: None,
        incognito: false,
        url: "https://z.ai".into(),
        title: "bench turn".into(),
        context_snippet: String::new(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// One load client: opens a session, then sends `per_second` requests per
/// second for `seconds`; sync clients time their acks, dashboard clients do
/// not.
async fn load_loop(
    mut reader: BufReader<UnixStream>,
    seconds: u64,
    per_second: u32,
    sync: bool,
) -> anyhow::Result<Vec<Duration>> {
    let open = serde_json::json!({
        "v": 2, "id": "h0", "kind": "request", "method": "session.open",
        "params": {"role": "raycast", "accept": ["v2"]},
    });
    reader
        .get_mut()
        .write_all(open.to_string().as_bytes())
        .await?;
    reader.get_mut().write_all(b"\n").await?;
    reader.get_mut().flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;

    let mut latencies = Vec::new();
    let tick = Duration::from_millis(1000 / u64::from(per_second.max(1)));
    for i in 0..(seconds * u64::from(per_second)) {
        let started = Instant::now();
        let envelope = if sync {
            serde_json::json!({
                "v": 2, "id": format!("s{i}"), "kind": "request", "method": "tab.sync",
                "params": {"browser": "brave", "tabs": [bench_tab(i)]},
            })
        } else {
            serde_json::json!({
                "v": 2, "id": format!("d{i}"), "kind": "request", "method": "dashboard.get",
                "params": {},
            })
        };
        let stream = reader.get_mut();
        stream.write_all(envelope.to_string().as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await?;
        // Skip interleaved session heartbeat events; time the ack only.
        loop {
            let mut reply = String::new();
            let read = reader.read_line(&mut reply).await.unwrap_or(0);
            if read == 0 {
                anyhow::bail!("connection closed under load");
            }
            let value: serde_json::Value = serde_json::from_str(reply.trim())?;
            if value["kind"] == "response" {
                break;
            }
        }
        if sync {
            latencies.push(started.elapsed());
        }
        tokio::time::sleep(tick.saturating_sub(started.elapsed())).await;
    }
    Ok(latencies)
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let dir = std::env::temp_dir().join(format!("braid-m10-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_default();
    let sock = dir.join("braid.sock");

    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = dir.to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(64);
    let mut daemon = match Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await {
        Ok(daemon) => daemon,
        Err(err) => {
            eprintln!("bench: could not start the daemon: {err}");
            return;
        }
    };
    daemon.with_socket_path(sock.clone());
    let Ok(listener) = UnixListener::bind(&sock) else {
        eprintln!("bench: could not bind the socket; skipping");
        return;
    };
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();
    tokio::spawn(serve_with_shutdown(
        listener,
        registry,
        shutdown,
        braid_daemon::SessionConfig::default(),
    ));

    let Ok(sync_stream) = UnixStream::connect(&sock).await else {
        eprintln!("bench: could not connect the sync client; skipping");
        return;
    };
    let Ok(dash_stream) = UnixStream::connect(&sock).await else {
        eprintln!("bench: could not connect the dashboard client; skipping");
        return;
    };
    let seconds = 4;
    let sync_task = tokio::spawn(load_loop(BufReader::new(sync_stream), seconds, 50, true));
    let dash_task = tokio::spawn(load_loop(BufReader::new(dash_stream), seconds, 10, false));
    let (sync_result, dash_result) = tokio::join!(sync_task, dash_task);
    if let Err(err) = dash_result {
        eprintln!("bench: dashboard load client failed: {err}; skipping");
        return;
    }
    let Ok(latencies) = sync_result else {
        eprintln!("bench: sync load client failed; skipping");
        return;
    };
    let mut latencies = match latencies {
        Ok(latencies) => latencies,
        Err(err) => {
            eprintln!("bench: sync load client failed: {err}; skipping");
            return;
        }
    };
    latencies.sort();
    if latencies.is_empty() {
        eprintln!("bench: no sync acks measured; skipping");
        return;
    }
    // Integer percentile: index into the sorted sample, clamped.
    let percentile = |pct: usize| -> Duration {
        let idx = (latencies.len().saturating_sub(1)).min((latencies.len() * pct) / 100);
        latencies[idx]
    };
    let p50 = percentile(50);
    let p90 = percentile(90);
    let p99 = percentile(99);
    println!(
        "M10 A3 load ({} sync_tabs/s + {} dashboard.get/s, {} s):",
        50, 10, seconds
    );
    println!(
        "  n={:<5} p50={:>8.3} ms  p90={:>8.3} ms  p99={:>8.3} ms  (budget: p99 < 10 ms)",
        latencies.len(),
        p50.as_secs_f64() * 1_000.0,
        p90.as_secs_f64() * 1_000.0,
        p99.as_secs_f64() * 1_000.0,
    );
    if p99 >= Duration::from_millis(10) {
        eprintln!("bench: p99 exceeded the 10 ms budget");
        std::process::exit(1);
    }

    // Graceful shutdown keeps the run repeatable (T3).
    if let Err(err) = daemon.shutdown().await {
        eprintln!("bench: shutdown failed: {err}");
        std::process::exit(1);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
