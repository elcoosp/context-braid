//! The shared provider transport (M78): the M73 request machinery — budget
//! gate, per-host concurrency limits, conditional GET (`ETag`/304), the
//! typed status mapping and the mutation path — factored into one module so
//! every new `Forge` provider rides the same client.
//!
//! [`crate::forge_github::GithubForge`] predates the split and keeps its
//! inlined copy; new providers (M78's [`crate::forge_gitlab::GitlabForge`])
//! compose this module. Guardrails pinned by M73 carry over verbatim:
//! **A1** every call honours a timeout, **A2** the branch is always a
//! parameter, **A3** a 304 costs no budget.
//!
//! Forbidden semantics differ per vendor: GitLab answers 403 for
//! scope/permission gaps (the re-run and auto-merge verbs need the
//! `api` scope), so the shared transport maps 403 → [`ForgeError::Auth`]
//! and 429 → [`ForgeError::RateLimit`] (with `Retry-After`), the inverse of
//! GitHub's secondary-rate-limit heuristic.

use crate::forge::ForgeError;
use crate::forge_github::ForgeConfig;
use crate::vault::{CredentialSource, ResolvedCredential};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// How a bearer credential rides the wire (M78 T1: GitLab answers
/// `PRIVATE-TOKEN` for personal access tokens and `Authorization: Bearer`
/// for OAuth/device-flow tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenHeader {
    /// GitLab personal access tokens (`PRIVATE-TOKEN:`).
    PrivateToken,
    /// OAuth 2 bearer tokens (`Authorization: Bearer`).
    Bearer,
}

#[derive(Clone)]
struct CacheEntry {
    etag: String,
    body: Value,
}

/// The shared HTTP transport for one provider instance: base URL, optional
/// credential, `ETag` cache, request budget and per-host concurrency.
pub(crate) struct ForgeHttp {
    http: Client,
    pub(crate) base: String,
    token: Option<String>,
    header: TokenHeader,
    credential_source: Option<CredentialSource>,
    etags: Mutex<HashMap<String, CacheEntry>>,
    budget_used: AtomicU32,
    budget_window: Mutex<Vec<Instant>>,
    budget_per_hour: u32,
    budget_window_len: Duration,
    backoff: Duration,
    permits: Arc<Semaphore>,
}

impl ForgeHttp {
    /// Builds the rustls client (M73 A1 deadlines ride every request); a
    /// self-managed deployment's custom CA is added as a trust root (M78
    /// A2). The PEM is validated first — reqwest's parser accepts
    /// PEM-less input as an empty trust root, which would silently
    /// downgrade TLS verification, so garbage surfaces as a typed error
    /// instead.
    ///
    /// # Errors
    ///
    /// [`ForgeError::Protocol`] when the custom CA PEM does not carry a
    /// well-formed `CERTIFICATE` block.
    pub fn build_client(
        config: &ForgeConfig,
        custom_ca: Option<&str>,
    ) -> Result<Client, ForgeError> {
        let mut builder = Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .user_agent(concat!("context-braid/", env!("CARGO_PKG_VERSION")));
        if let Some(pem) = custom_ca {
            validate_pem_certificate(pem)?;
            let certificate = reqwest::Certificate::from_pem(pem.as_bytes())
                .map_err(|err| ForgeError::Protocol(format!("invalid custom CA PEM: {err}")))?;
            builder = builder.add_root_certificate(certificate);
        }
        builder
            .build()
            .map_err(|err| ForgeError::Protocol(format!("http client build failed: {err}")))
    }

