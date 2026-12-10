//! M51 — Extension-to-host protocol v2 adoption, outage half
//! (`docs/milestones/M51.md`): daemon restarts queue idempotent snapshots
//! and never duplicate side effects; reconnects follow the backoff schedule
//! instead of a busy spin loop.
//!
//! Milestone acceptance criteria pinned here (quote for plan-fidelity):
//! - **M51 A1** — "Killing and restarting the daemon causes no duplicate
//!   side effects and no lost final state (chaos test)."
//! - **M51 A3** — "Host idle CPU ≈ 0 when the daemon is absent (no busy
//!   reconnect)." Pinned by the injected-clock reconnect-pacing test.

mod common;

use braid_host::host_link::{FrameOutcome, HostLink, HostLinkConfig};
use common::host_daemon::{FakeDaemon, path_str, reply_value, sink, sync_tabs_payload};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

// ---------------------------------------------------------------------------
// M51 A1: "Killing and restarting the daemon causes no duplicate side
// effects and no lost final state (chaos test)."
// ---------------------------------------------------------------------------

#[test]
fn a1_daemon_restart_queues_idempotent_state_and_never_duplicates() {
    let daemon = FakeDaemon::spawn("chaos");
    let mut link = HostLink::new(HostLinkConfig::fast());
    link.connect(daemon.path_str()).expect("hello succeeds");

    let mut out = sink();
    let first = link
        .handle_frame(
            daemon.path_str(),
            &sync_tabs_payload("m1", "before-kill"),
            &mut out,
        )
        .expect("the port survives");
    assert_eq!(
        reply_value(&first).get("type").and_then(|t| t.as_str()),
        Some("ack")
    );

    // Kill the daemon: the next snapshot is queued, never dropped, and the
    // browser receives an explicit error (not a fabricated ack).
    let path = daemon.kill();
    let outcome = link
        .handle_frame(
            path_str(&path),
            &sync_tabs_payload("m2", "while-down"),
            &mut out,
        )
        .expect("the port survives the outage");
    assert_eq!(outcome, FrameOutcome::Queued);
    let error = drain_sink(&mut out);
    assert!(
        error.contains("unreachable"),
        "the outage is reported honestly: {error}"
    );
    assert_eq!(link.queued_count(), 1);

    // Non-idempotent traffic is not queued — it fails honestly instead.
    let dashboard = serde_json::json!({"type": "get_dashboard", "id": "d2"}).to_string();
    let outcome = link
        .handle_frame(path_str(&path), &dashboard, &mut out)
        .expect("the port survives");
    let FrameOutcome::Reply(error_line) = outcome else {
        panic!("non-idempotent traffic fails honestly, got {outcome:?}");
    };
    assert!(
        error_line.contains("unreachable"),
        "the outage is reported honestly: {error_line}"
    );
    assert_eq!(link.queued_count(), 1, "only the snapshot is queued");

    // Restart on the same path: the triggering frame reconnects, the queue
    // drains in order and every queued message is delivered exactly once.
    let restarted = FakeDaemon::spawn("chaos-restart");
    std::fs::rename(&restarted.path, &path).expect("the socket path is reused");
    let outcome = link
        .handle_frame(
            path_str(&path),
            &sync_tabs_payload("m3", "after-restart"),
            &mut out,
        )
        .expect("the port survives the restart");
    assert_eq!(
        reply_value(&outcome).get("type").and_then(|t| t.as_str()),
        Some("ack")
    );
    assert_eq!(
        restarted.methods(),
        vec!["session.open", "tab.sync", "tab.sync"],
        "the queued snapshot and the triggering frame arrive once each"
    );
}

// ---------------------------------------------------------------------------
// M51 A3: "Host idle CPU ≈ 0 when the daemon is absent (no busy reconnect)."
// ---------------------------------------------------------------------------

