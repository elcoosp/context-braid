//! The self-hosted Drop Relay (M138, `docs/milestones/M138.md`): a tiny,
//! auditable one-time upload endpoint people can run on their own server
//! so sandboxed agents that can reach arbitrary HTTPS endpoints but not
//! GitHub uploads still have a Drop route — without the daemon exposing
//! any GitHub credential.
//!
//! Plan contract:
//!
//! > **T1.** Reference implementation (Rust, deployable as a single
//! > binary/Worker): `POST /u/<one-time-token>` stores ciphertext with
//! > TTL; daemon polls with a read key; payload encrypted client-side by
//! > the agent snippet using the user's age public key (snippet uses
//! > openssl/python stdlib), or plaintext with explicit warning.
//! > **T2.** One-time URL minting from the daemon (signed), size caps,
//! > rate limits, deletion after fetch.
//!
//! The seams:
//!
//! - [`mint_upload_token`] / [`verify_upload_token`] — the HMAC-SHA256
//!   grant format (the M136/M137 signing posture carried over: the relay
//!   secret signs `claims.tag`, both sides share only the secret). The
//!   daemon mints; the relay verifies; neither stores the other's key.
//! - [`RelayState::handle`] — the request router, a pure
//!   state-machine-over-files: the TCP layer ([`server::serve`]) only
//!   parses strict HTTP/1.1 and forwards, tests drive [`RelayRequest`]s
//!   directly with an injected clock (M24 discipline — deterministic, no
//!   sleeps, no network).
//! - Storage is two files per payload (`payloads/{id}.payload` +
//!   `meta/{id}.json`), written `.part`-then-renamed and 0600 — the M133
//!   atomic-write posture. The relay never transforms bytes: encrypted
//!   uploads stay ciphertext on disk (A2), plaintext uploads are stored
//!   as-is and the daemon-side minter is the one that warns (INV-11:
//!   the relay is agnostic transport, not a parser of agent output).
//!
//! Bounded resources (INV-13): the consumed-nonce registry, the rate
//! buckets and the manifest are all capped; the TTL sweep reclaims
//! expired payloads and registry entries.
//!
//! Zero telemetry (INV-08): the relay logs request metadata only when
//! `tracing` is enabled by its operator; it phones nowhere.

pub mod server;

use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// The grant TTL cap (T2: one-time URLs are short-lived; the daemon
/// minter refuses longer grants).
pub const MAX_GRANT_TTL_MS: u64 = 60 * 60 * 1000;

/// The grant name cap (the display name rides the manifest; INV-11:
/// names are data and stay bounded).
pub const MAX_NAME_BYTES: usize = 120;

/// The consumed-nonce registry cap (INV-13: bounded resources) — beyond
/// it the oldest-expired entries are pruned first.
const NONCE_REGISTRY_CAPACITY: usize = 4_096;

/// The per-client rate-bucket map cap (INV-13) — beyond it the oldest
/// buckets are pruned first.
const BUCKET_MAP_CAPACITY: usize = 8_192;

/// The one upload grant the relay accepts: bounded name, bounded size,
/// bounded TTL, and the encrypted flag the manifest surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadGrantParams {
    /// The display name the manifest lists (the ingestor sanitizes it).
    pub name: String,
    /// The per-grant payload cap in bytes.
    pub max_bytes: u64,
    /// The grant's lifetime in milliseconds (≤ [`MAX_GRANT_TTL_MS`]).
    pub ttl_ms: u64,
    /// Whether the payload is encrypted client-side (manifest metadata).
    pub encrypted: bool,
    /// The grant's unique id (also the stored payload's id) — the mint
    /// caller derives it (time + counter hash), the relay uses it for
    /// one-time enforcement.
    pub nonce: String,
    /// The mint time (injected for deterministic tests).
    pub now_ms: u64,
}

/// The verified grant the relay recovers from an upload token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedGrant {
    /// The display name.
    pub name: String,
    /// The per-grant payload cap.
    pub max_bytes: u64,
    /// Whether the payload is encrypted client-side.
    pub encrypted: bool,
    /// The absolute expiry (`mint time + ttl`).
    pub expires_at_ms: u64,
    /// The grant nonce (the payload id and one-time key).
    pub nonce: String,
}

