//! The M159 review-queue demo (`docs/milestones/M159.md`): the triage
//! loop end-to-end over the real in-process seams — ingest three
//! captures, watch the T1 order (focus, CI, age), land an A apply into a
//! real fixture repo, a D discard, and read the T2 review payload.
//!
//! Run: `cargo run -p braid-daemon --example review_queue_demo`.

use braid_daemon::review_queue_wire::{
    QueueInputs, handle_queue_decide_with_runner, handle_queue_list, handle_queue_view,
};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::review_queue::{CiSignal, QueueDecision};
use braid_proto::v2::{QueueDecideParams, QueueListParams, QueueViewParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{BraidStore, InMemoryStore, StoredArtifactApply};
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::sync::{Arc, Mutex};

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async_main())
}

async fn async_main() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join("cas");
    let service = Arc::new(ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(
            Box::new(InMemoryStore::new()) as Box<dyn BraidStore>
        )),
        None,
        Arc::new(NoopOpener),
    )?);

    // A two-commit fixture repo — the real apply target (the M140 edge).
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: &[&[&str]] = &[
        &["init", "-b", "main"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let status = Command::new("git")
            .args(*args)
            .current_dir(&repo)
            .status()?;
        anyhow::ensure!(status.success(), "git {args:?} failed");
    }

    let ingest = |name: &str, repo_label: Option<String>, seed: u8| {
        service.ingest(&IngestRequest {
            name: name.to_string(),
            kind: ArtifactKind::File,
            bytes: vec![b'h', b'i', seed],
            session: Some("sess-demo".to_string()),
            platform: "demo".to_string(),
            url: None,
            repo: repo_label,
            worktree: None,
            origin: ArtifactOrigin::Adapter,
        })
    };
    let landing = ingest("landing.txt", Some(repo.to_string_lossy().into_owned()), 1)?;
    let unrelated = ingest("unrelated.txt", Some("/elsewhere".to_string()), 2)?;

    // T1: the demo repo is focused and failing — it ranks first.
    let inputs = QueueInputs {
        focused_repos: BTreeSet::from([repo.to_string_lossy().into_owned()]),
        ci_by_repo: BTreeMap::from([
            (repo.to_string_lossy().into_owned(), CiSignal::Failing),
            ("/elsewhere".to_string(), CiSignal::Passing),
        ]),
    };
    let listed = handle_queue_list(&service, &inputs, &QueueListParams { limit: None }).await?;
    println!(
        "queue: {:?} (counts {:?})",
        listed
            .items
            .iter()
            .map(|item| item.artifact_id.as_str())
            .collect::<Vec<_>>(),
        listed.counts
    );

    // A apply — the real M140 pipeline lands the worktree.
    let decided = handle_queue_decide_with_runner(
        &service,
        &QueueDecideParams {
            ids: vec![landing.id.clone()],
            decision: QueueDecision::Apply,
            repo_path: None,
            mode: Some("overlay".to_string()),
            dry_run: Some(false),
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
        },
        Arc::new(|id: &str, mapping: &StoredArtifactApply| {
            println!("runner would review {id} on {}", mapping.branch);
            Ok(braid_git::review::ReviewReport {
                status: braid_git::review::ReviewStatus::NoCommands,
                steps: Vec::new(),
                duration_ms: 0,
                first_failure: None,
            })
        }),
    )
    .await?;
    println!("apply: {:?}", decided.results);

    // D discard — the lifecycle move.
    let discarded = handle_queue_decide_with_runner(
        &service,
        &QueueDecideParams {
            ids: vec![unrelated.id.clone()],
            decision: QueueDecision::Discard,
            repo_path: None,
            mode: None,
            dry_run: None,
            confirm_sensitive: false,
            confirm_pipeline_critical: false,
        },
        Arc::new(|_id: &str, _mapping: &StoredArtifactApply| {
            Ok(braid_git::review::ReviewReport {
                status: braid_git::review::ReviewStatus::NoCommands,
                steps: Vec::new(),
                duration_ms: 0,
                first_failure: None,
            })
        }),
    )
    .await?;
    println!("discard: {:?}", discarded.results);

    // T2: the time-boxed review payload for the applied artifact.
    let view = handle_queue_view(
        &service,
        &inputs,
        &QueueViewParams {
            id: landing.id.clone(),
        },
    )
    .await?;
    println!(
        "view: branch={:?} review={:?} diff={:?} timebox_budget_ms={}",
        view.item.branch, view.review, view.diff, view.timebox_budget_ms
    );
    Ok(())
}
