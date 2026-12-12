//! The Drop Inbox transport abstraction (M135 T1,
//! `docs/milestones/M135.md`): the audited GitHub-release drop mechanism
//! generalized into pluggable transports for getting files out of
//! sandboxed agents.
//!
//! The plan pins the seam:
//!
//! > **T1.** Define `DropTransport` (poll/subscribe, list, fetch, delete)
//! > with implementations: GitHub release (existing), GitHub repo
//! > branch/commit, iCloud Drive folder, local watched folder,
//! > S3-compatible bucket, and the optional relay (M138).
//!
//! Every transport answers the same three verbs — [`DropTransport::list`]
//! (with a conditional-request state, T2), [`DropTransport::fetch_plan`]
//! (a descriptor the download manager's `HttpSource` seam consumes, so
//! `.part`/resume/limits/inspection/rename stay the one audited pipeline)
//! and [`DropTransport::delete`] (INV-06: never re-download). The HTTP API
//! seam is [`DropHttp`], mirroring `download::HttpSource`: production
//! wires [`ReqwestDropHttp`], tests and the demo drive in-memory fakes
//! (M24 discipline — deterministic, no network, no sleeps).
//!
//! The relay transport (M138, `docs/milestones/M138.md`) is the optional
//! self-hosted relay — the `braid-drop-relay` binary on the wire, this
//! crate's [`RelayTransport`] polling it. It rounds out the plan-named set.

pub(crate) use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One artifact sighting listed by a transport. Plain data: `id` is the
/// transport's stable handle for [`DropTransport::fetch_plan`] and
/// [`DropTransport::delete`]; `name` is the display name the ingestor
/// sanitizes (INV-11: untrusted names are data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropEntry {
    /// The transport-stable identifier (GitHub asset id, repo path, file
    /// name, S3 object key).
    pub id: String,
    /// The display name (the ingestor reduces it to a safe basename).
    pub name: String,
    /// The advertised size in bytes (the ingestor bounds-checks it).
    pub size: u64,
}

/// The conditional-request state carried between polls (T2): the transport
/// interprets `condition` (an `ETag`, a folder fingerprint); `None` means
/// "first poll".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransportPollState {
    /// The opaque condition token the transport set on the previous list.
    pub condition: Option<String>,
}

/// One listing answer: the artifacts plus whether the remote answered
/// "unchanged" (a 304-style conditional response) so the ingestor can skip
/// the turn without any fetch (T2/A2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DropListing {
    /// The artifacts currently visible to the transport.
    pub entries: Vec<DropEntry>,
    /// `True` when the conditional poll found nothing changed.
    pub unchanged: bool,
}

/// The fetch descriptor a transport hands to the download manager: the URL
/// (an `https://` API URL or a `file://` path for folder transports) plus
/// the exact request headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropFetchPlan {
    /// The URL the routing source opens.
    pub url: String,
    /// The request headers (auth, API versioning, accept headers).
    pub headers: Vec<(String, String)>,
}

/// One transport-agnostic HTTP response.
#[derive(Debug, Clone)]
pub struct DropHttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The response headers (the `ETag` a conditional poll resumes from).
    pub headers: Vec<(String, String)>,
    /// The response body.
    pub body: Vec<u8>,
}

/// The HTTP API seam for transports (M135 T1): production wires
/// [`ReqwestDropHttp`]; tests drive fakes. INV-08: the URLs are always
/// user-configured drop destinations.
#[async_trait::async_trait]
pub trait DropHttp: Send + Sync {
    /// Issues one API request. HTTP-level failures surface as the status
    /// code; transport-level failures bubble as errors.
    ///
    /// # Errors
    ///
    /// Transport-level failures (DNS, TLS, connection) return an error.
    async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<DropHttpResponse>;
}

/// The production [`DropHttp`]: the daemon's shared reqwest (rustls)
/// client — no `curl` subprocess (the M133 posture carries over).
#[derive(Debug, Clone)]
pub struct ReqwestDropHttp {
    client: reqwest::Client,
}

impl ReqwestDropHttp {
    /// Builds the seam over an existing client (one client per daemon).
    #[must_use]
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait]
impl DropHttp for ReqwestDropHttp {
    async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<DropHttpResponse> {
        let method =
            reqwest::Method::from_bytes(method.as_bytes()).context("invalid drop HTTP verb")?;
        let mut request = self
            .client
            .request(method, url)
            .timeout(Duration::from_secs(15));
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request
            .send()
            .await
            .context("drop transport request failed")?;
        let status = response.status().as_u16();
        let mut headers_out = Vec::new();
        for (name, value) in response.headers() {
            if let Ok(value) = value.to_str() {
                headers_out.push((name.as_str().to_string(), value.to_string()));
            }
        }
        let body = response
            .bytes()
            .await
            .context("drop transport body read failed")?
            .to_vec();
        Ok(DropHttpResponse {
            status,
            headers: headers_out,
            body,
        })
    }
}

