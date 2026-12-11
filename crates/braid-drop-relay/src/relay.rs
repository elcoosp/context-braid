//! The relay store and request handler (M138 T1,
//! `docs/milestones/M138.md`): `POST /u/<token>` stores ciphertext with a
//! TTL; `GET /u/<read_key>` lists the outstanding uploads for one drop;
//! `GET /u/<read_key>/<id>` fetches (and deletes — one-time); `DELETE
//! /u/<read_key>/<id>` removes an upload.
//!
//! Plan contract:
//!
//! > **T1.** Reference implementation (Rust, deployable as a single
//! > binary/Worker): `POST /u/<one-time-token>` stores ciphertext with TTL;
//! > daemon polls with a read key; payload encrypted client-side by the
//! > agent snippet using the user's age public key …, or plaintext with
//! > explicit warning.
//!
//! Design decisions (recorded for review):
//!
//! - The relay stores **opaque bytes**. It never decrypts: when the agent
//!   encrypts client-side (age, M138 A2), the stored blob is ciphertext by
//!   construction; when the user opts into plaintext, the relay serves it
//!   with an explicit warning in the deployment notes. `handle_request`
//!   therefore has no crypto of its own beyond the token signature.
//! - Storage is in-memory and unpersisted. A reference relay keeps no
//!   durable footprint: an upload lives only until it is fetched or expires
//!   (M138 A2: "data auto-deletes within TTL"). A production deployment
//!   swaps this store for a TTL-bound KV; the trait-shaped handler stays.
//! - Every verb is total on untrusted input (INV-11): malformed paths,
//!   oversized bodies and unknown methods fail with a status code, never a
//!   panic.

use crate::token::OneTimeUploadToken;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

/// The default per-upload size cap (M138 T2: "size caps"). 64 MiB bounds a
/// generous agent archive while keeping a single connection's memory cost
/// predictable for the reference relay.
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The default TTL for a stored upload (M138 A2: "data auto-deletes within
/// TTL"). 8 h matches the token/session cap so an unread upload cannot
/// outlive the credential that authorized it.
pub const DEFAULT_TTL_MS: u64 = 8 * 60 * 60 * 1000;

/// The in-memory entry cap (INV-13: bounded resources). Beyond it the relay
/// refuses new uploads (503) until the TTL prune reclaims space.
const MAX_ENTRIES: usize = 4096;

/// One stored upload (the relay's in-memory record; never persisted).
#[derive(Debug, Clone)]
struct StoredUpload {
    read_key: String,
    name: String,
    bytes: Vec<u8>,
    expires_at_ms: u64,
}

/// One JSON listing entry served by `GET /u/<read_key>` (the daemon parses
/// this into a `DropEntry` through the `DropTransport` seam).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayListingEntry {
    /// The relay's stable id for the upload.
    pub id: String,
    /// The display name (the daemon sanitizes it on ingest).
    pub name: String,
    /// The advertised size in bytes.
    pub size: u64,
}

/// The relay's response to one request. [`DropRelay::handle_request`]
/// produces this; the HTTP framing in [`crate::http`] writes it on the wire.
#[derive(Debug, Clone)]
pub struct RelayResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The response headers (the listing `ETag` the conditional poll resumes
    /// from).
    pub headers: Vec<(String, String)>,
    /// The response body.
    pub body: Vec<u8>,
}

