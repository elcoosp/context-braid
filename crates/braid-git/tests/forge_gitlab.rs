//! M78 (`docs/milestones/M78.md`) — the GitLab provider specifics beyond the
//! shared conformance battery (`tests/forge_conformance.rs`).
//!
//! Roadmap contracts pinned here (quoted for plan-fidelity):
//! - **T1** — "Implement GitLab REST/GraphQL for pipelines, merge requests,
//!   default branch, approvals; token or OAuth device flow; custom base
//!   URLs."
//! - **A2** — "Self-managed instance with a custom CA is supported."
//! - **T2** — "Normalize concepts (MR ↔ PR, pipeline ↔ check suite) in the
//!   model."
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1 (`tests/common/mod.rs`).

mod common;

use braid_git::forge::{Forge, ForgeError, ForgeRepoRef};
use braid_git::forge_github::ForgeConfig;
use braid_git::forge_gitlab::GitlabForge;
use braid_git::vault::{CredentialSource, ResolvedCredential};
use common::{MockForge, error_response, ok_response};
use std::sync::Arc;

/// A self-signed test CA (generated offline; only the PEM parse is under
/// test — the TLS handshake belongs to reqwest/rustls).
const TEST_CA_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIDITCCAgmgAwIBAgIUQv7oZQvf8Zxdy5btE6z4oVP6ao0wDQYJKoZIhvcNAQEL
BQAwIDEeMBwGA1UEAwwVY29udGV4dC1icmFpZCB0ZXN0IENBMB4XDTI2MTIwNzIx
MzU0MVoXDTM2MTIwNDIxMzU0MVowIDEeMBwGA1UEAwwVY29udGV4dC1icmFpZCB0
ZXN0IENBMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAtAZbkdvN1UnR
+mdMeshudaNsVHMtTyvMk/El3BVPSuS16KufRfJTeK4cv4xlcDnMzJ2bWlCkGZBa
6iOPAZn2OE+RneMExDokfazl0irdiK6J3A0oSePUgkWQ6zB00mwBK0XWJL9khP7e
e3oNuSjAFmoVWIZxQeTszRyEB3236vSFBBg74KLcMI9JFeRuCvH7+cCsSq9cCLiE
1r7lfHxQSUSkVLmka8Ty/MxXDZmrBnXMcYzA1LFIekgWPVkTwCJzZb9etuX4Iq1N
PIsMBigareI4E+15/4ACqhmi3s/XjpwrXmuqPxZxzVwzSZickTcrH5OgM3hWNGXm
nteEZtEARwIDAQABo1MwUTAdBgNVHQ4EFgQUzbim7Um9WK7P6q/gZP8K06JoKvcw
HwYDVR0jBBgwFoAUzbim7Um9WK7P6q/gZP8K06JoKvcwDwYDVR0TAQH/BAUwAwEB
/zANBgkqhkiG9w0BAQsFAAOCAQEAOKxgVq3kAGjcOQEn/udGwcnvxtr1PN5NfyAe
jyjLJ/3RbENCgU6EaNwNz7hqL99D4bnZyu6K+A3Eck5IWrJsOz+cCL6Jw3InqmUr
/U+RfDg65vLo6/gzNhiaf9c+LFLBzGmE5/1fIwMOb4cf8t4uB0iFls+eyEh1KJWZ
NOVNu/JCbURtw/r33JgKbcrwVfxnUhBE4SFOjRN+vH8eJyoq4HlJchdeJrmUfFD1
1pOwRXvqqjHvFN3mm4TUmxtIkh2tUaBmOpIfWinb8MXD4XgVB/YYYL8Q61NVZvC1
uRct0xhu4AopD4YvRApzfOA5fzzWIA/c35I3wiulX7BjmyhZfg==
-----END CERTIFICATE-----";

fn pat_credential() -> ResolvedCredential {
    ResolvedCredential {
        token: "glpat-test-token".to_string(),
        source: CredentialSource::EnvVar("GITLAB_TOKEN"),
    }
}

#[test]
fn project_path_encodes_the_owner_repo_slash() {
    let repo = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    assert_eq!(GitlabForge::project_path(&repo), "o%2Fr");
    let nested = ForgeRepoRef {
        host: "gitlab.acme.dev".to_string(),
        owner: "group".to_string(),
        repo: "sub.project".to_string(),
    };
    assert_eq!(GitlabForge::project_path(&nested), "group%2Fsub.project");
}