/// The transport seam (M135 T1): one object per configured drop location.
#[async_trait::async_trait]
pub trait DropTransport: Send + Sync {
    /// The stable transport kind (`github_release`, `github_repo`,
    /// `folder`, `s3`) — the doctor and the logs name it.
    fn kind(&self) -> &'static str;

    /// Lists the current artifacts. `state` carries the previous
    /// conditional-request token; the answer pairs the listing with the
    /// state the *next* poll should present (T2).
    ///
    /// # Errors
    ///
    /// API failures bubble; the ingestor logs and keeps the previous state.
    async fn list(
        &self,
        state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)>;

    /// The fetch descriptor for one entry (the download manager's source
    /// seam consumes it).
    ///
    /// # Errors
    ///
    /// Fails when the entry is malformed for this transport.
    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan>;

    /// Removes the consumed artifact (INV-06: the archive never
    /// re-downloads).
    ///
    /// # Errors
    ///
    /// Fails when the remote refuses the removal; the ingestor marks the
    /// entry consumed and skips it on later polls instead of re-fetching.
    async fn delete(&self, entry: &DropEntry) -> Result<()>;
}

/// The configured drop location (M135 T4): parsed from `drop.json` —
/// the v0.2 legacy shape maps to [`DropSettings::GitHubRelease`] (A3:
/// existing drops keep working), the explicit `transport` key selects the
/// added implementations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropSettings {
    /// The audited transport: assets of one GitHub release.
    GitHubRelease {
        /// The `owner/repo` slug hosting the release.
        repo: String,
        /// The release id whose assets are pulled.
        release_id: u64,
    },
    /// A repo branch/commit directory: files under `dir` on `branch`.
    GitHubRepo {
        /// The `owner/repo` slug.
        repo: String,
        /// The branch (or tag/commit ref) the drops land on.
        branch: String,
        /// The directory inside the repo (repo-relative, no slashes).
        dir: String,
    },
    /// A local watched folder — an iCloud Drive drop folder is the same
    /// transport with the Drive path as `root` (M135 T1).
    Folder {
        /// The absolute folder path.
        root: PathBuf,
        /// INV-06: consume (delete) after a successful landing; `false`
        /// leaves the file in place (the seen-set prevents re-capture
        /// within the session only).
        delete_consumed: bool,
    },
    /// An S3-compatible bucket (AWS SigV4-signed; works with `MinIO` and
    /// other compatible endpoints).
    S3 {
        /// The endpoint root (`https://s3.example.test`).
        endpoint: String,
        /// The bucket name.
        bucket: String,
        /// The key prefix the drops land under.
        prefix: String,
        /// The access key id.
        access_key_id: String,
        /// The secret access key.
        secret_access_key: String,
    },
    /// A self-hosted Drop relay (M138, `docs/milestones/M138.md`): a tiny
    /// user-owned HTTP relay the daemon polls by `read_key`. The daemon mints
    /// signed one-time upload URLs against `upload_secret` (shared with the
    /// relay) for the agent prompt; the relay stores opaque bytes with a TTL
    /// and deletes them on fetch.
    Relay {
        /// The relay root (`https://relay.example.test`).
        endpoint: String,
        /// The daemon's poll key (the relay lists entries by it).
        read_key: String,
        /// The HMAC secret shared with the relay (signs one-time upload URLs).
        upload_secret: Vec<u8>,
    },
}

impl DropSettings {
    /// The doctor-facing kind name.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::GitHubRelease { .. } => "github_release",
            Self::GitHubRepo { .. } => "github_repo",
            Self::Folder { .. } => "folder",
            Self::S3 { .. } => "s3",
            Self::Relay { .. } => "relay",
        }
    }

    /// Whether the transport needs a GitHub credential (the M74 vault
    /// lookup applies).
    #[must_use]
    pub fn needs_github_credential(&self) -> bool {
        matches!(self, Self::GitHubRelease { .. } | Self::GitHubRepo { .. })
    }
}

/// The on-disk document shape (T4): every field optional — the parser
/// decides which combination is valid, and anything unknown or incomplete
/// reads as *unconfigured* (INV-15: honest state, no guessing).
#[derive(Debug, Default, Deserialize)]
struct RawDropDoc {
    transport: Option<String>,
    repo: Option<String>,
    release_id: Option<u64>,
    branch: Option<String>,
    dir: Option<String>,
    root: Option<String>,
    delete_consumed: Option<bool>,
    endpoint: Option<String>,
    bucket: Option<String>,
    prefix: Option<String>,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    read_key: Option<String>,
    upload_secret: Option<String>,
}

