//! Drop Inbox authentication hardening (M136, `docs/milestones/M136.md`):
//! the long-lived vault credential never reaches a prompt, and the
//! credential an agent *does* receive is a per-session upload token the
//! daemon can revoke (T1 option 3: "a per-session token that the daemon
//! can revoke after use").
//!
//! Plan contract:
//!
//! > **T1.** Token only ever in Keychain; prompts use short-lived,
//! > narrowly scoped upload credentials: GitHub App user tokens (8 h)
//! > limited to the drop repo, or one-time upload URLs from the relay
//! > (M138), or a per-session token that the daemon can revoke after use.
//! > **T2.** Prompt generator never embeds the long-lived secret…
//! > **T3.** Revocation UI, leak monitor (…) and rotation reminders.
//!
//! The seams:
//!
//! - [`DropSessionRegistry`] mints, validates, consumes and revokes
//!   session upload tokens. The persisted registry document is
//!   **hash-only** (SHA-256 of the secret) — the secret store never holds
//!   a reusable copy of the session credential, so a canary scan of
//!   bundles or dumps finds no secret material (A3, INV-11/13).
//! - [`prompt_credential`] is the prompt-side contract: its signature has
//!   no access to the vault, so structurally the copied prompt cannot
//!   embed the long-lived PAT (T2/A1).
//! - [`relay_upload`] is the enforcement point: validate the session,
//!   relay through a [`DropUploadSink`] presenting the *vault* bearer on
//!   the wire, then consume the session exactly once (INV-14). The
//!   session secret never leaves the machine.
//! - [`scan_secret_alerts`] is the T3 leak monitor over the
//!   [`DropHttp`](crate::drop_transport::DropHttp) seam (deterministic
//!   fakes in tests, INV-08: the destination is the user-configured drop
//!   repo); [`rotation_due`] is the rotation-reminder seam.

use crate::drop_transport::{DropHttp, github_headers};
use anyhow::{Context, Result, anyhow, bail};
use braid_platform::secrets::SecretStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

// The upload relay lives in `drop_upload.rs` (the M1 A3 source-file
// budget); the audited import paths stay here.
pub use crate::drop_upload::{
    DropUploadSink, GitHubReleaseUploadSink, UploadedAsset, relay_upload,
};

/// The plan's lifetime cap for a session upload token (T1/A1: "≤ 8 h").
pub const MAX_SESSION_TTL_MS: u64 = 8 * 60 * 60 * 1000;

/// The rotation-reminder window for the long-lived Drop credential (T3).
pub const ROTATION_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// The secret-store account holding the hash-only session registry
/// document (the token material itself lives nowhere on disk).
pub const SESSION_REGISTRY_ACCOUNT: &str = "session-registry";

/// The secret-store account holding the Drop credential's issuance
/// timestamp (the T3 rotation reminder's provenance record).
pub const CREDENTIAL_ISSUED_AT_ACCOUNT: &str = "credential-issued-at";

/// The registry document's record cap (INV-13: bounded resources) —
/// beyond it the oldest dead/expired records are pruned first.
const REGISTRY_CAPACITY: usize = 128;

/// The narrowly-scoped upload a session token authorizes: one asset of
/// one release of one repo (A1: "no credential able to access anything
/// beyond uploading one file").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropSessionScope {
    /// The `owner/repo` slug hosting the Drop Inbox release.
    pub repo: String,
    /// The release id the upload targets.
    pub release_id: u64,
}

/// One minted session upload token. `secret` is the material the prompt
/// embeds; it is zeroized when the handle drops and never persisted.
#[derive(Clone, PartialEq, Eq)]
pub struct DropSessionToken {
    /// The registry-facing session id.
    pub id: String,
    /// The secret the prompt carries (never persisted, zeroized on drop).
    pub secret: String,
    /// The single upload this token authorizes.
    pub scope: DropSessionScope,
    /// Epoch-milliseconds the token was minted.
    pub issued_at_ms: u64,
    /// Epoch-milliseconds the token stops validating (≤ 8 h after mint).
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for DropSessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The redaction contract (M74 A3 posture): shapes and lengths,
        // never values.
        f.debug_struct("DropSessionToken")
            .field("id", &self.id)
            .field("secret", &format_args!("len={}", self.secret.len()))
            .field("scope", &self.scope)
            .field("issued_at_ms", &self.issued_at_ms)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

impl Drop for DropSessionToken {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl DropSessionToken {
    /// The log/diagnostic summary (A3: never echoes the secret).
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "drop session {} — scope {} release {}, expires in {} ms (secret len={})",
            self.id,
            self.scope.repo,
            self.scope.release_id,
            self.expires_at_ms.saturating_sub(self.issued_at_ms),
            self.secret.len()
        )
    }
}

