//! M74 (`docs/milestones/M74.md`) — the credential vault, the GitHub device
//! flow, and the redaction guarantees, tested against a hand-rolled local
//! HTTP mock and the in-memory secret store (no new test dependency).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M74 A1** — "No credential is stored in plaintext config after
//!   migration; `doctor` verifies." (The drop.json migration + doctor check
//!   are pinned in `braid-daemon`'s `drop_token_migration.rs` and
//!   `doctor_checks.rs`.)
//! - **M74 A2** — "Expired tokens refresh silently; revoked tokens show a
//!   single actionable re-auth prompt."
//! - **M74 A3** — "Canary-token scanner finds nothing in logs, bundles or
//!   crash reports."
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1 (mirrors `forge_github.rs`).

use braid_git::device_flow::{DeviceFlowClient, PollOutcome};
use braid_git::vault::{CredentialSource, ForgeVault, VaultError, pick_credential, redact_token};
use braid_platform::secrets::{MemorySecretStore, SecretStore};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The canary: if this string survives into any formatted error, log line
/// or Debug output, the M74 A3 scan fails.
const CANARY: &str = "ghp_canaryABCDEF1234567890";

/// A tiny deterministic HTTP/1.1 mock: one path, one JSON body, counted
/// hits.
struct MockOauth {
    addr: String,
    hits: Arc<AtomicUsize>,
}

impl MockOauth {
    async fn spawn(body: &'static str, status: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|_err| std::process::exit(1));
        let addr = listener
            .local_addr()
            .unwrap_or_else(|_err| std::process::exit(1))
            .to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let _ = serve_one(stream, body, status, hits).await;
                });
            }
        });
        Self { addr, hits }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn hit_count(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

async fn serve_one(
    mut stream: TcpStream,
    body: &'static str,
    status: &'static str,
    hits: Arc<AtomicUsize>,
) -> std::io::Result<()> {
    {
        // Read to the end of the header block (a test mock never needs
        // buffering machinery; one byte at a time is plenty here).
        let mut headers = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let read = stream.read(&mut byte).await?;
            if read == 0 {
                break;
            }
            headers.push(byte[0]);
            if headers.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let header_text = String::from_utf8_lossy(&headers).to_ascii_lowercase();
        let content_length = header_text
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length:")
                    .map(str::trim)
                    .and_then(|v| v.parse::<usize>().ok())
            })
            .unwrap_or(0);
        if content_length > 0 {
            let mut buf = vec![0u8; content_length];
            stream.read_exact(&mut buf).await?;
        }
    }
    hits.fetch_add(1, Ordering::SeqCst);
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

// ---------------------------------------------------------------------------
// T1: the vault over the SecretStore seam.
// ---------------------------------------------------------------------------

#[test]
fn vault_roundtrip_is_per_service_and_per_account() {
    let store = Arc::new(MemorySecretStore::default());
    let vault = ForgeVault::new(Arc::clone(&store) as Arc<dyn SecretStore>);

    assert!(
        vault
            .github_token()
            .unwrap_or_else(|_err| std::process::exit(1))
            .is_none()
    ); // Honest: nothing stored yet.

    let stored = braid_git::vault::StoredGithubToken {
        access_token: CANARY.to_string(),
        refresh_token: Some("ghr_refresh123456".to_string()),
        expires_at_ms: Some(1_796_371_200_000),
        scopes: vec!["repo".to_string(), "read:org".to_string()],
    };
    vault
        .store_github_token(&stored)
        .unwrap_or_else(|_err| std::process::exit(1));
    let loaded = vault
        .github_token()
        .ok()
        .flatten()
        .unwrap_or_else(|| std::process::exit(1));
    assert_eq!(loaded.access_token, CANARY);
    assert_eq!(loaded.scopes, vec!["repo", "read:org"]);

    // Per-service items: a vault for a different service sees nothing.
    let other = ForgeVault::with_service(
        Arc::clone(&store) as Arc<dyn SecretStore>,
        "com.contextbraid.drop",
    );
    assert!(
        other
            .github_token()
            .unwrap_or_else(|_err| std::process::exit(1))
            .is_none()
    );

    vault
        .clear_github_token()
        .unwrap_or_else(|_err| std::process::exit(1));
    assert!(
        vault
            .github_token()
            .unwrap_or_else(|_err| std::process::exit(1))
            .is_none()
    );
}

#[test]
fn vault_reports_whether_the_store_persists() {
    let ephemeral = ForgeVault::new(Arc::new(MemorySecretStore::default()));
    assert!(!ephemeral.store_is_persistent());
    let scripted = MemorySecretStore::default();
    scripted.set_persistent(true);
    let persistent = ForgeVault::new(Arc::new(scripted));
    assert!(persistent.store_is_persistent());
}

