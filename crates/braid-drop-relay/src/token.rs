//! The signed one-time upload token for the self-hosted Drop relay
//! (M138 T2, `docs/milestones/M138.md`): the daemon mints a short-lived,
//! HMAC-signed token embedding the relay read key; the agent POSTs the
//! artifact to `<relay>/u/<token>`; the relay verifies it before storing the
//! ciphertext.
//!
//! Plan contract:
//!
//! > **T2.** One-time URL minting from the daemon (signed), size caps,
//! > rate limits, deletion after fetch.
//!
//! The token is `<id>.<expires_at_ms>.<read_key>.<signature>` — every field
//! is hex/url-safe so the token rides a URL path verbatim, and the read key
//! is bound into the signature so a token minted for one drop cannot be
//! replayed against another. The signature is HMAC-SHA256 over the
//! canonical `id|expires|read_key` string; verification is constant-time.

use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

/// The maximum lifetime of a relay upload token (M138 T2): capped at the M136
/// session lifetime so a relay upload never outlives the credential that
/// authorizes it (the manifest/TTL posture of M137 carries over).
pub const MAX_UPLOAD_TOKEN_TTL_MS: u64 = 8 * 60 * 60 * 1000;

/// One verified upload token — the relay's view after [`OneTimeUploadToken::verify`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerifiedUploadToken {
    /// The relay's stable id for the stored entry (the daemon lists/fetches
    /// by it).
    pub id: String,
    /// Epoch-milliseconds the token stops accepting uploads.
    pub expires_at_ms: u64,
    /// The daemon's poll key bound into the signature (the relay indexes the
    /// stored entry by it).
    pub read_key: String,
}

/// The signed one-time upload token (M138 T2).
///
/// `mint` lives on the daemon side (it holds the shared secret); `verify`
/// lives on the relay side. Both share this module so the token format and
/// signing key derivation stay in one audited place — the daemon and the
/// relay never disagree about what a valid token is.
pub struct OneTimeUploadToken;

impl OneTimeUploadToken {
    /// Mints a signed token authorizing one POST to `<relay>/u/<token>` for
    /// `ttl_ms` (capped at [`MAX_UPLOAD_TOKEN_TTL_MS`]). `read_key` is the
    /// daemon's poll key, bound into the signature so the token cannot be
    /// replayed against a different drop.
    ///
    /// # Errors
    ///
    /// Fails on a non-positive TTL.
    pub fn mint(secret: &[u8], now_ms: u64, ttl_ms: u64, read_key: &str) -> Result<String> {
        let ttl = ttl_ms.min(MAX_UPLOAD_TOKEN_TTL_MS);
        if ttl == 0 {
            bail!("the relay upload token TTL must be positive");
        }
        let id = fresh_hex(8);
        let expires_at_ms = now_ms + ttl;
        let signature = sign(secret, &id, expires_at_ms, read_key);
        Ok(format!("{id}.{expires_at_ms}.{read_key}.{signature}"))
    }

    /// Verifies a presented token: the signature must match and the token
    /// must still be live. Returns the verified fields (the relay stores the
    /// entry under `id` and indexes it by `read_key`).
    ///
    /// # Errors
    ///
    /// Fails closed on malformed tokens, a signature mismatch and expiry
    /// (INV-15: honest rejection, never a guess).
    pub fn verify(secret: &[u8], token: &str, now_ms: u64) -> Result<VerifiedUploadToken> {
        let (id, expires_at_ms, read_key, signature) = split(token)?;
        let expected = sign(secret, &id, expires_at_ms, &read_key);
        if !constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
            bail!("the relay upload token signature does not match");
        }
        if expires_at_ms <= now_ms {
            bail!("the relay upload token expired");
        }
        Ok(VerifiedUploadToken {
            id,
            expires_at_ms,
            read_key,
        })
    }
}

