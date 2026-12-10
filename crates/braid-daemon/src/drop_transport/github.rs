//! The GitHub drop transports (M135 T1): the migrated audited release
//! transport plus the repo branch/commit variant — contents listings
//! (conditional, T2), raw fetch descriptors, sha-resolved deletes.

use super::{
    DropEntry, DropFetchPlan, DropHttp, DropHttpResponse, DropListing, DropTransport,
    TransportPollState,
};
use super::{api_base, github_headers, response_header};
use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use std::sync::Arc;

/// The migrated audited transport (M135 T1 "GitHub release (existing)"):
/// the release-assets listing (now conditional, T2), the octet-stream
/// asset fetch descriptor and the post-landing delete — the exact URLs and
/// headers the pre-M135 inbox used.
pub struct GitHubReleaseTransport {
    http: Arc<dyn DropHttp>,
    repo: String,
    release_id: u64,
    token: String,
}

impl GitHubReleaseTransport {
    /// Builds the release transport over the shared HTTP seam.
    pub(crate) fn new(
        http: Arc<dyn DropHttp>,
        repo: String,
        release_id: u64,
        token: String,
    ) -> Self {
        Self {
            http,
            repo,
            release_id,
            token,
        }
    }
}

impl GitHubReleaseTransport {
    fn assets_url(&self) -> String {
        format!(
            "{}/releases/{}/assets",
            api_base(&self.repo),
            self.release_id
        )
    }

    fn asset_url(&self, asset_id: &str) -> String {
        format!("{}/releases/assets/{}", api_base(&self.repo), asset_id)
    }

    async fn api_list(
        &self,
        url: &str,
        condition: Option<&str>,
    ) -> Result<(DropHttpResponse, Vec<ReleaseAsset>)> {
        let mut headers = github_headers(&self.token, "application/vnd.github+json");
        if let Some(condition) = condition {
            headers.push(("If-None-Match".into(), condition.to_string()));
        }
        let response = self
            .http
            .request("GET", url, &headers, None)
            .await
            .context("github release listing failed")?;
        let assets = if response.status == 304 {
            Vec::new()
        } else {
            if response.status < 200 || response.status >= 300 {
                return Err(anyhow!(
                    "github release listing failed: HTTP {}",
                    response.status
                ));
            }
            serde_json::from_slice(&response.body).context("invalid GitHub release assets JSON")?
        };
        Ok((response, assets))
    }
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    id: u64,
    name: String,
    size: u64,
}

#[async_trait::async_trait]
impl DropTransport for GitHubReleaseTransport {
    fn kind(&self) -> &'static str {
        "github_release"
    }

    async fn list(
        &self,
        state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)> {
        let condition = state.and_then(|state| state.condition.as_deref());
        let (response, assets) = self.api_list(&self.assets_url(), condition).await?;
        let next = TransportPollState {
            condition: response_header(&response, "ETag"),
        };
        if response.status == 304 {
            return Ok((
                DropListing {
                    entries: Vec::new(),
                    unchanged: true,
                },
                next,
            ));
        }
        Ok((
            DropListing {
                entries: assets
                    .into_iter()
                    .map(|asset| DropEntry {
                        id: asset.id.to_string(),
                        name: asset.name,
                        size: asset.size,
                    })
                    .collect(),
                unchanged: false,
            },
            next,
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        let mut headers = github_headers(&self.token, "application/octet-stream");
        headers.retain(|(name, _)| name != "X-GitHub-Api-Version");
        Ok(DropFetchPlan {
            url: self.asset_url(&entry.id),
            headers,
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        let response = self
            .http
            .request(
                "DELETE",
                &self.asset_url(&entry.id),
                &github_headers(&self.token, "application/vnd.github+json"),
                None,
            )
            .await
            .context("github release asset delete failed")?;
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "github release asset delete failed: HTTP {}",
                response.status
            ));
        }
        Ok(())
    }
}

/// The GitHub repo branch/commit transport (M135 T1): files under a
/// directory of one branch. The listing rides the contents API
/// (conditional, T2); the fetch descriptor points at the raw content URL;
/// the delete resolves the blob sha then removes the file with a commit —
/// self-contained per entry, one extra listing-grade call per consumed
/// artifact.
pub struct GitHubRepoTransport {
    http: Arc<dyn DropHttp>,
    repo: String,
    branch: String,
    dir: String,
    token: String,
}