    /// One transport over `base` with the resolved credential and header
    /// style. A client build failure degrades to the default client (the
    /// M73 convention — the request deadlines still ride the config).
    #[must_use]
    pub fn new(
        base: &str,
        config: &ForgeConfig,
        credential: Option<ResolvedCredential>,
        header: TokenHeader,
    ) -> Self {
        let http = Self::build_client(config, None).unwrap_or_default();
        let permits = Arc::new(Semaphore::new(config.max_concurrency));
        let (token, credential_source) = credential.map_or((None, None), |resolved| {
            (Some(resolved.token.clone()), Some(resolved.source))
        });
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            token,
            header,
            credential_source,
            etags: Mutex::new(HashMap::new()),
            budget_used: AtomicU32::new(0),
            budget_window: Mutex::new(Vec::new()),
            budget_per_hour: config.budget_per_hour,
            budget_window_len: Duration::from_secs(3600),
            backoff: config.backoff,
            permits,
        }
    }

    /// One transport whose rustls client trusts an additional custom CA
    /// root (M78 A2). The PEM parse surfaces as a typed error, never a
    /// silently downgraded client.
    ///
    /// # Errors
    ///
    /// [`ForgeError::Protocol`] when the custom CA PEM does not parse.
    pub fn new_with_client(
        base: &str,
        config: &ForgeConfig,
        credential: Option<ResolvedCredential>,
        header: TokenHeader,
        custom_ca: Option<&str>,
    ) -> Result<Self, ForgeError> {
        let http = Self::build_client(config, custom_ca)?;
        let permits = Arc::new(Semaphore::new(config.max_concurrency));
        let (token, credential_source) = credential.map_or((None, None), |resolved| {
            (Some(resolved.token.clone()), Some(resolved.source))
        });
        Ok(Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            token,
            header,
            credential_source,
            etags: Mutex::new(HashMap::new()),
            budget_used: AtomicU32::new(0),
            budget_window: Mutex::new(Vec::new()),
            budget_per_hour: config.budget_per_hour,
            budget_window_len: Duration::from_secs(3600),
            backoff: config.backoff,
            permits,
        })
    }

    /// Requests consumed within the current budget window (M73 A3
    /// evidence).
    #[must_use]
    pub fn budget_used(&self) -> u32 {
        self.budget_used.load(Ordering::Relaxed)
    }

    /// The credential this transport resolves (M74 T4 evidence): token plus
    /// its chain source, or `None`.
    #[must_use]
    pub fn resolved_credential(&self) -> Option<ResolvedCredential> {
        self.token.as_ref().map(|token| ResolvedCredential {
            token: token.clone(),
            source: self
                .credential_source
                .unwrap_or(CredentialSource::EnvVar("GITLAB_TOKEN")),
        })
    }

    /// Pre-send gate (M73 A3): a full window refuses before another
    /// request leaves, without recording consumption.
    pub fn check_budget(&self) -> Result<(), ForgeError> {
        let window = self
            .budget_window
            .lock()
            .map_err(|_| ForgeError::Protocol("budget lock poisoned".into()))?;
        let now = Instant::now();
        let live = window
            .iter()
            .filter(|at| now.duration_since(**at) < self.budget_window_len)
            .count();
        if live >= usize::try_from(self.budget_per_hour).unwrap_or(usize::MAX) {
            return Err(ForgeError::RateLimit {
                retry_after_secs: None,
            });
        }
        Ok(())
    }

    /// Records one consumed request (M73 A3: a 304 never records).
    pub fn record_usage(&self) {
        if let Ok(mut window) = self.budget_window.lock() {
            window.push(Instant::now());
        }
        self.budget_used.fetch_add(1, Ordering::Relaxed);
    }

    fn cached(&self, url: &str) -> Option<CacheEntry> {
        self.etags.lock().ok()?.get(url).cloned()
    }

    fn store_cache(&self, url: &str, etag: String, body: Value) {
        if let Ok(mut cache) = self.etags.lock() {
            if cache.len() > 256 {
                cache.clear(); // INV-13: bounded cache, full reset is safe
            }
            cache.insert(url.to_string(), CacheEntry { etag, body });
        }
    }

    fn auth_headers(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match (&self.token, self.header) {
            (Some(token), TokenHeader::PrivateToken) => {
                request.header("PRIVATE-TOKEN", token.as_str())
            }
            (Some(token), TokenHeader::Bearer) => request.bearer_auth(token),
            (None, _) => request,
        }
    }

    /// One conditional GET with the M73 one-backoff secondary-rate-limit
    /// retry (the 403 → [`ForgeError::Auth`] mapping leaves the retry for
    /// genuine 429s, which [`Self::raw_get`] surfaces directly).
    pub async fn get(&self, path: &str) -> Result<Value, ForgeError> {
        let url = format!("{}{}", self.base, path);
        self.check_budget()?;
        match self.raw_get(&url).await {
            Ok(body) => Ok(body),
            Err(ForgeError::RateLimit {
                retry_after_secs: None,
            }) => {
                tokio::time::sleep(self.backoff).await;
                self.check_budget()?;
                self.raw_get(&url).await
            }
            Err(err) => Err(err),
        }
    }

    /// The single conditional request: the parsed body on 2xx/304 (a 304
    /// always finds its cache — the `If-None-Match` header is only sent
    /// when one exists).
    pub async fn raw_get(&self, url: &str) -> Result<Value, ForgeError> {
        let cached = self.cached(url);
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ForgeError::Protocol("concurrency semaphore closed".into()))?;
        let mut request = self.http.get(url);
        if let Some(entry) = &cached {
            request = request.header(reqwest::header::IF_NONE_MATCH, entry.etag.clone());
        }
        let response = self.auth_headers(request).send().await.map_err(|err| {
            if err.is_timeout() {
                ForgeError::Timeout
            } else {
                ForgeError::Network(err.to_string())
            }
        })?;
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED {
            drop(permit);
            return cached
                .map(|entry| entry.body)
                .ok_or_else(|| ForgeError::Protocol("304 without a cached body".into()));
        }
        self.record_usage();
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map_or_else(String::new, str::to_string);
        let outcome = match status {
            StatusCode::OK => {
                let body: Value = response
                    .json()
                    .await
                    .map_err(|err| ForgeError::Protocol(err.to_string()))?;
                if !etag.is_empty() {
                    self.store_cache(url, etag, body.clone());
                }
                Some(body)
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(ForgeError::Auth),
            StatusCode::NOT_FOUND => return Err(ForgeError::NotFound(url.to_string())),
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(ForgeError::RateLimit {
                    retry_after_secs: retry_after(&response),
                });
            }
            _ => return Err(ForgeError::Network(format!("unexpected status {status}"))),
        };
        drop(permit);
        outcome.ok_or_else(|| ForgeError::Protocol("200 without a body".into()))
    }

    /// One mutation request: budget gate → concurrency permit → credential
    /// → JSON body → typed status mapping. 403 maps to
    /// [`ForgeError::Auth`] (GitLab answers it for scope and permission
    /// gaps — the caller renders one actionable re-auth signal).
    ///
    /// # Errors
    ///
    /// [`ForgeError`] variants per the status taxonomy; a success body may
    /// be empty, which parses as `null`.
    pub async fn mutate(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, ForgeError> {
        let url = format!("{}{}", self.base, path);
        self.check_budget()?;
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ForgeError::Protocol("concurrency semaphore closed".into()))?;
        let response = self
            .auth_headers(self.http.request(method, &url))
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                if err.is_timeout() {
                    ForgeError::Timeout
                } else {
                    ForgeError::Network(err.to_string())
                }
            })?;
        let status = response.status();
        self.record_usage();
        let outcome = if status.is_success() {
            let text = response
                .text()
                .await
                .map_err(|err| ForgeError::Protocol(err.to_string()))?;
            Some(if text.trim().is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).map_err(|err| ForgeError::Protocol(err.to_string()))?
            })
        } else {
            return Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ForgeError::Auth,
                StatusCode::NOT_FOUND => ForgeError::NotFound(url.clone()),
                StatusCode::TOO_MANY_REQUESTS => ForgeError::RateLimit {
                    retry_after_secs: retry_after(&response),
                },
                _ => ForgeError::Network(format!("unexpected status {status}")),
            });
        };
        drop(permit);
        outcome.ok_or_else(|| ForgeError::Protocol("success without a body".into()))
    }
}

