//! M157 conformance tests — the Drop compatibility suite
//! (`docs/milestones/M157.md`): the versioned sandbox-capability matrix,
//! the method selector the prompt generator reads, and the regression
//! reporter that opens an issue when a capability drops.
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M157.md`
//! (ROADMAP.md §7 Phase E). The plan lines each test pins are cited in its
//! doc comment so reviewers can verify plan-fidelity:
//!
//! - **M157 A1** — "Matrix is versioned, documented and drives template
//!   selection." (see `matrix_is_versioned_and_drives_template_selection`)
//! - **M157 A2** — "A capability regression opens an issue automatically."
//!   (see `a_capability_regression_is_reported`,
//!   `a_regression_opens_a_github_issue_automatically`)
//! - **M157 T3** — "Prompt generator reads the matrix to choose the best
//!   method." (see `the_prompt_generator_reads_the_matrix_to_choose_a_method`)

use braid_daemon::drop_compat::{
    CapabilityRegression, DropMethodSelector, GithubIssueReporter, MatrixMethodSelector,
    RecordingReporter, RegressionReporter, SandboxCapabilityMatrix, detect_regressions,
    select_capability,
};
use braid_daemon::drop_prompt::DropCapability;
use braid_daemon::drop_transport::{DropHttp, DropHttpResponse, DropSettings};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// The matrix pins the documented capability per platform; the selector
/// drives the template the prompt generator renders (A1/T3).
#[test]
fn matrix_is_versioned_and_drives_template_selection() {
    let matrix = SandboxCapabilityMatrix::default_matrix();
    assert!(
        matrix.version >= 1,
        "A1: the matrix carries a version (got {})",
        matrix.version
    );
    assert!(
        matrix.find("codex-cli").is_some(),
        "A1: the matrix documents the codex-cli platform"
    );

    let selector = MatrixMethodSelector::new();
    // A shell-capable sandbox that can reach GitHub: the shell template.
    let github = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    let shell_choice = selector.select(&matrix, &github, "codex-cli");
    assert_eq!(
        shell_choice.capability,
        DropCapability::Shell,
        "A1: a shell+GitHub sandbox selects the shell template"
    );

    // A locked-down sandbox with no egress and no shell: the no-network
    // template (the deliverable lands in the watched folder).
    let folder = DropSettings::Folder {
        root: "/tmp/drops".into(),
        delete_consumed: true,
    };
    let nonet_choice = selector.select(&matrix, &folder, "locked-sandbox");
    assert_eq!(
        nonet_choice.capability,
        DropCapability::NoNetwork,
        "A1: a locked-down sandbox selects the no-network template"
    );
}

/// M157 T3 — "Prompt generator reads the matrix to choose the best method":
/// `select_capability` is the seam `drop_prompt::render_prompt` consults.
#[test]
fn the_prompt_generator_reads_the_matrix_to_choose_a_method() {
    let matrix = SandboxCapabilityMatrix::default_matrix();

    // codex-cli: shell + GitHub → shell method on the github transport.
    let github = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    assert_eq!(
        select_capability(&matrix, &github, "codex-cli"),
        DropCapability::Shell,
    );

    // python-only sandbox + relay (arbitrary HTTPS reachable): python method.
    let relay = DropSettings::Relay {
        endpoint: "https://relay.example.test".into(),
        read_key: "a1b2c3d4".into(),
        upload_secret: b"secret".to_vec(),
    };
    assert_eq!(
        select_capability(&matrix, &relay, "python-only-sandbox"),
        DropCapability::Python,
        "T3: a python-only sandbox that can reach the relay selects the python method"
    );

    // A sandbox that cannot reach GitHub: even with a shell, a github_release
    // drop degrades to no-network (the upload cannot land — honest state).
    assert_eq!(
        select_capability(&matrix, &github, "python-only-sandbox"),
        DropCapability::NoNetwork,
        "T3: an unreachable transport degrades to no-network (INV-15)"
    );
}

/// M157 A2 — "A capability regression opens an issue automatically": a
/// platform that loses a capability between two matrix versions is detected,
/// and the recording reporter captures it.
#[tokio::test]
async fn a_capability_regression_is_reported() -> anyhow::Result<()> {
    let previous = SandboxCapabilityMatrix::default_matrix();
    // The current matrix drops `has_shell` on codex-cli (a regression).
    let mut current = previous.clone();
    if let Some(platform) = current.find_mut("codex-cli") {
        platform.has_shell = false;
    }
    let regressions = detect_regressions(&previous, &current);
    assert_eq!(
        regressions.len(),
        1,
        "A2: exactly one regression is detected (codex-cli lost the shell)"
    );
    let regression = &regressions[0];
    assert_eq!(regression.platform, "codex-cli");
    assert!(
        regression
            .lost_capabilities
            .contains(&DropCapability::Shell),
        "A2: the lost shell capability is named"
    );

    let reporter = RecordingReporter::new();
    reporter.report_regression(regression).await?;
    assert_eq!(
        reporter.reports().len(),
        1,
        "A2: the regression is reported"
    );
    Ok(())
}

/// A scripted `DropHttp` recording one request (the GitHub issue POST).
#[derive(Default)]
struct RecordingHttp {
    request: Mutex<Option<RecordedRequest>>,
    calls: AtomicUsize,
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    url: String,
    body: Vec<u8>,
}

#[async_trait::async_trait]
impl DropHttp for RecordingHttp {
    async fn request(
        &self,
        method: &str,
        url: &str,
        _headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self
            .request
            .lock()
            .map_err(|err| anyhow::anyhow!("poisoned recorder: {err}"))? = Some(RecordedRequest {
            method: method.to_string(),
            url: url.to_string(),
            body: body.unwrap_or_default(),
        });
        Ok(DropHttpResponse {
            status: 201,
            headers: Vec::new(),
            body: br#"{"number":42}"#.to_vec(),
        })
    }
}

/// M157 A2 — a regression opens a GitHub issue automatically: the
/// `GithubIssueReporter` POSTs to the issues endpoint over the `DropHttp`
/// seam (deterministic fake, no network — INV-08).
#[tokio::test]
async fn a_regression_opens_a_github_issue_automatically() -> anyhow::Result<()> {
    let http = Arc::new(RecordingHttp::default());
    let reporter = GithubIssueReporter::new(
        Arc::clone(&http) as Arc<dyn DropHttp>,
        "acme/drops".into(),
        "ghs_test_token".into(),
    );
    let regression = CapabilityRegression {
        platform: "codex-cli".into(),
        lost_capabilities: vec![DropCapability::Shell],
        lost_transports: vec!["github_release".into()],
        from_version: 1,
        to_version: 2,
    };
    reporter.report_regression(&regression).await?;
    assert_eq!(
        http.calls.load(Ordering::SeqCst),
        1,
        "A2: exactly one issue POST was issued"
    );
    let recorded = http
        .request
        .lock()
        .map_err(|err| anyhow::anyhow!("poisoned recorder: {err}"))?
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no request was recorded"))?;
    assert_eq!(recorded.method, "POST");
    assert!(
        recorded
            .url
            .contains("api.github.com/repos/acme/drops/issues"),
        "A2: the issue targets the GitHub issues endpoint"
    );
    let body = std::str::from_utf8(&recorded.body).unwrap_or("");
    assert!(
        body.contains("codex-cli") && body.contains("regression"),
        "A2: the issue body names the regression"
    );
    Ok(())
}

/// M157 A1 — the matrix is documented: the capability probe prompt the user
/// runs to capture a platform's profile (T1) is non-empty and references the
/// matrix.
#[test]
fn the_capability_probe_prompt_is_documented() {
    let prompt = braid_daemon::drop_compat::capability_probe_prompt();
    assert!(!prompt.is_empty(), "T1: the probe prompt is documented");
    assert!(
        prompt.contains("ContextBraid") && prompt.contains("probe"),
        "T1: the probe prompt identifies itself"
    );
}
