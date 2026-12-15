//! M138 integration tests — the relay transport + grant minter end to
//! end (`docs/milestones/M138.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M138.md`
//! (ROADMAP.md §7 Phase E). The plan lines each test pins are cited in
//! its doc comment so reviewers can verify plan-fidelity:
//!
//! - **M138 A1** — "Round trip upload → ingestion works in the transport
//!   conformance suite with the relay." The suite run with the relay is
//!   in `drop_transport_conformance.rs`; here the round trip drives the
//!   **real** in-process relay server over loopback HTTP: agent upload →
//!   manifest poll → download-manager fetch → ingest → delete.
//!   (see `relay_round_trip_ingests_the_uploaded_archive`)
//! - **M138 T1** — "daemon polls with a read key"; the transport reads
//!   only through the authenticated manifest/payload routes.
//!   (see `relay_transport_requires_the_read_key_and_https`)
//! - **M138 T2** — "One-time URL minting from the daemon (signed), size
//!   caps, rate limits, deletion after fetch" — the daemon minter's
//!   caps + the vault-first read-key migration.
//!   (see `relay_settings_migrate_the_read_key_vault_first`,
//!   `the_minter_targets_a_configured_relay_transport`)

use braid_daemon::download::ReqwestHttpSource;
use braid_daemon::drop_inbox::DropIngestor;
use braid_daemon::drop_relay::{MAX_GRANT_TTL_MS, RelayUploadMinter, relay_upload_snippet};
use braid_daemon::drop_settings::{migrate_drop_settings, relay_read_key_account};
use braid_daemon::drop_transport::{
    DropHttp, DropSettings, ReqwestDropHttp, TransportPollState, build_transport,
};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use braid_relay::{UploadGrantParams, mint_upload_token};
use std::path::PathBuf;
use std::sync::Arc;

/// Shared ZIP payload — a real minimal archive, because the ingestor's
/// pre-rename gate runs the M134 safety inspection on the downloaded
/// bytes (a fake PK header is not enough).
fn zip_payload() -> anyhow::Result<Vec<u8>> {
    let path = temp_dir("zip-src")?.join("payload.zip");
    let file = std::fs::File::create(&path)?;
    let mut writer = zip::ZipWriter::new(file);
    writer.start_file("report.txt", zip::write::SimpleFileOptions::default())?;
    std::io::Write::write_all(&mut writer, b"braid relay round trip")?;
    writer.finish()?;
    Ok(std::fs::read(&path)?)
}

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m138-daemon-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The M138 A1 round trip over the real relay binary's library entry
/// point: mint → agent upload → daemon poll/fetch/ingest → delete, and
/// the second turn arrives nothing (INV-14: exactly once).
#[tokio::test]
async fn relay_round_trip_ingests_the_uploaded_archive() -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let secret = b"round-trip-secret".to_vec();
    let store_cfg = braid_relay::RelayConfig {
        data_dir: temp_dir("relay-store")?,
        secret: secret.clone(),
        read_key: "round-trip-read".to_owned(),
        max_bytes: 64 * 1024,
        ttl_secs: 3_600,
        upload_bucket: braid_relay::RateLimit {
            capacity: 8,
            refill_per_sec: 0,
        },
        read_bucket: braid_relay::RateLimit {
            capacity: 64,
            refill_per_sec: 0,
        },
    };
    let server = braid_relay::server::serve(store_cfg).await?;
    let endpoint = format!("http://{}", server.addr);

    // The daemon side: the configured transport over the real HTTP seam.
    let settings = DropSettings::Relay {
        endpoint: endpoint.clone(),
        read_key: "round-trip-read".to_owned(),
        upload_secret: b"round-trip-secret".to_vec(),
    };
    let http: Arc<dyn DropHttp> = Arc::new(ReqwestDropHttp::new(reqwest::Client::new()));
    let transport = build_transport(&settings, Arc::clone(&http), None)?;

    // The agent side: mint (the CLI path) and upload once. The mint
    // time is the real clock — the production relay verifies against
    // the wall clock.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
    let payload = zip_payload()?;
    let minter = RelayUploadMinter::new(secret)?;
    let grant = minter.mint(
        &endpoint,
        "widgets--20260101--abcd1234.zip",
        payload.len() as u64,
        60_000,
        true,
        now,
    )?;
    let upload = reqwest::Client::new()
        .post(&grant.upload_url)
        .body(payload)
        .send()
        .await?;
    assert_eq!(
        upload.status(),
        reqwest::StatusCode::CREATED,
        "the one-time upload lands on the relay"
    );

    // The daemon ingests: manifest poll → fetch plan → download manager
    // → landing + delete (INV-06).
    let platform = braid_platform::FakePlatform::new();
    let ingestor = DropIngestor::new(
        Some(transport),
        Arc::new(ReqwestHttpSource::new(reqwest::Client::new())),
        temp_dir("landing")?,
        4,
    )?;
    let mut state = TransportPollState::default();
    let report = ingestor
        .sync_once(
            &state,
            platform.handles().notifier.as_ref(),
            &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
        )
        .await?;
    state = report.state;
    assert_eq!(
        report.arrived, 1,
        "M138 A1: the uploaded archive arrives through the relay transport"
    );

    // The second turn is empty: the ingest consumed the payload (INV-14)
    // and deleted it (INV-06).
    let second = ingestor
        .sync_once(
            &state,
            platform.handles().notifier.as_ref(),
            &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
        )
        .await?;
    assert_eq!(
        second.arrived, 0,
        "the consumed artifact never re-downloads (INV-06/INV-14)"
    );
    server.shutdown().await;
    Ok(())
}

