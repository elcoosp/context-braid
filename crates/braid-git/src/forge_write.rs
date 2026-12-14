//! Mechanical M1 A3 split from `forge.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `forge.rs` re-exports these items.

use crate::forge::{ForgeError, ForgeRepoRef};
use anyhow::Result;

/// The PR action verbs (M76 T2: "open PR, copy URL, mark ready, request
/// review (confirmation), enable auto-merge where permitted"). Open/copy
/// are client-side (`html_url`) — only the forge-backed mutations live
/// here. Providers implement the subset they support; the confirmation
/// prompt is the caller's responsibility (INV-12: reversible-by-default
/// does not apply to forge-side actions, so they are explicit and scoped).
#[async_trait::async_trait]
pub trait ForgePrActions: Send + Sync {
    /// Marks a draft PR ready for review (`PATCH /pulls/{n}`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn mark_pr_ready(&self, repo: &ForgeRepoRef, number: u64) -> Result<(), ForgeError>;
    /// Requests `reviewer` on the PR (`POST …/requested_reviewers`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn request_pr_review(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        reviewer: &str,
    ) -> Result<(), ForgeError>;
    /// Enables auto-merge with `merge_method` (`PUT …/auto-merge`).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation.
    async fn enable_pr_auto_merge(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        merge_method: &str,
    ) -> Result<(), ForgeError>;
}

/// The workflow-run action verbs (M81 T2/A2): the cockpit's re-run button
/// ("Re-run failed jobs (confirm)"). The confirmation prompt is the
/// caller's responsibility (INV-12). A 403 means the credential lacks the
/// required scope (GitHub's `workflow`, GitLab's `api`) and surfaces as
/// [`ForgeError::Auth`] — one actionable re-auth signal, never a retry
/// loop (A2: "handles 403 gracefully").
#[async_trait::async_trait]
pub trait ForgeRunActions: Send + Sync {
    /// Re-runs only the failed jobs of one run
    /// (`POST …/actions/runs/{id}/rerun-failed-jobs` on GitHub,
    /// `POST …/pipelines/{id}/retry` on GitLab).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation
    /// (`Auth` on 403 — the token scope is insufficient).
    async fn rerun_failed_jobs(&self, repo: &ForgeRepoRef, run_id: u64) -> Result<(), ForgeError>;
}

/// The PR create draft (M143 T1): the write shape the fixture forge and
/// the providers receive — head/base/title/body plus the configurable
/// labels/assignees defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgePrDraft {
    /// The head branch (the artifact branch).
    pub head: String,
    /// The base branch.
    pub base: String,
    /// The PR title.
    pub title: String,
    /// The PR body (the M84 draft plus the provenance footer).
    pub body: String,
    /// Open as a draft PR.
    pub draft_pr: bool,
    /// The labels to apply (provider permitting; defaults empty).
    pub labels: Vec<String>,
    /// The assignees to apply (provider permitting; defaults empty).
    pub assignees: Vec<String>,
}

/// The PR create seam (M143 T1): "open PR with labels/assignees
/// defaults, attach provenance". One mutation per call; the caller owns
/// the confirmation surface (INV-12). A 401 surfaces as
/// [`ForgeError::Auth`] — one actionable re-auth signal, never a retry
/// loop (A2).
#[async_trait::async_trait]
pub trait ForgePrCreate: Send + Sync {
    /// Creates the pull request and returns the forge's answer (number
    /// + web URL). Providers implement the subset they support; the
    /// default answers [`ForgeError::Unsupported`] (M79 T3: a verb the
    /// provider does not declare degrades to the typed error — never a
    /// silent guess, INV-15).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses the mutation
    /// (`Auth` on 401/403, `Unsupported` when the provider lacks the
    /// verb).
    async fn create_pull_request(
        &self,
        _repo: &crate::forge::ForgeRepoRef,
        _draft: &ForgePrDraft,
    ) -> Result<crate::forge::ForgePullRequest, ForgeError> {
        Err(ForgeError::Unsupported(
            "this provider does not implement PR create yet".to_string(),
        ))
    }
}