/// The claims payload the token signs (compact JSON — auditable by eye).
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct GrantClaims {
    name: String,
    max_bytes: u64,
    encrypted: bool,
    expires_at_ms: u64,
    nonce: String,
}

/// Mints the one-time upload token (T2: "One-time URL minting from the
/// daemon (signed)"): canonical claims JSON + `.` + HMAC-SHA256 tag,
/// both URL-safe base64. The daemon embeds the token in
/// `POST {base}/u/{token}` — the URL carries the grant, never a
/// long-lived credential.
///
/// # Errors
///
/// Fails when the name is empty or too long, the TTL exceeds
/// [`MAX_GRANT_TTL_MS`], the size cap is zero, or the nonce is empty.
pub fn mint_upload_token(secret: &[u8], params: &UploadGrantParams) -> Result<String> {
    let name = params.name.trim();
    if name.is_empty() {
        bail!("the upload grant needs a display name");
    }
    if name.len() > MAX_NAME_BYTES {
        bail!("the upload grant name exceeds the {MAX_NAME_BYTES}-byte cap (INV-13)");
    }
    if params.max_bytes == 0 {
        bail!("the upload grant size cap must be positive");
    }
    if params.ttl_ms == 0 || params.ttl_ms > MAX_GRANT_TTL_MS {
        bail!("the upload grant TTL must be within the {MAX_GRANT_TTL_MS} ms cap (T2)");
    }
    if params.nonce.trim().is_empty() {
        bail!("the upload grant needs a nonce (the one-time key)");
    }
    let claims = GrantClaims {
        name: name.to_owned(),
        max_bytes: params.max_bytes,
        encrypted: params.encrypted,
        expires_at_ms: params
            .now_ms
            .checked_add(params.ttl_ms)
            .ok_or_else(|| anyhow::anyhow!("the grant expiry overflows"))?,
        nonce: params.nonce.trim().to_owned(),
    };
    let claims_json = serde_json::to_vec(&claims).context("the grant claims serialize")?;
    let tag = sign(secret, &claims_json)?;
    Ok(format!(
        "{}.{}",
        base64url_encode(&claims_json),
        base64url_encode(&tag)
    ))
}

/// Verifies an upload token: HMAC must match (constant-time), the grant
/// must be live at `now_ms`.
///
/// # Errors
///
/// Fails when the token shape is wrong, the signature does not match,
/// or the grant has expired.
pub fn verify_upload_token(secret: &[u8], token: &str, now_ms: u64) -> Result<VerifiedGrant> {
    let (claims_part, tag_part) = token
        .split_once('.')
        .ok_or_else(|| anyhow::anyhow!("the upload token is malformed"))?;
    let claims_json = base64url_decode(claims_part)
        .ok_or_else(|| anyhow::anyhow!("the upload token claims are malformed"))?;
    let tag = base64url_decode(tag_part)
        .ok_or_else(|| anyhow::anyhow!("the upload token tag is malformed"))?;
    let expected = sign(secret, &claims_json)?;
    if !constant_time_eq(&expected, &tag) {
        bail!("the upload token signature does not match (T2)");
    }
    let claims: GrantClaims =
        serde_json::from_slice(&claims_json).context("the grant claims deserialize")?;
    if claims.expires_at_ms <= now_ms {
        bail!("the upload grant expired at {}", claims.expires_at_ms);
    }
    Ok(VerifiedGrant {
        name: claims.name,
        max_bytes: claims.max_bytes,
        encrypted: claims.encrypted,
        expires_at_ms: claims.expires_at_ms,
        nonce: claims.nonce,
    })
}

/// The HMAC-SHA256 tag over the claims (the signing helper both mint and
/// verify share).
fn sign(secret: &[u8], claims_json: &[u8]) -> Result<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret)
        .map_err(|_| anyhow::anyhow!("the relay secret must be non-empty"))?;
    mac.update(claims_json);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Length-independent byte comparison (the signature check).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

