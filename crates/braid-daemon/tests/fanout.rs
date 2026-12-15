//! M151 daemon runner tests (`docs/milestones/M151.md`): the fan-out
//! runner over the composer-delivery seam, the variant-artifact ingest
//! and the pick-winner execution.
//!
//! The acceptance criteria pinned here, quoted for plan-fidelity:
//!
//! > **A1.** Fan-out to 3 mock agents shows live aggregated status and
//! > produces comparable artifacts.
//! > **A2.** Picking a winner creates a branch with provenance and
//! > archives the others.
//!
//! The runner never reads a wall clock (the M182 loop-guard discipline):
//! every stamp comes from the plan's dispatch stamps, so the staggered
//! path is deterministic without sleeps (M24). The pick-winner fixture
//! drives a real throwaway git repository (the `git()` helper pattern of
//! the M195 rebuild tests), so the provenance row's patch-id is the real
//! `git patch-id --stable` identity and the A2 branch is a real branch.

#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use braid_daemon::fanout::{
    BranchCreator, CreatedBranch, FanoutRunner, MockFanoutComposer, ingest_variant, pick_winner,
};
use braid_model::fanout::{
    FanoutRequest, FanoutStatus, FanoutTarget, VariantResult, plan_fanout, winner_branch_name,
};
use braid_store::artifacts::{ArtifactService, DesktopOpener};
use braid_store::sqlite::SqliteStore;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

/// The `git()` helper (the M195 rebuild-test convention).
///
/// # Errors
///
/// Fails when git exits non-zero.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The throwaway artifact store (tempdir CAS + SQLite).
///
/// # Errors
///
/// Fails when the store cannot open.
fn service_at(root: &Path) -> Result<ArtifactService> {
    let (db, _notice) = SqliteStore::open(&root.join("braid.db"))?;
    let service = ArtifactService::new(
        &root.join("cas"),
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(DesktopOpener),
    )?;
    Ok(service)
}

/// A test [`BranchCreator`] that runs the real git worktree flow: create
/// the branch in an isolated worktree, apply the patch, commit. The
/// production daemon wires the M140 apply engine behind the same trait.
struct GitBranchCreator {
    repos: Mutex<Vec<String>>,
}

impl BranchCreator for GitBranchCreator {
    /// Creates `branch` in `repo` carrying `patch` (A2) with real git.
    ///
    /// # Errors
    ///
    /// Fails when any git step fails.
    fn create_branch(&self, repo: &str, branch: &str, patch: &str) -> Result<CreatedBranch> {
        let worktree = PathBuf::from(repo).join("fanout-wt");
        git(
            Path::new(repo),
            &[
                "worktree",
                "add",
                "--detach",
                &worktree.display().to_string(),
            ],
        )?;
        git(&worktree, &["checkout", "-b", branch])?;
        let patch_file = worktree.join("fanout-variant.patch");
        std::fs::write(&patch_file, patch).context("writing the variant patch")?;
        git(&worktree, &["apply", "--index", "fanout-variant.patch"])?;
        git(&worktree, &["commit", "-m", "feat: fan-out winner variant"])?;
        let head_sha = git(&worktree, &["rev-parse", "HEAD"])?.trim().to_string();
        if let Ok(mut guard) = self.repos.lock() {
            guard.push(repo.to_string());
        }
        Ok(CreatedBranch {
            branch: branch.to_string(),
            head_sha,
        })
    }
}

/// Builds the three-target request and plan (the A1 shape) with a
/// 250 ms stagger.
fn plan() -> (FanoutRequest, braid_model::fanout::FanoutPlan) {
    let request = FanoutRequest {
        pack: "the shared context pack\n".repeat(8),
        adaptation: Some("Variant for {platform}".to_string()),
        targets: vec![
            FanoutTarget {
                session_id: "session:s1@zai".to_string(),
                platform: "zai".to_string(),
            },
            FanoutTarget {
                session_id: "session:s2@claude".to_string(),
                platform: "claude".to_string(),
            },
            FanoutTarget {
                session_id: "session:s3@chatgpt".to_string(),
                platform: "chatgpt".to_string(),
            },
        ],
        stagger_ms: 250,
        over_limit_confirmed: false,
    };
    let plan = plan_fanout(&request, 1_760_000_000_000).expect("the three-target plan plans");
    (request, plan)
}

