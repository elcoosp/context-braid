//! M136 (`docs/milestones/M136.md`) — Drop Inbox authentication hardening.
//!
//! The first failing tests encode the plan's acceptance criteria, quoted
//! for plan-fidelity:
//!
//! > **A1.** A prompt copied by default contains no credential able to
//! > access anything beyond uploading one file for ≤ 8 h.
//! > **A2.** Revoking from the UI invalidates outstanding prompts within
//! > 1 minute.
//! > **A3.** Canary scanner finds no secrets in logs, bundles or crash
//! > dumps.
//!
//! The seams: `drop_auth::DropSessionRegistry` mints per-session upload
//! tokens (T1 option 3: "a per-session token that the daemon can revoke
//! after use"), `prompt_credential` is the prompt-side contract that
//! structurally cannot embed the vault PAT (T2), `relay_upload` is the
//! enforcement point (validate → relay with the vault bearer → consume,
//! INV-14), `scan_secret_alerts` is the leak monitor (T3) and the S3-key
//! migration closes the flagged plaintext gap ("the keys ride drop.json in
//! plaintext until the M136 credential hardening" — the pre-M136 doctor).

use braid_daemon::drop_auth::{
    DropSessionRegistry, DropSessionScope, GitHubReleaseUploadSink, MAX_SESSION_TTL_MS,
    relay_upload,
};
use braid_daemon::drop_inbox::migrate_drop_settings;
use braid_daemon::drop_transport::{DropHttp, DropHttpResponse};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const VAULT_PAT: &str = "ghp_super_long_lived_pat_value_000000";

fn registry(persistent: bool) -> (Arc<MemorySecretStore>, DropSessionRegistry) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(persistent);
    let registry = DropSessionRegistry::new(store.clone());
    (store, registry)
}

fn scope() -> DropSessionScope {
    DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    }
}

/// A1 — the minted prompt credential is scoped to one upload and its
/// lifetime is capped at 8 h, no matter what TTL the caller asks for.
#[test]
fn m136_a1_session_credential_is_one_upload_for_at_most_eight_hours() -> anyhow::Result<()> {
    let (_store, registry) = registry(true);
    let now = 1_000_000_u64;
    // A caller asking for a month gets the 8 h cap (T1: "≤ 8 h").
    let token = registry.mint(scope(), now, 30 * 24 * 60 * 60 * 1000)?;
    assert_eq!(token.scope, scope(), "narrowly scoped to the drop repo");
    assert_eq!(token.issued_at_ms, now);
    assert_eq!(
        token.expires_at_ms - token.issued_at_ms,
        MAX_SESSION_TTL_MS,
        "the TTL is capped at 8 h"
    );

    // Exactly-once (INV-14): the first consume wins, a replay is rejected.
    registry.consume(&token.id, now + 1_000)?;
    let second = registry.consume(&token.id, now + 2_000);
    assert!(second.is_err(), "one session token uploads one file");

    // A short TTL is honoured verbatim (no inflation).
    let short = registry.mint(scope(), now, 60_000)?;
    assert_eq!(short.expires_at_ms - short.issued_at_ms, 60_000);
    Ok(())
}

/// A1 — the prompt-side credential never carries the vault PAT: the
/// minting seam has no access to the long-lived credential at all, so the
/// copied prompt embeds only the session token.
#[test]
fn m136_a1_prompt_credential_never_carries_the_vault_pat() -> anyhow::Result<()> {
    let (store, registry) = registry(true);
    // The vault holds the long-lived PAT exactly where M74 migrates it.
    store
        .set(
            braid_git::vault::DROP_SERVICE,
            braid_git::vault::GITHUB_ACCOUNT,
            VAULT_PAT.as_bytes(),
        )
        .map_err(|why| anyhow::anyhow!("store set: {why}"))?;
    let token = braid_daemon::drop_auth::prompt_credential(&registry, scope(), 5_000)?;
    assert_ne!(
        token.secret, VAULT_PAT,
        "the prompt credential is not the vault PAT"
    );
    assert_ne!(token.secret, "", "the session secret is non-empty");
    assert!(
        !token.summary().contains(&token.secret),
        "the summary never echoes the secret: {}",
        token.summary()
    );
    Ok(())
}