/// The relay transport fails closed on a non-http endpoint and on an
/// empty read key (M138 T1: the daemon polls with a read key).
#[test]
fn relay_transport_requires_the_read_key_and_https() {
    let http: Arc<dyn DropHttp> = Arc::new(ReqwestDropHttp::new(reqwest::Client::new()));
    let no_key = build_transport(
        &DropSettings::Relay {
            endpoint: "https://relay.example.test".to_owned(),
            read_key: "  ".to_owned(),
            upload_secret: b"k".to_vec(),
        },
        Arc::clone(&http),
        None,
    );
    assert!(
        no_key.is_err(),
        "an empty read key is not a configured relay (fail closed, INV-15)"
    );
    let bad_url = build_transport(
        &DropSettings::Relay {
            endpoint: "relay.example.test".to_owned(),
            read_key: "key".to_owned(),
            upload_secret: b"k".to_vec(),
        },
        Arc::clone(&http),
        None,
    );
    assert!(
        bad_url.is_err(),
        "a base without a scheme is not a configured relay"
    );
}

/// M138 T2 — the read key migrates vault-first exactly like the S3 key
/// (the M136 posture): a persistent store receives the item and the
/// scrubbed document drops the plaintext.
#[test]
fn relay_settings_migrate_the_read_key_vault_first() -> anyhow::Result<()> {
    let raw = r#"{"transport": "relay", "endpoint": "https://relay.example.test", "read_key": "read-me", "upload_secret": "upload-secret"}"#;
    let store = MemorySecretStore::default();
    store.set_persistent(true);
    let outcome = migrate_drop_settings(raw, &store);
    assert!(
        outcome.migrated,
        "the relay read key moves into the vault on load"
    );
    assert_eq!(
        store
            .get(
                braid_git::vault::DROP_SERVICE,
                &relay_read_key_account("https://relay.example.test"),
            )
            .map_err(|error| anyhow::anyhow!(error))?
            .as_deref(),
        Some(b"read-me".as_slice()),
        "the vault item carries the read key"
    );
    let scrubbed = outcome
        .scrubbed
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the migrated document scrubs the key"))?;
    assert!(
        !scrubbed.contains("read-me"),
        "the scrubbed document carries no plaintext read key"
    );
    let settings = outcome
        .settings
        .clone()
        .ok_or_else(|| anyhow::anyhow!("the migrated settings parse"))?;
    assert_eq!(
        settings,
        DropSettings::Relay {
            endpoint: "https://relay.example.test".to_owned(),
            read_key: "read-me".to_owned(),
            upload_secret: b"upload-secret".to_vec(),
        },
        "the parsed settings carry the relay transport"
    );

    // The session-only store honestly degrades (INV-15): no migration,
    // the document stays as-is, the doctor surfaces the plaintext.
    let session_store = MemorySecretStore::default();
    let degraded = migrate_drop_settings(raw, &session_store);
    assert!(
        !degraded.migrated,
        "a session-only store does not pretend to have migrated"
    );
    Ok(())
}

