//! The M151 fan-out runner (`docs/milestones/M151.md`): the daemon-side
//! engine behind [`braid_model::fanout`] — it dispatches the planned
//! packs through the composer-delivery seam, ingests the results as
//! comparable artifacts and executes the pick-winner flow (branch with
//! provenance, the others archived in the ledger).
//!
//! > **T1.** Multi-select targets, per-target adaptation of the context
//! > pack, send with staggering; aggregate status; results become
//! > artifacts for comparison.
//! > **T2.** Comparison view: diffs between resulting patches, test
//! > results per variant, "pick winner" creating a branch.
//! > **T3.** Guardrails: confirm before sending to N > 3 targets; show
//! > data-sharing summary.
//!
//! > **A1.** Fan-out to 3 mock agents shows live aggregated status and
//! > produces comparable artifacts.
//! > **A2.** Picking a winner creates a branch with provenance and
//! > archives the others.
//!
//! The runner never reads a wall clock (the M182 loop-guard discipline):
//! every stamp comes from the plan's dispatch stamps, so the staggered
//! path is deterministic without sleeps (M24). The delivery seam is a
//! trait object so the production daemon wires the M146
//! deliver-context-to-agent-tab composer (the same convention as the
//! M182 [`crate::ci_loop::ComposerSink`]) and tests wire
//! [`MockFanoutComposer`]. The pick-winner branch creation is a seam too
//! — production wires the M140 isolated-worktree apply engine, tests and
//! the demo wire a git-backed fixture — and the provenance row is the
//! real `git patch-id --stable` identity (M195 T3), so the A2 outcome is
//! a real branch, a real ledger trail and a relinkable provenance row.

use anyhow::{Context, Result};
use braid_git::provenance::commit_patch_id;
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::fanout::{
    FanoutAggregate, FanoutPlan, FanoutStatus, FanoutStatusEvent, VariantResult, winner_branch_name,
};
use braid_store::artifacts::{ArtifactService, IngestRequest};
use braid_store::cas::hash_hex;
use braid_store::provenance::ProvenanceRequest;
use braid_store::store::StoredLedgerEntry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

/// The composer-delivery sink (T1: "send with staggering"): the runner
/// hands each adapted pack to its target's composer. The production
/// daemon wires the M146 deliver-context-to-agent-tab seam; tests and
/// the demo wire [`MockFanoutComposer`].
pub trait FanoutSink {
    /// Inserts the adapted pack for `session_id` into the target's
    /// composer. Returns whether the insertion was accepted (A1's
    /// delivered/failed verdict); never submits on its own (M146 A2:
    /// nothing is sent without the user pressing send).
    fn deliver(&mut self, session_id: &str, platform: &str, adapted_pack: &str) -> bool;
}

/// A recording composer sink for tests and the demo (A1: "3 mock
/// agents"). Captures every delivery and can be told to refuse specific
/// targets so the failure path is exercised deterministically.
#[derive(Debug, Default, Clone)]
pub struct MockFanoutComposer {
    /// `(session_id, platform)` for every attempted delivery.
    pub delivered: Vec<(String, String)>,
    /// The sessions whose composer refuses the insertion (the failure
    /// path).
    pub fail_for: BTreeSet<String>,
}

impl MockFanoutComposer {
    /// Builds an empty composer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl FanoutSink for MockFanoutComposer {
    fn deliver(&mut self, session_id: &str, platform: &str, _adapted_pack: &str) -> bool {
        self.delivered
            .push((session_id.to_string(), platform.to_string()));
        !self.fail_for.contains(session_id)
    }
}

/// One run's dispatch report (A1): which targets the composer
/// acknowledged and which refused, in dispatch order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DispatchReport {
    /// The sessions whose composer accepted the pack.
    pub delivered: Vec<String>,
    /// The sessions whose composer refused the pack.
    pub failed: Vec<String>,
}

/// The fan-out runner (A1): holds the status events of the live runs and
/// dispatches plans through the sink. Each run stamps its transitions
/// with the plan's own dispatch stamps — no wall clock, deterministic
/// under test (M24) — and the fold answers the live aggregated status.
pub struct FanoutRunner {
    /// The status events recorded so far (the A1 fold's input).
    events: Mutex<Vec<FanoutStatusEvent>>,
}