/// A1: the runner dispatches the three adapted packs through the sink
/// (one target failing), the aggregate fold answers the live status and
/// the results become comparable artifacts (ingested into the CAS with
/// their variant session attribution).
#[test]
fn a1_three_mock_agents_reach_live_status_and_comparable_artifacts() -> Result<()> {
    let (_request, plan) = plan();
    let runner = FanoutRunner::new();

    // The composer seam: the chatgpt target refuses the insertion (the
    // delivery failure path A1 must show).
    let mut sink = MockFanoutComposer::new();
    sink.fail_for.insert("session:s3@chatgpt".to_string());
    let report = runner.run(&plan, &mut sink)?;

    ensure!(report.delivered.len() == 2, "A1: two targets delivered");
    ensure!(
        report.failed == vec!["session:s3@chatgpt".to_string()],
        "A1: the failing target is named"
    );
    ensure!(
        sink.delivered.len() == 3,
        "A1: every target was attempted exactly once (INV-14)"
    );

    let aggregate = runner.aggregate(&plan)?;
    ensure!(
        aggregate.per_target["session:s1@zai"] == FanoutStatus::Delivered
            && aggregate.per_target["session:s2@claude"] == FanoutStatus::Delivered,
        "A1: the acknowledged targets show Delivered"
    );
    ensure!(
        aggregate.per_target["session:s3@chatgpt"] == FanoutStatus::Failed,
        "A1: the refused target shows Failed (INV-15 honest state)"
    );
    ensure!(
        aggregate.delivered == 2 && aggregate.failed == 1,
        "A1: counts roll up"
    );

    // T1: the results become artifacts for comparison — two variants
    // land in the CAS with their session attribution.
    let base = tempfile::tempdir()?;
    let service = service_at(base.path())?;
    let mut artifact_ids = BTreeMap::new();
    for (session, patch) in [
        ("session:s1@zai", "+winner\n+shared\n"),
        ("session:s2@claude", "+winner\n+shared\n"),
    ] {
        let result = VariantResult {
            session_id: session.to_string(),
            platform: session.split('@').next_back().unwrap_or("web").to_string(),
            patch: patch.to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        };
        let ingested = ingest_variant(&service, &result, 1_760_000_001_000)?;
        artifact_ids.insert(session.to_string(), ingested.id.clone());
    }
    ensure!(artifact_ids.len() == 2, "A1: two comparable artifacts");
    for id in artifact_ids.values() {
        let artifact = service.get(id)?.context("the variant artifact exists");
        ensure!(artifact.is_ok(), "A1: the variant artifact is retrievable");
    }
    Ok(())
}

/// A2: picking a winner creates a real branch with a real provenance row
/// (the git patch-id identity) and archives the other variants in the
/// M144 ledger.
#[test]
fn a2_pick_winner_creates_branch_with_provenance_and_archives_others() -> Result<()> {
    let base = tempfile::tempdir()?;
    let repo = base.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    git(&repo, &["config", "user.email", "ci@contextbraid.dev"])?;
    git(&repo, &["config", "user.name", "CI"])?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-q", "-m", "feat: seed"])?;

    let service = service_at(base.path())?;
    let results = vec![
        VariantResult {
            session_id: "session:s1@zai".to_string(),
            platform: "zai".to_string(),
            patch: "--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+winner\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        },
        VariantResult {
            session_id: "session:s2@claude".to_string(),
            platform: "claude".to_string(),
            patch: "--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+loser\n".to_string(),
            tests_passed: Some(true),
            test_summary: "2 passed".to_string(),
        },
        VariantResult {
            session_id: "session:s3@chatgpt".to_string(),
            platform: "chatgpt".to_string(),
            patch: "--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+other\n".to_string(),
            tests_passed: Some(false),
            test_summary: "1 failed".to_string(),
        },
    ];
    let mut artifact_ids = BTreeMap::new();
    for (index, result) in results.iter().enumerate() {
        let ingested = ingest_variant(&service, result, 1_760_000_001_000 + u64::try_from(index)?)?;
        artifact_ids.insert(result.session_id.clone(), ingested.id.clone());
    }

    let creator = GitBranchCreator {
        repos: Mutex::new(Vec::new()),
    };
    let outcome = pick_winner(
        &service,
        &results,
        &artifact_ids,
        "session:s1@zai",
        &creator,
        &repo.display().to_string(),
        1_760_000_002_000,
    )?;

    // A2: the branch is `braid/<session>/<short>` (the M140 grammar) and
    // really exists.
    ensure!(
        outcome.branch.starts_with("braid/session-s1-zai/"),
        "A2: the winner branch carries the session grammar"
    );
    ensure!(
        outcome.branch == {
            let short = braid_store::cas::hash_hex(results[0].patch.as_bytes());
            winner_branch_name("session:s1@zai", &short)
        },
        "A2: the branch name is deterministic in the winning patch"
    );
    ensure!(
        !outcome.head_sha.is_empty(),
        "A2: the branch carries a real commit"
    );
    let branches = git(&repo, &["branch", "--list", &outcome.branch])?;
    ensure!(
        !branches.trim().is_empty(),
        "A2: the branch really exists in the repo"
    );

    // A2: the provenance row is real — the git patch-id identity, the
    // winner's artifact and its agent attribution (M195 T1).
    let rows = service.provenance(&braid_store::provenance::ProvenanceQuery {
        repo: None,
        since_ms: None,
        until_ms: None,
        limit: 10,
    })?;
    ensure!(rows.len() == 1, "A2: exactly one provenance row");
    ensure!(
        rows[0].commit_sha == outcome.head_sha,
        "A2: the row follows the winner's commit"
    );
    ensure!(
        rows[0].platform == "zai" && rows[0].session_id == "session:s1@zai",
        "A2: the agent attribution rides the artifact document"
    );

    // A2: the others are archived in the ledger (the M144 audit trail —
    // ids and branches only, never file contents).
    let ledger = service.ledger(10)?;
    let winner_rows = ledger
        .iter()
        .filter(|entry| entry.operation == "fanout_winner")
        .count();
    let archived_rows = ledger
        .iter()
        .filter(|entry| entry.operation == "fanout_archived")
        .count();
    ensure!(winner_rows == 1, "A2: the winner records one ledger row");
    ensure!(archived_rows == 2, "A2: the two losers are archived");
    ensure!(
        outcome.archived
            == vec![
                "session:s2@claude".to_string(),
                "session:s3@chatgpt".to_string()
            ],
        "A2: the archived list names the losers in result order"
    );
    Ok(())
}