/// Validates the shape of a PEM `CERTIFICATE` block (M78 A2): at least one
/// block whose body is base64-shaped. reqwest's parser alone accepts
/// PEM-less bytes as an empty trust root — a silently downgraded client —
/// so the validation runs before the parse.
fn validate_pem_certificate(pem: &str) -> Result<(), ForgeError> {
    let well_formed = pem
        .split("-----BEGIN CERTIFICATE-----")
        .skip(1)
        .any(|block| {
            let body = block
                .split("-----END CERTIFICATE-----")
                .next()
                .unwrap_or("");
            let stripped: String = body.lines().map(str::trim).collect::<Vec<&str>>().join("");
            stripped.len() >= 32
                && stripped.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/' || byte == b'='
                })
        });
    if well_formed {
        Ok(())
    } else {
        Err(ForgeError::Protocol(
            "invalid custom CA PEM: no CERTIFICATE block found".into(),
        ))
    }
}

/// The `Retry-After` header value in seconds (M73 T2).
fn retry_after(response: &reqwest::Response) -> Option<u64> {
    let raw = response.headers().get(reqwest::header::RETRY_AFTER)?;
    let text = raw.to_str().ok()?;
    u64::from_str(text.trim()).ok()
}

/// Re-exported here so both providers share the M77 timestamp parser
/// (the GitLab mapping imports it from the shared transport module).
/// Parses an RFC 3339 UTC timestamp (`2026-12-07T09:30:00Z`) into epoch
/// milliseconds (M77 T2): the pure days-from-civil conversion, no
/// dependencies, total on input — `None` for anything the forge answers
/// that is not a well-formed UTC timestamp.
#[must_use]
pub fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let rest = raw.strip_suffix('Z').or_else(|| raw.strip_suffix('z'))?;
    let (date, time) = rest.split_once('T')?;
    let (year, month_day) = date.split_once('-')?;
    let (month, day) = month_day.split_once('-')?;
    let (hour, minute_second) = time.split_once(':')?;
    let (minute, second) = minute_second.split_once(':')?;
    let (second, millis) = match second.split_once('.') {
        Some((secs, fraction)) => {
            let fraction = fraction.trim_end_matches('Z');
            let millis_text = format!("{fraction:0<3}");
            let millis: i64 = millis_text.get(0..3)?.parse().ok()?;
            (secs, millis)
        }
        None => (second, 0),
    };
    let year: i64 = year.parse().ok()?;
    let month: u32 = month.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    let hour: i64 = hour.parse().ok()?;
    let minute: i64 = minute.parse().ok()?;
    let second: i64 = second.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days-from-civil (Howard Hinnant's algorithm): valid for the whole
    // RFC 3339 range, leap years included.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + {
        // The day-of-era offset for the month, March = 0.
        let m = i64::from(month);
        let adjusted = if m > 2 { m - 3 } else { m + 9 };
        (153 * adjusted + 2) / 5
    };
    let days = era * 146_097 + doe + i64::from(day) - 1;
    // The civil-epoch → Unix-epoch offset (1970-01-01 = civil day 719 468).
    let unix_days = days - 719_468;
    let seconds = unix_days * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(seconds * 1_000 + millis)
}