/// URL-safe base64 without padding (tokens ride URLs).
fn base64url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3F] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3F] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(triple >> 6) as usize & 0x3F] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[triple as usize & 0x3F] as char);
        }
    }
    out
}

/// The inverse of [`base64url_encode`] (`None` on any malformed input).
fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    const INVALID: u8 = 255;
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut table = [INVALID; 256];
    for (index, byte) in ALPHABET.iter().enumerate() {
        table[*byte as usize] = u8::try_from(index).unwrap_or(INVALID);
    }
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut values = [0u8; 4];
        for (slot, byte) in values.iter_mut().zip(chunk.iter()) {
            let decoded = table[*byte as usize];
            if decoded == INVALID {
                return None;
            }
            *slot = decoded;
        }
        match chunk.len() {
            4 => out.extend_from_slice(&[
                (values[0] << 2) | (values[1] >> 4),
                (values[1] << 4) | (values[2] >> 2),
                (values[2] << 6) | values[3],
            ]),
            3 => out.extend_from_slice(&[
                (values[0] << 2) | (values[1] >> 4),
                (values[1] << 4) | (values[2] >> 2),
            ]),
            2 => out.push((values[0] << 2) | (values[1] >> 4)),
            _ => return None,
        }
    }
    Some(out)
}

/// The per-client token-bucket knobs (T2: rate limits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    /// The burst capacity (requests).
    pub capacity: u32,
    /// The steady-state refill (requests per second; `0` = no refill —
    /// the tests' deterministic setting).
    pub refill_per_sec: u64,
}

/// The relay's static configuration. `secret` is the HMAC key shared
/// with the daemon minter; `read_key` authenticates the daemon's read
/// surface. Both are operator-owned (the user hosts both sides).
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// The storage root (created on demand).
    pub data_dir: PathBuf,
    /// The HMAC-SHA256 signing secret (zeroized on drop).
    pub secret: Vec<u8>,
    /// The read-surface bearer key.
    pub read_key: String,
    /// The server-wide payload cap in bytes.
    pub max_bytes: u64,
    /// The server-wide TTL cap in seconds (grants beyond it are minted
    /// shorter by the daemon; the sweep reclaims at grant expiry).
    pub ttl_secs: u64,
    /// The upload rate limit (per client).
    pub upload_bucket: RateLimit,
    /// The read rate limit (per client).
    pub read_bucket: RateLimit,
}

impl Zeroize for RelayConfig {
    fn zeroize(&mut self) {
        self.secret.zeroize();
        self.read_key.zeroize();
    }
}

impl ZeroizeOnDrop for RelayConfig {}

/// One stored payload's metadata (the manifest entry + sweep input).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StoredMeta {
    name: String,
    size: u64,
    encrypted: bool,
    expires_at_ms: u64,
}

/// One manifest entry (the daemon transport parses this list).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ManifestEntry {
    id: String,
    name: String,
    size: u64,
    encrypted: bool,
    expires_at_ms: u64,
}

/// The transport-agnostic request the router answers (the TCP layer and
/// the tests both build these — the M24 fake idiom).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayRequest {
    /// The HTTP method (uppercase).
    pub method: String,
    /// The request path (no query string — the relay's routes carry ids
    /// and tokens in the path only).
    pub path: String,
    /// The `Authorization` header (the read surface's bearer).
    pub authorization: Option<String>,
    /// The `If-None-Match` header (the conditional manifest).
    pub if_none_match: Option<String>,
    /// The request body (uploads carry the payload bytes).
    pub body: Vec<u8>,
    /// The client identity the rate buckets key on (the peer address).
    pub client: String,
}

/// The router's plain-data answer (status + headers + body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayReply {
    /// The HTTP status code.
    pub status: u16,
    /// The response headers (`ETag`, `Content-Type`, name hint).
    pub headers: Vec<(String, String)>,
    /// The response body.
    pub body: Vec<u8>,
}