#[test]
fn credential_chain_prefers_vault_then_env_then_gh_hosts() {
    // The pure core of the M73→M74 chain: vault first (T1), then the
    // environment, then gh's own hosts.yml (M73 T4 behaviour preserved).
    let vault_hit = pick_credential(
        Some(CANARY.to_string()),
        Some("ghp_env".to_string()),
        Some("ghp_env2".to_string()),
        Some("ghp_hosts".to_string()),
    )
    .unwrap_or_else(|| std::process::exit(1));
    assert_eq!(vault_hit.token, CANARY);
    assert_eq!(vault_hit.source, CredentialSource::Vault);

    let env_hit = pick_credential(
        None,
        Some("ghp_env".to_string()),
        None,
        Some("ghp_hosts".to_string()),
    )
    .unwrap_or_else(|| std::process::exit(1));
    assert_eq!(env_hit.token, "ghp_env");
    assert_eq!(env_hit.source, CredentialSource::EnvVar("GH_TOKEN"));

    let hosts_hit = pick_credential(None, None, None, Some("ghp_hosts".to_string()))
        .unwrap_or_else(|| std::process::exit(1));
    assert_eq!(hosts_hit.source, CredentialSource::GhHosts);

    assert!(pick_credential(None, None, None, None).is_none());
}