/// Expands a leading `~` to the user's home directory (folder roots are
/// typically written as `~/Downloads/agent-drops`).
#[must_use]
pub(crate) fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .map(str::to_string)
}

/// Parses `drop.json` into transport settings (T4/A3). The legacy v0.2
/// document (`{repo, release_id, token?}` — no `transport` key) maps to
/// [`DropSettings::GitHubRelease`], so existing drops keep working after
/// the upgrade; an unknown or incomplete document returns `None` (the
/// honest "unconfigured" state).
#[must_use]
pub fn parse_drop_settings(raw: &str) -> Option<DropSettings> {
    let doc: RawDropDoc = serde_json::from_str(raw).ok()?;
    match doc.transport.as_deref().map(str::trim) {
        None | Some("") => {
            // Legacy shape: repo + release_id only.
            let repo = non_empty(doc.repo.as_deref())?;
            let release_id = doc.release_id?;
            if release_id == 0 {
                return None;
            }
            Some(DropSettings::GitHubRelease { repo, release_id })
        }
        Some("github_release") => {
            let repo = non_empty(doc.repo.as_deref())?;
            let release_id = doc.release_id.filter(|id| *id != 0)?;
            Some(DropSettings::GitHubRelease { repo, release_id })
        }
        Some("github_repo") => Some(DropSettings::GitHubRepo {
            repo: non_empty(doc.repo.as_deref())?,
            branch: non_empty(doc.branch.as_deref())?,
            dir: non_empty(doc.dir.as_deref())?,
        }),
        Some("folder") => {
            let root = expand_home(non_empty(doc.root.as_deref())?.as_str());
            Some(DropSettings::Folder {
                root,
                delete_consumed: doc.delete_consumed.unwrap_or(true),
            })
        }
        Some("s3") => Some(DropSettings::S3 {
            endpoint: non_empty(doc.endpoint.as_deref())?,
            bucket: non_empty(doc.bucket.as_deref())?,
            prefix: non_empty(doc.prefix.as_deref())?,
            access_key_id: non_empty(doc.access_key_id.as_deref())?,
            secret_access_key: non_empty(doc.secret_access_key.as_deref())?,
        }),
        Some("relay") => Some(DropSettings::Relay {
            endpoint: non_empty(doc.endpoint.as_deref())?,
            read_key: non_empty(doc.read_key.as_deref())?,
            upload_secret: non_empty(doc.upload_secret.as_deref())?.into_bytes(),
        }),
        Some(_) => None,
    }
}

/// Builds the transport for `settings` over the shared HTTP seam. The
/// GitHub transports require the M74-resolved credential; the folder and
/// S3 transports ignore it (S3 carries its own keys).
///
/// # Errors
///
/// Fails when a GitHub transport is configured without a credential —
/// the same fail-closed posture as the pre-M135 loader.
pub fn build_transport(
    settings: &DropSettings,
    http: Arc<dyn DropHttp>,
    token: Option<String>,
) -> Result<Box<dyn DropTransport>> {
    match settings {
        DropSettings::GitHubRelease { repo, release_id } => {
            let token = token
                .map(|supplied| supplied.trim().to_owned())
                .filter(|trimmed| !trimmed.is_empty())
                .ok_or_else(|| {
                    anyhow!("the github_release drop transport requires a credential (M74 vault)")
                })?;
            Ok(Box::new(GitHubReleaseTransport::new(
                http,
                repo.clone(),
                *release_id,
                token,
            )))
        }
        DropSettings::GitHubRepo { repo, branch, dir } => {
            let token = token
                .map(|supplied| supplied.trim().to_owned())
                .filter(|trimmed| !trimmed.is_empty())
                .ok_or_else(|| {
                    anyhow!("the github_repo drop transport requires a credential (M74 vault)")
                })?;
            Ok(Box::new(GitHubRepoTransport::new(
                http,
                repo.clone(),
                branch.clone(),
                dir.clone(),
                token,
            )))
        }
        DropSettings::Folder {
            root,
            delete_consumed,
        } => Ok(Box::new(FolderTransport::new(
            root.clone(),
            *delete_consumed,
        ))),
        DropSettings::S3 {
            endpoint,
            bucket,
            prefix,
            access_key_id,
            secret_access_key,
        } => Ok(Box::new(S3Transport::new(
            http,
            host_of(endpoint)?,
            bucket.clone(),
            prefix
                .trim_start_matches('/')
                .trim_end_matches('/')
                .to_string(),
            access_key_id.clone(),
            secret_access_key.clone(),
        ))),
        DropSettings::Relay {
            endpoint,
            read_key,
            upload_secret: _,
        } => {
            // M138 T1 fail-closed (INV-15): refuse an empty read key or a
            // scheme-less endpoint so the daemon never silently no-ops.
            let read_key = read_key.trim();
            let endpoint = endpoint.trim();
            if read_key.is_empty() {
                anyhow::bail!("the relay drop transport requires a non-empty read key");
            } else if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
                anyhow::bail!("the relay drop endpoint must be an http(s) URL");
            }
            Ok(Box::new(RelayTransport::new(
                http,
                endpoint.to_owned(),
                read_key.to_owned(),
            )))
        }
    }
}

