//! The M151 fan-out demo (`docs/milestones/M151.md`): plan a
//! three-target fan-out (A1), dispatch it through the mock composer,
//! fold the live aggregated status, ingest the variants as comparable
//! artifacts and pick a winner in a throwaway git repository (A2).
//!
//! Run: `cargo run -p braid-daemon --example fanout_demo`

use braid_daemon::fanout::{FanoutRunner, MockFanoutComposer, ingest_variant, pick_winner};
use braid_model::fanout::{FanoutRequest, FanoutTarget, VariantResult, plan_fanout};
use braid_store::artifacts::{ArtifactService, DesktopOpener};
use braid_store::sqlite::SqliteStore;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;

    // T1/T3: the plan staggers and carries the data-sharing summary.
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
    let plan = plan_fanout(&request, 1_760_000_000_000)?;
    println!(
        "plan: {} target(s), {} bytes, stagger {} ms",
        plan.summary.target_count, plan.summary.pack_bytes, request.stagger_ms
    );

    // A1: dispatch through the composer seam and fold the live status.
    let runner = FanoutRunner::new();
    let mut sink = MockFanoutComposer::new();
    let report = runner.run(&plan, &mut sink)?;
    let aggregate = runner.aggregate(&plan)?;
    println!(
        "delivered: {:?}, failed: {:?}",
        report.delivered, report.failed
    );
    println!(
        "aggregate: delivered {} failed {}",
        aggregate.delivered, aggregate.failed
    );

    // T1: the results become comparable artifacts.
    let service = ArtifactService::new(
        &dir.path().join("cas"),
        Arc::new(Mutex::new(Box::new(
            SqliteStore::open(&dir.path().join("braid.db"))?.0,
        ))),
        None,
        Arc::new(DesktopOpener),
    )?;
    let mut artifact_ids = BTreeMap::new();
    for (session, patch) in [
        ("session:s1@zai", "+winner\n+shared\n"),
        ("session:s2@claude", "+winner\n+shared\n"),
        ("session:s3@chatgpt", "+other\n"),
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
    println!("artifacts: {:?}", artifact_ids.values().collect::<Vec<_>>());

    // T2: the comparison view's data.
    let comparison = braid_model::fanout::compare_variants(&[
        VariantResult {
            session_id: "session:s1@zai".to_string(),
            platform: "zai".to_string(),
            patch: "+winner\n+shared\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        },
        VariantResult {
            session_id: "session:s2@claude".to_string(),
            platform: "claude".to_string(),
            patch: "+winner\n+shared\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        },
    ]);
    println!(
        "comparison reference: {} (comparable: {})",
        comparison.reference, comparison.comparable
    );

    // A2: pick the winner in a real throwaway repo.
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"][..],
        &["config", "user.name", "CI"][..],
    ] {
        Command::new("git").args(args).current_dir(&repo).output()?;
    }
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    for args in [&["add", "."][..], &["commit", "-q", "-m", "feat: seed"][..]] {
        Command::new("git").args(args).current_dir(&repo).output()?;
    }
    let creator = braid_daemon::fanout::GitWorktreeBranchCreator;
    let outcome = pick_winner(
        &service,
        &[VariantResult {
            session_id: "session:s1@zai".to_string(),
            platform: "zai".to_string(),
            patch: "--- a/seed.txt\n+++ b/seed.txt\n@@ -1 +1,2 @@\n seed\n+winner\n".to_string(),
            tests_passed: Some(true),
            test_summary: "3 passed".to_string(),
        }],
        &artifact_ids,
        "session:s1@zai",
        &creator,
        &repo.display().to_string(),
        1_760_000_002_000,
    )?;
    println!(
        "winner branch: {} at {}",
        outcome.branch,
        &outcome.head_sha[..12]
    );
    println!("archived: {:?}", outcome.archived);
    Ok(())
}
