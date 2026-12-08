//! The GitHub device flow (M74 T2, `docs/milestones/M74.md`): "GitHub
//! sign-in via device flow (GitHub App with expiring user tokens and
//! refresh) and fallback to reading `gh auth token`." The endpoints are
//! injectable so tests drive the flow against a local HTTP mock; the
//! error taxonomy is typed (`AuthFlowError`) and its renderings never
//! carry credential material (M74 A3).

use reqwest::Client;
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The GitHub device-flow grant type (RFC 8628 §3.3.1 as GitHub implements
/// it).
const GRANT_DEVICE_CODE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The refresh-token grant.
const GRANT_REFRESH: &str = "refresh_token";
/// Default polling interval when the start response omits it (RFC 8628
/// §3.2: 5 s minimum).
const DEFAULT_INTERVAL_SECS: u64 = 5;
/// `slow_down` adds 5 s to the interval (RFC 8628 §3.5).
const SLOW_DOWN_DELTA_SECS: u64 = 5;

/// One granted (or refreshed) token bundle. The `Debug` impl is the
/// redaction contract (M74 A3): lengths and shapes only, never values.
#[derive(Clone, PartialEq, Eq)]
pub struct GrantedToken {
    /// The new access token.
    pub access_token: String,
    /// The rotation refresh token, when GitHub issues one.
    pub refresh_token: Option<String>,
    /// Absolute epoch-milliseconds expiry (derived from `expires_in`).
    pub expires_at_ms: Option<u64>,
    /// Granted scopes, GitHub's comma-separated list split apart.
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for GrantedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrantedToken")
            .field(
                "access_token",
                &format_args!("len={}", self.access_token.len()),
            )
            .field(
                "refresh_token",
                &format_args!("len={}", self.refresh_token.as_ref().map_or(0, String::len)),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("scopes", &self.scopes)
            .finish()
    }
}

/// The response of the device-code request (RFC 8628 §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFlowStart {
    /// The code the client polls with — never shown to the user.
    pub device_code: String,
    /// The short code the user types at `verification_uri`.
    pub user_code: String,
    /// Where the user signs in.
    pub verification_uri: String,
    /// How long the device code stays valid.
    pub expires_in: Duration,
    /// The polling interval to respect.
    pub interval: Duration,
}

/// One poll's outcome (M74 T2).
#[derive(Clone)]
pub enum PollOutcome {
    /// The user has not authorized yet; keep polling at the interval.
    Pending,
    /// Poll too fast — back off by the given interval.
    SlowDown {
        /// The new interval (previous + 5 s).
        interval: Duration,
    },
    /// The user declined; surface one actionable re-auth prompt (M74 A2).
    Denied,
    /// The user authorized: store the bundle in the vault.
    Authorized(GrantedToken),
}

impl std::fmt::Debug for PollOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pending => write!(f, "Pending"),
            Self::SlowDown { interval } => f
                .debug_struct("SlowDown")
                .field("interval", interval)
                .finish(),
            Self::Denied => write!(f, "Denied"),
            Self::Authorized(token) => f.debug_tuple("Authorized").field(token).finish(),
        }
    }
}

/// The typed device-flow failure taxonomy (M74 T2). `Display`/`Debug`
/// carry error codes and descriptions only — never tokens (M74 A3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthFlowError {
    /// Terminal: the user (or the server) denied the grant.
    Denied(String),
    /// The device code expired; restart the flow.
    Expired,
    /// Transport or HTTP failures.
    Network(String),
    /// A response body this client cannot interpret.
    Protocol(String),
}

impl std::fmt::Display for AuthFlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(why) => write!(f, "device flow denied: {why}"),
            Self::Expired => write!(f, "device code expired — restart sign-in"),
            Self::Network(why) => write!(f, "device flow network failure: {why}"),
            Self::Protocol(why) => write!(f, "device flow protocol error: {why}"),
        }
    }
}

impl std::error::Error for AuthFlowError {}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| {
            u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The device-flow client (M74 T2). `with_base` points the client at a
/// mock for tests; production builds use [`DeviceFlowClient::new`]. M78 T1
/// extends the same RFC 8628 machinery to GitLab with injectable endpoint
/// paths and scope (`DeviceFlowClient::gitlab`).
pub struct DeviceFlowClient {
    http: Client,
    device_code_url: String,
    token_url: String,
    client_id: String,
    /// The scope requested at the start call (M78 T1: GitLab asks `api`;
    /// GitHub keeps the M73 `repo read:org` pair).
    scope: String,
}

impl DeviceFlowClient {
    /// The production client against `github.com`.
    ///
    /// # Errors
    ///
    /// [`AuthFlowError::Network`] when the rustls client cannot be built.
    pub fn new(client_id: &str) -> Result<Self, AuthFlowError> {
        Ok(Self::with_base("https://github.com", client_id))
    }

    /// A client against an explicit base (`http://127.0.0.1:port` mocks,
    /// or GHES-style hosts).
    #[must_use]
    pub fn with_base(base: &str, client_id: &str) -> Self {
        let base = base.trim_end_matches('/');
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("context-braid/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            http,
            device_code_url: format!("{base}/login/device/code"),
            token_url: format!("{base}/login/oauth/access_token"),
            client_id: client_id.to_string(),
            scope: "repo read:org".to_string(),
        }
    }

