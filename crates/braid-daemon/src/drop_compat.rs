//! The Drop compatibility suite (M157, `docs/milestones/M157.md`): a
//! versioned sandbox-capability matrix, a method selector the prompt
//! generator reads (T3), and a regression reporter that opens an issue when
//! a capability drops between matrix versions (A2).
//!
//! Plan contract:
//!
//! > **T1.** Maintain a matrix of sandbox capabilities per platform (tools
//! > available, egress rules) captured by an opt-in "probe prompt" the user
//! > can run; store results locally and in a public community-maintained file
//! > (no user data).
//! > **T2.** Contract tests using recorded capabilities; nightly maintainers'
//! > job that runs probes against test accounts where allowed by terms.
//! > **T3.** Prompt generator reads the matrix to choose the best method.
//!
//! Design decisions (recorded for review):
//!
//! - The matrix is a plain JSON document (`version` + per-platform
//!   capabilities) parsed by `serde` — total on untrusted input (INV-11).
//!   The shipped default lives in this module as a versioned constant; the
//!   community-maintained file (`docs/drop-compat/`) is the same shape.
//! - The selector answers the prompt generator's question ("which method do
//!   I render for this sandbox?") with a [`MethodChoice`]: the capability
//!   (shell/python/no-network) the platform can execute *and* the configured
//!   transport can reach. An unreachable transport degrades honestly to
//!   no-network (INV-15) rather than rendering a prompt that cannot land.
//! - The regression reporter is a trait ([`RegressionReporter`]) so tests
//!   drive a recording fake and the nightly canary wires a GitHub-issue
//!   reporter over the existing [`DropHttp`](crate::drop_transport::DropHttp)
//!   seam (no new network destination — INV-08).

use crate::drop_prompt::DropCapability;
use crate::drop_transport::{DropSettings, github_headers};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::Mutex;

/// The versioned sandbox-capability matrix (M157 T1/A1): one row per
/// supported platform recording the tools it offers and the egress it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SandboxCapabilityMatrix {
    /// The matrix document version (bumped on every change; the regression
    /// reporter carries `from_version`/`to_version`).
    #[serde(default)]
    pub version: u32,
    /// The per-platform capability rows.
    #[serde(default)]
    pub platforms: Vec<SandboxPlatform>,
}

/// One platform's sandbox capabilities (M157 T1): the tools available and the
/// egress rules the selector and the regression detector read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPlatform {
    /// The platform id (`codex-cli`, `claude-code-web`, …).
    pub platform: String,
    /// Whether any HTTPS egress exists at all.
    #[serde(default)]
    pub https_egress: bool,
    /// Whether `api.github.com` is reachable (the GitHub transports).
    #[serde(default)]
    pub can_reach_github: bool,
    /// Whether arbitrary HTTPS endpoints are reachable (the relay and S3
    /// transports, which hit user-configured destinations).
    #[serde(default)]
    pub can_reach_arbitrary_https: bool,
    /// Whether a shell is available (the shell template: `zip`/`sha256sum`).
    #[serde(default)]
    pub has_shell: bool,
    /// Whether only Python is available (the python template).
    #[serde(default)]
    pub has_python: bool,
}

impl SandboxPlatform {
    /// Whether the platform can execute a capability's template (T3).
    #[must_use]
    pub fn supports_capability(&self, capability: DropCapability) -> bool {
        match capability {
            DropCapability::Shell => self.has_shell,
            DropCapability::Python => self.has_python,
            DropCapability::NoNetwork => true,
        }
    }

    /// Whether the platform can reach a transport's destination (T3): GitHub
    /// transports need `can_reach_github`; the relay and S3 transports need
    /// `can_reach_arbitrary_https`; the folder transport is always reachable.
    #[must_use]
    pub fn supports_transport(&self, kind: &str) -> bool {
        match kind {
            "github_release" | "github_repo" => self.can_reach_github,
            "relay" | "s3" => self.can_reach_arbitrary_https,
            "folder" => true,
            _ => false,
        }
    }

    /// The capabilities the platform can execute, best-first (T3).
    #[must_use]
    pub fn supported_capabilities(&self) -> Vec<DropCapability> {
        let mut caps = Vec::new();
        if self.has_shell {
            caps.push(DropCapability::Shell);
        }
        if self.has_python {
            caps.push(DropCapability::Python);
        }
        caps.push(DropCapability::NoNetwork);
        caps
    }
}

