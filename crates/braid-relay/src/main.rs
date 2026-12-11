//! The `braid-relay` binary (M138 T1: "deployable as a single binary"):
//! a strict, single-purpose launcher for the relay server. The operator
//! owns the secret and the read key (the daemon mints with the same
//! secret); nothing is persisted beyond the payload store.

use anyhow::{Context, Result};
use braid_relay::{RateLimit, RelayConfig};
use clap::Parser;
use std::path::PathBuf;

/// The self-hosted Drop Relay (M138): stores one-time uploads until the
/// daemon fetches them or the TTL expires.
#[derive(Debug, Parser)]
#[command(name = "braid-relay", about = "The ContextBraid Drop Relay (M138)")]
struct RelayArgs {
    /// The storage root for payloads and their metadata.
    #[arg(long, default_value = "/var/lib/braid-relay")]
    data_dir: PathBuf,
    /// The file holding the hex-encoded HMAC secret shared with the
    /// daemon minter (create with `openssl rand -hex 32`).
    #[arg(long)]
    secret_file: PathBuf,
    /// The file holding the read key the daemon's transport presents.
    #[arg(long)]
    read_key_file: PathBuf,
    /// The server-wide payload cap in bytes.
    #[arg(long, default_value_t = 512 * 1024 * 1024)]
    max_bytes: u64,
    /// The TTL cap in seconds (payloads auto-delete at grant expiry).
    #[arg(long, default_value_t = 3_600)]
    ttl_secs: u64,
    /// The upload bucket capacity (per client).
    #[arg(long, default_value_t = 30)]
    upload_capacity: u32,
    /// The upload bucket refill per second (per client).
    #[arg(long, default_value_t = 1)]
    upload_refill: u64,
    /// The read bucket capacity (per client).
    #[arg(long, default_value_t = 120)]
    read_capacity: u32,
    /// The read bucket refill per second (per client).
    #[arg(long, default_value_t = 4)]
    read_refill: u64,
}

fn main() -> Result<()> {
    let args = RelayArgs::parse();
    tracing_subscriber_init();
    let secret = read_trimmed(&args.secret_file)?;
    let read_key = String::from_utf8(read_trimmed(&args.read_key_file)?)
        .context("the read key file is not UTF-8")?;
    let config = RelayConfig {
        data_dir: args.data_dir,
        secret,
        read_key,
        max_bytes: args.max_bytes,
        ttl_secs: args.ttl_secs,
        upload_bucket: RateLimit {
            capacity: args.upload_capacity,
            refill_per_sec: args.upload_refill,
        },
        read_bucket: RateLimit {
            capacity: args.read_capacity,
            refill_per_sec: args.read_refill,
        },
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("building the relay runtime")?;
    runtime.block_on(async move {
        let server = braid_relay::server::serve(config)
            .await
            .context("starting the relay")?;
        tracing::info!("the braid-relay is listening on {}", server.addr);
        // The single-purpose binary serves until the process is signalled.
        tokio::signal::ctrl_c()
            .await
            .context("waiting for the shutdown signal")?;
        server.shutdown().await;
        Ok::<(), anyhow::Error>(())
    })?;
    Ok(())
}

/// Reads and trims one small secret file (hex secret or read key).
fn read_trimmed(path: &PathBuf) -> Result<Vec<u8>> {
    let raw =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(raw.trim().as_bytes().to_vec())
}

/// Minimal tracing init (the operator opts into logs via `RUST_LOG`).
fn tracing_subscriber_init() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
}