/// A2 — revocation invalidates an outstanding prompt immediately (far
/// inside the plan's 1-minute budget): every later validation fails.
#[test]
fn m136_a2_revocation_invalidates_outstanding_prompts_immediately() -> anyhow::Result<()> {
    let (_store, registry) = registry(true);
    let now = 2_000_000_u64;
    let token = registry.mint(scope(), now, MAX_SESSION_TTL_MS)?;
    assert!(registry.validate(&token.id, &token.secret, now).is_ok());

    assert!(
        registry.revoke(&token.id)?,
        "revoking an outstanding token reports success"
    );
    let after = registry.validate(&token.id, &token.secret, now + 1_000);
    assert!(after.is_err(), "A2: a revoked prompt must stop validating");

    // Revoke-all (the UI's "revoke everything") invalidates the rest too.
    let other = registry.mint(scope(), now, MAX_SESSION_TTL_MS)?;
    let revoked_count = registry.revoke_all()?;
    assert_eq!(revoked_count, 1, "one outstanding token was revoked");
    assert!(
        registry
            .validate(&other.id, &other.secret, now + 2_000)
            .is_err(),
        "revoke-all invalidates every outstanding prompt"
    );
    Ok(())
}

/// A1 — validation fails closed on expiry, wrong secret and unknown ids.
#[test]
fn validation_fails_closed_on_expiry_wrong_secret_and_unknown_ids() -> anyhow::Result<()> {
    let (_store, registry) = registry(true);
    let now = 3_000_000_u64;
    let token = registry.mint(scope(), now, 60_000)?;
    assert!(
        registry
            .validate(&token.id, &token.secret, now + 61_000)
            .is_err(),
        "expired sessions are rejected"
    );
    assert!(
        registry.validate(&token.id, "wrong-secret", now).is_err(),
        "a wrong secret is rejected"
    );
    assert!(
        registry.validate("no-such-id", &token.secret, now).is_err(),
        "an unknown session id is rejected"
    );
    Ok(())
}

/// A3 — the persisted registry document is hash-only: the store never
/// holds a copy of the session secret, so a canary scan of the secret
/// store finds no usable credential material (INV-11/13 posture).
#[test]
fn m136_a3_registry_document_is_hash_only_canary() -> anyhow::Result<()> {
    let (store, registry) = registry(true);
    let token = registry.mint(scope(), 4_000_000, MAX_SESSION_TTL_MS)?;
    let raw = store
        .get(
            braid_git::vault::DROP_SERVICE,
            braid_daemon::drop_auth::SESSION_REGISTRY_ACCOUNT,
        )
        .map_err(|why| anyhow::anyhow!("store get: {why}"))?
        .unwrap_or_default();
    let doc = String::from_utf8_lossy(&raw).into_owned();
    assert!(
        !doc.contains(&token.secret),
        "the registry document must not embed the session secret"
    );
    assert!(
        doc.contains(&token.id),
        "the registry records the session id"
    );
    Ok(())
}

/// A3 — the log/diagnostic summary of a session token is redacted by the
/// M74 redactor and the token's own summary: neither echoes the secret.
#[test]
fn m136_a3_session_secret_is_redacted_in_summaries() -> anyhow::Result<()> {
    let (_store, registry) = registry(false);
    let token = registry.mint(scope(), 5_000_000, MAX_SESSION_TTL_MS)?;
    let summary = token.summary();
    assert!(!summary.contains(&token.secret));
    let redacted = braid_git::vault::redact_token(&token.secret);
    assert!(
        redacted.contains("***redacted***"),
        "the M74 redactor collapses session secrets too: {redacted}"
    );
    assert!(!redacted.contains(&token.secret));
    Ok(())
}

/// A scripted sink recording every upload call (no network, INV-08).
struct RecordingSink {
    calls: AtomicUsize,
    next_asset_id: u64,
}

impl RecordingSink {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            next_asset_id: 1001,
        }
    }
}

#[async_trait::async_trait]
impl braid_daemon::drop_auth::DropUploadSink for RecordingSink {
    async fn upload(
        &self,
        _asset_name: &str,
        _body: Vec<u8>,
    ) -> anyhow::Result<braid_daemon::drop_auth::UploadedAsset> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(braid_daemon::drop_auth::UploadedAsset {
            asset_id: self.next_asset_id,
            name: _asset_name.to_string(),
        })
    }
}

