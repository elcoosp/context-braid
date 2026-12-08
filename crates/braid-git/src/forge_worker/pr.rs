//! The M76 PR cache (`docs/milestones/M76.md` T3/T4): the per-repository
//! branch-PR snapshot with its derived events, refreshed alongside the
//! receipts by the same forge worker cycle. Semantics carried over from
//! H-031: last-good data survives failed refreshes, and the entry set is
//! bounded (INV-13). The pure converters ([`pr_payload`],
//! [`pr_event_payloads`]) are the hot paths the `pr_criterion` bench pins.

use crate::forge::{Forge, ForgePullRequest, ForgeRepoRef, PrEvent, pr_events};
use braid_model::{PrEventPayload, PrPayload};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// INV-13: the branch-PR cache holds a bounded number of repositories.
const BRANCH_PR_CACHE_CAP: usize = 256;

/// One cached branch-PR answer: the snapshot plus the events derived
/// between the previous and the fresh snapshot (empty on a steady state —
/// the daemon's notification seam deduplicates per event id, INV-14).
#[derive(Debug, Clone)]
struct BranchPrEntry {
    pr: ForgePullRequest,
    events: Vec<PrEvent>,
}

/// The bounded per-repository branch-PR cache (INV-13).
#[derive(Debug, Default)]
pub struct PrCache {
    entries: Mutex<HashMap<String, BranchPrEntry>>,
}

impl PrCache {
    /// An empty cache (tests start isolated; production shares the global).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached snapshot and its derived events, when one was stored.
    fn get(&self, repo_key: &str) -> Option<(ForgePullRequest, Vec<PrEvent>)> {
        let entries = self.entries.lock().ok()?;
        entries
            .get(repo_key)
            .map(|entry| (entry.pr.clone(), entry.events.clone()))
    }

    /// Stores one refresh (H-031: last-good replacement only — a failed
    /// refresh never wipes the previous entry).
    fn store(&self, repo_key: &str, pr: ForgePullRequest, events: Vec<PrEvent>) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= BRANCH_PR_CACHE_CAP && !entries.contains_key(repo_key) {
                entries.clear(); // INV-13: bounded cache, full reset is safe
            }
            entries.insert(repo_key.to_string(), BranchPrEntry { pr, events });
        }
    }
}

/// The production branch-PR cache (shared by the refresh cycle and the
/// dashboard's non-blocking reads).
fn branch_pr_cache() -> &'static PrCache {
    static CACHE: OnceLock<PrCache> = OnceLock::new();
    CACHE.get_or_init(PrCache::new)
}

/// The cached branch-PR snapshot for `repo_key` (the repository path) —
/// the dashboard's non-blocking read; `None` before the first fetch.
#[must_use]
pub fn cached_branch_pr(repo_key: &str) -> Option<ForgePullRequest> {
    branch_pr_cache().get(repo_key).map(|(pr, _)| pr)
}

/// The events the latest refresh derived for the branch's PR (empty on a
/// steady state or before the first fetch).
#[must_use]
pub fn cached_branch_pr_events(repo_key: &str) -> Vec<PrEvent> {
    branch_pr_cache()
        .get(repo_key)
        .map_or_else(Vec::new, |(_, events)| events)
}

/// Converts a snapshot into the dashboard payload (M76 T1). An absent
/// review decision renders as `unknown` — the honest answer when the forge
/// could not compute one (INV-15), never a fabricated verdict.
#[must_use]
pub fn pr_payload(pr: &ForgePullRequest) -> PrPayload {
    PrPayload {
        number: pr.number,
        title: pr.title.clone(),
        url: pr.html_url.clone(),
        state: pr.state.as_str().to_string(),
        review_decision: pr.review_decision.map_or_else(
            || "unknown".to_string(),
            |decision| decision.as_str().to_string(),
        ),
        merge_state: pr.merge_state.as_str().to_string(),
        head_branch: pr.head_branch.clone(),
        requested_reviewers: pr.requested_reviewers.clone(),
        labels: pr.labels.clone(),
        unresolved_threads: pr.unresolved_comment_threads,
    }
}

/// Converts the derived events into the notification payloads (M76 T3):
/// each event carries its stable id, the kind vocabulary, the PR number
/// and the deep link the cockpit and rules act on.
#[must_use]
pub fn pr_event_payloads(events: &[PrEvent], pr: &ForgePullRequest) -> Vec<PrEventPayload> {
    events
        .iter()
        .map(|event| PrEventPayload {
            id: event.id.clone(),
            kind: event.kind.as_str().to_string(),
            number: pr.number,
            url: pr.html_url.clone(),
        })
        .collect()
}