/// The HMAC-SHA256 signature over the canonical `id|expires|read_key` string.
///
/// HMAC accepts any key length, so `new_from_slice` is always `Ok`; the
/// `Err` arm is a fail-safe that yields an empty signature (verification
/// then mismatches and rejects) rather than a panic — the M0 posture of no
/// panics on credential paths.
fn sign(secret: &[u8], id: &str, expires_at_ms: u64, read_key: &str) -> String {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return String::new();
    };
    mac.update(format!("{id}|{expires_at_ms}|{read_key}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// Splits `<id>.<expires>.<read_key>.<sig>` into its verified parts.
///
/// # Errors
///
/// Fails on a non-four-field token, non-hex `id`/`read_key`, a non-numeric
/// expiry or a non-hex signature.
fn split(token: &str) -> Result<(String, u64, String, String)> {
    let mut parts = token.split('.');
    let id = parts
        .next()
        .filter(|field| !field.is_empty() && field.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow::anyhow!("the relay upload token carries no hex id"))?;
    let expires_field = parts
        .next()
        .filter(|field| !field.is_empty() && field.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| anyhow::anyhow!("the relay upload token carries no numeric expiry"))?;
    let read_key = parts
        .next()
        .filter(|field| {
            // The read key is the daemon's poll key (user/daemon-chosen), not
            // mint material — it only has to be URL-safe and free of `.` so it
            // never blurs the token's field separator.
            !field.is_empty()
                && field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .ok_or_else(|| anyhow::anyhow!("the relay upload token carries no url-safe read key"))?;
    let signature = parts
        .next()
        .filter(|field| field.len() == 64 && field.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow::anyhow!("the relay upload token carries no 64-hex signature"))?;
    if parts.next().is_some() {
        bail!("the relay upload token carries trailing fields");
    }
    let expires_at_ms = expires_field
        .parse::<u64>()
        .context("the relay upload token expiry overflows")?;
    Ok((
        id.to_string(),
        expires_at_ms,
        read_key.to_string(),
        signature.to_string(),
    ))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (left_byte, right_byte) in left.iter().zip(right.iter()) {
        diff |= left_byte ^ right_byte;
    }
    diff == 0
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// `n_bytes` of fresh entropy rendered as hex (the id; the relay's security
/// rests on the signature, not the id — every presentation verifies it).
fn fresh_hex(n_bytes: usize) -> String {
    let mut hasher = sha2::Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |duration| duration.as_nanos());
    hasher.update(nanos.to_be_bytes());
    hasher.update(std::process::id().to_be_bytes());
    hasher.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_be_bytes());
    hex(&hasher.finalize()[..n_bytes])
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"shared-secret";
    const READ_KEY: &str = "a1b2c3d4e5f6";
    const NOW: u64 = 1_700_000_000_000;

    /// M138 T2 — a minted token verifies and binds the read key.
    #[test]
    fn a_minted_token_verifies_and_binds_the_read_key() {
        let token = OneTimeUploadToken::mint(SECRET, NOW, 60_000, READ_KEY).unwrap_or_default();
        let verified = OneTimeUploadToken::verify(SECRET, &token, NOW + 1_000)
            .expect("the freshly minted token verifies");
        assert_eq!(verified.read_key, READ_KEY);
        assert_eq!(verified.expires_at_ms, NOW + 60_000);
    }

    /// M138 T2 — a wrong secret, a tampered field and an expired token all
    /// fail closed.
    #[test]
    fn malformed_or_replayed_tokens_fail_closed() {
        let token = OneTimeUploadToken::mint(SECRET, NOW, 60_000, READ_KEY).unwrap_or_default();
        assert!(OneTimeUploadToken::verify(b"other", &token, NOW).is_err());
        assert!(OneTimeUploadToken::verify(SECRET, &token, NOW + 120_000).is_err());
        assert!(OneTimeUploadToken::verify(SECRET, "not.a.token", NOW).is_err());
        assert!(OneTimeUploadToken::verify(SECRET, "deadbeef.1700.x.deadbeef", NOW).is_err());
        assert!(
            OneTimeUploadToken::mint(SECRET, NOW, 0, READ_KEY).is_err(),
            "a non-positive TTL is rejected"
        );
    }

    /// M138 T2 — the TTL is capped at the session lifetime.
    #[test]
    fn the_token_ttl_is_capped() {
        let token = OneTimeUploadToken::mint(SECRET, NOW, u64::MAX, READ_KEY).unwrap_or_default();
        let verified = OneTimeUploadToken::verify(SECRET, &token, NOW).unwrap_or_default();
        assert_eq!(
            verified.expires_at_ms - NOW,
            MAX_UPLOAD_TOKEN_TTL_MS,
            "the TTL is capped at the session lifetime"
        );
    }
}
