//! The M138 Drop Relay round trip demo (`docs/milestones/M138.md`):
//! boots the real relay in-process, mints a one-time upload grant, plays
//! the agent posting a real archive, then ingests it through the relay
//! transport — the exact A1 scenario the conformance suite and
//! `tests/drop_relay.rs` pin, with every step narrated.
//!
//! ```text
//! cargo run -p braid-daemon --example drop_relay_demo
//! ```

use braid_daemon::drop_inbox::DropIngestor;
use braid_daemon::drop_relay::{RelayUploadMinter, relay_upload_snippet};
use braid_daemon::drop_settings::relay_read_key_account;
use braid_daemon::drop_transport::{
    DropSettings, ReqwestDropHttp, TransportPollState, build_transport,
};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use std::path::PathBuf;
use std::sync::Arc;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m138-demo-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let secret = b"demo-relay-secret".to_vec();

    // 1. The relay: the single binary's library entry point, on a
    //    loopback port — the operator would run `braid-relay` instead.
    let config = braid_relay::RelayConfig {
        data_dir: temp_dir("store")?,
        secret: secret.clone(),
        read_key: "demo-read-key".to_owned(),
        max_bytes: 64 * 1024 * 1024,
        ttl_secs: 3_600,
        upload_bucket: braid_relay::RateLimit {
            capacity: 30,
            refill_per_sec: 1,
        },
        read_bucket: braid_relay::RateLimit {
            capacity: 120,
            refill_per_sec: 4,
        },
    };
    let server = braid_relay::server::serve(config).await?;
    let endpoint = format!("http://{}", server.addr);
    println!("1. relay listening on {endpoint} (data dir wiped on exit)");

    // 2. The daemon side: the relay transport over drop.json's shape.
    let settings = DropSettings::Relay {
        endpoint: endpoint.clone(),
        read_key: "demo-read-key".to_owned(),
        upload_secret: b"demo-upload-secret".to_vec(),
    };
    let http: Arc<dyn braid_daemon::drop_transport::DropHttp> =
        Arc::new(ReqwestDropHttp::new(reqwest::Client::new()));
    let transport = build_transport(&settings, Arc::clone(&http), None)?;
    println!("2. transport kind: {}", transport.kind());

    // 3. Mint the one-time grant (what `braid drop relay-mint` does).
    let minter = RelayUploadMinter::new(secret.clone())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
    let grant = minter.mint(
        &endpoint,
        "widgets--20260101--abcd1234.zip",
        1024,
        60_000,
        true,
        now,
    )?;
    println!("3. minted grant (expires at {}):", grant.expires_at_ms);
    print!("{}", relay_upload_snippet(&grant));

    // 4. The agent: one POST of a real archive to the minted URL.
    let zip_path = temp_dir("src")?.join("widgets.zip");
    let writer_holder = std::fs::File::create(&zip_path)?;
    let mut writer = zip::ZipWriter::new(writer_holder);
    writer.start_file("report.txt", zip::write::SimpleFileOptions::default())?;
    std::io::Write::write_all(&mut writer, b"braid relay demo payload")?;
    writer.finish()?;
    let payload = std::fs::read(&zip_path)?;
    let response = reqwest::Client::new()
        .post(&grant.upload_url)
        .body(payload)
        .send()
        .await?;
    println!("4. agent upload: HTTP {}", response.status());

    // 5. The daemon ingests: poll → fetch → land → delete.
    let platform = braid_platform::FakePlatform::new();
    let ingestor = DropIngestor::new(
        Some(transport),
        Arc::new(braid_daemon::download::ReqwestHttpSource::new(
            reqwest::Client::new(),
        )),
        temp_dir("landing")?,
        64,
    )?;
    let mut state = TransportPollState::default();
    let report = ingestor
        .sync_once(
            &state,
            platform.handles().notifier.as_ref(),
            &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
        )
        .await?;
    state = report.state.clone();
    println!("5. first sync: {} artifact(s) arrived", report.arrived);
    let second = ingestor
        .sync_once(
            &state,
            platform.handles().notifier.as_ref(),
            &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
        )
        .await?;
    println!(
        "6. second sync: {} artifact(s) (INV-06: never re-download)",
        second.arrived
    );

    // 7. The vault posture: the read key migrates vault-first, the same
    //    way the S3 secret key does (M136's rule carried to M138).
    let store = MemorySecretStore::default();
    store.set_persistent(true);
    let raw = format!(
        r#"{{"transport": "relay", "endpoint": "{endpoint}", "read_key": "demo-read-key"}}"#
    );
    let outcome = braid_daemon::drop_settings::migrate_drop_settings(&raw, &store);
    let vaulted = store
        .get(
            braid_git::vault::DROP_SERVICE,
            &relay_read_key_account(&endpoint),
        )
        .map_err(|error| anyhow::anyhow!(error))?;
    println!(
        "7. read key migrated into the vault: {} (item present: {})",
        outcome.migrated,
        vaulted.is_some()
    );

    server.shutdown().await;
    println!("done — the relay accepted one upload, the daemon ingested exactly once");
    Ok(())
}