/// The shipped default matrix (versioned) — the documented baseline
/// (`docs/drop-compat/` carries the same shape for the community file).
const DEFAULT_MATRIX_JSON: &str = r#"{
  "version": 1,
  "platforms": [
    {"platform":"codex-cli","https_egress":true,"can_reach_github":true,"can_reach_arbitrary_https":true,"has_shell":true,"has_python":true},
    {"platform":"python-only-sandbox","https_egress":true,"can_reach_github":false,"can_reach_arbitrary_https":true,"has_shell":false,"has_python":true},
    {"platform":"claude-code-web","https_egress":true,"can_reach_github":false,"can_reach_arbitrary_https":true,"has_shell":false,"has_python":false},
    {"platform":"locked-sandbox","https_egress":false,"can_reach_github":false,"can_reach_arbitrary_https":false,"has_shell":false,"has_python":false}
  ]
}"#;

/// The permissive fallback for an unknown platform (the honest default:
/// assume the sandbox can do everything until the matrix records otherwise —
/// never silently deny a method the platform may support, INV-15).
fn permissive_fallback() -> SandboxPlatform {
    SandboxPlatform {
        platform: String::new(),
        https_egress: true,
        can_reach_github: true,
        can_reach_arbitrary_https: true,
        has_shell: true,
        has_python: true,
    }
}

impl SandboxCapabilityMatrix {
    /// Parses a matrix document (total on untrusted input — INV-11).
    ///
    /// # Errors
    ///
    /// Fails on malformed JSON.
    pub fn parse(json: &str) -> Result<Self> {
        serde_json::from_str(json).context("the sandbox capability matrix is not valid JSON")
    }

    /// The shipped default matrix (versioned).
    #[must_use]
    pub fn default_matrix() -> Self {
        Self::parse(DEFAULT_MATRIX_JSON).unwrap_or_default()
    }

    /// Finds one platform's row by id.
    #[must_use]
    pub fn find(&self, platform: &str) -> Option<&SandboxPlatform> {
        self.platforms.iter().find(|row| row.platform == platform)
    }

    /// Finds one platform's row by id (mutable — used by the regression
    /// detector's tests and the matrix editor).
    pub fn find_mut(&mut self, platform: &str) -> Option<&mut SandboxPlatform> {
        self.platforms
            .iter_mut()
            .find(|row| row.platform == platform)
    }
}

/// One selector decision (T3): the capability the prompt renders, the
/// transport it rides, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodChoice {
    /// The capability the prompt generator renders (`shell`/`python`/
    /// `no-network`).
    pub capability: DropCapability,
    /// The configured transport kind the prompt rides.
    pub transport_kind: &'static str,
    /// Why this method (the degradation note when a transport is unreachable).
    pub rationale: String,
}

/// T3 — the method selector the prompt generator reads. The trait lets tests
/// drive a fixed decision and the daemon wire the matrix-driven impl.
pub trait DropMethodSelector: Send + Sync {
    /// Selects the method for `platform` given the configured `settings`.
    fn select(
        &self,
        matrix: &SandboxCapabilityMatrix,
        settings: &DropSettings,
        platform: &str,
    ) -> MethodChoice;
}

/// The matrix-driven selector (T3).
pub struct MatrixMethodSelector;