impl GitHubRepoTransport {
    /// Builds the repo transport over the shared HTTP seam.
    pub(crate) fn new(
        http: Arc<dyn DropHttp>,
        repo: String,
        branch: String,
        dir: String,
        token: String,
    ) -> Self {
        Self {
            http,
            repo,
            branch,
            dir,
            token,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhContent {
    name: String,
    path: String,
    size: u64,
    #[serde(rename = "type")]
    content_type: String,
}

impl GitHubRepoTransport {
    fn contents_url(&self, path: &str) -> String {
        let trimmed = path.trim_matches('/');
        if trimmed.is_empty() {
            format!("{}/contents/{}", api_base(&self.repo), self.dir)
        } else {
            format!("{}/contents/{}/{}", api_base(&self.repo), self.dir, trimmed)
        }
    }

    fn raw_url(&self, path: &str) -> String {
        format!(
            "https://raw.githubusercontent.com/{}/{}/{}",
            self.repo.trim_matches('/'),
            self.branch,
            path
        )
    }

    async fn contents_for(&self, path: &str) -> Result<(DropHttpResponse, serde_json::Value)> {
        // `path` is the repo-relative id the listing handed out (it already
        // carries the directory) — no second dir prefix.
        let url = format!(
            "{}/contents/{}?ref={}",
            api_base(&self.repo),
            path,
            self.branch
        );
        let response = self
            .http
            .request(
                "GET",
                &url,
                &github_headers(&self.token, "application/vnd.github+json"),
                None,
            )
            .await
            .context("github repo listing failed")?;
        if response.status == 304 {
            return Ok((response, serde_json::Value::Null));
        }
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "github repo listing failed: HTTP {}",
                response.status
            ));
        }
        let parsed: serde_json::Value =
            serde_json::from_slice(&response.body).context("invalid GitHub contents JSON")?;
        Ok((response, parsed))
    }
}

#[async_trait::async_trait]
impl DropTransport for GitHubRepoTransport {
    fn kind(&self) -> &'static str {
        "github_repo"
    }

    async fn list(
        &self,
        state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)> {
        let mut headers = github_headers(&self.token, "application/vnd.github+json");
        if let Some(condition) = state.and_then(|state| state.condition.as_deref()) {
            headers.push(("If-None-Match".into(), condition.to_string()));
        }
        let url = format!("{}?ref={}", self.contents_url(""), self.branch);
        let response = self
            .http
            .request("GET", &url, &headers, None)
            .await
            .context("github repo listing failed")?;
        let next = TransportPollState {
            condition: response_header(&response, "ETag"),
        };
        if response.status == 304 {
            return Ok((
                DropListing {
                    entries: Vec::new(),
                    unchanged: true,
                },
                next,
            ));
        }
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "github repo listing failed: HTTP {}",
                response.status
            ));
        }
        let parsed: Vec<GhContent> =
            serde_json::from_slice(&response.body).context("invalid GitHub contents JSON")?;
        Ok((
            DropListing {
                entries: parsed
                    .into_iter()
                    .filter(|content| content.content_type == "file")
                    .map(|content| DropEntry {
                        id: content.path,
                        name: content.name,
                        size: content.size,
                    })
                    .collect(),
                unchanged: false,
            },
            next,
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        let mut headers = github_headers(&self.token, "application/octet-stream");
        headers.retain(|(name, _)| name != "X-GitHub-Api-Version");
        Ok(DropFetchPlan {
            url: self.raw_url(&entry.id),
            headers,
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        // The contents API deletes need the blob sha — resolve it for this
        // path (one listing-grade call), then commit the removal.
        let (_, parsed) = self.contents_for(&entry.id).await?;
        let sha = parsed
            .get("sha")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow!("the contents entry for {} carries no sha", entry.id))?
            .to_string();
        let body = serde_json::json!({
            "sha": sha,
            "branch": self.branch,
            "message": "contextbraid: consume drop artifact (INV-06)",
        });
        // The delete targets the same repo-relative path the listing
        // handed out (no second dir prefix).
        let delete_url = format!("{}/contents/{}", api_base(&self.repo), entry.id);
        let response = self
            .http
            .request(
                "DELETE",
                &delete_url,
                &github_headers(&self.token, "application/vnd.github+json"),
                Some(body.to_string().into_bytes()),
            )
            .await
            .context("github repo delete failed")?;
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "github repo delete failed: HTTP {}",
                response.status
            ));
        }
        Ok(())
    }
}