impl FanoutRunner {
    /// Builds an idle runner.
    #[must_use]
    pub fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    /// Dispatches `plan` through `sink` in send order (T1: the plan's
    /// stagger is carried by the stamps, the runner needs no sleeps) and
    /// records the transitions. Every target is attempted exactly once
    /// (INV-14: a retry is a new run, not a double send).
    ///
    /// # Errors
    ///
    /// Returns an error when the internal event ledger is poisoned.
    pub fn run(&self, plan: &FanoutPlan, sink: &mut dyn FanoutSink) -> Result<DispatchReport> {
        let mut report = DispatchReport::default();
        let mut events = self
            .events
            .lock()
            .map_err(|_| anyhow::anyhow!("the fan-out runner's event ledger is poisoned"))?;
        for item in &plan.items {
            events.push(FanoutStatusEvent {
                session_id: item.session_id.clone(),
                at_ms: item.dispatch_at_ms,
                status: FanoutStatus::Dispatched,
            });
            if sink.deliver(&item.session_id, &item.platform, &item.adapted_pack) {
                events.push(FanoutStatusEvent {
                    session_id: item.session_id.clone(),
                    at_ms: item.dispatch_at_ms,
                    status: FanoutStatus::Delivered,
                });
                report.delivered.push(item.session_id.clone());
            } else {
                events.push(FanoutStatusEvent {
                    session_id: item.session_id.clone(),
                    at_ms: item.dispatch_at_ms,
                    status: FanoutStatus::Failed,
                });
                report.failed.push(item.session_id.clone());
            }
        }
        Ok(report)
    }

    /// The live aggregated status over the plan (A1: the fold is the
    /// M177 latest-event-wins convention).
    ///
    /// # Errors
    ///
    /// Returns an error when the internal event ledger is poisoned.
    pub fn aggregate(&self, plan: &FanoutPlan) -> Result<FanoutAggregate> {
        let events = self
            .events
            .lock()
            .map_err(|_| anyhow::anyhow!("the fan-out runner's event ledger is poisoned"))?;
        Ok(braid_model::fanout::aggregate_status(plan, &events))
    }
}

/// Ingests one variant result as a comparable artifact (T1: "results
/// become artifacts for comparison"): the patch lands in the CAS as a
/// `Patch` artifact attributed to the variant's session and platform
/// (the M72 grammar ids only — the M185 privacy posture carries over).
///
/// # Errors
///
/// [`anyhow::Error`] when the artifact store refuses the ingest.
pub fn ingest_variant(
    service: &ArtifactService,
    result: &VariantResult,
    at_ms: u64,
) -> Result<braid_store::artifacts::IngestedArtifact> {
    // intentionally unused: `at_ms` stays in the seam signature for future fanout timestamping (M29 T2)
    // intentionally unused: `at_ms` stays in the seam signature for future fanout timestamping (M29 T2)
    let _ = at_ms;
    service.ingest(&IngestRequest {
        name: format!(
            "fanout-variant-{}.patch",
            result.session_id.split(':').next_back().unwrap_or("target")
        ),
        kind: ArtifactKind::Patch,
        bytes: result.patch.clone().into_bytes(),
        session: Some(result.session_id.clone()),
        platform: result.platform.clone(),
        url: None,
        repo: None,
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    })
}

/// The branch-creation seam (A2: "pick winner creating a branch"):
/// production wires the M140 isolated-worktree apply engine; tests and
/// the demo wire a git-backed fixture.
pub trait BranchCreator {
    /// Creates `branch` in `repo` carrying `patch` and returns the real
    /// branch head (A2).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the branch cannot be created.
    fn create_branch(&self, repo: &str, branch: &str, patch: &str) -> Result<CreatedBranch>;
}

/// The created branch (A2): its name and the real HEAD sha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedBranch {
    /// The branch name (`braid/<session>/<short>`).
    pub branch: String,
    /// The branch's HEAD commit sha.
    pub head_sha: String,
}

/// The git-backed [`BranchCreator`]: creates the winner's branch in an
/// isolated worktree (`git worktree add --detach` → `checkout -b` →
/// `apply --index` → `commit`) so the branch and its HEAD are real —
/// the A2 outcome is reviewable and reversible through the M144 ledger.
/// The daemon's settings own the worktree parent; nothing outside it is
/// touched (the M140 worktree discipline).
#[derive(Debug, Default, Clone, Copy)]
pub struct GitWorktreeBranchCreator;

impl BranchCreator for GitWorktreeBranchCreator {
    fn create_branch(&self, repo: &str, branch: &str, patch: &str) -> Result<CreatedBranch> {
        let repo_path = Path::new(repo);
        let worktree = repo_path.join("fanout-winner-wt");
        run_git(
            repo_path,
            &[
                "worktree",
                "add",
                "--detach",
                &worktree.display().to_string(),
            ],
        )?;
        let outcome = (|| -> Result<CreatedBranch> {
            run_git(&worktree, &["checkout", "-b", branch])?;
            let patch_file = worktree.join("fanout-variant.patch");
            std::fs::write(&patch_file, patch).context("writing the variant patch")?;
            run_git(&worktree, &["apply", "--index", "fanout-variant.patch"])?;
            run_git(&worktree, &["commit", "-m", "feat: fan-out winner variant"])?;
            let head_sha = run_git(&worktree, &["rev-parse", "HEAD"])?
                .trim()
                .to_string();
            Ok(CreatedBranch {
                branch: branch.to_string(),
                head_sha,
            })
        })();
        // INV-13/12: the scratch worktree never lingers after the pick.
        // best-effort prune; a stale worktree registration is retried by the next prune (M29 T2)
        let _ = std::fs::remove_dir_all(&worktree);
        // best-effort prune; a stale worktree registration is retried by the next prune (M29 T2)
        let _ = run_git(repo_path, &["worktree", "prune"]);
        outcome
    }
}