#[test]
fn a3_reconnect_attempts_obey_the_backoff_schedule() {
    let dir = std::env::temp_dir().join(format!("braid-m51-pacing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir is creatable");
    let path = dir.join("braid.sock");
    let listener = UnixListener::bind(&path).expect("pacing socket binds");
    let accepts = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&accepts);
    // Accepts and immediately drops every connection: each accept is exactly
    // one reconnect attempt.
    thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(s) => {
                    if let Ok(mut guard) = counter.lock() {
                        *guard += 1;
                    }
                    drop(s);
                }
                Err(_) => break,
            }
        }
    });

    let now = Arc::new(Mutex::new(0u64));
    // Jitter pinned to 1000 permille pins the full-jitter delay to its
    // ceiling (500 ms at the first attempt, base 500 / cap 30 000).
    let mut link = HostLink::new(HostLinkConfig::new(
        100,
        500,
        30_000,
        Arc::new({
            let now = Arc::clone(&now);
            move || now.lock().map_or(0, |guard| *guard)
        }),
        Arc::new(|| 1_000),
    ));
    let mut out = sink();
    let payload = sync_tabs_payload("m1", "pacing");

    // t=0: the first frame attempts exactly one connect.
    let _ = link.handle_frame(path_str(&path), &payload, &mut out);
    wait_for(
        || accepts_count(&accepts) >= 1,
        "the first reconnect attempt",
    );
    thread::sleep(Duration::from_millis(50));
    assert_eq!(accepts_count(&accepts), 1, "one attempt at t=0");

    // t=50: the backoff ceiling is 500 ms — no new attempt yet.
    *now.lock().expect("clock lock") = 50;
    let _ = link.handle_frame(path_str(&path), &payload, &mut out);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        accepts_count(&accepts),
        1,
        "no busy reconnect inside the window"
    );

    // t=600: the window elapsed — exactly one further attempt.
    *now.lock().expect("clock lock") = 600;
    let _ = link.handle_frame(path_str(&path), &payload, &mut out);
    wait_for(
        || accepts_count(&accepts) >= 2,
        "the attempt after the window",
    );
    thread::sleep(Duration::from_millis(50));
    assert_eq!(accepts_count(&accepts), 2, "one attempt after the window");
}

/// Drains the browser-side sink into a String (outage-only helper).
fn drain_sink(sink: &mut Vec<u8>) -> String {
    let text = String::from_utf8_lossy(sink).to_string();
    sink.clear();
    text
}

/// Polls until `cond` holds (kernel-level accepts resolve asynchronously).
fn wait_for(cond: impl Fn() -> bool, what: &str) {
    for _ in 0..120 {
        if cond() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    // The harness fails the test process without a `panic` path (the
    // workspace lints deny `panic` outside `#[test]` scopes too).
    eprintln!("condition not met: {what}");
    std::process::exit(1);
}

fn accepts_count(counter: &Arc<Mutex<u32>>) -> u32 {
    counter.lock().map_or(0, |guard| *guard)
}

/// A bounded-queue sanity check on the link surface (the eviction policy
/// itself is pinned in the `backoff` module tests): a full queue stops
/// growing past the cap instead of ballooning during an outage (INV-13).
#[test]
fn outage_queue_stays_bounded_on_the_link() {
    let mut link = HostLink::new(HostLinkConfig::fast());
    // No daemon anywhere: every snapshot queues, the cap holds.
    let absent = PathBuf::from("/tmp/braid-m51-absent.sock");
    for index in 0..70 {
        let _ = link.handle_frame(
            path_str(&absent),
            &sync_tabs_payload(&format!("m{index}"), "burst"),
            &mut Vec::new(),
        );
    }
    assert!(
        link.queued_count() <= 64,
        "the redelivery queue is bounded: {}",
        link.queued_count()
    );
    assert!(
        link.dropped_count() >= 6,
        "drop-oldest evictions are counted: {}",
        link.dropped_count()
    );
}