/// The persisted, hash-only record of one session (A3: the registry
/// document never contains the session secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// The session id the token carries.
    pub id: String,
    /// The SHA-256 hex of the secret (verification compares hashes).
    pub secret_hash: String,
    /// The authorized repo slug.
    pub repo: String,
    /// The authorized release id.
    pub release_id: u64,
    /// Epoch-milliseconds the session was minted.
    pub issued_at_ms: u64,
    /// Epoch-milliseconds the session expires.
    pub expires_at_ms: u64,
    /// Set exactly once after a successful relay (INV-14).
    pub consumed_at_ms: Option<u64>,
    /// Set by an explicit revocation (A2).
    pub revoked: bool,
}

impl SessionRecord {
    /// Whether the record still authorizes an upload at `now_ms`.
    #[must_use]
    pub fn outstanding_at(&self, now_ms: u64) -> bool {
        !self.revoked && self.consumed_at_ms.is_none() && self.expires_at_ms > now_ms
    }
}

/// The persisted session registry document (hash-only records, INV-13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRegistryDoc {
    /// Bumped by every revoke-all — records lineage for diagnostics.
    #[serde(default)]
    pub generation: u64,
    /// The live records (bounded, pruned).
    #[serde(default)]
    pub tokens: Vec<SessionRecord>,
}

/// The session-token registry over a [`SecretStore`] (T1: the token
/// material lives in the Keychain-backed store only as hashes; the
/// registry itself survives restarts so revocation outlives the minting
/// process).
pub struct DropSessionRegistry {
    store: Arc<dyn SecretStore>,
    counter: AtomicU64,
}