impl RelayReply {
    /// A bodyless status reply.
    #[must_use]
    pub fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// A JSON reply with optional extra headers.
    fn json(status: u16, value: &impl Serialize, extra: Vec<(String, String)>) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_default();
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        headers.extend(extra);
        Self {
            status,
            headers,
            body,
        }
    }
}

/// The mutable relay state: consumed nonces, rate buckets and the clock.
struct RelayInner {
    consumed: HashMap<String, u64>,
    buckets: HashMap<String, (f64, u64)>,
    clock: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
}

/// The relay's request state (router + store root + config). Cheap to
/// clone behind an [`Arc`]; every handle call is a short critical
/// section, no locks cross awaits (INV-01).
pub struct RelayState {
    config: RelayConfig,
    inner: Mutex<RelayInner>,
}

impl RelayState {
    /// Builds the state over `config`; `clock` overrides wall time in
    /// tests (the production binary passes `None`).
    #[must_use]
    pub fn new(
        config: RelayConfig,
        clock: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            inner: Mutex::new(RelayInner {
                consumed: HashMap::new(),
                buckets: HashMap::new(),
                clock,
            }),
        })
    }

    /// The wall clock (or the injected one).
    fn now_ms(&self) -> u64 {
        if let Some(clock) = &self.inner.lock().ok().and_then(|guard| guard.clock.clone()) {
            return clock();
        }
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0))
    }

    /// The server-wide payload cap (the TCP layer reads it before
    /// reading the body).
    #[must_use]
    pub fn max_bytes(&self) -> u64 {
        self.config.max_bytes
    }

    /// Answers one request (the router). Body caps were enforced by the
    /// TCP layer before the bytes got here; the router re-checks the
    /// grant cap as defense in depth.
    pub fn handle(&self, request: &RelayRequest) -> RelayReply {
        // Rate limit first: even malformed traffic consumes the bucket.
        // The two buckets key separately (upload vs read) so one kind
        // cannot drain the other's budget.
        let (bucket_key, bucket) = match request.method.as_str() {
            "POST" => (
                format!("upload/{}", request.client),
                self.config.upload_bucket,
            ),
            "GET" | "DELETE" | "HEAD" => {
                (format!("read/{}", request.client), self.config.read_bucket)
            }
            _ => return RelayReply::status(405),
        };
        if !self.consume_bucket(&bucket_key, bucket) {
            return RelayReply::status(429);
        }
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/healthz") => RelayReply::status(204),
            ("POST", path) if path.starts_with("/u/") => self.upload(&path["/u/".len()..], request),
            ("GET", "/api/v1/manifest") => self.manifest(
                request.authorization.as_deref(),
                request.if_none_match.as_deref(),
            ),
            ("GET", path) if path.starts_with("/api/v1/payload/") => self.fetch(
                request.authorization.as_deref(),
                &path["/api/v1/payload/".len()..],
            ),
            ("DELETE", path) if path.starts_with("/api/v1/payload/") => self.remove(
                request.authorization.as_deref(),
                &path["/api/v1/payload/".len()..],
            ),
            ("GET" | "POST" | "DELETE", _) => RelayReply::status(404),
            _ => RelayReply::status(405),
        }
    }

    /// The one-time upload endpoint (T1: `POST /u/<one-time-token>`).
    fn upload(&self, token: &str, request: &RelayRequest) -> RelayReply {
        let now = self.now_ms();
        let grant = match verify_upload_token(&self.config.secret, token, now) {
            Ok(grant) => grant,
            Err(error) if error.to_string().contains("expired") => {
                return RelayReply::status(410);
            }
            Err(_) => return RelayReply::status(403),
        };
        {
            let Ok(mut inner) = self.inner.lock() else {
                return RelayReply::status(500);
            };
            if inner.consumed.contains_key(&grant.nonce) {
                return RelayReply::status(409);
            }
            if request.body.len() as u64 > grant.max_bytes
                || request.body.len() as u64 > self.config.max_bytes
            {
                return RelayReply::status(413);
            }
            // Mark consumed exactly once (INV-14): the registry holds the
            // nonce until the grant expires, then the sweep prunes it.
            inner
                .consumed
                .insert(grant.nonce.clone(), grant.expires_at_ms);
            if inner.consumed.len() > NONCE_REGISTRY_CAPACITY {
                let cutoff = now.saturating_sub(1);
                let expired: Vec<String> = inner
                    .consumed
                    .iter()
                    .filter(|(_, expires)| **expires <= cutoff)
                    .map(|(nonce, _)| nonce.clone())
                    .collect();
                for nonce in expired {
                    inner.consumed.remove(&nonce);
                }
            }
        }
        let meta = StoredMeta {
            name: grant.name.clone(),
            size: request.body.len() as u64,
            encrypted: grant.encrypted,
            expires_at_ms: grant.expires_at_ms,
        };
        if self.store(&grant.nonce, &meta, &request.body).is_ok() {
            RelayReply::json(
                201,
                &serde_json::json!({
                    "id": grant.nonce,
                    "expires_at_ms": grant.expires_at_ms,
                    "size": meta.size,
                }),
                Vec::new(),
            )
        } else {
            // Roll the one-time consumption back so the agent may
            // retry a failed store (the grant is still live).
            if let Ok(mut inner) = self.inner.lock() {
                inner.consumed.remove(&grant.nonce);
            }
            RelayReply::status(500)
        }
    }

    /// The read-key guard (401 missing, 403 wrong — constant-time).
    fn authorize(&self, authorization: Option<&str>) -> Option<u16> {
        let Some(presented) = authorization else {
            return Some(401);
        };
        let prefix = "Bearer ";
        let Some(key) = presented.strip_prefix(prefix) else {
            return Some(403);
        };
        if !constant_time_eq(key.trim().as_bytes(), self.config.read_key.as_bytes()) {
            return Some(403);
        }
        None
    }

    /// The manifest listing (conditional via `If-None-Match` / `ETag` — the
    /// M135 T2 poll-budget seam). Expired payloads are excluded.
    fn manifest(&self, authorization: Option<&str>, if_none_match: Option<&str>) -> RelayReply {
        if let Some(status) = self.authorize(authorization) {
            return RelayReply::status(status);
        }
        let now = self.now_ms();
        let Ok(entries) = self.list_entries(now) else {
            return RelayReply::status(500);
        };
        let mut etag_material = Vec::new();
        for entry in &entries {
            etag_material.extend_from_slice(entry.id.as_bytes());
            etag_material.push(b'|');
            etag_material.extend_from_slice(entry.expires_at_ms.to_string().as_bytes());
            etag_material.push(b'|');
        }
        let digest = Sha256::digest(&etag_material);
        let etag = format!("W/\"{}\"", hex(&digest.as_slice()[..8]));
        let headers = vec![("ETag".to_owned(), etag.clone())];
        if let Some(presented) = if_none_match
            && presented.trim() == etag
        {
            return RelayReply {
                status: 304,
                headers,
                body: Vec::new(),
            };
        }
        RelayReply::json(200, &serde_json::json!({ "entries": entries }), headers)
    }

    /// The payload bytes (read key required; expired is 410, gone is
    /// 404 — INV-06: no re-download after consumption).
    fn fetch(&self, authorization: Option<&str>, id: &str) -> RelayReply {
        if let Some(status) = self.authorize(authorization) {
            return RelayReply::status(status);
        }
        if !is_safe_id(id) {
            return RelayReply::status(404);
        }
        let now = self.now_ms();
        let (meta, bytes) = match self.load(id) {
            Ok(Some(pair)) => pair,
            Ok(None) => return RelayReply::status(404),
            Err(_) => return RelayReply::status(500),
        };
        if meta.expires_at_ms <= now {
            return RelayReply::status(410);
        }
        RelayReply {
            status: 200,
            headers: vec![
                (
                    "Content-Type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
                ("X-Braid-Name".to_owned(), meta.name),
            ],
            body: bytes,
        }
    }

    /// Deletion after fetch (T2/INV-06).
    fn remove(&self, authorization: Option<&str>, id: &str) -> RelayReply {
        if let Some(status) = self.authorize(authorization) {
            return RelayReply::status(status);
        }
        if !is_safe_id(id) {
            return RelayReply::status(404);
        }
        match self.delete_stored(id) {
            Ok(()) => RelayReply::status(204),
            Err(_) => RelayReply::status(500),
        }
    }

    /// The TTL sweep (A2: "data auto-deletes within TTL"): removes
    /// expired payloads and prunes the nonce registry. Returns the
    /// number of payloads reclaimed.
    pub fn sweep_expired(&self) -> usize {
        let now = self.now_ms();
        let mut reclaimed = 0usize;
        if let Ok(dir) = std::fs::read_dir(self.config.data_dir.join("meta")) {
            for entry in dir.flatten() {
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let id = match id.strip_suffix(".json") {
                    Some(stripped) => stripped.to_owned(),
                    None => continue,
                };
                if !is_safe_id(&id) {
                    continue;
                }
                let expired = match self.load(&id) {
                    Ok(Some((meta, _))) => meta.expires_at_ms <= now,
                    _ => false,
                };
                if expired && self.delete_stored(&id).is_ok() {
                    reclaimed += 1;
                }
            }
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.consumed.retain(|_, expires| *expires > now);
        }
        reclaimed
    }

    /// One token-bucket charge (`false` = empty → 429). Buckets refill
    /// linearly with the clock and prune beyond the map cap (INV-13).
    fn consume_bucket(&self, client: &str, limit: RateLimit) -> bool {
        let now = self.now_ms();
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        if inner.buckets.len() > BUCKET_MAP_CAPACITY {
            let mut oldest: Vec<(String, u64)> = inner
                .buckets
                .iter()
                .map(|(key, (_, stamp))| (key.clone(), *stamp))
                .collect();
            oldest.sort_by_key(|(_, stamp)| *stamp);
            for (key, _) in oldest.into_iter().take(BUCKET_MAP_CAPACITY / 4) {
                inner.buckets.remove(&key);
            }
        }
        let entry = inner
            .buckets
            .entry(client.to_owned())
            .or_insert_with(|| (f64::from(limit.capacity), now));
        let (tokens, last) = *entry;
        let elapsed_ms = now.saturating_sub(last);
        let refill = f64::from(u32::try_from(elapsed_ms / 1_000).unwrap_or(u32::MAX))
            * f64::from(u32::try_from(limit.refill_per_sec).unwrap_or(u32::MAX));
        let tokens = (tokens + refill).min(f64::from(limit.capacity));
        if tokens < 1.0 {
            *entry = (tokens, last);
            return false;
        }
        *entry = (tokens - 1.0, now);
        true
    }

    /// Lists the live manifest entries (expired excluded, sorted by id
    /// so the `ETag` is stable). A store that nothing has landed in yet is
    /// an empty listing, not an error.
    fn list_entries(&self, now: u64) -> Result<Vec<ManifestEntry>> {
        let mut entries = Vec::new();
        let meta_dir = self.config.data_dir.join("meta");
        if !meta_dir.is_dir() {
            return Ok(entries);
        }
        let dir = std::fs::read_dir(&meta_dir)
            .with_context(|| format!("reading {}", meta_dir.display()))?;
        for entry in dir.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            if !is_safe_id(id) {
                continue;
            }
            let meta_path = self.config.data_dir.join("meta").join(name);
            let raw = std::fs::read(&meta_path)
                .with_context(|| format!("reading {}", meta_path.display()))?;
            let meta: StoredMeta =
                serde_json::from_slice(&raw).context("the payload metadata parse")?;
            if meta.expires_at_ms <= now {
                continue;
            }
            entries.push(ManifestEntry {
                id: id.to_owned(),
                name: meta.name,
                size: meta.size,
                encrypted: meta.encrypted,
                expires_at_ms: meta.expires_at_ms,
            });
        }
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(entries)
    }

    /// Writes payload + meta atomically (`.part` then rename, 0600 —
    /// the M133 posture carried to the relay's store).
    fn store(&self, id: &str, meta: &StoredMeta, bytes: &[u8]) -> Result<()> {
        if !is_safe_id(id) {
            bail!("the payload id is not store-safe");
        }
        let payloads = self.config.data_dir.join("payloads");
        let meta_dir = self.config.data_dir.join("meta");
        std::fs::create_dir_all(&payloads)
            .with_context(|| format!("creating {}", payloads.display()))?;
        std::fs::create_dir_all(&meta_dir)
            .with_context(|| format!("creating {}", meta_dir.display()))?;
        let payload_path = payloads.join(format!("{id}.payload"));
        let meta_path = meta_dir.join(format!("{id}.json"));
        write_atomic_0600(&payload_path, bytes)?;
        let meta_json = serde_json::to_vec(meta).context("the payload metadata serialize")?;
        write_atomic_0600(&meta_path, &meta_json)?;
        Ok(())
    }

    /// Reads one payload + its metadata (`None` when absent).
    fn load(&self, id: &str) -> Result<Option<(StoredMeta, Vec<u8>)>> {
        let meta_path = self.config.data_dir.join("meta").join(format!("{id}.json"));
        let payload_path = self
            .config
            .data_dir
            .join("payloads")
            .join(format!("{id}.payload"));
        let Ok(raw) = std::fs::read(&meta_path) else {
            return Ok(None);
        };
        let meta: StoredMeta =
            serde_json::from_slice(&raw).context("the payload metadata parse")?;
        match std::fs::read(&payload_path) {
            Ok(bytes) => Ok(Some((meta, bytes))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                Err(anyhow::Error::from(error)
                    .context(format!("reading {}", payload_path.display())))
            }
        }
    }

    /// Removes one payload's files (best-effort both halves).
    fn delete_stored(&self, id: &str) -> Result<()> {
        let meta_path = self.config.data_dir.join("meta").join(format!("{id}.json"));
        let payload_path = self
            .config
            .data_dir
            .join("payloads")
            .join(format!("{id}.payload"));
        let meta_removed = match std::fs::remove_file(&meta_path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(
                    anyhow::Error::from(error).context(format!("removing {}", meta_path.display()))
                );
            }
        };
        match std::fs::remove_file(&payload_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if meta_removed {
                    Ok(())
                } else {
                    bail!("the payload {id} was already absent")
                }
            }
            Err(error) => {
                Err(anyhow::Error::from(error)
                    .context(format!("removing {}", payload_path.display())))
            }
        }
    }
}

