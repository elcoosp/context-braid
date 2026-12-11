//! Demonstrates the relay API end-to-end through `handle_request` (no
//! network — the M24 discipline): mint a signed one-time upload token, POST
//! ciphertext, list, fetch, and show the round-tripped bytes. Run with
//! `cargo run -p braid-drop-relay --example relay_demo`.

use braid_drop_relay::{DropRelay, OneTimeUploadToken, RelayListingEntry};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> anyhow::Result<()> {
    let now: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            duration.as_millis().try_into().unwrap_or(u64::MAX)
        });
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(move || now);
    let relay = DropRelay::new(b"demo-secret".to_vec(), 1024, clock);

    // M138 T2 — the daemon mints a signed one-time upload URL.
    let token = OneTimeUploadToken::mint(b"demo-secret", now, 60_000, "demo-read-key")?;
    let payload = b"PK\x03\x04 demo archive bytes";

    // POST the artifact (the agent's step).
    let posted = relay.handle_request(
        "POST",
        &format!("/u/{token}"),
        &[("X-Drop-Name".into(), "demo.zip".into())],
        payload,
    );
    println!("POST /u/<token>  -> HTTP {}", posted.status);

    // The daemon polls the listing by read key.
    let listed = relay.handle_request("GET", "/u/demo-read-key", &[], &[]);
    println!(
        "GET  /u/<read>   -> HTTP {}: {}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    let entries: Vec<RelayListingEntry> = serde_json::from_slice(&listed.body)?;
    let Some(entry) = entries.first() else {
        println!("(no listing — nothing to fetch)");
        return Ok(());
    };
    let id = &entry.id;

    // Fetch consumes the entry (one-time — M138 T2: deletion after fetch).
    let fetched = relay.handle_request("GET", &format!("/u/demo-read-key/{id}"), &[], &[]);
    println!(
        "GET  /u/<read>/<id> -> HTTP {} ({} bytes)",
        fetched.status,
        fetched.body.len()
    );
    let again = relay.handle_request("GET", &format!("/u/demo-read-key/{id}"), &[], &[]);
    println!(
        "GET  /u/<read>/<id> (again) -> HTTP {} (one-time)",
        again.status
    );
    Ok(())
}