impl DropSessionRegistry {
    /// The registry over `store` (per-service item under
    /// `braid_git::vault::DROP_SERVICE`).
    #[must_use]
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            counter: AtomicU64::new(0),
        }
    }

    /// Loads the registry document. An absent item is the empty registry;
    /// a corrupt item surfaces as an error rather than pretending there
    /// are no sessions (INV-15).
    ///
    /// # Errors
    ///
    /// Fails when the store refuses the read or the document is corrupt.
    pub fn load_doc(&self) -> Result<SessionRegistryDoc> {
        let raw = self
            .store
            .get(braid_git::vault::DROP_SERVICE, SESSION_REGISTRY_ACCOUNT)
            .map_err(|why| anyhow!("the drop session registry read failed: {why}"))?
            .unwrap_or_default();
        if raw.is_empty() {
            return Ok(SessionRegistryDoc::default());
        }
        serde_json::from_slice(&raw).context("the drop session registry document is corrupt")
    }

    fn save_doc(&self, doc: &SessionRegistryDoc) -> Result<()> {
        let json = serde_json::to_vec(doc).context("the drop session registry encode failed")?;
        self.store
            .set(
                braid_git::vault::DROP_SERVICE,
                SESSION_REGISTRY_ACCOUNT,
                &json,
            )
            .map_err(|why| anyhow!("the drop session registry write failed: {why}"))
    }

    /// Mints one session upload token for `scope`. The requested TTL is
    /// capped at [`MAX_SESSION_TTL_MS`] (A1) and must be positive. The
    /// registry persists the hash-only record.
    ///
    /// # Errors
    ///
    /// Fails on a non-positive TTL or a registry store failure.
    pub fn mint(
        &self,
        scope: DropSessionScope,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<DropSessionToken> {
        let ttl = ttl_ms.min(MAX_SESSION_TTL_MS);
        if ttl == 0 {
            bail!("the drop session TTL must be positive");
        }
        let mut doc = self.load_doc()?;
        // Prune expired records (bounded registry, INV-13), then keep the
        // newest `REGISTRY_CAPACITY` records.
        doc.tokens.retain(|record| record.expires_at_ms > now_ms);
        if doc.tokens.len() >= REGISTRY_CAPACITY {
            let excess = doc.tokens.len() + 1 - REGISTRY_CAPACITY;
            doc.tokens.drain(..excess);
        }
        let id = self.fresh_id();
        let secret = self.fresh_secret();
        doc.tokens.push(SessionRecord {
            id: id.clone(),
            secret_hash: hash_secret(&secret),
            repo: scope.repo.clone(),
            release_id: scope.release_id,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl,
            consumed_at_ms: None,
            revoked: false,
        });
        self.save_doc(&doc)?;
        Ok(DropSessionToken {
            id,
            secret,
            scope,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl,
        })
    }

    /// Validates a presented session: unknown ids, revoked, already
    /// consumed, expired sessions and wrong secrets all fail closed
    /// (A2's enforcement basis — a revoked prompt stops validating on the
    /// next presentation, far inside the 1-minute budget).
    ///
    /// # Errors
    ///
    /// Fails with the specific rejection reason.
    pub fn validate(&self, id: &str, secret: &str, now_ms: u64) -> Result<SessionRecord> {
        let doc = self.load_doc()?;
        let record = doc
            .tokens
            .iter()
            .find(|record| record.id == id)
            .ok_or_else(|| anyhow!("unknown drop session"))?;
        if record.revoked {
            bail!("the drop session was revoked");
        }
        if record.consumed_at_ms.is_some() {
            bail!("the drop session was already consumed");
        }
        if record.expires_at_ms <= now_ms {
            bail!("the drop session expired");
        }
        if hash_secret(secret) != record.secret_hash {
            bail!("the drop session secret does not match");
        }
        Ok(record.clone())
    }

    /// Marks the session consumed exactly once (INV-14: "an artifact is
    /// captured/applied at most once").
    ///
    /// # Errors
    ///
    /// Fails for unknown, revoked, consumed or expired sessions, or a
    /// registry store failure.
    pub fn consume(&self, id: &str, now_ms: u64) -> Result<SessionRecord> {
        let mut doc = self.load_doc()?;
        let record = doc
            .tokens
            .iter_mut()
            .find(|record| record.id == id)
            .ok_or_else(|| anyhow!("unknown drop session"))?;
        if record.revoked {
            bail!("the drop session was revoked");
        }
        if record.consumed_at_ms.is_some() {
            bail!("the drop session was already consumed");
        }
        if record.expires_at_ms <= now_ms {
            bail!("the drop session expired");
        }
        record.consumed_at_ms = Some(now_ms);
        let snapshot = record.clone();
        self.save_doc(&doc)?;
        Ok(snapshot)
    }

    /// Revokes one session (A2). Returns whether an outstanding session
    /// was invalidated.
    ///
    /// # Errors
    ///
    /// Fails on a registry store failure.
    pub fn revoke(&self, id: &str) -> Result<bool> {
        let mut doc = self.load_doc()?;
        let Some(record) = doc.tokens.iter_mut().find(|record| record.id == id) else {
            return Ok(false);
        };
        if record.revoked || record.consumed_at_ms.is_some() {
            return Ok(false);
        }
        record.revoked = true;
        self.save_doc(&doc)?;
        Ok(true)
    }

    /// Revokes every outstanding session and bumps the generation (the
    /// UI's "revoke everything" — A2's strongest form).
    ///
    /// # Errors
    ///
    /// Fails on a registry store failure.
    pub fn revoke_all(&self) -> Result<usize> {
        let mut doc = self.load_doc()?;
        let mut count = 0;
        for record in &mut doc.tokens {
            if !record.revoked && record.consumed_at_ms.is_none() {
                record.revoked = true;
                count += 1;
            }
        }
        doc.generation += 1;
        self.save_doc(&doc)?;
        Ok(count)
    }

    /// The outstanding (revocable, unconsumed, unexpired) sessions.
    ///
    /// # Errors
    ///
    /// Fails on a registry read or decode failure.
    pub fn outstanding(&self, now_ms: u64) -> Result<Vec<SessionRecord>> {
        Ok(self
            .load_doc()?
            .tokens
            .into_iter()
            .filter(|record| record.outstanding_at(now_ms))
            .collect())
    }

    /// A fresh, collision-resistant session id (entropy: wall-clock nanos,
    /// process id and a process-local counter; the token's security does
    /// not rest on the id — every presentation validates the secret).
    fn fresh_id(&self) -> String {
        let digest = self.fresh_entropy();
        let mut id = String::from("drop-session-");
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            // write! to a String cannot fail (M29 rationale)
            let _ = write!(id, "{byte:02x}");
        }
        id
    }

    /// The session secret: 256 bits of SHA-256 over the entropy pool,
    /// rendered as 64 hex characters. Local-only scope: it is meaningful
    /// exclusively at the daemon's enforcement point ([`relay_upload`]).
    fn fresh_secret(&self) -> String {
        hex(&self.fresh_entropy())
    }

    fn fresh_entropy(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |duration| duration.as_nanos());
        hasher.update(nanos.to_be_bytes());
        hasher.update(std::process::id().to_be_bytes());
        hasher.update(self.counter.fetch_add(1, Ordering::SeqCst).to_be_bytes());
        hasher.finalize().into()
    }
}

