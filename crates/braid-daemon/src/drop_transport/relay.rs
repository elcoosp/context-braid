//! The relay transport (M138, `docs/milestones/M138.md`): the
//! `DropTransport` implementation for the optional self-hosted Drop
//! Relay — the seam M135 explicitly reserved ("The relay transport is
//! deliberately absent: the plan assigns it to M138, and the trait is
//! the seam it will implement").
//!
//! Plan contract:
//!
//! > **T1.** Reference implementation … `POST /u/<one-time-token>` stores
//! > ciphertext with TTL; daemon polls with a read key; …
//! > **T2.** One-time URL minting from the daemon (signed), size caps,
//! > rate limits, deletion after fetch.
//!
//! The daemon answers the same three verbs as every other transport —
//! [`DropTransport::list`] (conditional via the relay's manifest `ETag`,
//! T2), [`DropTransport::fetch_plan`] (a descriptor the download
//! manager's `HttpSource` seam consumes, so `.part`/resume/limits/
//! inspection/rename stay the one audited pipeline) and
//! [`DropTransport::delete`] (INV-06: deletion after fetch, never
//! re-download). All HTTP rides the [`DropHttp`] seam: production wires
//! [`crate::drop_transport::ReqwestDropHttp`], the conformance suite and
//! the tests drive the deterministic fakes (M24 discipline — no
//! network, no sleeps).

use super::{DropEntry, DropFetchPlan, DropHttp, DropListing, DropTransport, TransportPollState};
pub(crate) use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use std::sync::Arc;

/// One manifest entry the relay answers (`GET /api/v1/manifest`).
#[derive(Debug, Deserialize)]
struct RelayManifestEntry {
    id: String,
    name: String,
    size: u64,
}

/// The relay manifest document.
#[derive(Debug, Deserialize)]
struct RelayManifest {
    #[serde(default)]
    entries: Vec<RelayManifestEntry>,
}

/// The relay transport: one object per configured relay endpoint.
pub struct RelayTransport {
    http: Arc<dyn DropHttp>,
    base: String,
    read_key: String,
}

impl RelayTransport {
    /// Builds the transport over a normalized relay base URL (scheme +
    /// host, no trailing slash).
    ///
    /// # Errors
    ///
    /// Fails when the endpoint is not an `http(s)` URL.
    pub(crate) fn new(http: Arc<dyn DropHttp>, base: &str, read_key: &str) -> Result<Self> {
        let base = base.trim().trim_end_matches('/').to_owned();
        if !base.starts_with("https://") && !base.starts_with("http://") {
            return Err(anyhow!(
                "the relay endpoint must be an http(s) URL (M138 T1)"
            ));
        }
        if read_key.trim().is_empty() {
            return Err(anyhow!(
                "the relay transport requires a read key (the daemon polls with it, T1)"
            ));
        }
        Ok(Self {
            http,
            base,
            read_key: read_key.trim().to_owned(),
        })
    }

    /// The read-surface headers (the bearer the relay's router checks).
    fn read_headers(&self) -> Vec<(String, String)> {
        vec![(
            "Authorization".to_owned(),
            format!("Bearer {}", self.read_key),
        )]
    }
}

/// The daemon polls with a read key; expired payloads answer 410 and
/// read as absent (the manifest excludes them already).
fn status_error(what: &str, status: u16) -> Result<()> {
    Err(anyhow!("{what} failed: HTTP {status} (M138 T1)"))
}

/// Parses a relay manifest body into transport entries. Public so the
/// bench prices the poll parse (INV-16) and the tests pin the wire
/// shape the daemon accepts.
///
/// # Errors
///
/// Fails when the body is not the relay's manifest JSON.
pub fn parse_relay_manifest(body: &[u8]) -> Result<Vec<DropEntry>> {
    let manifest: RelayManifest =
        serde_json::from_slice(body).context("the relay manifest parse failed")?;
    Ok(manifest
        .entries
        .into_iter()
        .map(|entry| DropEntry {
            id: entry.id,
            name: entry.name,
            size: entry.size,
        })
        .collect())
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
        let mut headers = self.read_headers();
        if let Some(condition) = state.and_then(|state| state.condition.as_deref()) {
            headers.push(("If-None-Match".to_owned(), condition.to_owned()));
        }
        let response = self
            .http
            .request(
                "GET",
                &format!("{}/api/v1/manifest", self.base),
                &headers,
                None,
            )
            .await
            .context("the relay manifest request failed")?;
        if response.status == 304 {
            // The conditional poll: the manifest is unchanged, the turn
            // costs nothing (the M135 T2 budget seam carried over).
            return Ok((
                DropListing {
                    entries: Vec::new(),
                    unchanged: true,
                },
                state.cloned().unwrap_or_default(),
            ));
        }
        if response.status < 200 || response.status >= 300 {
            status_error("the relay listing", response.status)?;
        }
        let entries = parse_relay_manifest(&response.body)?;
        let next = TransportPollState {
            condition: response
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("ETag"))
                .map(|(_, value)| value.clone()),
        };
        Ok((
            DropListing {
                entries,
                unchanged: false,
            },
            next,
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        if entry.id.trim().is_empty() {
            return Err(anyhow!("the relay entry carries no payload id"));
        }
        Ok(DropFetchPlan {
            url: format!("{}/api/v1/payload/{}", self.base, entry.id.trim()),
            headers: self.read_headers(),
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        let response = self
            .http
            .request(
                "DELETE",
                &format!("{}/api/v1/payload/{}", self.base, entry.id.trim()),
                &self.read_headers(),
                None,
            )
            .await
            .context("the relay delete request failed")?;
        // 204 consumed, 404 already gone — both end the artifact's life
        // (INV-06: the archive never re-downloads).
        if response.status == 204 || response.status == 404 {
            return Ok(());
        }
        status_error("the relay delete", response.status)
    }
}
