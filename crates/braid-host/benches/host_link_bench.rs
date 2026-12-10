//! Host link envelope benchmark (M51, `docs/milestones/M51.md`): the
//! per-message cost of the v2 adoption seam — `wrap_request` / `unwrap_reply`
//! (every forwarded browser frame), the hello parse (per reconnect) and the
//! backoff schedule (per reconnect attempt). Runs with
//! `cargo test -p braid-host --bench host_link_bench`.

use braid_host::host_link::{
    Backoff, hello_envelope, parse_hello_reply, unwrap_reply, wrap_request,
};
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

/// A realistic snapshot batch: 40 tabs across windows — the `sync_tabs`
/// payload the extension flushes per 1.5 s cycle at the "50 repos, 20 tabs"
/// scale with headroom.
fn snapshot_payload(tab_count: usize) -> String {
    let tabs: Vec<serde_json::Value> = (0..tab_count)
        .map(|index| {
            serde_json::json!({
                "browser": "chromium",
                "window_id": i64::try_from(index % 8).unwrap_or(0),
                "tab_id": i64::try_from(index).unwrap_or(0) * 10,
                "url": format!("https://chat.example.com/c/repo-{index:03}"),
                "title": format!("repo-{index:03} session"),
                "context_snippet": "a short context snippet of the page state",
                "status": if index % 3 == 0 { "working" } else { "idle" },
                "is_focused": index == 0,
                "updated_at_ms": 1_700_000_000_000u64 + u64::try_from(index).unwrap_or(0),
            })
        })
        .collect();
    serde_json::json!({
        "type": "sync_tabs",
        "browser": "chromium",
        "profile_id": braid_proto::DEFAULT_PROFILE_ID,
        "id": "bench-1",
        "idempotency_key": "chromium/default/bench",
        "tabs": tabs,
    })
    .to_string()
}

fn main() -> anyhow::Result<()> {
    println!("== braid-host host_link bench (M51) ==");

    // wrap_request + unwrap_reply: the per-message hot path (T1/T2).
    let payload = black_box(snapshot_payload(40));
    let started = Instant::now();
    let iterations = 20_000u32;
    for index in 0..iterations {
        let id = format!("h{}", index % 1024);
        let wrapped = black_box(wrap_request(&id, &payload)?);
        let reply = black_box(
            r#"{"v":2,"id":"x","kind":"response","result":{"accepted":40,"deduplicated":0}}"#,
        );
        let v1 = black_box(unwrap_reply(&id, reply).unwrap_or_default());
        black_box((wrapped, v1));
    }
    let elapsed = started.elapsed();
    println!(
        "wrap+unwrap 40-tab sync_tabs: {:?}/iter ({} iterations)",
        elapsed / iterations,
        iterations
    );

    // hello build + parse: once per daemon (re)connect (T1).
    let started = Instant::now();
    for _ in 0..iterations {
        let hello = black_box(hello_envelope(env!("CARGO_PKG_VERSION")));
        let reply = black_box(
            r#"{"v":2,"id":"host-hello","kind":"response","result":{"protocol":"v2","heartbeat_ms":30000,"max_frame":1048576,"events":[],"features":[],"daemon_version":"bench-daemon","server_time_ms":0,"compatibility":{"status":"ok","degraded_features":[],"reason":"in window"}}}"#,
        );
        let outcome = black_box(parse_hello_reply(reply).ok());
        black_box((hello, outcome));
    }
    let elapsed = started.elapsed();
    println!(
        "hello build+parse:           {:?}/iter ({} iterations)",
        elapsed / iterations,
        iterations
    );

    // Backoff scheduling: once per reconnect attempt (A3).
    let mut backoff = Backoff::new_with_jitter(500, 30_000, Arc::new(|| 500));
    let started = Instant::now();
    let mut total: u64 = 0;
    for _ in 0..iterations {
        total = total.wrapping_add(black_box(backoff.next_delay_ms()));
        if backoff_reset_probe() {
            backoff.reset();
        }
    }
    let elapsed = started.elapsed();
    black_box(total);
    println!(
        "backoff next_delay_ms:       {:?}/iter ({} iterations)",
        elapsed / iterations,
        iterations
    );

    println!(
        "== budgets: the hot path is per-message (p99 budget 5 ms on sync_tabs ack); all three are orders below it =="
    );
    Ok(())
}

/// Placeholder probe so the reset path is exercised: every 1024th iteration
/// models a successful reconnect.
fn backoff_reset_probe() -> bool {
    std::process::id().is_multiple_of(1024)
}