    /// A client with fully injectable endpoints (M78 T1: GitLab's RFC 8628
    /// paths differ from GitHub's); the scope stays the GitHub default.
    #[must_use]
    pub fn with_endpoints(
        base: &str,
        device_code_path: &str,
        token_path: &str,
        client_id: &str,
    ) -> Self {
        let mut client = Self::with_base(base, client_id);
        let base = base.trim_end_matches('/');
        client.device_code_url = format!("{base}{device_code_path}");
        client.token_url = format!("{base}{token_path}");
        client
    }

    /// The GitLab device-flow client (M78 T1): GitLab implements the same
    /// RFC 8628 grant with `/oauth/authorize/device` + `/oauth/token` and
    /// the `api` scope.
    #[must_use]
    pub fn gitlab(base: &str, client_id: &str) -> Self {
        let mut client =
            Self::with_endpoints(base, "/oauth/authorize/device", "/oauth/token", client_id);
        client.scope = "api".to_string();
        client
    }

    /// Starts the flow (RFC 8628 §3.1/3.2): returns the user code and the
    /// verification URI the user visits.
    ///
    /// # Errors
    ///
    /// [`AuthFlowError`] for transport and protocol failures.
    pub async fn start(&self) -> Result<DeviceFlowStart, AuthFlowError> {
        let response = self
            .http
            .post(&self.device_code_url)
            .header("Accept", "application/json")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("scope", self.scope.as_str()),
            ])
            .send()
            .await
            .map_err(|e| AuthFlowError::Network(e.to_string()))?;
        let body: Value = response
            .json()
            .await
            .map_err(|e| AuthFlowError::Protocol(e.to_string()))?;
        let device_code = string_field(&body, "device_code")?;
        let user_code = string_field(&body, "user_code")?;
        let verification_uri = string_field(&body, "verification_uri")?;
        Ok(DeviceFlowStart {
            device_code,
            user_code,
            verification_uri,
            expires_in: Duration::from_secs(u64_field(&body, "expires_in", 900)),
            interval: Duration::from_secs(u64_field(&body, "interval", DEFAULT_INTERVAL_SECS)),
        })
    }

    /// One poll of the token endpoint (RFC 8628 §3.3/3.5).
    ///
    /// # Errors
    ///
    /// [`AuthFlowError`] for transport, protocol and terminal denials.
    pub async fn poll(&self, device_code: &str) -> Result<PollOutcome, AuthFlowError> {
        let body = self
            .token_request(&[
                ("grant_type", GRANT_DEVICE_CODE),
                ("device_code", device_code),
                ("client_id", self.client_id.as_str()),
            ])
            .await?;
        if let Some(error) = body.get("error").and_then(Value::as_str) {
            return match error {
                "authorization_pending" => Ok(PollOutcome::Pending),
                "slow_down" => Ok(PollOutcome::SlowDown {
                    interval: Duration::from_secs(DEFAULT_INTERVAL_SECS + SLOW_DOWN_DELTA_SECS),
                }),
                // The user declined during sign-in: a terminal outcome of
                // the poll loop, not a transport failure (M74 A2: one
                // actionable re-auth prompt follows from this).
                "access_denied" => Ok(PollOutcome::Denied),
                "expired_token" => Err(AuthFlowError::Expired),
                other => Err(AuthFlowError::Protocol(format!(
                    "unexpected error code {other}"
                ))),
            };
        }
        Ok(PollOutcome::Authorized(granted_from(&body)?))
    }

    /// M74 T2: exchanges a refresh token for a renewed bundle (expiring
    /// user tokens renew silently through the vault).
    ///
    /// # Errors
    ///
    /// [`AuthFlowError`] for transport, protocol and terminal denials.
    pub async fn refresh(&self, refresh_token: &str) -> Result<GrantedToken, AuthFlowError> {
        let body = self
            .token_request(&[
                ("grant_type", GRANT_REFRESH),
                ("refresh_token", refresh_token),
                ("client_id", self.client_id.as_str()),
            ])
            .await?;
        if let Some(error) = body.get("error").and_then(Value::as_str) {
            return match error {
                "bad_refresh_token" | "invalid_grant" | "access_denied" => {
                    Err(AuthFlowError::Denied(
                        string_field(&body, "error_description")
                            .unwrap_or_else(|_| error.to_string()),
                    ))
                }
                "expired_token" => Err(AuthFlowError::Expired),
                other => Err(AuthFlowError::Protocol(format!(
                    "unexpected error code {other}"
                ))),
            };
        }
        granted_from(&body)
    }

    async fn token_request(&self, form: &[(&str, &str)]) -> Result<Value, AuthFlowError> {
        let response = self
            .http
            .post(&self.token_url)
            .header("Accept", "application/json")
            .form(form)
            .send()
            .await
            .map_err(|e| AuthFlowError::Network(e.to_string()))?;
        response
            .json()
            .await
            .map_err(|e| AuthFlowError::Protocol(e.to_string()))
    }
}

fn string_field(body: &Value, key: &str) -> Result<String, AuthFlowError> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AuthFlowError::Protocol(format!("missing {key} in response")))
}

fn u64_field(body: &Value, key: &str, default: u64) -> u64 {
    body.get(key).and_then(Value::as_u64).unwrap_or(default)
}

fn granted_from(body: &Value) -> Result<GrantedToken, AuthFlowError> {
    let access_token = string_field(body, "access_token")?;
    let expires_in = u64_field(body, "expires_in", 0);
    let scopes = body
        .get("scope")
        .and_then(Value::as_str)
        .map_or_else(Vec::new, |raw| {
            raw.split([',', ' '])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect::<Vec<String>>()
        });
    Ok(GrantedToken {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at_ms: (expires_in > 0)
            .then(|| now_ms().saturating_add(expires_in.saturating_mul(1_000))),
        scopes,
    })
}
