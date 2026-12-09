//! The provider capability matrix (M79 T1/A1, `docs/milestones/M79.md`):
//! "Implement providers behind the same trait with feature flags and
//! capability reporting (not every provider supports every feature)" and
//! "Capability matrix is generated into docs and consumed by the UI."
//!
//! One [`ForgeCapability`] per provider verb the [`Forge`] seam answers;
//! every provider declares its supported set through
//! [`ForgeCapabilities`] (the trait's `capabilities()`), the registry
//! maps remote hosts onto the presets, and
//! [`capability_matrix_markdown`] renders the checked-in
//! `docs/forge-capabilities.md` (kept in sync by
//! `tests/forge_providers.rs`). The UI payload rides the same
//! declarations — a front-end that sees `pr_actions` absent renders no
//! auto-merge button (T3: graceful degradation, INV-15 honest state).

use std::collections::BTreeSet;

/// One forge verb the [`crate::forge::Forge`] seam can answer (M79 T1).
/// Declaration order is the display order of the generated matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ForgeCapability {
    /// Repository facts (default branch, web URL).
    RepoInfo,
    /// The branch CI rollup (`ChecksSummary`).
    BranchChecks,
    /// The typed branch CI with failing check names (`BranchCi`).
    BranchCi,
    /// Merged-PR receipts for the dashboard.
    PrReceipts,
    /// The branch's open/draft PR with its review decision.
    PrAwareness,
    /// The [`crate::forge::ForgePrActions`] mutation verbs.
    PrActions,
    /// Workflow/pipeline runs for a branch.
    RunMonitor,
    /// The jobs of one workflow run (M81).
    RunJobs,
    /// Re-running the failed jobs of one run (M81).
    RunRerun,
    /// Open issues.
    Issues,
    /// The single-issue fetch with its open/closed state (M80 T2).
    IssueFetch,
    /// File upload for agent hand-off (M147 T3): GitHub's release
    /// assets are the declared path — the same mechanism the Drop
    /// Inbox uses; the other presets stay conservative.
    FileUpload,
}

impl ForgeCapability {
    /// The payload/matrix vocabulary (lowercase snake case).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RepoInfo => "repo_info",
            Self::BranchChecks => "branch_checks",
            Self::BranchCi => "branch_ci",
            Self::PrReceipts => "pr_receipts",
            Self::PrAwareness => "pr_awareness",
            Self::PrActions => "pr_actions",
            Self::RunMonitor => "run_monitor",
            Self::RunJobs => "run_jobs",
            Self::RunRerun => "run_rerun",
            Self::Issues => "issues",
            Self::IssueFetch => "issue_fetch",
            Self::FileUpload => "file_upload",
        }
    }
}

/// The set of verbs one provider declares. A set is built once per
/// provider preset — lookups stay allocation-free.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForgeCapabilities {
    supported: BTreeSet<ForgeCapability>,
}

impl ForgeCapabilities {
    /// Declares `caps` as the provider's supported verbs.
    #[must_use]
    pub fn new(caps: &[ForgeCapability]) -> Self {
        Self {
            supported: caps.iter().copied().collect(),
        }
    }

    /// Whether the provider declared `cap` (never guessed — INV-15).
    #[must_use]
    pub fn supports(&self, cap: ForgeCapability) -> bool {
        self.supported.contains(&cap)
    }

    /// The payload vocabulary (sorted by declaration order).
    #[must_use]
    pub fn vocabulary(&self) -> Vec<&'static str> {
        self.supported.iter().map(|cap| cap.as_str()).collect()
    }

    /// The full vocabulary — the test fakes' declaration (the GitHub
    /// preset adds the M147 `file_upload` verb; GitLab/Gitea do not).
    #[must_use]
    pub fn all() -> Self {
        Self::new(&[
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
            ForgeCapability::IssueFetch,
            ForgeCapability::FileUpload,
        ])
    }
}

/// The GitHub vocabulary (M73/M75/M76/M81): the full set.
#[must_use]
pub fn github_capabilities() -> ForgeCapabilities {
    ForgeCapabilities::new(&[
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
        ForgeCapability::IssueFetch,
        ForgeCapability::FileUpload,
    ])
}

/// The GitLab vocabulary (M78): the full set — MRs normalize onto the PR
/// shapes and pipelines onto the run/jobs vocabulary. `file_upload`
/// stays undeclared (M147 T3: no asset surface is mapped for it).
#[must_use]
pub fn gitlab_capabilities() -> ForgeCapabilities {
    ForgeCapabilities::new(&[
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
        ForgeCapability::IssueFetch,
    ])
}