/// M138 T2 — the minter only targets a configured relay transport and
/// its grants expire within the plan's cap.
#[test]
fn the_minter_targets_a_configured_relay_transport() -> anyhow::Result<()> {
    let github = DropSettings::GitHubRelease {
        repo: "acme/drops".to_owned(),
        release_id: 7,
    };
    assert!(
        braid_daemon::drop_relay::relay_endpoint(Some(&github)).is_err(),
        "a github_release transport is not a relay endpoint"
    );
    assert!(
        braid_daemon::drop_relay::relay_endpoint(None).is_err(),
        "unconfigured is not a relay endpoint"
    );
    let relay = DropSettings::Relay {
        endpoint: "https://relay.example.test".to_owned(),
        read_key: "k".to_owned(),
        upload_secret: b"k".to_vec(),
    };
    assert_eq!(
        braid_daemon::drop_relay::relay_endpoint(Some(&relay))?,
        "https://relay.example.test"
    );

    // The minted grant obeys the TTL cap and names the upload route.
    let minter = RelayUploadMinter::new(b"k".to_vec())?;
    let grant = minter.mint(
        "https://relay.example.test",
        "report.zip",
        1_024,
        MAX_GRANT_TTL_MS,
        true,
        1_000,
    )?;
    assert!(
        grant
            .upload_url
            .starts_with("https://relay.example.test/u/"),
        "the grant posts to the relay's one-time route"
    );
    assert_eq!(grant.expires_at_ms, 1_000 + MAX_GRANT_TTL_MS);
    assert!(
        relay_upload_snippet(&grant).contains("/u/"),
        "the snippet carries the minted URL"
    );
    Ok(())
}

/// The relay-side token contract the daemon relies on: the minted URL's
/// token verifies against the same secret and expires on schedule.
#[test]
fn the_minted_grant_token_verifies_against_the_relay_secret() -> anyhow::Result<()> {
    let secret = b"shared".to_vec();
    let minter = RelayUploadMinter::new(secret.clone())?;
    let grant = minter.mint(
        "https://relay.example.test",
        "report.zip",
        1_024,
        60_000,
        false,
        1_000,
    )?;
    let token = grant
        .upload_url
        .rsplit("/u/")
        .next()
        .ok_or_else(|| anyhow::anyhow!("the URL carries the token"))?
        .to_owned();
    let verified = braid_relay::verify_upload_token(&secret, &token, 2_000)?;
    assert_eq!(verified.name, "report.zip");
    assert!(!verified.encrypted, "the plaintext flag rides the claims");
    assert!(
        grant
            .warning
            .ok_or_else(|| anyhow::anyhow!("plaintext grants warn (T1)"))?
            .contains("UNENCRYPTED"),
        "the T1 explicit plaintext warning is present"
    );
    assert!(
        braid_relay::verify_upload_token(&secret, &token, 61_001).is_err(),
        "the grant expires within its TTL"
    );
    let _ = mint_upload_token(
        &secret,
        &UploadGrantParams {
            name: "unused.zip".to_owned(),
            max_bytes: 1,
            ttl_ms: 1,
            encrypted: true,
            nonce: "n".to_owned(),
            now_ms: 1,
        },
    )?;
    Ok(())
}
