//! M138 integration test — the relay binary's HTTP surface (T1/A1):
//! a real loopback round trip `POST → GET list → GET fetch → DELETE` through
//! the hand-rolled HTTP/1.1 framing. The pure `handle_request` invariants
//! (TTL, size caps, rate limit, no-plaintext) are pinned in `src/relay.rs`;
//! this file pins the wire.
//!
//! Test oracle: `docs/milestones/M138.md` A1 — "Round trip upload →
//! ingestion works in the transport conformance suite with the relay." The
//! transport conformance (daemon-side) lives in
//! `braid-daemon/tests/drop_relay_transport.rs`; this is the relay-side half.

use anyhow::{Context, Result};
use braid_drop_relay::{DropRelay, OneTimeUploadToken, RelayListingEntry};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const SECRET: &[u8] = b"loopback-secret";
const READ_KEY: &str = "loopbackdeadbeef";
const PAYLOAD: &[u8] = b"PK\x03\x04 loopback archive bytes";

/// Spawns the relay on an ephemeral loopback port and returns its address.
/// The listener is bound inside the thread's tokio runtime and the address
/// is signalled back through a channel, so the returned address is already
/// accepting when this function returns (no bind/timing race).
fn spawn_relay() -> Result<std::net::SocketAddr> {
    let now_ms: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| {
                duration.as_millis().try_into().unwrap_or(u64::MAX)
            })
    });
    let relay = Arc::new(DropRelay::new(SECRET.to_vec(), 1024, now_ms));
    let (ready_tx, ready_rx) = mpsc::channel::<std::net::SocketAddr>();
    thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("relay loopback runtime: {error}");
                return;
            }
        };
        runtime.block_on(async move {
            let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                Ok(listener) => listener,
                Err(error) => {
                    eprintln!("relay loopback bind: {error}");
                    return;
                }
            };
            let addr = match listener.local_addr() {
                Ok(addr) => addr,
                Err(error) => {
                    eprintln!("relay loopback local_addr: {error}");
                    return;
                }
            };
            // Signal readiness before the blocking serve loop takes over.
            let _ = ready_tx.send(addr);
            if let Err(error) = braid_drop_relay::http::serve(relay, listener).await {
                eprintln!("relay loopback serve: {error}");
            }
        });
    });
    ready_rx
        .recv()
        .context("the relay loopback thread did not bind a port")
}

#[test]
fn the_relay_round_trips_over_real_http() -> Result<()> {
    let addr = spawn_relay()?;
    let base = format!("http://{addr}");
    let client = reqwest::blocking::Client::new();
    let now: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            duration.as_millis().try_into().unwrap_or(u64::MAX)
        });
    let token = OneTimeUploadToken::mint(SECRET, now, 60_000, READ_KEY)?;

    // POST the artifact (the agent's step).
    let posted = client
        .post(format!("{base}/u/{token}"))
        .header("X-Drop-Name", "loopback.zip")
        .body(PAYLOAD.to_vec())
        .send()
        .context("POST failed")?;
    assert_eq!(posted.status(), 201);

    // The daemon polls the listing by read key.
    let listed = client
        .get(format!("{base}/u/{READ_KEY}"))
        .send()
        .context("GET list failed")?;
    assert_eq!(listed.status(), 200);
    let entries: Vec<RelayListingEntry> = listed.json().context("listing JSON")?;
    let entry = entries
        .first()
        .context("the listing carries the uploaded artifact")?;
    assert_eq!(entry.name, "loopback.zip");
    assert_eq!(entry.size, PAYLOAD.len() as u64);

    // Fetch consumes the entry (one-time — deletion after fetch).
    let fetched = client
        .get(format!("{base}/u/{READ_KEY}/{}", entry.id))
        .send()
        .context("GET fetch failed")?;
    assert_eq!(fetched.status(), 200);
    let bytes = fetched.bytes().context("fetch body")?;
    assert_eq!(&bytes[..], PAYLOAD, "the round-tripped bytes match");

    // One-time: the second fetch is gone (INV-06: never re-download).
    let again = client
        .get(format!("{base}/u/{READ_KEY}/{}", entry.id))
        .send()
        .context("GET re-fetch failed")?;
    assert_eq!(again.status(), 404);

    // DELETE is idempotent (the fetch already consumed the entry).
    let deleted = client
        .delete(format!("{base}/u/{READ_KEY}/{}", entry.id))
        .send()
        .context("DELETE failed")?;
    assert_eq!(deleted.status(), 204);
    Ok(())
}
