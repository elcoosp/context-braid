//! The Drop Relay grant minter (M138 T2, `docs/milestones/M138.md`):
//! the daemon-side half of the optional self-hosted relay — signed
//! one-time upload URLs, size caps, TTL bounds and the explicit
//! plaintext warning.
//!
//! Plan contract:
//!
//! > **T1.** … payload encrypted client-side by the agent snippet using
//! > the user's age public key (snippet uses openssl/python stdlib), or
//! > plaintext with explicit warning.
//! > **T2.** One-time URL minting from the daemon (signed), size caps,
//! > rate limits, deletion after fetch.
//!
//! The seams:
//!
//! - [`RelayUploadMinter`] holds the relay's HMAC secret (the operator
//!   runs both sides; the secret rides the vault, never a prompt) and
//!   mints [`RelayUploadGrant`]s — the signed token format is
//!   [`braid_relay::mint_upload_token`]'s, so the daemon and the relay
//!   share one auditable implementation instead of two drift-prone
//!   copies.
//! - [`relay_upload_snippet`] is the agent-facing instruction block:
//!   upload once, never auto-send anything else; plaintext mode carries
//!   the plan's explicit warning (INV-11: the relay stores bytes; the
//!   caller decides what those bytes are).
//!
//! INV-08: the relay base URL is the user-configured Drop destination —
//! the mint path performs no other network traffic.

use crate::drop_transport::DropSettings;
use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// The grant TTL cap the minter enforces (one-time URLs are
/// short-lived; the relay's own cap matches).
pub const MAX_GRANT_TTL_MS: u64 = braid_relay::MAX_GRANT_TTL_MS;

/// The default grant TTL (30 minutes — a sandbox session's upload
/// window).
pub const DEFAULT_GRANT_TTL_MS: u64 = 30 * 60 * 1000;

/// The minter's grant size ceiling (the relay's own cap binds too; the
/// minter refuses bigger grants instead of minting doomed URLs).
pub const MAX_GRANT_BYTES: u64 = 512 * 1024 * 1024;

/// The vault account of the relay's HMAC secret (the shared signing key
/// — set it with `braid auth set` or the platform keychain; never in
/// `drop.json`, the T2 posture carried over from M136).
pub const RELAY_SECRET_ACCOUNT: &str = "relay/secret";

/// One minted one-time upload grant (T2): the agent posts the payload
/// to [`RelayUploadGrant::upload_url`] exactly once, before
/// [`RelayUploadGrant::expires_at_ms`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayUploadGrant {
    /// The one-time upload URL (the signed token rides the path).
    pub upload_url: String,
    /// The absolute expiry the relay enforces.
    pub expires_at_ms: u64,
    /// The payload cap baked into the grant.
    pub max_bytes: u64,
    /// Whether the payload is expected to be encrypted client-side.
    pub encrypted: bool,
    /// The explicit plaintext warning (`Some` when `encrypted == false`,
    /// T1: "or plaintext with explicit warning").
    pub warning: Option<String>,
}

impl RelayUploadGrant {
    /// The plaintext-mode warning text (T1).
    fn plaintext_warning() -> String {
        "WARNING: this grant uploads the payload UNENCRYPTED — anyone who can \
         read the relay's storage or traffic can read the archive. Encrypt \
         client-side (age/openssl) and mint with --encrypted whenever possible."
            .to_owned()
    }
}

/// The grant minter (T2). `secret` is the relay's HMAC secret; the
/// minter zeroizes it when dropped.
pub struct RelayUploadMinter {
    secret: Vec<u8>,
    grant_counter: AtomicU64,
}

impl Zeroize for RelayUploadMinter {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl ZeroizeOnDrop for RelayUploadMinter {}

impl std::fmt::Debug for RelayUploadMinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayUploadMinter")
            .field("secret", &"<zeroized on drop>")
            .finish()
    }
}

impl RelayUploadMinter {
    /// Builds the minter over the relay's shared secret.
    ///
    /// # Errors
    ///
    /// Fails when the secret is empty (an unsigned relay is not a
    /// relay, T2: "signed").
    pub fn new(secret: Vec<u8>) -> Result<Self> {
        if secret.is_empty() {
            bail!("the relay minter needs the shared HMAC secret (vault item relay/secret)");
        }
        Ok(Self {
            secret,
            grant_counter: AtomicU64::new(1),
        })
    }

