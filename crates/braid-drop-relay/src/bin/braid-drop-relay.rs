//! The `braid-drop-relay` binary (M138 T1): a single deployable process that
//! serves the relay on a bound TCP port. Configuration is by environment
//! (the deployment templates — `docs/drop-relay/fly.toml`,
//! `docs/drop-relay/worker.js` — set them).
//!
//!   `BIND`            — the bind address (default `127.0.0.1:7780`).
//!   `UPLOAD_SECRET`   — the HMAC secret shared with the daemon (required).
//!   `MAX_BYTES`       — the per-upload size cap (default 64 MiB).
//!   `TTL_SECS`        — the upload TTL in seconds (default 8 h).

use anyhow::{Context, Result, bail};
use braid_drop_relay::{DEFAULT_MAX_BYTES, DEFAULT_TTL_MS, DropRelay};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    let bind = std::env::var("BIND").unwrap_or_else(|_| "127.0.0.1:7780".to_string());
    let secret = std::env::var("UPLOAD_SECRET")
        .context("UPLOAD_SECRET must be set (the HMAC shared with the daemon)")?;
    if secret.trim().is_empty() {
        bail!("UPLOAD_SECRET must not be empty");
    }
    let max_bytes = std::env::var("MAX_BYTES")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MAX_BYTES);
    let ttl_secs = std::env::var("TTL_SECS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_TTL_MS / 1000);

    // The wall-clock closure reads the epoch on each request; the TTL prune
    // is driven off it. A production relay may swap in a monotonic clock.
    let now_ms: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| {
                duration.as_millis().try_into().unwrap_or(u64::MAX)
            })
    });
    let relay = Arc::new(DropRelay::new(secret.into_bytes(), max_bytes, now_ms));
    let listener = TcpListener::bind(&bind)
        .await
        .with_context(|| format!("the relay could not bind {bind}"))?;
    eprintln!(
        "braid-drop-relay listening on {bind} (max {max_bytes} bytes/upload, {ttl_secs}s TTL)"
    );
    braid_drop_relay::http::serve(relay, listener).await
}
