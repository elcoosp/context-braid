//! Protocol v2 server benchmark (`docs/milestones/M7.md`): full request →
//! response round trips over a real Unix socket against the v2 router —
//! `dashboard.get` (H-026 off-lock pipeline), `tab.sync` (state write path)
//! and `session.ping` (minimal envelope handling). Runs with
//! `cargo test -p braid-daemon --benches`.

use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_socket(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("braid-m7-bench-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_default();
    dir.join("braid.sock")
}

fn bench_tab(browser: &str, window: i64, tab: i64) -> TabContextPayload {
    TabContextPayload {
        browser: browser.into(),
        window_id: window,
        tab_id: tab,
        opener_tab_id: None,
        incognito: false,
        url: "https://z.ai".into(),
        title: "bench turn".into(),
        context_snippet: String::new(),
        status: AgentStatus::Working,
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

async fn request(
    writer: &mut OwnedWriteHalf,
    lines: &mut BufReader<OwnedReadHalf>,
    next_id: &mut u64,
    method: &str,
    params: &serde_json::Value,
) -> String {
    *next_id += 1;
    let env = serde_json::json!({
        "v": 2,
        "id": format!("b{}", next_id),
        "kind": "request",
        "method": method,
        "params": params,
    });
    let _ = writer.write_all(env.to_string().as_bytes()).await;
    let _ = writer.write_all(b"\n").await;
    let _ = writer.flush().await;
    let mut line = String::new();
    let read = lines.read_line(&mut line).await.unwrap_or(0);
    if read == 0 {
        line.clear();
    }
    line
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let sock = temp_socket("proto");
    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = std::env::temp_dir().to_string_lossy().into_owned();
    let (push_tx, _) = broadcast::channel(64);
    let daemon = match Daemon::start(cfg, push_tx, FakePlatform::new().handles()).await {
        Ok(daemon) => daemon,
        Err(err) => {
            eprintln!("bench: could not start the daemon: {err}");
            return;
        }
    };
    let Ok(listener) = UnixListener::bind(&sock) else {
        eprintln!("bench: could not bind the socket; skipping");
        return;
    };
    tokio::spawn(serve_with_session_config(
        listener,
        daemon.registry.clone(),
        SessionConfig::default(),
    ));

    let Ok(stream) = UnixStream::connect(&sock).await else {
        eprintln!("bench: could not connect; skipping");
        return;
    };
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader);
    let mut next_id = 0u64;

    // Handshake (REQ-013) — not timed.
    let _caps = request(
        &mut writer,
        &mut lines,
        &mut next_id,
        "session.open",
        &serde_json::json!({"role": "raycast", "accept": ["v2"]}),
    )
    .await;

    let tabs: Vec<TabContextPayload> = (0..20)
        .map(|i| bench_tab(if i % 2 == 0 { "brave" } else { "chrome" }, i, i * 10))
        .collect();

    let rounds = 2_000u32;
    for phase in [
        ("session.ping", serde_json::json!({})),
        ("dashboard.get", serde_json::json!({})),
        (
            "tab.sync",
            serde_json::json!({"browser": "brave", "tabs": tabs}),
        ),
    ] {
        let started = Instant::now();
        for _ in 0..rounds {
            let reply = request(&mut writer, &mut lines, &mut next_id, phase.0, &phase.1).await;
            black_box(reply.len());
        }
        let per_call = started.elapsed() / rounds;
        println!(
            "{:<14} {:>8.3} ms/round-trip ({} rounds)",
            phase.0,
            per_call.as_secs_f64() * 1_000.0,
            rounds
        );
    }

    // M9 T3: the authorization gate on the hot path — a scope-denied call
    // still round-trips handshake → matrix check → error envelope, so the
    // denial path cost is measurable.
    let Ok(ext_stream) = UnixStream::connect(&sock).await else {
        eprintln!("bench: could not open the extension connection; skipping");
        return;
    };
    let (ext_reader, mut ext_writer) = ext_stream.into_split();
    let mut ext_lines = BufReader::new(ext_reader);
    let mut ext_id = 0u64;
    let _caps = request(
        &mut ext_writer,
        &mut ext_lines,
        &mut ext_id,
        "session.open",
        &serde_json::json!({"role": "extension", "accept": ["v2"]}),
    )
    .await;
    let started = Instant::now();
    for _ in 0..rounds {
        let reply = request(
            &mut ext_writer,
            &mut ext_lines,
            &mut ext_id,
            "repo.open",
            &serde_json::json!({"repo_path": "/tmp", "target": "editor"}),
        )
        .await;
        black_box(reply.len());
    }
    let per_call = started.elapsed() / rounds;
    println!(
        "{:<14} {:>8.3} ms/round-trip ({} rounds, E2003 denied)",
        "scope.denied",
        per_call.as_secs_f64() * 1_000.0,
        rounds
    );

    // Cleanup so repeated bench runs do not accumulate temp dirs.
    let _ = std::fs::remove_file(&sock);
}
