//! The forge credential vault (M74 T1, `docs/milestones/M74.md`): tokens
//! live in the platform secret store (Keychain on macOS) under per-service
//! items, typed handles zeroize in memory on drop, and the credential
//! chain prefers the vault, then the environment, then gh's own config —
//! the M73 T4 behaviour preserved underneath.
//!
//! Plan contract: **T1** "Keychain wrapper (`SecItem*`) with access
//! control, per-service items, zeroize in memory; migrate `drop.json`
//! tokens"; **T3** "Token redaction in logs/diagnostics; tests ensure no
//! token string appears anywhere (canary token scan)."
//!
//! A1 verification ("no credential is stored in plaintext config after
//! migration; `doctor` verifies") is the daemon-side migration
//! (`braid_daemon::drop_inbox::migrate_drop_token`) plus the
//! `forge.credentials` doctor check.

use braid_platform::secrets::SecretStore;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroize;

/// The service namespace of the forge vault: GitHub tokens for cockpit
/// operations live under this service, one item per API host.
pub const FORGE_SERVICE: &str = "com.contextbraid.forge";
/// The Drop Inbox service (the migrated `drop.json` token moves here).
pub const DROP_SERVICE: &str = "com.contextbraid.drop";
/// The default GitHub account slug inside [`FORGE_SERVICE`].
pub const GITHUB_ACCOUNT: &str = "github.com";

/// Where a resolved credential came from (M74 T2: the chain keeps the M73
/// sources alive underneath the vault).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    /// The platform secret store (Keychain on macOS).
    Vault,
    /// The `GH_TOKEN` / `GITHUB_TOKEN` environment variable.
    EnvVar(&'static str),
    /// gh's own `hosts.yml` (M73 T4), read as data (INV-11).
    GhHosts,
    /// M78 T1: a GitLab OAuth device-flow token (`Authorization: Bearer`,
    /// stored in the vault under the instance's host account).
    GitlabOauth,
}

/// A resolved credential plus its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCredential {
    /// The bearer token (zeroized with the handle).
    pub token: String,
    /// Where it came from.
    pub source: CredentialSource,
}

impl Drop for ResolvedCredential {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

/// The pure credential chain (M74 T2 over M73 T4): vault first, then
/// `GH_TOKEN`, then `GITHUB_TOKEN`, then gh's `hosts.yml`. Fully
/// deterministic — the environment reads happen once in
/// [`resolve_credential_chain`] and tests pin the ordering here.
#[must_use]
pub fn pick_credential(
    vault: Option<String>,
    gh_token: Option<String>,
    github_token: Option<String>,
    gh_hosts: Option<String>,
) -> Option<ResolvedCredential> {
    let (token, source) = if let Some(token) = vault.filter(|t| !t.trim().is_empty()) {
        (token, CredentialSource::Vault)
    } else if let Some(token) = gh_token.filter(|t| !t.trim().is_empty()) {
        (token, CredentialSource::EnvVar("GH_TOKEN"))
    } else if let Some(token) = github_token.filter(|t| !t.trim().is_empty()) {
        (token, CredentialSource::EnvVar("GITHUB_TOKEN"))
    } else {
        let hosts = gh_hosts.filter(|t| !t.trim().is_empty())?;
        (hosts, CredentialSource::GhHosts)
    };
    Some(ResolvedCredential { token, source })
}

/// The live chain: the vault's stored token (when a vault is supplied),
/// then the process environment, then the gh config file.
#[must_use]
pub fn resolve_credential_chain(vault: Option<&ForgeVault>) -> Option<ResolvedCredential> {
    let vault_token = vault.and_then(|v| v.github_token().ok()).flatten();
    pick_credential(
        vault_token.map(|t| t.access_token.clone()),
        std::env::var("GH_TOKEN").ok(),
        std::env::var("GITHUB_TOKEN").ok(),
        std::fs::read_to_string(dirs::home_dir()?.join(".config/gh/hosts.yml"))
            .ok()
            .and_then(|content| crate::forge::parse_gh_hosts_token(&content)),
    )
}

/// A stored GitHub credential: the access token, the rotation refresh
/// token, the expiry and the granted scopes (M74 T2: "show granted
/// scopes").
///
/// The Debug impl is the redaction contract (M74 A3): it shows shapes and
/// lengths, never values.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredGithubToken {
    /// The bearer token used for API calls.
    pub access_token: String,
    /// The rotation token for silent renewal, when the app issues one.
    pub refresh_token: Option<String>,
    /// Epoch-milliseconds expiry of `access_token`, when known.
    pub expires_at_ms: Option<u64>,
    /// The granted scopes as GitHub reports them (`repo`, `read:org`, …).
    pub scopes: Vec<String>,
}

impl StoredGithubToken {
    /// The user-facing summary (M74 T4 `braid auth status`): shape and
    /// scopes, never the token itself.
    #[must_use]
    pub fn summary(&self) -> String {
        let expiry = self
            .expires_at_ms
            .map_or_else(|| "unknown".to_string(), |ms| format!("{ms} ms"));
        format!(
            "token len={} refresh={} expires_at={expiry} scopes={}",
            self.access_token.len(),
            self.refresh_token.as_ref().map_or(0, String::len),
            self.scopes.join(",")
        )
    }
}