    /// Mints one one-time upload URL (T2). The grant nonce derives from
    /// the mint time, the archive name and a process counter — unique
    /// per grant without pulling in an RNG.
    ///
    /// # Errors
    ///
    /// Fails when the base URL is not `http(s)`, the name is not a
    /// sanitized `.zip` basename, the TTL exceeds
    /// [`MAX_GRANT_TTL_MS`], or the size cap is zero or above
    /// [`MAX_GRANT_BYTES`].
    pub fn mint(
        &self,
        base_url: &str,
        name: &str,
        max_bytes: u64,
        ttl_ms: u64,
        encrypted: bool,
        now_ms: u64,
    ) -> Result<RelayUploadGrant> {
        let base = base_url.trim().trim_end_matches('/');
        if !base.starts_with("https://") && !base.starts_with("http://") {
            bail!(
                "the relay base must be an http(s) URL (INV-08: the user-configured destination)"
            );
        }
        let zip_ext = name
            .to_lowercase()
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension == "zip");
        if !zip_ext
            || name.contains('/')
            || name.contains('\\')
            || name != name.trim()
            || name.len() > braid_relay::MAX_NAME_BYTES
        {
            bail!(
                "the grant name must be a sanitized `.zip` basename (the ingestor reduces it again)"
            );
        }
        if ttl_ms == 0 || ttl_ms > MAX_GRANT_TTL_MS {
            bail!("the grant TTL must be within the {MAX_GRANT_TTL_MS} ms cap (T2)");
        }
        if max_bytes == 0 || max_bytes > MAX_GRANT_BYTES {
            bail!("the grant size cap must be within the {MAX_GRANT_BYTES} byte cap (T2)");
        }
        let counter = self.grant_counter.fetch_add(1, Ordering::SeqCst);
        let nonce = grant_nonce(now_ms, name, counter);
        let token = braid_relay::mint_upload_token(
            &self.secret,
            &braid_relay::UploadGrantParams {
                name: name.to_owned(),
                max_bytes,
                ttl_ms,
                encrypted,
                nonce: nonce.clone(),
                now_ms,
            },
        )
        .context("the relay grant token mint failed")?;
        Ok(RelayUploadGrant {
            upload_url: format!("{base}/u/{token}"),
            expires_at_ms: now_ms
                .checked_add(ttl_ms)
                .ok_or_else(|| anyhow!("the grant expiry overflows"))?,
            max_bytes,
            encrypted,
            warning: (!encrypted).then(RelayUploadGrant::plaintext_warning),
        })
    }
}

/// The grant nonce: `sha256(now_ms | name | counter)` truncated to 16
/// hex chars — deterministic inputs, unique per mint (INV-14: the
/// one-time key is unique), no RNG dependency.
#[must_use]
pub fn grant_nonce(now_ms: u64, name: &str, counter: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(now_ms.to_le_bytes());
    hasher.update(b"|");
    hasher.update(name.as_bytes());
    hasher.update(b"|");
    hasher.update(counter.to_le_bytes());
    let digest = hasher.finalize();
    digest[..8]
        .iter()
        .fold(String::with_capacity(16), |mut out, byte| {
            // fmt::Write to a String cannot fail (M29 rationale)
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
            out
        })
}

/// The agent-facing upload instruction block (T1): one `curl` line —
/// the URL stops working after one use or at expiry — plus the
/// encryption expectation. The snippet is text, never executed by the
/// daemon (INV-11: agent output and prompt templates are data).
#[must_use]
pub fn relay_upload_snippet(grant: &RelayUploadGrant) -> String {
    let encryption_line = if grant.encrypted {
        "encrypt the archive client-side first (age -r <your-age-pubkey> -o archive.zip.age), then upload the ciphertext"
    } else {
        "the payload uploads as-is (plaintext — see the warning)"
    };
    let mut block = String::new();
    // write! to a String cannot fail (M29 rationale)
    let _ = write!(
        block,
        "Drop Relay upload (one-time, expires at {}):\n  curl --fail-with-body -X POST --data-binary @<archive> '{}'\n  {encryption_line}\n",
        grant.expires_at_ms, grant.upload_url
    );
    if let Some(warning) = &grant.warning {
        // writeln! to a String cannot fail (M29 rationale)
        let _ = writeln!(block, "  {warning}");
    }
    block
}