/// The `owner/repo` API base — a single trim point for both GitHub
/// transports (the audited slug normalization).
pub(crate) fn api_base(repo: &str) -> String {
    format!(
        "https://api.github.com/repos/{}",
        repo.trim().trim_start_matches('/')
    )
}

/// Extracts the `host[:port]` part of an S3 endpoint URL.
pub(crate) fn host_of(endpoint: &str) -> Result<String> {
    let trimmed = endpoint.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| anyhow!("the s3 drop endpoint must be an http(s) URL"))?;
    let host = without_scheme
        .split('/')
        .next()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| anyhow!("the s3 drop endpoint carries no host"))?;
    Ok(host.to_string())
}

/// The GitHub headers every assets/contents call carries (the audited
/// acceptance + API-version headers from the pre-M135 client).
pub(crate) fn github_headers(token: &str, accept: &str) -> Vec<(String, String)> {
    vec![
        ("Accept".into(), accept.into()),
        ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
        ("Authorization".into(), format!("Bearer {}", token.trim())),
    ]
}

pub(crate) fn response_header(response: &DropHttpResponse, name: &str) -> Option<String> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

mod folder;
mod github;
mod relay;
mod s3;

pub use folder::FolderTransport;
pub use github::{GitHubReleaseTransport, GitHubRepoTransport};
pub use relay::{RelayTransport, mint_relay_upload_url};
pub(crate) use s3::aws_uri_encode;
pub use s3::{S3_REGION, S3Transport};

#[cfg(test)]
mod tests {
    use super::s3::{aws_uri_encode, parse_s3_listing};
    use super::{DropEntry, DropSettings, host_of, parse_drop_settings};

    /// T4 — the legacy v0.2 document maps to the audited transport (A3)
    /// and unknown transports are rejected (INV-15). The full matrix
    /// lives in `tests/drop_config_migration.rs`.
    #[test]
    fn parsing_matches_the_migration_contract() {
        assert_eq!(
            parse_drop_settings(r#"{"repo": "acme/drops", "release_id": 7}"#),
            Some(DropSettings::GitHubRelease {
                repo: "acme/drops".into(),
                release_id: 7,
            })
        );
        assert_eq!(
            parse_drop_settings("{\"transport\": \"carrier-pigeon\"}"),
            None
        );
        assert_eq!(parse_drop_settings("{\"transport\": \"folder\"}"), None);
        assert_eq!(parse_drop_settings(""), None);
    }

    /// T1 — the S3 endpoint reduces to its host; non-http endpoints are
    /// rejected before any network seam is built.
    #[test]
    fn s3_endpoint_reduces_to_the_host() {
        assert_eq!(
            host_of("https://s3.example.test").ok().as_deref(),
            Some("s3.example.test")
        );
        assert_eq!(
            host_of("http://localhost:9000").ok().as_deref(),
            Some("localhost:9000")
        );
        assert!(host_of("ftp://nope").is_err());
    }

    /// T1 — the `SigV4` URI encoding keeps unreserved characters and slashes,
    /// escapes everything else uppercase-hex.
    #[test]
    fn uri_encoding_is_canonical() {
        assert_eq!(aws_uri_encode("drops/report.zip", true), "drops/report.zip");
        assert_eq!(aws_uri_encode("a b&c=d", false), "a%20b%26c%3Dd");
        assert_eq!(aws_uri_encode("a b&c=d", true), "a%20b%26c%3Dd");
    }

    /// T1 — the `ListObjectsV2` reader extracts the bounded key/size pairs.
    #[test]
    fn s3_listing_parse_is_total() {
        let entries = parse_s3_listing(
            br"<ListBucketResult><Contents><Key>drops/a.zip</Key><Size>10</Size></Contents><Contents><Key>drops/b.zip</Key><Size>20</Size></Contents></ListBucketResult>",
        )
        .ok()
        .unwrap_or_default();
        assert_eq!(
            entries,
            vec![
                DropEntry {
                    id: "drops/a.zip".into(),
                    name: "a.zip".into(),
                    size: 10,
                },
                DropEntry {
                    id: "drops/b.zip".into(),
                    name: "b.zip".into(),
                    size: 20,
                },
            ]
        );
        assert!(
            parse_s3_listing(b"<not-xml").is_err(),
            "garbage fails closed"
        );
    }
}
