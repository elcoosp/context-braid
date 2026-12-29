//! The daemon-assisted artifact fetch (M48 T3, `docs/milestones/M48.md`):
//! the transport the Safari capability profile degrades to when the
//! browser ships no `downloads` API.
//!
//! > **T3.** Implement ZIP handling via content-script-triggered downloads
//! > or daemon-assisted fetch with the user's consent; document limitations.
//!
//! The extension sends `artifact.zip_fetch` over the M51 ack link; this
//! module owns the peer-side truth so the extension's gates are
//! convenience, never the boundary:
//!
//! - **Consent** — the daemon-owned `auto_download_zip` config flag (M108)
//!   gates every fetch; off by default (INV-08: zero egress by default).
//! - **Allow-list** — the URL must be https, carry no userinfo and resolve
//!   under the requested platform's registry hosts (H-044 suffix
//!   semantics, the generated `PLATFORMS` table — one source of truth).
//! - **The M133 pipeline** — the fetch rides the one `DownloadManager`
//!   (streaming `.part`, byte budgets, incremental SHA-256, the M134
//!   inspection gate, quarantine, atomic rename — INV-06/INV-11/INV-12).
//! - **Exactly-once** — a bounded ledger keyed by
//!   `(platform, conversation, artifact)` (INV-14): a redelivered request
//!   after a daemon restart declines with `AlreadyFetched` instead of
//!   re-downloading (INV-13: oldest entries evicted).
//!
//! A decline is a *result* (`ZipFetchDecline`), never a fabricated success
//! or a bare error (INV-15: honest state) — only a malformed request
//! (unparseable URL, oversized fields) is the coded `E3004` error.

use crate::download::{DownloadManager, DownloadRequest, HttpSource};
use crate::drop_inbox::{drop_pre_rename_check, is_zip_magic};
use anyhow::{Context, Result};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{
    MAX_ZIP_FETCH_FIELD_LEN, ZipFetchDecline, ZipFetchParams, ZipFetchReceipt, ZipFetchResult,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{debug, info};

/// The per-entry byte cap (INV-13; the audited 512 MiB release cap).
const DEFAULT_MAX_ENTRY_MIB: u64 = 512;

/// The ledger bound (INV-13): at most this many receipts remembered;
/// oldest evicted first.
const SEEN_CAP: usize = 256;

/// One allowed fetch plan (the gate's output): everything the download
/// pass needs, already validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipFetchPlan {
    /// The validated URL (https, registry-host).
    pub url: String,
    /// The platform id the host resolved under.
    pub platform_id: String,
    /// The naming-template display name (`{repo}--…` drives the M133 T2
    /// label; the artifact lands as `{platform}--{ts}--{hash}.zip`).
    pub display_name: String,
    /// The ledger key (`platform|conversation|artifact`).
    pub key: String,
}

/// The gate's verdict: allowed, or the honest decline reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipFetchGate {
    /// Fetch it.
    Allowed(ZipFetchPlan),
    /// Decline with the plan-pinned reason (INV-15).
    Declined(ZipFetchDecline),
}