/// Resolves the relay minter's secret from the vault (the session-only
/// store honestly reports absence — the caller degrades, INV-15).
///
/// # Errors
///
/// Fails when the store errors or the item is empty.
pub fn relay_secret(store: &dyn braid_platform::secrets::SecretStore) -> Result<Vec<u8>> {
    let bytes = store
        .get(braid_git::vault::DROP_SERVICE, RELAY_SECRET_ACCOUNT)
        .map_err(|error| anyhow!("the relay secret lookup failed: {error}"))?
        .ok_or_else(|| anyhow!("no relay secret in the vault (set relay/secret)"))?;
    if bytes.is_empty() {
        bail!("the relay secret item is empty");
    }
    Ok(bytes)
}

/// The relay settings the minter targets (the `endpoint` of a
/// configured relay transport).
///
/// # Errors
///
/// Fails when no relay transport is configured.
pub fn relay_endpoint(settings: Option<&DropSettings>) -> Result<String> {
    match settings {
        Some(DropSettings::Relay { endpoint, .. }) => Ok(endpoint.clone()),
        _ => bail!(
            "no relay transport configured — add \"transport\": \"relay\" to drop.json (M138 T1)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The minter's caps bind: TTL, size, name shape and base URL.
    #[test]
    fn mint_enforces_the_grant_caps() -> Result<()> {
        let minter = RelayUploadMinter::new(b"k".to_vec())?;
        assert!(
            minter
                .mint(
                    "https://relay.test",
                    "report.zip",
                    1024,
                    MAX_GRANT_TTL_MS + 1,
                    true,
                    1_000
                )
                .is_err(),
            "beyond the TTL cap is refused"
        );
        assert!(
            minter
                .mint("https://relay.test", "report.zip", 0, 1_000, true, 1_000)
                .is_err(),
            "a zero size cap is refused"
        );
        assert!(
            minter
                .mint(
                    "https://relay.test",
                    "unsanitized/name.zip",
                    1024,
                    1_000,
                    true,
                    1_000
                )
                .is_err(),
            "an unsanitized name is refused"
        );
        assert!(
            minter
                .mint("relay.test", "report.zip", 1024, 1_000, true, 1_000)
                .is_err(),
            "a base without a scheme is refused"
        );
        let grant = minter.mint(
            "https://relay.test/",
            "report.zip",
            1024,
            60_000,
            true,
            1_000,
        )?;
        assert!(
            grant.upload_url.starts_with("https://relay.test/u/"),
            "the minted URL targets the normalized base"
        );
        assert!(grant.warning.is_none(), "encrypted grants carry no warning");
        Ok(())
    }

    /// Plaintext mode carries the plan's explicit warning (T1).
    #[test]
    fn plaintext_grants_warn() -> Result<()> {
        let minter = RelayUploadMinter::new(b"k".to_vec())?;
        let grant = minter.mint(
            "https://relay.test",
            "report.zip",
            1024,
            60_000,
            false,
            1_000,
        )?;
        let warning = grant
            .warning
            .clone()
            .ok_or_else(|| anyhow!("the plaintext grant must warn"))?;
        assert!(warning.contains("UNENCRYPTED"));
        let snippet = relay_upload_snippet(&grant);
        assert!(
            snippet.contains("curl --fail-with-body -X POST --data-binary"),
            "the snippet uploads once via POST"
        );
        assert!(snippet.contains("UNENCRYPTED"));
        Ok(())
    }

    /// Nonces are unique per mint and stable for the same inputs.
    #[test]
    fn grant_nonces_are_unique_per_counter() {
        let a = grant_nonce(1_000, "report.zip", 1);
        let b = grant_nonce(1_000, "report.zip", 2);
        let again = grant_nonce(1_000, "report.zip", 1);
        assert_ne!(a, b);
        assert_eq!(a, again);
    }
}
