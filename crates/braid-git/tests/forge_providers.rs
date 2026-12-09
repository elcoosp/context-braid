//! The M79 provider suite (`docs/milestones/M79.md`): capability
//! declarations, host autodetection, config overrides, the Azure remote
//! shapes and the provider-specific action verbs.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M79 A1** — "Capability matrix is generated into docs and consumed
//!   by the UI." (the doc-sync test + the `capabilities_payload_for_remote`
//!   lookups the daemon payload rides)
//! - **M79 T1** — "Implement providers behind the same trait with feature
//!   flags and capability reporting (not every provider supports every
//!   feature)." (the preset-declaration tests; a provider reports exactly
//!   what it supports — never guessed, INV-15)
//! - **M79 A2** — "Each provider passes the conformance suite for its
//!   declared capabilities." (the battery runs in
//!   `tests/forge_conformance.rs`; this file pins the declarations the
//!   battery gates on)

use braid_git::forge::{Forge, ForgePrActions, ForgeRepoRef, ForgeRunActions};
use braid_git::forge_azure::AzureDevOpsForge;
use braid_git::forge_bitbucket::BitbucketForge;
use braid_git::forge_capabilities::{
    ForgeCapability, capabilities_by_name, capability_matrix_markdown,
};
use braid_git::forge_gitea::GiteaForge;
use braid_git::forge_registry::{
    ForgeHostOverrides, ForgeProviderKind, capabilities_payload_for_remote, provider_kind_for_host,
};
use braid_model::config_v2::{ForgeHostOverrideV2, ForgeV2};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

mod common;

use common::{MockForge, ok_response};

// ---------------------------------------------------------------------------
// A1: the capability matrix is generated into docs
// ---------------------------------------------------------------------------

/// The repository-root `docs/` directory (the test runs from the crate).
fn repo_docs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
}