// ---------------------------------------------------------------------------
// T2: the device flow against the local mock.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn device_flow_start_and_poll_cover_every_state() {
    // Start: the mock answers the device-code request.
    let start_mock = MockOauth::spawn(
        r#"{"device_code":"DC123","user_code":"ABCD-1234","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&start_mock.base(), "test-client-id");
    let start = client
        .start()
        .await
        .unwrap_or_else(|_err| std::process::exit(1));
    assert_eq!(start.device_code, "DC123");
    assert_eq!(start.user_code, "ABCD-1234");
    assert_eq!(start.verification_uri, "https://github.com/login/device");
    assert_eq!(start.interval, Duration::from_secs(5));
    assert_eq!(start_mock.hit_count(), 1);

    // Poll: pending → slow-down → success (each mock answers once).
    let pending = MockOauth::spawn(
        r#"{"error":"authorization_pending","error_description":"pending"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&pending.base(), "test-client-id");
    assert!(matches!(
        client
            .poll("DC123")
            .await
            .unwrap_or_else(|_err| std::process::exit(1)),
        PollOutcome::Pending
    ));

    let slow = MockOauth::spawn(
        r#"{"error":"slow_down","error_description":"slow"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&slow.base(), "test-client-id");
    let outcome = client
        .poll("DC123")
        .await
        .unwrap_or_else(|_err| std::process::exit(1));
    assert!(
        matches!(outcome, PollOutcome::SlowDown { interval } if interval == Duration::from_secs(10)),
        "expected slow-down, got {outcome:?}"
    );

    let ok = MockOauth::spawn(
        r#"{"access_token":"gho_userToken123","refresh_token":"ghr_refresh789","expires_in":28800,"scope":"repo,read:org"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&ok.base(), "test-client-id");
    let outcome = client
        .poll("DC123")
        .await
        .unwrap_or_else(|_err| std::process::exit(1));
    let PollOutcome::Authorized(granted) = outcome else {
        std::process::exit(1);
    };
    assert_eq!(granted.access_token, "gho_userToken123");
    assert_eq!(granted.refresh_token.as_deref(), Some("ghr_refresh789"));
    assert_eq!(granted.scopes, vec!["repo", "read:org"]);

    let denied = MockOauth::spawn(
        r#"{"error":"access_denied","error_description":"denied"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&denied.base(), "test-client-id");
    assert!(matches!(
        client
            .poll("DC123")
            .await
            .unwrap_or_else(|_err| std::process::exit(1)),
        PollOutcome::Denied
    ));
}

#[tokio::test]
async fn m74_a2_expired_token_refreshes_silently() {
    // **M74 A2** (quoted above): an expired token with a refresh token is
    // refreshed and re-stored — no error, no re-auth prompt.
    let store = Arc::new(MemorySecretStore::default());
    let vault = ForgeVault::new(Arc::clone(&store) as Arc<dyn SecretStore>);
    vault
        .store_github_token(&braid_git::vault::StoredGithubToken {
            access_token: "gho_expired".to_string(),
            refresh_token: Some("ghr_valid".to_string()),
            expires_at_ms: Some(1_000),
            scopes: vec!["repo".to_string()],
        })
        .unwrap_or_else(|_err| std::process::exit(1));

    let refresh_mock = MockOauth::spawn(
        r#"{"access_token":"gho_refreshed","refresh_token":"ghr_rotated","expires_in":28800,"scope":"repo,read:org"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&refresh_mock.base(), "test-client-id");

    let fresh = vault
        .ensure_fresh(&client, 2_000 /* now: expired */)
        .await
        .unwrap_or_else(|_err| std::process::exit(1));
    let Some(fresh) = fresh else {
        std::process::exit(1);
    };
    assert_eq!(fresh.access_token, "gho_refreshed");
    // Rotated refresh token is persisted, not dropped (silent renewal).
    assert_eq!(fresh.refresh_token.as_deref(), Some("ghr_rotated"));
    let restored = vault
        .github_token()
        .ok()
        .flatten()
        .unwrap_or_else(|| std::process::exit(1));
    assert_eq!(restored.access_token, "gho_refreshed");
    assert_eq!(refresh_mock.hit_count(), 1);
    assert!(!vault.take_reauth_prompt(), "no re-auth needed");
}

#[tokio::test]
async fn m74_a2_revoked_token_prompts_for_reauth_exactly_once() {
    // **M74 A2** (quoted above): a revoked token yields a single actionable
    // re-auth prompt — repeated checks must not re-prompt.
    let store = Arc::new(MemorySecretStore::default());
    let vault = ForgeVault::new(Arc::clone(&store) as Arc<dyn SecretStore>);
    vault
        .store_github_token(&braid_git::vault::StoredGithubToken {
            access_token: "gho_revoked".to_string(),
            refresh_token: Some("ghr_revoked".to_string()),
            expires_at_ms: Some(1_000),
            scopes: vec!["repo".to_string()],
        })
        .unwrap_or_else(|_err| std::process::exit(1));

    let revoked_mock = MockOauth::spawn(
        r#"{"error":"bad_refresh_token","error_description":"revoked"}"#,
        "200 OK",
    )
    .await;
    let client = DeviceFlowClient::with_base(&revoked_mock.base(), "test-client-id");

    let outcome = vault
        .ensure_fresh(&client, 2_000)
        .await
        .unwrap_or_else(|_err| std::process::exit(1));
    assert!(outcome.is_none(), "the dead token is cleared");
    assert!(vault.take_reauth_prompt(), "first check prompts");
    assert!(
        !vault.take_reauth_prompt(),
        "second check does not re-prompt"
    );
    assert!(
        vault
            .github_token()
            .unwrap_or_else(|_err| std::process::exit(1))
            .is_none(),
        "revoked token removed"
    );
}

// ---------------------------------------------------------------------------
// T3: the redaction guarantees.
// ---------------------------------------------------------------------------

#[test]
fn m74_a3_token_strings_never_survive_debug_or_display() {
    // **M74 A3** (quoted above): the canary scanner — the token must not
    // survive into any Debug/Display/summary rendering.
    let stored = braid_git::vault::StoredGithubToken {
        access_token: CANARY.to_string(),
        refresh_token: Some("ghr_canary987654321".to_string()),
        expires_at_ms: Some(1),
        scopes: vec!["repo".to_string()],
    };
    let debugged = format!("{stored:?}");
    assert!(
        !debugged.contains(CANARY),
        "Debug leaks the token: {debugged}"
    );
    assert!(
        !debugged.contains("ghr_canary987654321"),
        "Debug leaks the refresh token"
    );
    assert!(
        debugged.contains("len=26"),
        "Debug shows the length, not the value"
    );

    let summary = stored.summary();
    assert!(!summary.contains(CANARY));
    assert_eq!(redact_token(CANARY), "ghp_***redacted***");

    // VaultError renderings never embed a token either.
    let err = VaultError::Storage("disk full".to_string());
    assert!(!format!("{err}").contains(CANARY));
    assert!(!format!("{err:?}").contains(CANARY));
}

#[test]
fn redact_token_handles_short_and_empty_inputs() {
    assert_eq!(redact_token(""), "***redacted***");
    assert_eq!(redact_token("abc"), "***redacted***");
    let long = "abcdefghijklmnopqrstuvwxyz";
    assert!(redact_token(long).ends_with("***redacted***"));
    assert!(!redact_token(long).contains(long));
}

#[tokio::test]
async fn forge_provider_resolves_the_vault_first() {
    // Wire-up: `GithubForge::with_vault` resolves vault → env → gh hosts.
    let store = Arc::new(MemorySecretStore::default());
    let vault = ForgeVault::new(Arc::clone(&store) as Arc<dyn SecretStore>);
    vault
        .store_github_token(&braid_git::vault::StoredGithubToken {
            access_token: CANARY.to_string(),
            refresh_token: None,
            expires_at_ms: None,
            scopes: vec!["repo".to_string()],
        })
        .unwrap_or_else(|_err| std::process::exit(1));

    let forge = braid_git::forge_github::GithubForge::with_vault(
        "http://127.0.0.1:1",
        &braid_git::forge_github::ForgeConfig::default(),
        Some(&vault),
    );
    assert_eq!(
        forge.resolved_credential().map(|c| c.token.clone()),
        Some(CANARY.to_string())
    );

    // No vault → the M73 environment chain still answers (or None).
    let bare = braid_git::forge_github::GithubForge::with_vault(
        "http://127.0.0.1:1",
        &braid_git::forge_github::ForgeConfig::default(),
        None,
    );
    let resolved = bare.resolved_credential();
    if let Some(cred) = resolved {
        assert_ne!(cred.token, CANARY);
    }
}