/// Store-safe ids: the relay only ever stores minted nonces, but the
/// read/delete routes must not trust the path (INV-11: path components
/// are data). Alphanumerics, `-` and `_`, ≤ 64 bytes.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Atomic 0600 write (`{path}.part` → rename; the M133 posture).
fn write_atomic_0600(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let part = path.with_extension("part");
    {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&part)
                .with_context(|| format!("opening {}", part.display()))?
        };
        #[cfg(not(unix))]
        let mut file = {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part)
                .with_context(|| format!("opening {}", part.display()))?
        };
        file.write_all(bytes)
            .with_context(|| format!("writing {}", part.display()))?;
        file.sync_all()
            .with_context(|| format!("syncing {}", part.display()))?;
    }
    std::fs::rename(&part, path)
        .with_context(|| format!("renaming {} into place", part.display()))?;
    Ok(())
}

/// The lowercase hex helper (`ETag` material).
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The base64url helper round-trips the whole byte alphabet.
    #[test]
    fn base64url_round_trips_all_bytes() {
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(
            base64url_decode(&base64url_encode(&all)).as_deref(),
            Some(all.as_slice())
        );
        assert_eq!(base64url_decode("a"), None, "1-byte input is malformed");
    }

    /// Safe ids keep traversal out of the store paths (INV-11).
    #[test]
    fn unsafe_ids_are_rejected() {
        for hostile in ["../etc/passwd", "a/b", "", "a b", "a..b"] {
            assert!(!is_safe_id(hostile), "{hostile} is not store-safe");
        }
        assert!(is_safe_id("nonce-1"));
        assert!(is_safe_id("Ab_09"));
    }
}