/// The SHA-256 hex of a session secret (the registry's only record of it).
fn hash_secret(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // write! to a String cannot fail (M29 rationale)
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The prompt-side credential (T2/A1): mints the session token a prompt
/// embeds. The signature receives *only* the registry — structurally this
/// seam cannot embed the long-lived vault PAT, which is the plan's A1:
/// the copied prompt carries no credential beyond one scoped upload for
/// ≤ 8 h.
///
/// # Errors
///
/// Registry failures bubble.
pub fn prompt_credential(
    registry: &DropSessionRegistry,
    scope: DropSessionScope,
    now_ms: u64,
) -> Result<DropSessionToken> {
    registry.mint(scope, now_ms, MAX_SESSION_TTL_MS)
}

/// One open secret-scanning alert on the drop repo (T3 leak monitor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeakFinding {
    /// The alert number on the forge.
    pub alert_number: u64,
    /// The alert state (`open`, `resolved`, …).
    pub state: String,
    /// The forge's creation timestamp, when present.
    pub created_at: String,
}

/// The T3 leak monitor: reads the drop repo's secret-scanning alerts over
/// the [`DropHttp`](crate::drop_transport::DropHttp) seam (INV-08: the
/// destination is the user-configured drop repo; deterministic fakes in
/// tests). Non-200 and non-JSON answers fail closed — a broken scan is an
/// error, never a silent "all clear".
///
/// # Errors
///
/// Fails on transport errors, non-200 answers and unparseable payloads.
pub async fn scan_secret_alerts(
    http: Arc<dyn DropHttp>,
    repo: &str,
    bearer: &str,
) -> Result<Vec<LeakFinding>> {
    let url = format!(
        "https://api.github.com/repos/{}/secret-scanning/alerts?state=all&per_page=100",
        repo.trim().trim_start_matches('/')
    );
    let response = http
        .request(
            "GET",
            &url,
            &github_headers(bearer, "application/vnd.github+json"),
            None,
        )
        .await
        .context("the secret-scanning alert query failed")?;
    if response.status != 200 {
        return Err(anyhow!(
            "the secret-scanning alert query was refused (HTTP {})",
            response.status
        ));
    }
    let alerts: serde_json::Value = serde_json::from_slice(&response.body)
        .context("the secret-scanning alert answer is not JSON")?;
    let array = alerts
        .as_array()
        .ok_or_else(|| anyhow!("the secret-scanning alert answer is not an alert list"))?;
    let mut findings = Vec::with_capacity(array.len());
    for alert in array {
        let alert_number = alert
            .get("number")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| anyhow!("an alert record carries no number"))?;
        findings.push(LeakFinding {
            alert_number,
            state: alert
                .get("state")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
            created_at: alert
                .get("created_at")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    Ok(findings)
}

/// The T3 rotation reminder: whether a credential minted at
/// `issued_at_ms` is older than the [`ROTATION_WINDOW_MS`].
#[must_use]
pub fn rotation_due(issued_at_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(issued_at_ms) >= ROTATION_WINDOW_MS
}

/// Reads the Drop credential's issuance provenance (the T3 reminder's
/// input): `Some(epoch_ms)` when the migration recorded it.
///
/// # Errors
///
/// Fails when the store refuses the read or the record is corrupt.
pub fn credential_issued_at_ms(store: &dyn SecretStore) -> Result<Option<u64>> {
    let raw = store
        .get(braid_git::vault::DROP_SERVICE, CREDENTIAL_ISSUED_AT_ACCOUNT)
        .map_err(|why| anyhow!("the drop credential provenance read failed: {why}"))?
        .unwrap_or_default();
    if raw.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&raw);
    text.trim()
        .parse::<u64>()
        .map(Some)
        .context("the drop credential provenance record is corrupt")
}

/// Records the Drop credential's issuance provenance (called by the M74
/// migration when a credential is vaulted).
///
/// # Errors
///
/// Fails when the store refuses the write.
pub fn record_credential_issued_at(store: &dyn SecretStore, now_ms: u64) -> Result<()> {
    store
        .set(
            braid_git::vault::DROP_SERVICE,
            CREDENTIAL_ISSUED_AT_ACCOUNT,
            now_ms.to_string().as_bytes(),
        )
        .map_err(|why| anyhow!("the drop credential provenance write failed: {why}"))
}