impl RelayResponse {
    fn new(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body,
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

/// The self-hosted Drop relay (M138 T1): an in-memory, TTL-bounded store of
/// one-time uploads behind a tiny, audited HTTP surface.
///
/// The clock is injectable (`now_ms`) so tests and benches are
/// deterministic; production wires the wall clock.
pub struct DropRelay {
    secret: Vec<u8>,
    max_bytes: u64,
    entries: Arc<Mutex<HashMap<String, StoredUpload>>>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl DropRelay {
    /// Builds the relay over `secret` (shared with the daemon's minting
    /// side), a per-upload `max_bytes` cap and an injectable clock.
    #[must_use]
    pub fn new(
        secret: Vec<u8>,
        max_bytes: u64,
        now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            secret,
            max_bytes,
            entries: Arc::new(Mutex::new(HashMap::new())),
            now_ms,
        }
    }

    /// The pure request handler (M138 T1) — testable without HTTP. `path` is
    /// the request target (e.g. `/u/<token>` or `/u/<read_key>/<id>`);
    /// `headers` and `body` are the parsed request.
    ///
    /// The verbs:
    ///
    /// | method | path                  | effect                                   |
    /// |--------|-----------------------|------------------------------------------|
    /// | POST   | `/u/<token>`          | verify token, store ciphertext with TTL  |
    /// | GET    | `/u/<read_key>`       | list outstanding uploads (conditional)    |
    /// | GET    | `/u/<read_key>/<id>`  | fetch bytes, delete the entry (one-time)  |
    /// | DELETE | `/u/<read_key>/<id>`  | remove the entry (idempotent)             |
    #[must_use]
    pub fn handle_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> RelayResponse {
        let now_ms = (self.now_ms)();
        self.prune_expired(now_ms);
        let Some(rest) = path.strip_prefix("/u/") else {
            return RelayResponse::new(404, b"not found\n".to_vec());
        };
        if rest.is_empty() {
            return RelayResponse::new(404, b"not found\n".to_vec());
        }
        let segments: Vec<&str> = rest.split('/').collect();
        match (method, segments.as_slice()) {
            ("POST", [token]) => self.handle_upload(token, headers, body, now_ms),
            ("GET", [read_key]) => self.handle_list(read_key, headers),
            ("GET", [read_key, id]) => self.handle_fetch(read_key, id),
            ("DELETE", [read_key, id]) => self.handle_delete(read_key, id),
            _ => RelayResponse::new(405, b"method not allowed\n".to_vec()),
        }
    }

    fn handle_upload(
        &self,
        token: &str,
        headers: &[(String, String)],
        body: &[u8],
        now_ms: u64,
    ) -> RelayResponse {
        let verified = match OneTimeUploadToken::verify(&self.secret, token, now_ms) {
            Ok(verified) => verified,
            Err(error) => {
                return RelayResponse::new(401, format!("unauthorized: {error}\n").into_bytes());
            }
        };
        if body.len() as u64 > self.max_bytes {
            return RelayResponse::new(413, b"payload too large\n".to_vec());
        }
        let name = header_value(headers, "X-Drop-Name")
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "drop.zip".to_string());
        let Ok(mut entries) = self.entries.lock() else {
            return RelayResponse::new(500, b"internal error\n".to_vec());
        };
        if entries.len() >= MAX_ENTRIES {
            return RelayResponse::new(503, b"relay full\n".to_vec());
        }
        if entries.contains_key(&verified.id) {
            // M138 T2 rate limit: one upload per token (one-time).
            return RelayResponse::new(409, b"already uploaded\n".to_vec());
        }
        entries.insert(
            verified.id.clone(),
            StoredUpload {
                read_key: verified.read_key.clone(),
                name: name.clone(),
                bytes: body.to_vec(),
                expires_at_ms: verified.expires_at_ms,
            },
        );
        let json = serde_json::to_vec(&RelayListingEntry {
            id: verified.id,
            name,
            size: body.len() as u64,
        })
        .unwrap_or_default();
        RelayResponse::new(201, json).with_header("Content-Type", "application/json")
    }

    fn handle_list(&self, read_key: &str, headers: &[(String, String)]) -> RelayResponse {
        let Ok(entries) = self.entries.lock() else {
            return RelayResponse::new(500, b"internal error\n".to_vec());
        };
        let mut listing: Vec<RelayListingEntry> = entries
            .iter()
            .filter(|(_, entry)| entry.read_key == read_key)
            .map(|(id, entry)| RelayListingEntry {
                id: id.clone(),
                name: entry.name.clone(),
                size: entry.bytes.len() as u64,
            })
            .collect();
        listing.sort_by(|left, right| left.id.cmp(&right.id));
        let etag = listing_etag(&listing);
        if let Some(inm) = header_value(headers, "If-None-Match")
            && inm == etag
        {
            return RelayResponse::new(304, Vec::new()).with_header("ETag", &etag);
        }
        let body = serde_json::to_vec(&listing).unwrap_or_default();
        RelayResponse::new(200, body)
            .with_header("Content-Type", "application/json")
            .with_header("ETag", &etag)
    }

    fn handle_fetch(&self, read_key: &str, id: &str) -> RelayResponse {
        let Ok(mut entries) = self.entries.lock() else {
            return RelayResponse::new(500, b"internal error\n".to_vec());
        };
        let entry = entries
            .get(id)
            .filter(|entry| entry.read_key == read_key)
            .cloned();
        match entry {
            Some(entry) => {
                // M138 T2: deletion after fetch — one-time download.
                entries.remove(id);
                RelayResponse::new(200, entry.bytes)
                    .with_header("Content-Type", "application/octet-stream")
            }
            None => RelayResponse::new(404, b"not found\n".to_vec()),
        }
    }

    fn handle_delete(&self, read_key: &str, id: &str) -> RelayResponse {
        let Ok(mut entries) = self.entries.lock() else {
            return RelayResponse::new(500, b"internal error\n".to_vec());
        };
        // Idempotent: a fetch already consumed the entry (INV-06: never
        // re-download), so a missing entry is still a success.
        if entries
            .get(id)
            .is_some_and(|entry| entry.read_key == read_key)
        {
            entries.remove(id);
        }
        RelayResponse::new(204, Vec::new())
    }

    /// Drops expired entries (M138 A2: data auto-deletes within TTL).
    fn prune_expired(&self, now_ms: u64) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, entry| entry.expires_at_ms > now_ms);
        }
    }

    /// The number of currently-stored uploads (the health check / tests).
    #[must_use]
    pub fn stored_count(&self) -> usize {
        self.entries.lock().map_or(0, |entries| entries.len())
    }
}