#[test]
fn self_managed_custom_ca_is_accepted_and_malformed_pem_is_typed() {
    // A2: "Self-managed instance with a custom CA is supported."
    let config = ForgeConfig::default();
    let valid = GitlabForge::with_custom_ca(
        "https://gitlab.acme.dev/api/v4",
        &config,
        Some(TEST_CA_PEM),
        Some(pat_credential()),
    );
    assert!(
        valid.is_ok(),
        "a self-managed base with a valid custom CA must build"
    );
    let invalid = GitlabForge::with_custom_ca(
        "https://gitlab.acme.dev/api/v4",
        &config,
        Some("not a pem"),
        None,
    );
    let detail = match &invalid {
        Err(ForgeError::Protocol(detail)) => detail.clone(),
        _ => String::new(),
    };
    assert!(
        detail.contains("custom CA"),
        "expected a typed Protocol error naming the custom CA, got: {detail}"
    );
}

#[tokio::test]
async fn pat_credentials_use_the_private_token_header() -> anyhow::Result<()> {
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let seen_hdr = Arc::clone(&seen);
    let mock = MockForge::spawn(Arc::new(move |path, headers| {
        if path.starts_with("/projects/o%2Fr") {
            *seen_hdr
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = headers.to_string();
            return ok_response(
                r#"{"id":42,"default_branch":"main","web_url":"https://gitlab.com/o/r"}"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let forge = GitlabForge::with_token(
        &mock.base(),
        &ForgeConfig::default(),
        Some(pat_credential()),
    );
    let repo = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let info = forge.repo_info(&repo).await?;
    assert_eq!(info.default_branch, "main");
    let headers = seen
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert!(
        headers
            .to_lowercase()
            .contains("private-token: glpat-test-token"),
        "PAT credentials ride the PRIVATE-TOKEN header, got: {headers}"
    );
    assert!(mock.hits() >= 1, "the repo read must have reached the mock");
    mock.shutdown();
    Ok(())
}

#[tokio::test]
async fn oauth_credentials_use_the_bearer_header() -> anyhow::Result<()> {
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let seen_hdr = Arc::clone(&seen);
    let mock = MockForge::spawn(Arc::new(move |path, headers| {
        if path.starts_with("/projects/o%2Fr") {
            *seen_hdr
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = headers.to_string();
            return ok_response(
                r#"{"id":42,"default_branch":"main","web_url":"https://gitlab.com/o/r"}"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let forge =
        GitlabForge::with_oauth_token(&mock.base(), &ForgeConfig::default(), "oauth-access-token");
    let repo = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    forge.repo_info(&repo).await?;
    let headers = seen
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert!(
        headers
            .to_lowercase()
            .contains("authorization: bearer oauth-access-token"),
        "device-flow credentials ride the Bearer header, got: {headers}"
    );
    assert!(!headers.to_lowercase().contains("private-token:"));
    mock.shutdown();
    Ok(())
}

#[test]
fn pipeline_statuses_normalize_to_the_run_vocabulary() {
    // T2: "Normalize concepts (MR ↔ PR, pipeline ↔ check suite) in the
    // model." Terminal GitLab pipeline statuses map onto the GitHub
    // `status` + `conclusion` pair the `Forge` trait answers.
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("success"),
        "completed"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("failed"),
        "completed"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("canceled"),
        "completed"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("skipped"),
        "completed"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("running"),
        "in_progress"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("pending"),
        "queued"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_run_status("preparing"),
        "queued"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_conclusion("success"),
        "success"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_conclusion("failed"),
        "failure"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_conclusion("canceled"),
        "cancelled"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_conclusion("skipped"),
        "skipped"
    );
    assert_eq!(
        GitlabForge::map_pipeline_status_to_conclusion("running"),
        ""
    );
    assert_eq!(GitlabForge::map_commit_status_state("success"), "success");
    assert_eq!(GitlabForge::map_commit_status_state("failed"), "failure");
    assert_eq!(GitlabForge::map_commit_status_state("running"), "pending");
    assert_eq!(GitlabForge::map_commit_status_state("pending"), "pending");
    assert_eq!(GitlabForge::map_commit_status_state("canceled"), "failure");
    assert_eq!(GitlabForge::map_commit_status_state("skipped"), "neutral");
    assert_eq!(GitlabForge::map_commit_status_state("not_found"), "");
}

#[test]
fn pipelines_map_to_normalized_workflow_runs() {
    let body: serde_json::Value = serde_json::from_str(
        r#"[{"id":9001,"iid":11,"project_id":42,"status":"success","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9001"},
            {"id":9004,"iid":12,"project_id":42,"status":"running","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9004"},
            {"id":9005,"iid":13,"project_id":42,"status":"canceled","ref":"main","sha":"abc123","web_url":"https://gl/pipeline/9005"}]"#,
    )
    .unwrap_or(serde_json::Value::Null);
    let runs = GitlabForge::map_pipelines_to_runs(&body);
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].id, 9001);
    assert_eq!(runs[0].status, "completed");
    assert_eq!(runs[0].conclusion, "success");
    assert_eq!(runs[0].html_url, "https://gl/pipeline/9001");
    assert_eq!(runs[1].status, "in_progress");
    assert_eq!(runs[1].conclusion, "");
    assert_eq!(runs[2].status, "completed");
    assert_eq!(runs[2].conclusion, "cancelled");
}

#[test]
fn merged_mrs_map_to_model_receipts() {
    let body: serde_json::Value = serde_json::from_str(
        r#"[{"iid":7,"title":"feat: trunk rollup","web_url":"https://gitlab.com/o/r/-/merge_requests/7","state":"merged","merged_at":"2026-12-01T00:00:00Z","author":{"username":"alice"},"target_branch":"main"},
            {"iid":9,"title":"no merge time","web_url":"https://gitlab.com/o/r/-/merge_requests/9","state":"merged","author":{"username":"bob"},"target_branch":"main"}]"#,
    )
    .unwrap_or(serde_json::Value::Null);
    let receipts = GitlabForge::map_merged_mrs(&body, 10);
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0].number, 7);
    assert_eq!(receipts[0].title, "feat: trunk rollup");
    assert_eq!(receipts[0].author, "alice");
    assert_eq!(receipts[0].base_branch, "main");
    let expected_ms = braid_git::forge_github::parse_rfc3339_utc_ms("2026-12-01T00:00:00Z");
    assert_eq!(receipts[0].merged_at_ms, expected_ms.unwrap_or(i64::MIN));
    assert_eq!(receipts[1].merged_at_ms, 0, "absent timestamps stay 0");
}

#[test]
fn mr_rows_map_to_pull_requests_with_gitlab_vocabulary() -> anyhow::Result<()> {
    let base_row: serde_json::Value = serde_json::from_str(
        r#"{"iid":8,"title":"Draft: fix thing","web_url":"https://gitlab.com/o/r/-/merge_requests/8","state":"opened","draft":true,"detailed_merge_status":"mergeable","labels":["bug","ci"],"reviewer":[{"username":"bob"}],"target_branch":"main","source_branch":"feature/x"}"#,
    )
    .unwrap_or(serde_json::Value::Null);
    let pr = match GitlabForge::map_mr_row_to_pull_request(&base_row) {
        Some(pr) => pr,
        None => anyhow::bail!("the draft MR row must map"),
    };
    assert_eq!(pr.number, 8);
    assert_eq!(pr.state, braid_git::forge::PrState::Draft);
    assert_eq!(pr.merge_state, braid_git::forge::PrMergeState::Mergeable);
    assert_eq!(pr.labels, vec!["bug".to_string(), "ci".to_string()]);
    assert_eq!(pr.requested_reviewers, vec!["bob".to_string()]);
    assert_eq!(pr.head_branch, "feature/x");
    Ok(())
}

#[test]
fn gitlab_env_token_chain_prefers_the_documented_variables() {
    // T1: "token or OAuth device flow" — the token chain mirrors the M73
    // GitHub chain, pure and testable without touching the process env.
    assert_eq!(
        braid_git::forge_gitlab::pick_gitlab_token(Some(" primary "), None),
        Some("primary".to_string())
    );
    assert_eq!(
        braid_git::forge_gitlab::pick_gitlab_token(None, Some("fallback")),
        Some("fallback".to_string())
    );
    assert_eq!(
        braid_git::forge_gitlab::pick_gitlab_token(Some("  "), None),
        None
    );
    assert_eq!(braid_git::forge_gitlab::pick_gitlab_token(None, None), None);
}

#[tokio::test]
async fn gitlab_device_flow_uses_the_oauth_endpoints() -> anyhow::Result<()> {
    // T1: the OAuth device flow rides RFC 8628 with GitLab's endpoint
    // paths (`/oauth/authorize/device` + `/oauth/token`).
    use braid_git::device_flow::DeviceFlowClient;
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/oauth/authorize/device") {
            return ok_response(
                r#"{"device_code":"dc-1","user_code":"ABCD-EFGH","verification_uri":"https://gitlab.com/oauth/device","expires_in":600,"interval":1}"#,
                &[],
            );
        }
        if path.starts_with("/oauth/token") {
            return ok_response(
                r#"{"access_token":"at-1","token_type":"bearer","expires_in":7200,"refresh_token":"rt-1","scope":"api"}"#,
                &[],
            );
        }
        error_response("404 Not Found", &[])
    }))
    .await?;
    let client = DeviceFlowClient::gitlab(&mock.base(), "client-id");
    let start = client.start().await?;
    assert_eq!(start.user_code, "ABCD-EFGH");
    let granted = match client.poll("dc-1").await? {
        braid_git::device_flow::PollOutcome::Authorized(granted) => granted,
        other => {
            anyhow::bail!("expected an immediate grant from the mock, got {other:?}");
        }
    };
    assert_eq!(granted.access_token, "at-1");
    mock.shutdown();
    Ok(())
}