impl std::fmt::Debug for StoredGithubToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredGithubToken")
            .field(
                "access_token",
                &format_args!("len={}", self.access_token.len()),
            )
            .field(
                "refresh_token",
                &format_args!("len={}", self.refresh_token.as_ref().map_or(0, String::len)),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl Drop for StoredGithubToken {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(refresh) = self.refresh_token.as_mut() {
            refresh.zeroize();
        }
    }
}

/// Redaction helper for logs and diagnostics (M74 T3): anything
/// token-shaped collapses to a fixed marker. The marker is constant so a
/// scanner never has to match on the secret itself.
#[must_use]
pub fn redact_token(token: &str) -> String {
    if token.len() < 8 {
        return "***redacted***".to_string();
    }
    // Keep only the scheme prefix (ghp_, gho_, ghr_, github_pat_) so logs
    // stay readable without carrying the secret.
    let scheme = token.split('_').next().unwrap_or("");
    if scheme.len() < token.len() && scheme.len() <= 12 && !scheme.is_empty() {
        format!("{scheme}_***redacted***")
    } else {
        "***redacted***".to_string()
    }
}

/// The typed vault failure taxonomy (M74 T1/T2). `Debug`/`Display` never
/// embed credential material — messages describe the failure class only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// The platform store refused the operation.
    Storage(String),
    /// The stored payload is not a vault document (corrupted item).
    Corrupt,
    /// The refresh flow failed transiently; the existing token stays.
    Network(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Storage(why) => write!(f, "secret store failure: {why}"),
            Self::Corrupt => write!(f, "stored credential payload is corrupt"),
            Self::Network(why) => write!(f, "credential refresh failed: {why}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// The forge vault over a [`SecretStore`] (M74 T1): one JSON document per
/// `(service, account)` pair, single re-auth flag for the A2 contract.
pub struct ForgeVault {
    store: Arc<dyn SecretStore>,
    service: String,
    account: String,
    /// Set exactly once when a credential is found revoked (M74 A2: "a
    /// single actionable re-auth prompt").
    reauth_prompted: AtomicBool,
}

impl ForgeVault {
    /// The default forge vault: `FORGE_SERVICE` / `GITHUB_ACCOUNT`.
    #[must_use]
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self::with_service(store, FORGE_SERVICE)
    }

    /// A vault for another service namespace (the Drop Inbox migration
    /// uses `DROP_SERVICE`; tests use per-service isolation).
    #[must_use]
    pub fn with_service(store: Arc<dyn SecretStore>, service: &str) -> Self {
        Self {
            store,
            service: service.to_string(),
            account: GITHUB_ACCOUNT.to_string(),
            reauth_prompted: AtomicBool::new(false),
        }
    }

    /// A vault for another account slug inside a service namespace (M78
    /// T1: GitLab hosts store their token under their own account —
    /// `gitlab.com`, or the instance host for self-managed — inside
    /// [`FORGE_SERVICE`]).
    #[must_use]
    pub fn with_account(store: Arc<dyn SecretStore>, service: &str, account: &str) -> Self {
        Self {
            store,
            service: service.to_string(),
            account: account.to_string(),
            reauth_prompted: AtomicBool::new(false),
        }
    }

    /// Whether the underlying store persists across restarts (the doctor's
    /// A1 verdict and the drop.json migration both depend on this).
    #[must_use]
    pub fn store_is_persistent(&self) -> bool {
        self.store.persistent()
    }

    /// The stored token for this vault's account, deserialized. A corrupt
    /// payload surfaces as an error rather than pretending there is no
    /// credential (INV-15). The M78 generic form —
    /// [`ForgeVault::github_token`] reads the `github.com` account, a
    /// [`ForgeVault::with_account`] vault reads its own host's.
    ///
    /// # Errors
    ///
    /// [`VaultError::Storage`] when the store fails, [`VaultError::Corrupt`]
    /// when the payload does not deserialize.
    pub fn account_token(&self) -> Result<Option<StoredGithubToken>, VaultError> {
        let raw = self
            .store
            .get(&self.service, &self.account)
            .map_err(VaultError::Storage)?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        serde_json::from_slice(&raw)
            .map(Some)
            .map_err(|_| VaultError::Corrupt)
    }

    /// The stored GitHub token (the `github.com` account), deserialized.
    ///
    /// # Errors
    ///
    /// [`VaultError::Storage`] when the store fails, [`VaultError::Corrupt`]
    /// when the payload does not deserialize.
    pub fn github_token(&self) -> Result<Option<StoredGithubToken>, VaultError> {
        self.account_token()
    }

    /// Creates or overwrites the stored token.
    ///
    /// # Errors
    ///
    /// [`VaultError::Storage`] when the store refuses the write.
    pub fn store_github_token(&self, token: &StoredGithubToken) -> Result<(), VaultError> {
        let payload = serde_json::to_vec(token).map_err(|_| VaultError::Corrupt)?;
        self.store
            .set(&self.service, &self.account, &payload)
            .map_err(VaultError::Storage)
    }

    /// Removes the stored token (M74 T4 disconnect).
    ///
    /// # Errors
    ///
    /// [`VaultError::Storage`] when the store refuses the delete.
    pub fn clear_github_token(&self) -> Result<(), VaultError> {
        self.store
            .delete(&self.service, &self.account)
            .map_err(VaultError::Storage)
    }

    /// M74 A2: "Expired tokens refresh silently; revoked tokens show a
    /// single actionable re-auth prompt."
    ///
    /// * No stored token → `Ok(None)`.
    /// * Fresh token → returned unchanged.
    /// * Expired with a refresh token → refreshed via `client`, re-stored
    ///   (rotation included) and returned.
    /// * Expired without refresh, or a revoked/invalid refresh → the dead
    ///   token is cleared, the single re-auth flag is raised, `Ok(None)`
    ///   (M74 A2: "revoked tokens show a single actionable re-auth prompt" —
    ///   [`ForgeVault::take_reauth_prompt`] fires exactly once).
    ///
    /// # Errors
    ///
    /// Store failures and transient refresh/network failures surface as
    /// [`VaultError`]; the existing token stays stored in that case.
    pub async fn ensure_fresh(
        &self,
        client: &crate::device_flow::DeviceFlowClient,
        now_ms: u64,
    ) -> Result<Option<StoredGithubToken>, VaultError> {
        let Some(current) = self.github_token()? else {
            return Ok(None);
        };
        // 60 s margin: a token that expires within a minute is already
        // treated as expired so the next API call never races the refresh.
        let expiry_margin_ms = 60_000;
        let still_fresh = current
            .expires_at_ms
            .is_none_or(|expiry| expiry.saturating_sub(now_ms) > expiry_margin_ms);
        if still_fresh {
            return Ok(Some(current));
        }
        let Some(refresh_token) = current.refresh_token.clone() else {
            self.retire_revoked()?;
            return Ok(None);
        };
        match client.refresh(&refresh_token).await {
            Ok(granted) => {
                let renewed = StoredGithubToken {
                    access_token: granted.access_token,
                    refresh_token: granted
                        .refresh_token
                        .or_else(|| current.refresh_token.clone()),
                    expires_at_ms: granted.expires_at_ms,
                    scopes: granted.scopes,
                };
                self.store_github_token(&renewed)?;
                Ok(Some(renewed))
            }
            // Revoked / invalid refresh: retire the credential and raise
            // the single re-auth prompt (M74 A2).
            Err(
                crate::device_flow::AuthFlowError::Denied(_)
                | crate::device_flow::AuthFlowError::Expired,
            ) => {
                self.retire_revoked()?;
                Ok(None)
            }
            Err(other) => Err(VaultError::Network(other.to_string())),
        }
    }

    /// Whether a re-auth prompt is pending, draining it (M74 A2: the
    /// prompt fires exactly once per revoked credential).
    #[must_use]
    pub fn take_reauth_prompt(&self) -> bool {
        self.reauth_prompted.swap(false, Ordering::SeqCst)
    }

    fn retire_revoked(&self) -> Result<(), VaultError> {
        self.clear_github_token()?;
        self.reauth_prompted.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// The `GET /user` verification result (M74 T4 "test connection").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAccount {
    /// The GitHub login the token belongs to.
    pub login: String,
    /// The scopes the server reports for the token (`X-OAuth-Scopes`).
    pub scopes: Vec<String>,
}

/// Verifies a credential against the GitHub API (`GET /user`, M74 T4):
/// returns the login and granted scopes, or a typed [`ForgeError`].
///
/// # Errors
///
/// [`crate::forge::ForgeError::Auth`] on 401/403 (revoked or missing token),
/// [`crate::forge::ForgeError::RateLimit`] on 429, [`Network`]/[`Protocol`]
/// for transport and shape failures.
pub async fn verify_github_token(
    api_root: &str,
    token: &str,
) -> Result<VerifiedAccount, crate::forge::ForgeError> {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("context-braid/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| crate::forge::ForgeError::Network(e.to_string()))?;
    let root = api_root.trim_end_matches('/');
    let response = client
        .get(format!("{root}/user"))
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| crate::forge::ForgeError::Network(e.to_string()))?;
    // The scope header must be read before the body is consumed.
    let scopes = response
        .headers()
        .get("x-oauth-scopes")
        .and_then(|v| v.to_str().ok())
        .map_or_else(Vec::new, |raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect::<Vec<String>>()
        });
    let status = response.status().as_u16();
    match status {
        401 | 403 => return Err(crate::forge::ForgeError::Auth),
        429 => {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            return Err(crate::forge::ForgeError::RateLimit {
                retry_after_secs: retry_after,
            });
        }
        _ => {}
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| crate::forge::ForgeError::Protocol(e.to_string()))?;
    let login = body
        .get("login")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            crate::forge::ForgeError::Protocol("missing login in /user response".into())
        })?
        .to_string();
    Ok(VerifiedAccount { login, scopes })
}