impl MatrixMethodSelector {
    /// Builds the selector (stateless — the matrix is passed per call).
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Default for MatrixMethodSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl DropMethodSelector for MatrixMethodSelector {
    fn select(
        &self,
        matrix: &SandboxCapabilityMatrix,
        settings: &DropSettings,
        platform: &str,
    ) -> MethodChoice {
        let fallback = permissive_fallback();
        let caps = matrix.find(platform).unwrap_or(&fallback);
        let transport_kind = settings.kind();
        let supports_transport = caps.supports_transport(transport_kind);
        let capability = best_capability(caps, supports_transport);
        let rationale = if supports_transport {
            format!("capability {capability:?} on {platform}; transport {transport_kind} reachable")
        } else {
            format!(
                "transport {transport_kind} not reachable from {platform} — delivering to the watched folder (no-network, INV-15)"
            )
        };
        MethodChoice {
            capability,
            transport_kind,
            rationale,
        }
    }
}

/// T3 — the seam `drop_prompt::render_prompt` consults: the capability for
/// `platform` given the configured `settings`. An unreachable transport
/// degrades to [`DropCapability::NoNetwork`].
#[must_use]
pub fn select_capability(
    matrix: &SandboxCapabilityMatrix,
    settings: &DropSettings,
    platform: &str,
) -> DropCapability {
    let fallback = permissive_fallback();
    let caps = matrix.find(platform).unwrap_or(&fallback);
    best_capability(caps, caps.supports_transport(settings.kind()))
}

/// The best executable capability for `caps`, gated by transport reachability.
fn best_capability(caps: &SandboxPlatform, supports_transport: bool) -> DropCapability {
    if !supports_transport {
        return DropCapability::NoNetwork;
    }
    if caps.has_shell {
        DropCapability::Shell
    } else if caps.has_python {
        DropCapability::Python
    } else {
        DropCapability::NoNetwork
    }
}

/// One detected regression (A2): the capabilities/transports a platform lost
/// between two matrix versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityRegression {
    /// The platform id.
    pub platform: String,
    /// The capabilities the platform could execute before but not after.
    pub lost_capabilities: Vec<DropCapability>,
    /// The transports the platform could reach before but not after.
    pub lost_transports: Vec<String>,
    /// The previous matrix version.
    pub from_version: u32,
    /// The current matrix version.
    pub to_version: u32,
}

/// M157 A2 — detects the regressions between two matrix versions: for each
/// platform present in both, the capabilities and transports it lost.
#[must_use]
pub fn detect_regressions(
    previous: &SandboxCapabilityMatrix,
    current: &SandboxCapabilityMatrix,
) -> Vec<CapabilityRegression> {
    let mut regressions = Vec::new();
    for prev in &previous.platforms {
        let Some(curr) = current.find(&prev.platform) else {
            continue;
        };
        let lost_capabilities: Vec<DropCapability> = prev
            .supported_capabilities()
            .into_iter()
            .filter(|cap| !curr.supports_capability(*cap))
            .collect();
        let lost_transports: Vec<String> =
            ["github_release", "github_repo", "relay", "s3", "folder"]
                .into_iter()
                .filter(|kind| prev.supports_transport(kind) && !curr.supports_transport(kind))
                .map(String::from)
                .collect();
        if !lost_capabilities.is_empty() || !lost_transports.is_empty() {
            regressions.push(CapabilityRegression {
                platform: prev.platform.clone(),
                lost_capabilities,
                lost_transports,
                from_version: previous.version,
                to_version: current.version,
            });
        }
    }
    regressions
}

/// M157 A2 — the regression reporter: opens an issue when a capability drops.
/// The trait lets tests drive a recording fake and the nightly canary wire a
/// GitHub-issue reporter over the `DropHttp` seam (no new network
/// destination — INV-08).
#[async_trait::async_trait]
pub trait RegressionReporter: Send + Sync {
    /// Reports one regression.
    ///
    /// # Errors
    ///
    /// Bubbles transport or forge failures (a broken report is an error,
    /// never a silent "all clear").
    async fn report_regression(&self, regression: &CapabilityRegression) -> Result<()>;
}

/// A recording reporter (tests): captures every regression in order.
pub struct RecordingReporter {
    reports: Mutex<Vec<CapabilityRegression>>,
}

impl RecordingReporter {
    /// Builds an empty recorder.
    #[must_use]
    pub fn new() -> Self {
        Self {
            reports: Mutex::new(Vec::new()),
        }
    }

    /// The recorded regressions (in arrival order).
    #[must_use]
    pub fn reports(&self) -> Vec<CapabilityRegression> {
        match self.reports.lock() {
            Ok(reports) => reports.clone(),
            Err(_) => Vec::new(),
        }
    }
}

impl Default for RecordingReporter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl RegressionReporter for RecordingReporter {
    async fn report_regression(&self, regression: &CapabilityRegression) -> Result<()> {
        self.reports
            .lock()
            .map_err(|_| anyhow!("the regression recorder is poisoned"))?
            .push(regression.clone());
        Ok(())
    }
}