impl super::ForgeRefresher {
    /// Refreshes the branch's PR snapshot (M76 T3/T4): resolve the branch
    /// like the CI path (checked-out with upstream, default-branch
    /// fallback, detached → honest skip), fetch through the provider, and
    /// derive the events against the previous snapshot. A failed fetch
    /// keeps the last-good entry (H-031); a branch without a PR answers
    /// `Ok(())` and leaves the previous entry served.
    ///
    /// # Errors
    ///
    /// Returns the transport/repository error when the forge refuses or
    /// the repository carries no forge remote.
    pub async fn refresh_pr(&self, repo_path: &Path) -> anyhow::Result<()> {
        let result = self.refresh_pr_inner(repo_path).await;
        let key = repo_path.to_string_lossy().into_owned();
        match &result {
            Ok(()) => crate::forge_freshness::record_success(
                crate::forge_freshness::Field::BranchPr,
                &key,
            ),
            Err(err) => crate::forge_freshness::record_failure(
                crate::forge_freshness::Field::BranchPr,
                &key,
                err,
            ),
        }
        result
    }

    /// The refresh body ([`ForgeRefresher::refresh_pr`] wraps it with the
    /// M88 freshness recording).
    async fn refresh_pr_inner(&self, repo_path: &Path) -> anyhow::Result<()> {
        let repo = gix::discover(repo_path)?;
        let Some(raw_url) = crate::status::read_default_remote_url(&repo) else {
            anyhow::bail!("repository carries no forge remote");
        };
        let Some(repo_ref) = crate::forge::parse_remote(&raw_url) else {
            anyhow::bail!("remote '{raw_url}' is not a forge repository");
        };
        let source = super::resolve_branch_source(repo_path)?;
        let branch = match source {
            // A detached HEAD has no branch PR to track (INV-15).
            super::BranchSource::Detached => return Ok(()),
            super::BranchSource::CheckedOut(branch) => branch,
            super::BranchSource::DefaultBranch => self
                .forge
                .default_branch(&repo_ref)
                .await
                .map_err(anyhow::Error::new)?,
        };
        self.refresh_pr_with(repo_path, &repo_ref, &branch, &self.forge)
            .await
            .map(|_| ())
    }

    /// The dependency-injected variant of [`ForgeRefresher::refresh_pr`]
    /// (M76): callers that already resolved the [`ForgeRepoRef`] and hold a
    /// specific [`Forge`] (tests with a mock, the daemon with a per-host
    /// provider) refresh the same production cache explicitly and receive
    /// the events the refresh derived — the daemon's notification seam
    /// deduplicates them per stable id (INV-14).
    ///
    /// # Errors
    ///
    /// Returns the provider error when the forge refuses.
    pub async fn refresh_pr_with(
        &self,
        repo_path: &Path,
        repo_ref: &ForgeRepoRef,
        branch: &str,
        forge: &Arc<dyn Forge>,
    ) -> anyhow::Result<Vec<PrEvent>> {
        let repo_key = repo_path.to_string_lossy().into_owned();
        let mut derived: Vec<PrEvent> = Vec::new();
        let fetched = forge.pull_request_for_branch(repo_ref, branch).await;
        match &fetched {
            Ok(Some(pr)) => {
                let previous = branch_pr_cache().get(&repo_key).map(|(pr, _)| pr);
                derived = pr_events(previous.as_ref(), pr);
                branch_pr_cache().store(&repo_key, pr.clone(), derived.clone());
                crate::forge_freshness::record_success(
                    crate::forge_freshness::Field::BranchPr,
                    &repo_key,
                );
            }
            Ok(None) => {
                // No PR on the branch: the fetch itself succeeded (INV-15
                // honest absence) — the field's freshness records it.
                crate::forge_freshness::record_success(
                    crate::forge_freshness::Field::BranchPr,
                    &repo_key,
                );
            }
            Err(err) => {
                // The typed error stays downcastable for the freshness
                // reason mapping (M88 T1) and rides the return verbatim.
                let wrapped = anyhow::Error::new(err.clone());
                crate::forge_freshness::record_failure(
                    crate::forge_freshness::Field::BranchPr,
                    &repo_key,
                    &wrapped,
                );
                return Err(wrapped);
            }
        }
        Ok(derived)
    }
}