/// **M79 A1** — "Capability matrix is generated into docs": the checked-in
/// `docs/forge-capabilities.md` must equal what the code generates, so a
/// capability change that skips the generator fails here (the matrix can
/// never drift from the declarations).
#[test]
fn capability_matrix_document_stays_generated() -> anyhow::Result<()> {
    let path = repo_docs_dir().join("forge-capabilities.md");
    let checked_in = std::fs::read_to_string(&path)
        .map_err(|err| anyhow::anyhow!("docs/forge-capabilities.md unreadable: {err}"))?;
    anyhow::ensure!(
        checked_in == capability_matrix_markdown(),
        "docs/forge-capabilities.md drifted from capability_matrix_markdown() — regenerate it"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T1: capability reporting — declared, never guessed (INV-15)
// ---------------------------------------------------------------------------

/// **M79 T1** — "not every provider supports every feature": Bitbucket
/// Cloud has no PR-action/re-run API and its pipeline steps need the
/// pipeline uuid (the run id carries the build number), Azure DevOps has
/// no mapped issues surface and no failed-jobs-only re-run, Gitea/Forgejo
/// implements the full vocabulary.
#[test]
fn provider_capability_presets_are_declared_not_guessed() -> anyhow::Result<()> {
    // M147 T3: `file_upload` is declared only where the repo documents
    // the surface (GitHub release assets — the Drop Inbox mechanism);
    // the other presets stay conservative.
    let github = require(capabilities_by_name("github"), "github preset")?;
    assert!(github.supports(ForgeCapability::FileUpload));
    let bitbucket = require(capabilities_by_name("bitbucket"), "bitbucket preset")?;
    for undeclared in [
        ForgeCapability::PrActions,
        ForgeCapability::RunJobs,
        ForgeCapability::RunRerun,
        ForgeCapability::FileUpload,
    ] {
        assert!(
            !bitbucket.supports(undeclared),
            "bitbucket must not declare {undeclared:?}"
        );
    }
    let azure = require(capabilities_by_name("azure-devops"), "azure preset")?;
    for undeclared in [
        ForgeCapability::PrActions,
        ForgeCapability::RunRerun,
        ForgeCapability::Issues,
        ForgeCapability::FileUpload,
    ] {
        assert!(
            !azure.supports(undeclared),
            "azure-devops must not declare {undeclared:?}"
        );
    }
    let gitlab = require(capabilities_by_name("gitlab"), "gitlab preset")?;
    assert!(
        !gitlab.supports(ForgeCapability::FileUpload),
        "gitlab must not declare file_upload"
    );
    let gitea = require(capabilities_by_name("gitea"), "gitea preset")?;
    for declared in [
        ForgeCapability::RepoInfo,
        ForgeCapability::BranchChecks,
        ForgeCapability::BranchCi,
        ForgeCapability::PrReceipts,
        ForgeCapability::PrAwareness,
        ForgeCapability::PrActions,
        ForgeCapability::RunMonitor,
        ForgeCapability::RunJobs,
        ForgeCapability::RunRerun,
        ForgeCapability::Issues,
    ] {
        assert!(gitea.supports(declared), "gitea must declare {declared:?}");
    }
    // The unknown name is honestly absent — never a guessed preset (INV-15).
    assert!(capabilities_by_name("glorp").is_none());
    Ok(())
}

// ---------------------------------------------------------------------------
// T3: provider autodetection and the `[forge]` override vocabulary
// ---------------------------------------------------------------------------

/// **M79 T3** (via M78 T3's registry): the new hosts autodetect —
/// `bitbucket.org` → Bitbucket, gitea/forgejo-labelled and codeberg hosts
/// → Gitea, Azure DevOps hosts (dev.azure.com, ssh., legacy
/// visualstudio.com) → Azure — while unknown hosts keep GitHub and GitLab
/// hosts keep GitLab.
#[test]
fn provider_autodetect_maps_the_new_hosts() {
    let overrides = ForgeHostOverrides::default();
    let cases: [(&str, ForgeProviderKind); 10] = [
        ("bitbucket.org", ForgeProviderKind::Bitbucket),
        ("git.example.com", ForgeProviderKind::GitHub),
        ("gitea.acme.dev", ForgeProviderKind::Gitea),
        ("forgejo.example.org", ForgeProviderKind::Gitea),
        ("codeberg.org", ForgeProviderKind::Gitea),
        ("dev.azure.com", ForgeProviderKind::AzureDevOps),
        ("ssh.dev.azure.com", ForgeProviderKind::AzureDevOps),
        ("acme.visualstudio.com", ForgeProviderKind::AzureDevOps),
        ("gitlab.com", ForgeProviderKind::GitLab),
        ("self.gitlab.acme.dev", ForgeProviderKind::GitLab),
    ];
    for (host, expected) in cases {
        assert_eq!(
            provider_kind_for_host(host, &overrides),
            expected,
            "host {host} must autodetect to {expected:?}"
        );
    }
}

/// The M14 `[forge]` override section accepts the new provider vocabulary
/// (`bitbucket`, `gitea`, `forgejo`, `azure`, `azure-devops`,
/// `azuredevops`) and still skips unknown entries — never guessed (INV-15).
#[test]
fn config_overrides_accept_the_new_vocabularies() {
    let hosts = [
        "bitbucket.org",
        "git.acme.dev",
        "codeberg.org",
        "dev.azure.com",
        "legacy.visualstudio.com",
        "dev.example.com",
    ];
    let providers = [
        "bitbucket",
        "gitea",
        "forgejo",
        "azure",
        "azure-devops",
        "azuredevops",
    ];
    let mut overrides = BTreeMap::new();
    for (host, provider) in hosts.iter().zip(providers) {
        overrides.insert(
            (*host).to_string(),
            ForgeHostOverrideV2 {
                provider: provider.to_string(),
                base: None,
            },
        );
    }
    overrides.insert(
        "weird.example.com".to_string(),
        ForgeHostOverrideV2 {
            provider: "glorp".to_string(),
            base: None,
        },
    );
    let parsed = ForgeHostOverrides::from_config_v2(&ForgeV2 {
        offline: false,
        overrides,
    });
    let expected = [
        ("bitbucket.org", ForgeProviderKind::Bitbucket),
        ("git.acme.dev", ForgeProviderKind::Gitea),
        ("codeberg.org", ForgeProviderKind::Gitea),
        ("dev.azure.com", ForgeProviderKind::AzureDevOps),
        ("legacy.visualstudio.com", ForgeProviderKind::AzureDevOps),
        ("dev.example.com", ForgeProviderKind::AzureDevOps),
    ];
    for (host, kind) in expected {
        assert_eq!(
            parsed.per_host.get(host).map(|entry| entry.provider),
            Some(kind),
            "override for {host} must parse onto {kind:?}"
        );
    }
    assert!(
        !parsed.per_host.contains_key("weird.example.com"),
        "an unknown provider vocabulary is skipped, never guessed (INV-15)"
    );
}

// ---------------------------------------------------------------------------
// Azure remote shapes (T2: contract tests ride the recorded shapes)
// ---------------------------------------------------------------------------

/// Azure DevOps remotes carry four path segments (`org/project/_git/repo`
/// over https, `v3/org/project/repo` over ssh), which the generic
/// [`braid_git::forge::parse_remote`] honestly rejects; the Azure parser
/// maps both onto `owner = org/project`, `repo = repo`.
#[test]
fn azure_remote_urls_parse_to_repo_refs() -> anyhow::Result<()> {
    let https = AzureDevOpsForge::parse_remote("https://alice@dev.azure.com/acme/widgets/_git/api");
    assert_eq!(
        https,
        Some(ForgeRepoRef {
            host: "dev.azure.com".to_string(),
            owner: "acme/widgets".to_string(),
            repo: "api".to_string(),
        })
    );
    let ssh = AzureDevOpsForge::parse_remote("git@ssh.dev.azure.com:v3/acme/widgets/api");
    assert_eq!(
        ssh,
        Some(ForgeRepoRef {
            host: "ssh.dev.azure.com".to_string(),
            owner: "acme/widgets".to_string(),
            repo: "api".to_string(),
        })
    );
    // Non-Azure and malformed shapes stay absent — never guessed.
    assert_eq!(
        AzureDevOpsForge::parse_remote("https://github.com/o/r.git"),
        None
    );
    assert_eq!(
        AzureDevOpsForge::parse_remote("git@ssh.dev.azure.com:v3/acme/api"),
        None
    );
    // The web URL renders the same cockpit deep link both shapes share.
    let web = require(https, "https parse")?;
    assert_eq!(
        AzureDevOpsForge::web_url(&web),
        "https://dev.azure.com/acme/widgets/_git/api"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// A1 (consumed by the UI): the payload lookups ride the same declarations
// ---------------------------------------------------------------------------

/// The daemon attaches the provider's declared capabilities to the
/// workspace payload from the remote URL; the vocabulary is the matrix's
/// (T3: the UI degrades gracefully when a capability is absent).
#[test]
fn remote_urls_resolve_to_capability_payloads() -> anyhow::Result<()> {
    let payload = require(
        capabilities_payload_for_remote("https://bitbucket.org/o/r.git"),
        "bitbucket remote",
    )?;
    assert_eq!(payload.provider, "bitbucket");
    assert!(
        !payload.capabilities.iter().any(|c| c == "pr_actions"),
        "the UI must see pr_actions absent for bitbucket (T3)"
    );
    let github = require(
        capabilities_payload_for_remote("https://github.com/o/r.git"),
        "github remote",
    )?;
    assert_eq!(github.provider, "github");
    assert!(github.capabilities.iter().any(|c| c == "pr_actions"));
    assert!(
        capabilities_payload_for_remote("/local/path").is_none(),
        "a non-remote path carries no provider (honest absence, INV-15)"
    );
    Ok(())
}

/// `Option::expect` without `expect_used` (workspace lints deny it): maps
/// a missing value onto a labelled error the test propagates.
fn require<T>(value: Option<T>, label: &str) -> anyhow::Result<T> {
    value.ok_or_else(|| anyhow::anyhow!("{label}: absent"))
}

// ---------------------------------------------------------------------------
// T1/T2: the declared action verbs over recorded shapes
// ---------------------------------------------------------------------------

/// The recorded Gitea shapes the action verbs answer: the current PR title
/// (the draft marker rides it), and the empty success bodies the three
/// mutations get.
fn gitea_actions_routes(path: &str, method: &str) -> Vec<u8> {
    if path.contains("/pulls/8/requested_reviewers") && method == "POST" {
        return ok_response("null", &[]);
    }
    if path.contains("/pulls/8/merge") && method == "POST" {
        return ok_response("null", &[]);
    }
    if path.contains("/actions/runs/9002/rerun-failed-jobs") && method == "POST" {
        return ok_response("null", &[]);
    }
    if path.contains("/pulls/8") && method == "GET" {
        return ok_response(r#"{"number":8,"title":"Draft: fix thing"}"#, &[]);
    }
    if path.contains("/pulls/8") && method == "PATCH" {
        return ok_response("null", &[]);
    }
    ok_response("null", &[])
}

/// **M79 T1** — the declared Gitea verbs fire the documented mutations:
/// mark-ready strips the draft marker (the M78 GitLab convention), the
/// review request rides `requested_reviewers`, the auto-merge schedules
/// `merge_when_checks_succeed`, and the re-run verb targets
/// `rerun-failed-jobs` (M81 A2).
#[tokio::test]
async fn gitea_declared_action_verbs_fire_the_documented_mutations() -> anyhow::Result<()> {
    use std::sync::Mutex;

    let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mock = MockForge::spawn(Arc::new(move |path, headers| {
        let method = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or_default()
            .to_string();
        log.lock()
            .map(|mut seen| seen.push((method.clone(), path.to_string())))
            .ok();
        gitea_actions_routes(path, &method)
    }))
    .await?;
    let forge = GiteaForge::with_config(
        &mock.base(),
        &braid_git::forge_github::ForgeConfig::default(),
    );
    let repo = ForgeRepoRef {
        host: "gitea.test".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };

    forge.mark_pr_ready(&repo, 8).await?;
    forge.request_pr_review(&repo, 8, "bob").await?;
    forge.enable_pr_auto_merge(&repo, 8, "squash").await?;
    forge.rerun_failed_jobs(&repo, 9002).await?;

    let calls = seen.lock().map_or_else(|_| Vec::new(), |log| log.clone());
    let patch = calls
        .iter()
        .find(|(method, path)| method == "PATCH" && path.contains("/pulls/8"))
        .ok_or_else(|| anyhow::anyhow!("mark-ready must ride PATCH (the draft-marker strip)"))?;
    assert_eq!(patch.0, "PATCH");
    assert!(
        calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("/requested_reviewers"))
    );
    assert!(
        calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("/pulls/8/merge"))
    );
    assert!(
        calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("/rerun-failed-jobs"))
    );
    mock.shutdown();
    Ok(())
}

/// **M79 T1** — `workflow_run_jobs` follows the declaration: Gitea and
/// Azure DevOps map their recorded job pages; Bitbucket (undeclared)
/// answers the trait default's empty list — honest absence, not a guess
/// (INV-15).
#[tokio::test]
async fn workflow_run_jobs_follows_the_declaration() -> anyhow::Result<()> {
    // Gitea: the recorded /actions/runs/{id}/jobs page.
    let gitea = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/actions/runs/9002/jobs") {
            return ok_response(
                r#"{"total_count":2,"jobs":[
                    {"id":1,"name":"lint","status":"failure","html_url":"https://gitea.test/o/r/actions/jobs/1"},
                    {"id":2,"name":"tests","status":"success","html_url":"https://gitea.test/o/r/actions/jobs/2"}]}"#,
                &[],
            );
        }
        ok_response("null", &[])
    }))
    .await?;
    let gitea_forge = GiteaForge::with_config(
        &gitea.base(),
        &braid_git::forge_github::ForgeConfig::default(),
    );
    let repo = ForgeRepoRef {
        host: "gitea.test".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let jobs = gitea_forge.workflow_run_jobs(&repo, 9002).await?;
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].name, "lint");
    assert!(jobs[0].failed, "the failure conclusion sets the flag");
    assert!(!jobs[1].failed);
    gitea.shutdown();

    // Azure DevOps: the recorded build timeline (Task records only).
    let azure = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/build/builds/9002/timeline") {
            return ok_response(
                r#"{"records":[
                    {"id":"r1","type":"Task","name":"lint","result":"failed"},
                    {"id":"r2","type":"Task","name":"build","result":"succeeded"},
                    {"id":"p1","type":"Pipeline","name":"phase","result":"failed"}]}"#,
                &[],
            );
        }
        ok_response("null", &[])
    }))
    .await?;
    let az_repo = ForgeRepoRef {
        host: "dev.azure.com".to_string(),
        owner: "o/p".to_string(),
        repo: "r".to_string(),
    };
    let azure_forge = AzureDevOpsForge::with_config(
        &azure.base(),
        &braid_git::forge_github::ForgeConfig::default(),
        &az_repo,
    );
    let jobs = azure_forge.workflow_run_jobs(&az_repo, 9002).await?;
    assert_eq!(jobs.len(), 1, "only the failed Task record surfaces");
    assert_eq!(jobs[0].name, "lint");
    azure.shutdown();

    // Bitbucket: undeclared — the trait default answers an empty page.
    let bitbucket = MockForge::spawn(Arc::new(|_path, _headers| ok_response("null", &[]))).await?;
    let bitbucket_forge = BitbucketForge::with_config(
        &bitbucket.base(),
        &braid_git::forge_github::ForgeConfig::default(),
    );
    let bb_repo = ForgeRepoRef {
        host: "forge.test".to_string(),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };
    let jobs = bitbucket_forge.workflow_run_jobs(&bb_repo, 101).await?;
    assert!(
        jobs.is_empty(),
        "an undeclared run_jobs answers honestly empty (INV-15)"
    );
    assert!(
        !bitbucket_forge
            .capabilities()
            .supports(ForgeCapability::RunJobs),
        "the declaration stays off so the UI renders no job list (T3)"
    );
    bitbucket.shutdown();
    Ok(())
}

/// The Bitbucket timestamp shape (`+00:00` offsets) normalizes onto the
/// shared M77 parser — a receipt the forge answered always carries its
/// merge time.
#[test]
fn bitbucket_times_normalize_to_utc_ms() -> anyhow::Result<()> {
    let parsed = require(
        BitbucketForge::parse_bitbucket_time("2026-12-01T00:00:00+00:00"),
        "bitbucket time",
    )?;
    let expected = require(
        braid_git::forge_github::parse_rfc3339_utc_ms("2026-12-01T00:00:00Z"),
        "shared parser",
    )?;
    assert_eq!(parsed, expected);
    assert!(parsed > 1_700_000_000_000);
    assert!(BitbucketForge::parse_bitbucket_time("not-a-time").is_none());
    Ok(())
}
