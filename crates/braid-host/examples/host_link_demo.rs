//! M51 — host link demo (`docs/milestones/M51.md`): the protocol-v2 thin
//! transport end to end against an in-process fake daemon.
//!
//! Shows the three contracts the milestone pins: the `session.open` hello
//! (T1), the stamped acks for envelope-wrapped browser frames (T2) and the
//! honest outage behavior — an idempotent snapshot queued while the daemon
//! is down, redelivered exactly once after the restart (A1). Runs with
//! `cargo run -p braid-host --example host_link_demo`.

use braid_host::host_link::{FrameOutcome, HostLink, HostLinkConfig};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    println!("== braid-host host_link demo (M51) ==");
    let dir = std::env::temp_dir().join(format!("braid-m51-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("braid.sock");
    // The socket path is ASCII (a temp tag); lossy keeps the demo total.
    let demo_path = path.to_string_lossy().into_owned();
    let shutdown = spawn_fake_daemon(&path)?;

    let mut link = HostLink::new(HostLinkConfig::fast());
    let hello = link.connect(&demo_path)?;
    println!(
        "hello: daemon {} negotiated, verdict {:?}",
        hello.daemon_version,
        hello.compatibility.map(|v| v.status)
    );

    // A well-formed snapshot: wrapped into a `tab.sync` request, the reply
    // is the daemon's real ack stamped with the browser's message id (T2).
    let mut sink = Vec::new();
    let outcome = link.handle_frame(&demo_path, &snapshot("m1", "first"), &mut sink)?;
    print_outcome("first snapshot", &outcome);

    // Kill the daemon: the next snapshot is queued (bounded) and the browser
    // receives an explicit error — never a fabricated ack (A1).
    shutdown.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(&path); // wake the accept loop so it exits
    thread::sleep(Duration::from_millis(50));
    let outcome = link.handle_frame(&demo_path, &snapshot("m2", "while-down"), &mut sink)?;
    print_outcome("snapshot while the daemon is down", &outcome);
    println!("queued for redelivery: {} message(s)", link.queued_count());

    // Restart on the same socket path: the next frame reconnects (backoff
    // paced), the queue drains in order and every queued message is
    // delivered exactly once (A1). The restarted daemon binds a fresh inode
    // beside the path, which is then renamed into place.
    let restart_path = dir.join("braid-restart.sock");
    let shutdown_two = spawn_fake_daemon(&restart_path)?;
    std::fs::rename(&restart_path, &path)?;
    let outcome = link.handle_frame(&demo_path, &snapshot("m3", "after-restart"), &mut sink)?;
    print_outcome("snapshot after the restart", &outcome);
    println!("queued after the drain: {}", link.queued_count());

    // A2: an oversized message is rejected locally and the port survives.
    let oversized = format!(
        r#"{{"type":"sync_tabs","browser":"chromium","id":"big","tabs":[{{"context_snippet":"{}"}}]}}"#,
        "x".repeat(2 * 1024 * 1024)
    );
    let outcome = link.handle_frame(&demo_path, &oversized, &mut sink)?;
    print_outcome("oversized snapshot", &outcome);
    println!("link still connected: {}", link.is_connected());

    shutdown_two.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(&path);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

fn print_outcome(label: &str, outcome: &FrameOutcome) {
    match outcome {
        FrameOutcome::Reply(line) => println!("{label}: reply {line}"),
        FrameOutcome::Queued => println!("{label}: queued for redelivery"),
    }
}

fn snapshot(id: &str, marker: &str) -> String {
    serde_json::json!({
        "type": "sync_tabs",
        "browser": "chromium",
        "id": id,
        "idempotency_key": format!("chromium/demo/{marker}"),
        "tabs": [{"browser": "chromium", "window_id": 1, "tab_id": 11,
                  "url": format!("https://chat.example.com/c/{marker}"),
                  "title": marker, "context_snippet": "", "status": "working",
                  "is_focused": false, "updated_at_ms": 1u64}]
    })
    .to_string()
}

/// A minimal fake protocol-v2 daemon: hello → capabilities, catalogue
/// methods → typed replies. Spawning twice on the same path demonstrates
/// the reconnect path (the second bind reuses the path).
fn spawn_fake_daemon(path: &PathBuf) -> anyhow::Result<Arc<AtomicBool>> {
    let listener = UnixListener::bind(path)?;
    let shutdown = Arc::new(AtomicBool::new(false));
    thread::spawn({
        let shutdown = Arc::clone(&shutdown);
        move || {
            for stream in listener.incoming() {
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { break };
                serve(stream);
            }
        }
    });
    Ok(shutdown)
}

fn serve(stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).map_or(true, |n| n == 0) {
        return;
    }
    let hello_id = serde_json::from_str::<serde_json::Value>(line.trim())
        .ok()
        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
        .unwrap_or_else(|| "host-hello".to_string());
    let caps = serde_json::json!({
        "v": 2, "id": hello_id, "kind": "response",
        "result": {
            "protocol": "v2", "heartbeat_ms": 30_000u64, "max_frame": 1_048_576u32,
            "events": [], "features": [],
            "daemon_version": "demo-daemon", "server_time_ms": 0u64,
            "compatibility": {"status": "ok", "degraded_features": [], "reason": "in window"}
        }
    });
    if writeln!(writer, "{caps}").is_err() {
        return;
    }
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let id = value.get("id").and_then(|i| i.as_str()).unwrap_or("");
        let reply = serde_json::json!({
            "v": 2, "id": id, "kind": "response",
            "result": {"accepted": 1u32, "deduplicated": 0u32}
        });
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
    }
}
