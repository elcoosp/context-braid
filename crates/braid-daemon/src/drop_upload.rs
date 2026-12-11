//! The Drop upload relay (M136 T1, `docs/milestones/M136.md`): the
//! sender-side seam the session credential is meaningful at. The daemon
//! relays an agent's archive to the configured drop destination while the
//! *vault* credential stays inside the process — the wire sees the sink's
//! bearer, never the session token (A1). Split from `drop_auth.rs` for
//! the M1 A3 source-file budget.

use crate::drop_auth::DropSessionRegistry;
use crate::drop_transport::{DropHttp, github_headers};
use anyhow::{Context, Result, anyhow};
use std::sync::Arc;
use zeroize::Zeroize;

/// One completed relayed upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedAsset {
    /// The transport-assigned asset id.
    pub asset_id: u64,
    /// The asset name the archive landed under.
    pub name: String,
}

/// The sender-side transport seam (M136 T1): the daemon relays an agent's
/// archive to the configured drop destination while the *vault* credential
/// stays inside the process. Production wires
/// [`GitHubReleaseUploadSink`]; tests and the demo drive fakes.
#[async_trait::async_trait]
pub trait DropUploadSink: Send + Sync {
    /// Uploads one asset under `asset_name`.
    ///
    /// # Errors
    ///
    /// Fails when the destination refuses the upload (the relay then does
    /// *not* consume the session — a retry stays possible).
    async fn upload(&self, asset_name: &str, body: Vec<u8>) -> Result<UploadedAsset>;
}

/// The GitHub-release upload sink: `POST
/// uploads.github.com/repos/{repo}/releases/{release_id}/assets` with the
/// vault bearer — the audited destination, but the credential presented
/// on the wire is the vault's, never the session's.
pub struct GitHubReleaseUploadSink {
    http: Arc<dyn DropHttp>,
    repo: String,
    release_id: u64,
    bearer: String,
}

impl Drop for GitHubReleaseUploadSink {
    fn drop(&mut self) {
        self.bearer.zeroize();
    }
}

impl GitHubReleaseUploadSink {
    /// Builds the sink over the shared HTTP seam.
    #[must_use]
    pub fn new(http: Arc<dyn DropHttp>, repo: &str, release_id: u64, bearer: String) -> Self {
        Self {
            http,
            repo: repo.trim().trim_start_matches('/').to_string(),
            release_id,
            bearer,
        }
    }

    /// The diagnostic summary (the bearer is never echoed).
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "github_release upload sink for {} (release {}, bearer len={})",
            self.repo,
            self.release_id,
            self.bearer.len()
        )
    }
}

#[async_trait::async_trait]
impl DropUploadSink for GitHubReleaseUploadSink {
    async fn upload(&self, asset_name: &str, body: Vec<u8>) -> Result<UploadedAsset> {
        let url = format!(
            "https://uploads.github.com/repos/{}/releases/{}/assets?name={}",
            self.repo,
            self.release_id,
            crate::drop_transport::aws_uri_encode(asset_name, false)
        );
        let mut headers = github_headers(&self.bearer, "application/vnd.github+json");
        headers.push(("Content-Type".into(), "application/zip".into()));
        let response = self
            .http
            .request("POST", &url, &headers, Some(body))
            .await
            .context("the drop asset upload request failed")?;
        if response.status != 201 {
            return Err(anyhow!(
                "the drop asset upload was refused (HTTP {})",
                response.status
            ));
        }
        let answer: serde_json::Value =
            serde_json::from_slice(&response.body).with_context(|| {
                format!("the drop asset upload answer for {asset_name} is not JSON")
            })?;
        let asset_id = answer
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| anyhow!("the drop asset upload answer carries no asset id"))?;
        Ok(UploadedAsset {
            asset_id,
            name: asset_name.to_string(),
        })
    }
}

/// The enforcement point (T1/A2/INV-14): validate the presented session,
/// relay through `sink` (the wire sees the sink's vault bearer), then
/// consume the session exactly once. A sink failure leaves the session
/// unconsumed so the same prompt can retry; a rejected session performs
/// no sink call at all.
///
/// # Errors
///
/// Fails closed for invalid sessions and bubbles sink failures.
pub async fn relay_upload(
    registry: &DropSessionRegistry,
    sink: &dyn DropUploadSink,
    token_id: &str,
    token_secret: &str,
    now_ms: u64,
    asset_name: &str,
    body: Vec<u8>,
) -> Result<UploadedAsset> {
    registry
        .validate(token_id, token_secret, now_ms)
        .context("the drop upload session is not valid")?;
    let asset = sink
        .upload(asset_name, body)
        .await
        .context("the drop upload relay failed")?;
    registry
        .consume(token_id, now_ms)
        .context("the drop upload session could not be consumed")?;
    Ok(asset)
}