/// M157 A2 — the GitHub-issue reporter: opens an issue on the configured drop
/// repo over the `DropHttp` seam (deterministic fakes in tests; the nightly
/// canary wires the daemon's shared client).
pub struct GithubIssueReporter {
    http: Arc<dyn crate::drop_transport::DropHttp>,
    repo: String,
    bearer: String,
}

impl GithubIssueReporter {
    /// Builds the reporter over the shared HTTP seam.
    #[must_use]
    pub fn new(
        http: Arc<dyn crate::drop_transport::DropHttp>,
        repo: String,
        bearer: String,
    ) -> Self {
        Self { http, repo, bearer }
    }
}

#[async_trait::async_trait]
impl RegressionReporter for GithubIssueReporter {
    async fn report_regression(&self, regression: &CapabilityRegression) -> Result<()> {
        let url = format!(
            "https://api.github.com/repos/{}/issues",
            self.repo.trim().trim_start_matches('/')
        );
        let lost_caps = regression
            .lost_capabilities
            .iter()
            .map(|cap| format!("{cap:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let title = format!(
            "Drop compat regression: {} lost capabilities (matrix v{}→v{})",
            regression.platform, regression.from_version, regression.to_version
        );
        let body = format!(
            "A sandbox capability regression was detected during the M157 compat sweep.\n\n\
             Platform: {}\n\
             Lost capabilities: {}\n\
             Lost transports: {}\n\
             Matrix version: v{} → v{}\n\n\
             Update the matrix (`docs/drop-compat/`) or the adapter to restore the method.",
            regression.platform,
            lost_caps,
            regression.lost_transports.join(", "),
            regression.from_version,
            regression.to_version,
        );
        let payload = serde_json::json!({
            "title": title,
            "body": body,
            "labels": ["drop-compat", "regression"],
        });
        let body_bytes =
            serde_json::to_vec(&payload).context("the regression issue payload encode failed")?;
        let response = self
            .http
            .request(
                "POST",
                &url,
                &github_headers(&self.bearer, "application/vnd.github+json"),
                Some(body_bytes),
            )
            .await
            .context("the regression issue POST failed")?;
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!(
                "the regression issue POST was refused (HTTP {})",
                response.status
            ));
        }
        Ok(())
    }
}

/// M157 T1 — the opt-in capability probe prompt the user runs to capture a
/// platform's profile for the matrix. The output is pasted into the
/// community-maintained file (no user data — only the sandbox's capability
/// fingerprint).
#[must_use]
pub fn capability_probe_prompt() -> &'static str {
    "# ContextBraid Drop compat probe (M157 T1)\n\
     # Run this inside the agent sandbox and paste the printed profile into\n\
     # docs/drop-compat/matrix.json (the community-maintained file).\n\
     set -euo pipefail\n\
     echo 'platform: <name this sandbox>'\n\
     command -v zip >/dev/null 2>&1 && echo 'has_shell: true' || echo 'has_shell: false'\n\
     command -v python3 >/dev/null 2>&1 && echo 'has_python: true' || echo 'has_python: false'\n\
     curl -fsS -o /dev/null -w 'can_reach_github: %{http_code}\\n' https://api.github.com || echo 'can_reach_github: false'\n\
     curl -fsS -o /dev/null -w 'can_reach_arbitrary_https: %{http_code}\\n' https://example.com || echo 'can_reach_arbitrary_https: false'\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shipped default matrix parses and is versioned.
    #[test]
    fn the_default_matrix_parses_and_is_versioned() {
        let matrix = SandboxCapabilityMatrix::default_matrix();
        assert_eq!(matrix.version, 1);
        assert!(matrix.find("codex-cli").is_some());
    }

    /// A platform's supported capabilities are best-first.
    #[test]
    fn supported_capabilities_are_best_first() {
        let platform = SandboxPlatform {
            platform: "test".into(),
            https_egress: true,
            can_reach_github: true,
            can_reach_arbitrary_https: true,
            has_shell: true,
            has_python: true,
        };
        assert_eq!(
            platform.supported_capabilities(),
            vec![
                DropCapability::Shell,
                DropCapability::Python,
                DropCapability::NoNetwork
            ]
        );
    }
}