/// Evaluates one fetch request against the consent flag and the registry
/// allow-list (pure — the hot path the bench drives).
///
/// # Errors
///
/// Returns the coded `E3004` validation error for a malformed request: an
/// unparseable URL, a non-https scheme, embedded userinfo, or a field
/// beyond the `MAX_ZIP_FETCH_FIELD_LEN` budget (INV-10 — rejected
/// wholesale before any policy runs).
pub fn evaluate_zip_fetch(params: &ZipFetchParams, consent: bool) -> Result<ZipFetchGate> {
    let coded =
        |detail: String| anyhow::Error::new(CodedError::new(ErrorCode::ParamsInvalid, detail));
    if !params.fields_bounded() {
        return Err(coded(format!(
            "artifact.zip_fetch carries a field beyond the bounded schema (max {MAX_ZIP_FETCH_FIELD_LEN} chars per field)"
        )));
    }
    let url = params.url.trim();
    let parsed = reqwest::Url::parse(url)
        .map_err(|err| coded(format!("artifact.zip_fetch url is not parseable ({err})")))?;
    if parsed.scheme() != "https" {
        return Err(coded(format!(
            "artifact.zip_fetch url must be https, got {}",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(coded(
            "artifact.zip_fetch url must not embed credentials".to_string(),
        ));
    }
    if !consent {
        return Ok(ZipFetchGate::Declined(ZipFetchDecline::ConsentDisabled));
    }
    let host = parsed.host_str().unwrap_or_default().to_lowercase();
    let Some(platform) = braid_platform::platform_registry::platform_for_host(&host) else {
        return Ok(ZipFetchGate::Declined(ZipFetchDecline::UnknownPlatform));
    };
    if platform.id != params.platform_id {
        // The request's declared platform must be the one the host resolves
        // to — a mismatched declaration is exactly the spoofing shape the
        // allow-list exists to refuse (INV-11: untrusted labels are data).
        return Ok(ZipFetchGate::Declined(ZipFetchDecline::HostNotAllowed));
    }
    Ok(ZipFetchGate::Allowed(ZipFetchPlan {
        url: url.to_string(),
        platform_id: platform.id.to_string(),
        display_name: format!("{}--artifact.zip", platform.id),
        key: format!(
            "{}|{}|{}",
            params.platform_id.trim().to_lowercase(),
            params.conversation_id.trim().to_lowercase(),
            if params.artifact_id.trim().is_empty() {
                url.to_lowercase()
            } else {
                params.artifact_id.trim().to_lowercase()
            }
        ),
    }))
}

/// The bounded exactly-once ledger (INV-14, INV-13): the receipts of the
/// artifacts this daemon already fetched, keyed by the capture key.
#[derive(Default)]
pub struct ZipFetchLedger {
    entries: VecDeque<(String, ZipFetchReceipt)>,
}

impl ZipFetchLedger {
    /// The receipt for `key`, when this daemon already fetched it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<ZipFetchReceipt> {
        self.entries
            .iter()
            .find(|(seen, _)| seen == key)
            .map(|(_, receipt)| receipt.clone())
    }

    /// Records one landed receipt; the oldest entry evicts at the cap.
    pub fn record(&mut self, key: &str, receipt: ZipFetchReceipt) {
        while self.entries.len() >= SEEN_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back((key.to_string(), receipt));
    }

    /// How many receipts the ledger holds (the soak/observability probe).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ledger is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The daemon-assisted fetch service (M48 T3): the gate + the M133
/// `DownloadManager` pipeline + the exactly-once ledger. Cheap to clone;
/// the ledger is shared through `Arc`.
pub struct ZipFetchService<S: HttpSource> {
    manager: DownloadManager<S>,
    downloads_dir: PathBuf,
    max_entry_bytes: u64,
    ledger: Arc<Mutex<ZipFetchLedger>>,
}

impl<S: HttpSource> ZipFetchService<S> {
    /// Builds a service over the transport seam (tests and the demo drive
    /// a deterministic source; production wires the routing source).
    ///
    /// # Errors
    ///
    /// Fails when the downloads directory cannot be created.
    pub fn new(
        source: S,
        downloads_dir: PathBuf,
        ledger: Arc<Mutex<ZipFetchLedger>>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&downloads_dir)
            .with_context(|| format!("failed to create {}", downloads_dir.display()))?;
        Ok(Self {
            manager: DownloadManager::new(source),
            downloads_dir,
            max_entry_bytes: DEFAULT_MAX_ENTRY_MIB.saturating_mul(1024 * 1024),
            ledger,
        })
    }

    /// One daemon-assisted fetch (T3): gate → ledger → download. A decline
    /// is a result; only a malformed request or a pipeline fault errors.
    ///
    /// # Errors
    ///
    /// Transport-level faults (stream broke, filesystem) bubble; policy
    /// outcomes come back as `accepted: false` results.
    pub async fn fetch(&self, params: &ZipFetchParams, consent: bool) -> Result<ZipFetchResult> {
        match evaluate_zip_fetch(params, consent)? {
            ZipFetchGate::Declined(reason) => {
                debug!(target: "zip_fetch", reason = ?reason, platform = %params.platform_id, "artifact.zip_fetch declined");
                Ok(ZipFetchResult {
                    accepted: false,
                    declined: Some(reason),
                    receipt: None,
                })
            }
            ZipFetchGate::Allowed(plan) => {
                if let Some(receipt) = self
                    .ledger
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&plan.key)
                {
                    return Ok(ZipFetchResult {
                        accepted: false,
                        declined: Some(ZipFetchDecline::AlreadyFetched),
                        receipt: Some(receipt),
                    });
                }
                let mut request = DownloadRequest::new(&plan.url, &plan.display_name);
                request.limits.max_bytes = self.max_entry_bytes;
                request.first_bytes_validator = Some(Arc::new(is_zip_magic));
                request.pre_rename_check = Some(drop_pre_rename_check(plan.display_name.clone()));
                let receipt = self
                    .manager
                    .download(&request, &self.downloads_dir)
                    .await
                    .with_context(|| format!("daemon-assisted fetch of {} failed", plan.url))?;
                let landed = ZipFetchReceipt {
                    path: receipt.path.display().to_string(),
                    sha256: receipt.sha256,
                    bytes: receipt.bytes,
                    already_present: receipt.already_present,
                };
                self.ledger
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record(&plan.key, landed.clone());
                info!(
                    target: "zip_fetch",
                    platform = %plan.platform_id,
                    bytes = landed.bytes,
                    sha256 = %landed.sha256,
                    "daemon-assisted artifact fetch landed"
                );
                Ok(ZipFetchResult {
                    accepted: true,
                    declined: None,
                    receipt: Some(landed),
                })
            }
        }
    }

    /// Where the archives land (the observability probe).
    #[must_use]
    pub fn downloads_dir(&self) -> &Path {
        &self.downloads_dir
    }
}

/// The daemon's shared ledger handle (INV-14 across connections).
#[must_use]
pub fn shared_ledger() -> Arc<Mutex<ZipFetchLedger>> {
    static LEDGER: std::sync::OnceLock<Arc<Mutex<ZipFetchLedger>>> = std::sync::OnceLock::new();
    Arc::clone(LEDGER.get_or_init(|| Arc::new(Mutex::new(ZipFetchLedger::default()))))
}

/// The daemon's shared fetch source (INV-13: one process-wide reqwest
/// client, built lazily on the first consented fetch — zero calls before
/// that). `file://` URLs ride the same routing source the Drop transports
/// use, so the whole pipeline stays one seam.
#[must_use]
pub fn shared_http_source() -> Arc<dyn HttpSource> {
    static SOURCE: std::sync::OnceLock<Arc<dyn HttpSource>> = std::sync::OnceLock::new();
    Arc::clone(SOURCE.get_or_init(|| {
        let client = reqwest::Client::new();
        Arc::new(crate::download::RoutingHttpSource::new(
            crate::download::ReqwestHttpSource::new(client),
        ))
    }))
}

#[cfg(test)]
mod tests {
    use super::evaluate_zip_fetch;
    use braid_proto::DEFAULT_PROFILE_ID;
    use braid_proto::error_codes::{CodedError, ErrorCode};
    use braid_proto::v2::{ZipFetchDecline, ZipFetchParams};

    fn params(url: &str, platform: &str) -> ZipFetchParams {
        ZipFetchParams {
            url: url.to_string(),
            platform_id: platform.to_string(),
            conversation_id: "c7f3b2a9d8e4".into(),
            artifact_id: url.to_string(),
            profile_id: DEFAULT_PROFILE_ID.into(),
        }
    }

    /// M48 T3 — the consent gate fails closed: with the daemon-owned flag
    /// off, nothing is allowed, whatever the URL looks like (INV-08).
    #[test]
    fn consent_gate_fails_closed() {
        let p = params("https://chat.z.ai/api/v1/files/report.zip", "zai");
        assert_eq!(
            evaluate_zip_fetch(&p, false).ok(),
            Some(super::ZipFetchGate::Declined(
                ZipFetchDecline::ConsentDisabled
            ))
        );
    }

    /// The registry allow-list: a declared platform host passes, a
    /// look-alike host never matches (H-044), and an undeclared host
    /// declines honestly instead of erroring.
    #[test]
    fn allow_list_is_registry_driven() {
        let good = params("https://chat.z.ai/api/v1/files/report.zip", "zai");
        assert!(matches!(
            evaluate_zip_fetch(&good, true),
            Ok(super::ZipFetchGate::Allowed(_))
        ));
        // A look-alike host resolves to no registry platform at all — the
        // honest decline is `UnknownPlatform` (the declared-id spoof shape
        // is `platform_spoof_is_refused` below, a real platform host with
        // a mismatched `platform_id`).
        let lookalike = params("https://z.ai.evil.com/report.zip", "zai");
        assert_eq!(
            evaluate_zip_fetch(&lookalike, true).ok(),
            Some(super::ZipFetchGate::Declined(
                ZipFetchDecline::UnknownPlatform
            ))
        );
        let undeclared = params("https://example.com/report.zip", "example");
        assert_eq!(
            evaluate_zip_fetch(&undeclared, true).ok(),
            Some(super::ZipFetchGate::Declined(
                ZipFetchDecline::UnknownPlatform
            ))
        );
    }

    /// A spoofed platform declaration (the URL resolves to a different
    /// registry platform than the request claims) is refused (INV-11).
    #[test]
    fn platform_spoof_is_refused() {
        let spoofed = params("https://chat.qwen.ai/files/report.zip", "zai");
        assert_eq!(
            evaluate_zip_fetch(&spoofed, true).ok(),
            Some(super::ZipFetchGate::Declined(
                ZipFetchDecline::HostNotAllowed
            ))
        );
    }

    /// Malformed requests are the coded `E3004` validation error, not a
    /// decline: non-https, credential-embedding, oversized.
    #[test]
    fn malformed_requests_are_coded_validation_errors() {
        let http = params("http://chat.z.ai/report.zip", "zai");
        let err = evaluate_zip_fetch(&http, true).expect_err("http must fail");
        let coded = err.downcast_ref::<CodedError>().expect("coded error");
        assert_eq!(coded.code, ErrorCode::ParamsInvalid);

        let userinfo = params("https://user:pass@chat.z.ai/report.zip", "zai");
        assert!(evaluate_zip_fetch(&userinfo, true).is_err());

        let garbage = params("not a url at all", "zai");
        assert!(evaluate_zip_fetch(&garbage, true).is_err());

        let oversized = params(&format!("https://chat.z.ai/{}", "a".repeat(4096)), "zai");
        assert!(evaluate_zip_fetch(&oversized, true).is_err());
    }
}