/// One git invocation with the scrub environment (the M195
/// `run_git` convention: no network prompts, no inherited config).
///
/// # Errors
///
/// [`anyhow::Error`] when git is missing or exits non-zero.
fn run_git(dir: &Path, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .with_context(|| format!("running git {args:?}"))?;
    if !output.status.success() {
        anyhow::bail!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The pick-winner outcome (A2): what was created, recorded and
/// archived — ids and branch names only, never file contents (the M144
/// ledger discipline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinnerOutcome {
    /// The winning variant's session.
    pub winner_session: String,
    /// The created branch (`braid/<session>/<short>`).
    pub branch: String,
    /// The branch's HEAD commit sha.
    pub head_sha: String,
    /// The stable `git patch-id --stable` identity of the winner's
    /// commit (the M195 rebuild's relink key).
    pub patch_id: String,
    /// The sessions whose variants were archived, in result order.
    pub archived: Vec<String>,
}

/// Executes the user's pick (A2): creates the winner's branch through
/// the [`BranchCreator`] seam, records the real provenance row (the git
/// patch-id identity, the agent attribution riding the variant artifact
/// — M195 T1) and archives the other variants in the M144 ledger
/// (`fanout_winner` / `fanout_archived` operations, ids and branch names
/// only). The user picked; the runner never picks (INV-12: explicit user
/// action, reversible through the M144 ledger).
///
/// # Errors
///
/// [`anyhow::Error`] when the branch creation, the patch-id pipeline or
/// the store write fails.
pub fn pick_winner(
    service: &ArtifactService,
    results: &[VariantResult],
    artifact_ids: &BTreeMap<String, String>,
    winner_session: &str,
    creator: &dyn BranchCreator,
    repo: &str,
    at_ms: u64,
) -> Result<WinnerOutcome> {
    let winner = results
        .iter()
        .find(|result| result.session_id == winner_session)
        .with_context(|| format!("no variant result for winner `{winner_session}`"))?;
    let artifact_id = artifact_ids
        .get(winner_session)
        .with_context(|| format!("no artifact ingested for `{winner_session}`"))?;

    // The branch name is deterministic in the winning patch's content
    // hash (A2: the M140 `braid/<session>/<short>` grammar).
    let content_sha = hash_hex(winner.patch.as_bytes());
    let branch = winner_branch_name(winner_session, &content_sha[..12]);
    let created = creator.create_branch(repo, &branch, &winner.patch)?;

    // The provenance identity is the real `git patch-id --stable` of the
    // created commit (M195 T3): a rebase keeps it, so the row stays
    // relinkable by the M195 rebuild.
    let patch_id = commit_patch_id(Path::new(repo), &created.head_sha)
        .context("computing the winner commit's patch-id")?;
    let patch_id = patch_id.trim().to_string();
    service.record_provenance(&ProvenanceRequest {
        artifact_id,
        commit_sha: &created.head_sha,
        patch_id: &patch_id,
        repo,
        trailer: None,
    })?;

    let store = service.store();
    let guard = store
        .lock()
        .map_err(|_| anyhow::anyhow!("the artifact store is poisoned"))?;
    guard.record_ledger_entry(&StoredLedgerEntry {
        artifact_id: artifact_id.clone(),
        operation: "fanout_winner".to_string(),
        detail: branch.clone(),
        base_sha: String::new(),
        result_sha: created.head_sha.clone(),
        worktree: String::new(),
        at_ms,
    })?;
    let mut archived = Vec::new();
    for result in results {
        if result.session_id == winner_session {
            continue;
        }
        let Some(id) = artifact_ids.get(&result.session_id) else {
            continue;
        };
        guard.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: id.clone(),
            operation: "fanout_archived".to_string(),
            detail: result.session_id.clone(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: String::new(),
            at_ms,
        })?;
        archived.push(result.session_id.clone());
    }
    drop(guard);

    Ok(WinnerOutcome {
        winner_session: winner_session.to_string(),
        branch,
        head_sha: created.head_sha,
        patch_id,
        archived,
    })
}