/// The Gitea/Forgejo vocabulary (M79 T1): the full set — combined commit
/// statuses, Actions runs/jobs, the review-request/auto-merge/re-run
/// mutation verbs and the issues page. `file_upload` stays undeclared
/// (M147 T3: no asset surface is mapped for it).
#[must_use]
pub fn gitea_capabilities() -> ForgeCapabilities {
    ForgeCapabilities::new(&[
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
        ForgeCapability::IssueFetch,
    ])
}

/// The Bitbucket Cloud vocabulary (M79 T1): data reads only — the REST
/// 2.0 API exposes no PR-mutation verbs, no failed-jobs-only re-run, and
/// pipeline steps answer by pipeline uuid while the run id carries the
/// per-repo build number (so `workflow_run_jobs` stays undeclared).
#[must_use]
pub fn bitbucket_capabilities() -> ForgeCapabilities {
    ForgeCapabilities::new(&[
        ForgeCapability::RepoInfo,
        ForgeCapability::BranchChecks,
        ForgeCapability::BranchCi,
        ForgeCapability::PrReceipts,
        ForgeCapability::PrAwareness,
        ForgeCapability::RunMonitor,
        ForgeCapability::Issues,
    ])
}

/// The Azure DevOps vocabulary (M79 T1): the git/build/PR surfaces; the
/// work-item (issue) surface is not mapped and the build queue has no
/// failed-jobs-only re-run, so both stay undeclared.
#[must_use]
pub fn azure_devops_capabilities() -> ForgeCapabilities {
    ForgeCapabilities::new(&[
        ForgeCapability::RepoInfo,
        ForgeCapability::BranchChecks,
        ForgeCapability::BranchCi,
        ForgeCapability::PrReceipts,
        ForgeCapability::PrAwareness,
        ForgeCapability::RunMonitor,
        ForgeCapability::RunJobs,
    ])
}

/// The built-in provider presets by registry vocabulary name
/// (`ForgeProviderKind` maps onto these); an unknown name is honestly
/// absent — never guessed (INV-15).
#[must_use]
pub fn capabilities_by_name(name: &str) -> Option<ForgeCapabilities> {
    match name {
        "github" => Some(github_capabilities()),
        "gitlab" => Some(gitlab_capabilities()),
        "gitea" => Some(gitea_capabilities()),
        "bitbucket" => Some(bitbucket_capabilities()),
        "azure-devops" => Some(azure_devops_capabilities()),
        _ => None,
    }
}

/// The matrix row label and registry vocabulary per built-in provider
/// (declaration order = matrix order).
/// One provider's capability preset constructor.
type CapabilityPreset = fn() -> ForgeCapabilities;

const BUILT_INS: [(&str, CapabilityPreset); 5] = [
    ("github", github_capabilities),
    ("gitlab", gitlab_capabilities),
    ("gitea", gitea_capabilities),
    ("bitbucket", bitbucket_capabilities),
    ("azure-devops", azure_devops_capabilities),
];

/// The declaration order of the matrix columns.
const ALL_CAPABILITIES: [ForgeCapability; 12] = [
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
    ForgeCapability::IssueFetch,
    ForgeCapability::FileUpload,
];

/// Renders the capability matrix (M79 A1: "generated into docs"). The
/// checked-in `docs/forge-capabilities.md` must equal this output —
/// `tests/forge_providers.rs` fails when the file drifts from the
/// declarations.
#[must_use]
pub fn capability_matrix_markdown() -> String {
    let mut out = String::from("# Forge capability matrix\n\n");
    out.push_str("Generated from the provider declarations (`crates/braid-git/src/forge_capabilities.rs`); `tests/forge_providers.rs` keeps this file in sync.\n\n");
    out.push_str("| Provider | ");
    out.push_str(
        &ALL_CAPABILITIES
            .iter()
            .map(|cap| cap.as_str())
            .collect::<Vec<_>>()
            .join(" | "),
    );
    out.push_str(" |\n");
    out.push_str("|---|");
    out.push_str(&"|".repeat(ALL_CAPABILITIES.len()));
    out.push('\n');
    for (name, preset) in BUILT_INS {
        let caps = preset();
        out.push('|');
        out.push('`');
        out.push_str(name);
        out.push('`');
        for cap in ALL_CAPABILITIES {
            out.push_str(if caps.supports(cap) {
                " | ✓"
            } else {
                " | —"
            });
        }
        out.push_str(" |\n");
    }
    out.push_str(
        "\nA provider answers every verb it declares; an undeclared verb degrades to `ForgeError::Unsupported` and the UI renders no action for it (M79 T3).\n",
    );
    out
}