/// A fake transport HTTP seam that records the Authorization header and
/// counts the relayed upload calls.
struct HeaderCapturingHttp {
    bearer: Mutex<Option<String>>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl DropHttp for HeaderCapturingHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some((_, value)) = headers.iter().find(|(name, _)| name == "Authorization") {
            *self
                .bearer
                .lock()
                .map_err(|err| anyhow::anyhow!("capturing http: {err}"))? = Some(value.clone());
        }
        Ok(DropHttpResponse {
            status: 201,
            headers: Vec::new(),
            body: br#"{"id":42}"#.to_vec(),
        })
    }
}

/// The enforcement point: a relayed upload validates the session token,
/// presents the *vault* bearer to the wire (never the session token) and
/// consumes the session exactly once (INV-14).
#[tokio::test]
async fn relay_upload_validates_then_consumes_exactly_once() -> anyhow::Result<()> {
    let (_store, registry) = registry(true);
    let now = 6_000_000_u64;
    let token = registry.mint(scope(), now, MAX_SESSION_TTL_MS)?;

    let http = Arc::new(HeaderCapturingHttp {
        bearer: Mutex::new(None),
        calls: AtomicUsize::new(0),
    });
    let sink =
        GitHubReleaseUploadSink::new(http.clone(), "elcoosp/agent-drops", 42, VAULT_PAT.into());
    let asset = relay_upload(
        &registry,
        &sink,
        &token.id,
        &token.secret,
        now + 500,
        "project--20261210-120000.zip",
        b"zip-bytes".to_vec(),
    )
    .await?;
    // The real sink parsed the canned GitHub answer's asset id.
    assert_eq!(asset.asset_id, 42);
    assert_eq!(http.calls.load(Ordering::SeqCst), 1);

    // The wire saw the vault bearer — the session secret never leaves the
    // machine (A1: it is only meaningful at the daemon's enforcement point).
    let seen = http
        .bearer
        .lock()
        .map_err(|err| anyhow::anyhow!("capturing http: {err}"))?
        .clone()
        .unwrap_or_default();
    assert_eq!(seen, format!("Bearer {VAULT_PAT}"));
    assert!(!seen.contains(&token.secret));

    // Exactly-once: the consumed session cannot relay again.
    let replay = relay_upload(
        &registry,
        &sink,
        &token.id,
        &token.secret,
        now + 1_500,
        "project--again.zip",
        b"zip-bytes".to_vec(),
    )
    .await;
    assert!(replay.is_err(), "INV-14: one session, one upload");
    assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

/// A relay with a revoked session is rejected before any sink call (A2).
#[tokio::test]
async fn relay_upload_rejects_revoked_and_expired_sessions() -> anyhow::Result<()> {
    let (_store, registry) = registry(true);
    let now = 7_000_000_u64;
    let revoked = registry.mint(scope(), now, MAX_SESSION_TTL_MS)?;
    registry.revoke(&revoked.id)?;
    let expired = registry.mint(scope(), now, 1_000)?;
    let sink = RecordingSink::new();

    let rejected_revoked = relay_upload(
        &registry,
        &sink,
        &revoked.id,
        &revoked.secret,
        now + 500,
        "a.zip",
        Vec::new(),
    )
    .await;
    assert!(rejected_revoked.is_err(), "revoked sessions never relay");
    let rejected_expired = relay_upload(
        &registry,
        &sink,
        &expired.id,
        &expired.secret,
        now + 5_000,
        "a.zip",
        Vec::new(),
    )
    .await;
    assert!(rejected_expired.is_err(), "expired sessions never relay");
    assert_eq!(
        sink.calls.load(Ordering::SeqCst),
        0,
        "no sink call for rejected sessions"
    );
    Ok(())
}

/// T3 — the leak monitor reads the drop repo's open secret-scanning
/// alerts over the transport HTTP seam (deterministic fake; INV-08: the
/// destination is the user-configured drop repo).
#[tokio::test]
async fn leak_monitor_scans_secret_alerts_fail_closed() -> anyhow::Result<()> {
    use braid_daemon::drop_auth::scan_secret_alerts;

    let alerts = br#"[{"number":7,"state":"open","created_at":"2026-12-01T00:00:00Z"},{"number":8,"state":"resolved","created_at":"2026-12-02T00:00:00Z"}]"#;
    let http: Arc<dyn DropHttp> = Arc::new(StaticHttp {
        status: 200,
        body: alerts.to_vec(),
    });
    let findings = scan_secret_alerts(http, "elcoosp/agent-drops", VAULT_PAT).await?;
    assert_eq!(findings.len(), 2, "both alerts are surfaced to the caller");
    assert_eq!(findings[0].alert_number, 7);
    assert_eq!(findings[0].state, "open");

    // Fail closed: a non-JSON answer is an error, not a silent "all clear".
    let bad: Arc<dyn DropHttp> = Arc::new(StaticHttp {
        status: 200,
        body: b"<html>not json</html>".to_vec(),
    });
    assert!(
        scan_secret_alerts(bad, "elcoosp/agent-drops", VAULT_PAT)
            .await
            .is_err()
    );
    Ok(())
}

/// T3 — the rotation reminder fires only past the rotation window.
#[test]
fn rotation_reminder_fires_only_past_the_window() {
    use braid_daemon::drop_auth::{ROTATION_WINDOW_MS, rotation_due};
    let issued = 10_000_u64;
    assert!(!rotation_due(issued, issued + ROTATION_WINDOW_MS - 1));
    assert!(rotation_due(issued, issued + ROTATION_WINDOW_MS));
}

/// T1/T4 companion — the S3 transport keys migrate into the secret store
/// and the scrubbed document drops the plaintext key (the pre-M136 doctor
/// flagged exactly this file).
#[test]
fn m136_s3_keys_migrate_into_the_secret_store_and_the_file_is_scrubbed() -> anyhow::Result<()> {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let raw = r#"{"transport":"s3","endpoint":"https://s3.example.test","bucket":"drops","prefix":"inbox","access_key_id":"AKIAEXAMPLE","secret_access_key":"super-secret-s3-key-0001"}"#;
    let outcome = migrate_drop_settings(raw, store.as_ref());
    assert!(
        outcome.migrated,
        "the S3 secret moves on a persistent store"
    );
    let settings = outcome.settings.unwrap_or_else(|| std::process::exit(1));
    match settings {
        braid_daemon::drop_transport::DropSettings::S3 {
            ref secret_access_key,
            ..
        } => assert_eq!(secret_access_key, "super-secret-s3-key-0001"),
        other => assert_eq!(
            other.kind(),
            "s3",
            "the S3 document parses as the S3 transport"
        ),
    }
    let scrubbed = outcome.scrubbed.unwrap_or_default();
    assert!(
        !scrubbed.contains("super-secret-s3-key-0001"),
        "the scrubbed document drops the plaintext key: {scrubbed}"
    );
    assert!(scrubbed.contains("AKIAEXAMPLE"), "the access key id stays");
    let stored = store
        .get(braid_git::vault::DROP_SERVICE, "s3/drops")
        .map_err(|why| anyhow::anyhow!("store get: {why}"))?
        .unwrap_or_default();
    assert_eq!(
        String::from_utf8_lossy(&stored),
        "super-secret-s3-key-0001",
        "the key lives in the per-bucket store item"
    );
    Ok(())
}

/// The honest degraded mode (INV-15): on a session-only store the
/// plaintext document is kept and no migration is claimed.
#[test]
fn m136_s3_migration_keeps_plaintext_honestly_on_session_store() {
    let store = Arc::new(MemorySecretStore::default());
    let raw = r#"{"transport":"s3","endpoint":"https://s3.example.test","bucket":"drops","prefix":"inbox","access_key_id":"AKIAEXAMPLE","secret_access_key":"super-secret-s3-key-0001"}"#;
    let outcome = migrate_drop_settings(raw, store.as_ref());
    assert!(!outcome.migrated);
    assert!(
        outcome.scrubbed.is_none(),
        "nothing was scrubbed — the file keeps the key (INV-15)"
    );
}

/// A canned HTTP seam for the leak-monitor test.
struct StaticHttp {
    status: u16,
    body: Vec<u8>,
}

#[async_trait::async_trait]
impl DropHttp for StaticHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        Ok(DropHttpResponse {
            status: self.status,
            headers: Vec::new(),
            body: self.body.clone(),
        })
    }
}