/// The listing `ETag` (M135 T2 conditional): a SHA-256 over the sorted
/// `id|size` pairs so two listings with the same uploads collide and a 304
/// short-circuits the poll.
fn listing_etag(listing: &[RelayListingEntry]) -> String {
    let mut hasher = Sha256::new();
    for entry in listing {
        hasher.update(entry.id.as_bytes());
        hasher.update(b"|");
        hasher.update(entry.size.to_be_bytes());
        hasher.update(b";");
    }
    format!("\"{}\"", hex(&hasher.finalize()))
}

fn header_value(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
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
    use crate::token::OneTimeUploadToken;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SECRET: &[u8] = b"shared-secret";
    const READ_KEY: &str = "a1b2c3d4e5f6";

    /// A shared, mutable clock: tests advance it with `store` so the *same*
    /// relay (and its backing store) sees the new time (the TTL prune is
    /// time-driven).
    fn shared_clock(initial: u64) -> (Arc<AtomicU64>, Arc<dyn Fn() -> u64 + Send + Sync>) {
        let time = Arc::new(AtomicU64::new(initial));
        let clock: Arc<dyn Fn() -> u64 + Send + Sync> = {
            let time = Arc::clone(&time);
            Arc::new(move || time.load(Ordering::SeqCst))
        };
        (time, clock)
    }

    fn relay(now_ms: u64) -> (DropRelay, Arc<AtomicU64>) {
        let (time, clock) = shared_clock(now_ms);
        (DropRelay::new(SECRET.to_vec(), 1024, clock), time)
    }

    fn minted_token(now_ms: u64) -> String {
        OneTimeUploadToken::mint(SECRET, now_ms, 60_000, READ_KEY).unwrap_or_default()
    }

    const NOW: u64 = 1_700_000_000_000;

    /// M138 A1/T1 — POST then GET-list then GET-fetch round-trips the bytes,
    /// and the fetch deletes the entry (one-time).
    #[test]
    fn upload_list_fetch_round_trips_and_deletes_after_fetch() {
        let (relay, _time) = relay(NOW);
        let token = minted_token(NOW);
        let payload = b"PK\x03\x04 encrypted-or-plain bytes";

        let posted = relay.handle_request(
            "POST",
            &format!("/u/{token}"),
            &[("X-Drop-Name".into(), "widgets.zip".into())],
            payload,
        );
        assert_eq!(posted.status, 201);

        let listed = relay.handle_request("GET", &format!("/u/{READ_KEY}"), &[], &[]);
        assert_eq!(listed.status, 200);
        let entries: Vec<RelayListingEntry> =
            serde_json::from_slice(&listed.body).unwrap_or_default();
        let entry = entries
            .first()
            .expect("the listing carries the uploaded artifact");
        assert_eq!(entry.name, "widgets.zip");
        assert_eq!(entry.size, payload.len() as u64);

        let fetched = relay.handle_request("GET", &format!("/u/{READ_KEY}/{}", entry.id), &[], &[]);
        assert_eq!(fetched.status, 200);
        assert_eq!(fetched.body, payload);

        // One-time: the second fetch is gone.
        let again = relay.handle_request("GET", &format!("/u/{READ_KEY}/{}", entry.id), &[], &[]);
        assert_eq!(again.status, 404);
    }

    /// M138 A2 — data auto-deletes within TTL: advancing the shared clock
    /// past the token's TTL prunes the entry before the next verb serves it.
    #[test]
    fn expired_uploads_auto_delete_within_ttl() {
        let (relay, time) = relay(NOW);
        let token = minted_token(NOW);
        let _ = relay.handle_request("POST", &format!("/u/{token}"), &[], b"payload");
        assert_eq!(relay.stored_count(), 1);

        time.store(NOW + 120_000, Ordering::SeqCst);
        let listed = relay.handle_request("GET", &format!("/u/{READ_KEY}"), &[], &[]);
        let entries: Vec<RelayListingEntry> =
            serde_json::from_slice(&listed.body).unwrap_or_default();
        assert_eq!(entries.len(), 0, "the expired upload was pruned");
    }

    /// M138 T2 — size caps reject an oversized upload.
    #[test]
    fn size_caps_reject_an_oversized_upload() {
        let (relay, _time) = relay(NOW);
        let token = minted_token(NOW);
        let oversized = vec![0u8; 1025];
        let posted = relay.handle_request("POST", &format!("/u/{token}"), &[], &oversized);
        assert_eq!(posted.status, 413);
    }

    /// M138 T2 — rate limit: a second POST with the same token is refused.
    #[test]
    fn a_second_upload_with_the_same_token_is_refused() {
        let (relay, _time) = relay(NOW);
        let token = minted_token(NOW);
        let first = relay.handle_request("POST", &format!("/u/{token}"), &[], b"a");
        let second = relay.handle_request("POST", &format!("/u/{token}"), &[], b"b");
        assert_eq!(first.status, 201);
        assert_eq!(second.status, 409);
    }

    /// M138 A2 — the relay stores opaque bytes: a plaintext payload is stored
    /// verbatim (when the agent encrypts, the ciphertext is stored verbatim
    /// by the same path).
    #[test]
    fn the_relay_stores_opaque_bytes() {
        let (relay, _time) = relay(NOW);
        let token = minted_token(NOW);
        let ciphertext = b"\x00\x01\x02 age-ciphertext-bytes";
        let _ = relay.handle_request("POST", &format!("/u/{token}"), &[], ciphertext);
        let listed = relay.handle_request("GET", &format!("/u/{READ_KEY}"), &[], &[]);
        let entries: Vec<RelayListingEntry> =
            serde_json::from_slice(&listed.body).unwrap_or_default();
        let id = entries.first().expect("the entry exists").id.clone();
        let fetched = relay.handle_request("GET", &format!("/u/{READ_KEY}/{id}"), &[], &[]);
        assert_eq!(fetched.body, ciphertext, "the bytes are stored verbatim");
    }

    /// M138 T1 — the conditional list returns 304 against the previous `ETag`.
    #[test]
    fn the_conditional_list_returns_304_against_the_previous_etag() {
        let (relay, _time) = relay(NOW);
        let token = minted_token(NOW);
        let _ = relay.handle_request("POST", &format!("/u/{token}"), &[], b"payload");
        let listed = relay.handle_request("GET", &format!("/u/{READ_KEY}"), &[], &[]);
        let etag = header_value(&listed.headers, "ETag").expect("the list carries an ETag");
        let conditional = relay.handle_request(
            "GET",
            &format!("/u/{READ_KEY}"),
            &[("If-None-Match".into(), etag)],
            &[],
        );
        assert_eq!(conditional.status, 304);
        assert_eq!(
            conditional.body.len(),
            0,
            "the 304 conditional body is empty"
        );
    }

    /// M138 T1 — unknown methods and malformed paths fail closed.
    #[test]
    fn unknown_methods_and_malformed_paths_fail_closed() {
        let (relay, _time) = relay(NOW);
        assert_eq!(
            relay.handle_request("PUT", "/u/anything", &[], &[]).status,
            405
        );
        assert_eq!(relay.handle_request("GET", "/", &[], &[]).status, 404);
    }
}
