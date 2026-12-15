//! The self-hosted relay transport (M138, `docs/milestones/M138.md`): polls
//! a user-owned Drop relay over the [`DropHttp`](super::DropHttp) seam —
//! `GET /u/<read_key>` (list), `GET /u/<read_key>/<id>` (fetch) and
//! `DELETE /u/<read_key>/<id>` (consume). The relay binary itself lives in
//! the `braid-drop-relay` crate; this transport is the daemon's view of it.
//!
//! Plan contract:
//!
//! > **T1.** Reference implementation (Rust, deployable as a single
//! > binary/Worker): `POST /u/<one-time-token>` stores ciphertext with TTL;
//! > daemon polls with a read key …
//! > **T2.** One-time URL minting from the daemon (signed), size caps,
//! > rate limits, deletion after fetch.
//!
//! The transport answers the same three verbs every Drop transport answers,
//! so it slots into the M135 conformance suite unchanged; the signed one-time
//! upload URL the daemon mints ([`mint_relay_upload_url`]) is the T2 seam the
//! relay verifies (the `braid-drop-relay` crate owns the HMAC format).

use super::{
    DropEntry, DropFetchPlan, DropHttp, DropListing, DropTransport, TransportPollState,
    response_header,
};
use anyhow::{Context, Result, anyhow};
use braid_drop_relay::{OneTimeUploadToken, RelayListingEntry};
use std::sync::Arc;

/// The self-hosted relay transport (M138 T1): one object per configured
/// relay endpoint + read key. The relay stores opaque bytes the daemon
/// fetches through the download manager's unified pipeline (M135 T3).
pub struct RelayTransport {
    http: Arc<dyn DropHttp>,
    endpoint: String,
    read_key: String,
}

impl RelayTransport {
    /// Builds the transport over the shared HTTP seam (production wires
    /// [`ReqwestDropHttp`](super::ReqwestDropHttp); tests drive fakes).
    pub(crate) fn new(http: Arc<dyn DropHttp>, endpoint: String, read_key: String) -> Self {
        Self {
            http,
            endpoint,
            read_key,
        }
    }

    /// The manifest route (the relay's `GET /api/v1/manifest`); the read
    /// key travels as the bearer credential.
    fn list_url(&self) -> String {
        format!("{}/api/v1/manifest", self.endpoint.trim_end_matches('/'))
    }

    /// The payload route (the relay's `GET|DELETE /api/v1/payload/<id>`).
    fn entry_url(&self, id: &str) -> String {
        format!(
            "{}/api/v1/payload/{}",
            self.endpoint.trim_end_matches('/'),
            id
        )
    }

    /// The bearer credential the relay's read surface requires (M138 T1:
    /// "daemon polls with a read key").
    fn read_auth(&self) -> (String, String) {
        (
            "Authorization".to_string(),
            format!("Bearer {}", self.read_key),
        )
    }
}

#[async_trait::async_trait]
impl DropTransport for RelayTransport {
    fn kind(&self) -> &'static str {
        "relay"
    }

    async fn list(
        &self,
        state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)> {
        let mut headers = Vec::new();
        headers.push(self.read_auth());
        if let Some(condition) = state.and_then(|previous| previous.condition.as_ref()) {
            headers.push(("If-None-Match".to_string(), condition.clone()));
        }
        let response = self
            .http
            .request("GET", &self.list_url(), &headers, None)
            .await
            .context("the relay list request failed")?;
        // M135 T2 — a conditional 304 short-circuits the turn without fetches.
        if response.status == 304 {
            return Ok((
                DropListing {
                    entries: Vec::new(),
                    unchanged: true,
                },
                state.cloned().unwrap_or_default(),
            ));
        }
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "the relay list was refused (HTTP {})",
                response.status
            ));
        }
        let entries = parse_manifest(&response.body)?;
        let next = TransportPollState {
            condition: response_header(&response, "ETag"),
        };
        Ok((
            DropListing {
                entries: entries.into_iter().map(into_drop_entry).collect(),
                unchanged: false,
            },
            next,
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        Ok(DropFetchPlan {
            url: self.entry_url(&entry.id),
            headers: vec![self.read_auth()],
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        let response = self
            .http
            .request(
                "DELETE",
                &self.entry_url(&entry.id),
                &[self.read_auth()],
                None,
            )
            .await
            .context("the relay delete request failed")?;
        // 204 (removed) and 404 (already fetched — INV-06: never re-download)
        // are both success: the entry is gone either way.
        if response.status == 204 || response.status == 404 {
            return Ok(());
        }
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "the relay delete was refused (HTTP {})",
                response.status
            ));
        }
        Ok(())
    }
}

/// The manifest body shape (`{"entries": [...]}` — the relay's JSON
/// envelope, not a bare array).
#[derive(serde::Deserialize)]
struct ManifestBody {
    entries: Vec<RelayListingEntry>,
}

/// Parses the manifest body (INV-11: data, never instructions).
fn parse_manifest(body: &[u8]) -> anyhow::Result<Vec<RelayListingEntry>> {
    let manifest: ManifestBody =
        serde_json::from_slice(body).context("the relay listing is not JSON")?;
    Ok(manifest.entries)
}

/// Maps one relay listing entry to the transport-agnostic [`DropEntry`] (the
/// ingestor derives its idempotency key from it).
fn into_drop_entry(entry: RelayListingEntry) -> DropEntry {
    DropEntry {
        id: entry.id,
        name: entry.name,
        size: entry.size,
    }
}

/// M138 T2 — mints the signed one-time upload URL the daemon hands to the
/// agent prompt: `<endpoint>/u/<token>`, where `<token>` is an HMAC-signed
/// one-time token binding the relay `read_key` and an expiry. The relay
/// verifies it before storing the ciphertext (see `braid-drop-relay`).
///
/// # Errors
///
/// Bubbles a non-positive TTL (capped at the session lifetime internally).
pub fn mint_relay_upload_url(
    endpoint: &str,
    secret: &[u8],
    now_ms: u64,
    ttl_ms: u64,
    read_key: &str,
) -> Result<String> {
    let token = OneTimeUploadToken::mint(secret, now_ms, ttl_ms, read_key)?;
    Ok(format!("{}/u/{token}", endpoint.trim_end_matches('/')))
}
