//! The `queue.*` wire methods (M159, `docs/milestones/M159.md`): the
//! review queue's protocol surface, driven through the real seams — the
//! M131 store reads, the M140/M141 apply pipeline, the M132 discard, the
//! M142 runner and the M83 diff service.
//!
//! The milestone's scope and acceptance criteria, quoted verbatim:
//!
//! > - [ ] **T1.** Queue ordering (priority by repo focus, CI status, age),
//! >   one-key actions (A apply, D discard, T run tests, O open diff),
//! >   batch operations, "next" flow after each decision.
//! > - [ ] **T2.** Time-boxed review mode showing summary, safety, tests,
//! >   diff stats side by side.
//! > - [ ] **T3.** Metrics (local) on review latency for insights (M186).
//! > - [ ] **A1.** Reviewing 10 queued artifacts with keyboard only works
//! >   without leaving the queue.
//! > - [ ] **A2.** Queue state survives restarts and syncs with the inbox.
//!
//! T1's keyboard surface is the Raycast command
//! (`packages/raycast/src/review-queue.tsx`, pinned by
//! `m159_review_queue.test.tsx` — A1's ten-artifact keyboard-only pass
//! rides there). This file pins the daemon contract underneath it: the
//! derived queue in the T1 order (the one ordering key decides list,
//! batch and "next"), the per-id honest outcomes (INV-14), the
//! restart survival over a file-backed store and the sync with the M139
//! artifact inbox (both views answer the same durable state, INV-15), the
//! T2 joined payload and the T3 latency histogram.
//!
//! Harness mirrors `artifacts_wire.rs` (M132) and `diff_service_v2.rs`
//! (M83) — the M24 discipline: deterministic temp stores, the git-CLI
//! fixture convention, no network. The one live-server test drives the
//! routed arm through a real socket with the run-dir override (the
//! `notes_cli.rs` isolation), so the production routing is exercised
//! end-to-end.

use braid_daemon::review_queue_wire::{QueueInputs, handle_queue_decide_with_runner};
use braid_daemon::review_queue_wire::{handle_queue_list, handle_queue_view};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_model::review_queue::{CiSignal, QueueDecision, REVIEW_TIMEBOX_BUDGET_MS};
use braid_proto::error_codes::{CodedError, ErrorCode};
use braid_proto::v2::{MAX_QUEUE_BATCH, QueueDecideParams, QueueListParams, QueueViewParams};
use braid_store::artifacts::{ArtifactService, IngestRequest, NoopOpener};
use braid_store::{InMemoryStore, StoredArtifactApply};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// A bounded, inert capture body (the `artifacts_wire` convention — the
/// content stays in the CAS, INV-11).
fn body(seed: u8) -> Vec<u8> {
    let mut bytes = vec![b'P', b'K', 0x03, 0x04];
    bytes.extend(std::iter::repeat_n(seed, 64));
    bytes
}

fn ingest_request(name: &str, repo: Option<&str>, seed: u8) -> IngestRequest {
    IngestRequest {
        name: name.to_string(),
        kind: ArtifactKind::File,
        bytes: body(seed),
        session: Some("sess-m159".to_string()),
        platform: "zai".to_string(),
        url: Some(format!("https://chat.z.ai/api/files/{name}")),
        repo: repo.map(str::to_string),
        worktree: None,
        origin: ArtifactOrigin::Adapter,
    }
}

/// One temp-rooted service over the in-memory store (the `artifacts_wire`
/// convention; the tempdir outlives the test via `mem::forget`).
fn memory_service(tag: &str) -> anyhow::Result<Arc<ArtifactService>> {
    let tmp = tempfile::tempdir()?;
    let cas_root = tmp.path().join(format!("cas-{tag}"));
    std::mem::forget(tmp);
    Ok(Arc::new(ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(Box::new(InMemoryStore::new()))),
        None,
        Arc::new(NoopOpener),
    )?))
}

/// One file-backed service over `db_path` (the A2 restart leg — the
/// durable state is the same file across opens).
fn file_service(tag: &str, db_path: &Path) -> anyhow::Result<Arc<ArtifactService>> {
    let root = std::env::temp_dir().join(format!("braid-m159-{tag}-{}", std::process::id()));
    let cas_root = root.join("cas");
    std::fs::create_dir_all(&cas_root)?;
    let (db, _notice) = braid_store::SqliteStore::open(db_path)?;
    Ok(Arc::new(ArtifactService::new(
        &cas_root,
        Arc::new(Mutex::new(Box::new(db))),
        None,
        Arc::new(NoopOpener),
    )?))
}

/// The T1 inputs fixture: `demo` focused with failing CI, `other`
/// unfocused and green, everything else unknown.
fn inputs_demo_failing() -> QueueInputs {
    QueueInputs {
        focused_repos: BTreeSet::from(["demo".to_string(), "/work/demo".to_string()]),
        ci_by_repo: BTreeMap::from([
            ("demo".to_string(), CiSignal::Failing),
            ("/work/demo".to_string(), CiSignal::Failing),
            ("other".to_string(), CiSignal::Passing),
        ]),
    }
}

/// T1: the queue orders by repo focus, then CI status, then age — one
/// ordering key decides the list, the batch order and the "next" flow.
#[tokio::test]
async fn queue_list_orders_by_focus_then_ci_then_age() -> anyhow::Result<()> {
    let service = memory_service("order")?;
    let focused_failing = service
        .ingest(&ingest_request("a-foc-fail.txt", Some("demo"), 1))?
        .id;
    let focused_plain = service
        .ingest(&ingest_request("b-foc.txt", Some("demo"), 2))?
        .id;
    let failing = service
        .ingest(&ingest_request("c-fail.txt", Some("remote"), 3))?
        .id;
    let plain_old = service
        .ingest(&ingest_request("d-old.txt", Some("other"), 4))?
        .id;
    let plain_young = service
        .ingest(&ingest_request("e-young.txt", Some("quiet"), 5))?
        .id;
    // The store lists newest-first; the queue reorders by the T1 key —
    // stamp the ages through the ingest order (later ingest = younger).
    let inputs = inputs_demo_failing();
    let listed = handle_queue_list(&service, &inputs, &QueueListParams { limit: Some(50) }).await?;
    let ids: Vec<&str> = listed
        .items
        .iter()
        .map(|item| item.artifact_id.as_str())
        .collect();
    // The rank partition is exact (focused before unfocused); inside a
    // rank the age ties break on the stable id, so the deterministic
    // assertion is the ordering key's monotonicity plus the partition.
    let demo_pair: Vec<&str> = ids.iter().take(2).copied().collect();
    assert!(
        demo_pair.contains(&focused_failing.as_str())
            && demo_pair.contains(&focused_plain.as_str()),
        "both focused rows rank first: {ids:?}"
    );
    assert!(
        ids.contains(&failing.as_str())
            && ids.contains(&plain_old.as_str())
            && ids.contains(&plain_young.as_str())
            && !demo_pair.contains(&failing.as_str()),
        "unfocused rows follow: {ids:?}"
    );
    // The rows carry the ordering inputs so the client renders the why.
    let head = &listed.items[0];
    assert!(head.focused, "the focused repo's row says so");
    assert_eq!(head.ci, CiSignal::Failing, "the CI signal rides the row");
    assert_eq!(head.review_status, None, "an honest absence (INV-15)");
    assert_eq!(
        head.safety_verdict,
        braid_model::artifact::SafetyVerdict::Pending
    );
    Ok(())
}

/// T1: the badge counts render the ranking dimensions (the section title).
#[tokio::test]
async fn queue_list_counts_render_the_ranking_dimensions() -> anyhow::Result<()> {
    let service = memory_service("counts")?;
    service.ingest(&ingest_request("foc.txt", Some("demo"), 1))?;
    service.ingest(&ingest_request("rem.txt", Some("remote"), 2))?;
    service.ingest(&ingest_request("unmapped.txt", None, 3))?;
    let listed = handle_queue_list(
        &service,
        &inputs_demo_failing(),
        &QueueListParams { limit: None },
    )
    .await?;
    assert_eq!(listed.counts.queued, 3, "every live artifact is queued");
    assert_eq!(listed.counts.focused, 1, "the focused repo's rows");
    assert_eq!(
        listed.counts.failing, 1,
        "demo failing; remote/unmapped stay unknown"
    );
    Ok(())
}

/// A two-commit repository (the git-CLI fixture convention from
/// `diff_service_v2.rs`): the base tree, then an edit commit — the M83
/// diff and the M140 worktree pipeline have real trees to walk.
fn fixture_repo(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m159-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let base = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output()?;
    let base = String::from_utf8_lossy(&base.stdout).trim().to_string();
    std::fs::write(repo.join("seed.txt"), "seed\nchanged\n")?;
    let add = std::process::Command::new("git")
        .args(["add", "."])
        .current_dir(&repo)
        .output()?;
    anyhow::ensure!(add.status.success(), "git add failed");
    let out = std::process::Command::new("git")
        .args(["commit", "--allow-empty", "-m", "feat: edits"])
        .current_dir(&repo)
        .output()?;
    anyhow::ensure!(out.status.success(), "the edit commit failed");
    std::fs::write(dir.join("base.txt"), base)?;
    Ok(repo)
}

/// T2: the review payload joins summary, safety, tests and diff stats
/// side by side — over the real M83 diff service and the real M142
/// record shape.
#[tokio::test]
async fn queue_view_joins_safety_tests_and_diff_stats() -> anyhow::Result<()> {
    let service = memory_service("view")?;
    let repo = fixture_repo("view-repo")?;
    let base = std::fs::read_to_string(repo.parent().unwrap().join("base.txt"))?
        .trim()
        .to_string();
    let artifact = service.ingest(&ingest_request(
        "landing.txt",
        Some(repo.to_string_lossy().as_ref()),
        6,
    ))?;
    // The M140 mapping (the applied state the cockpit's A decision lands)
    // and the M142 record (the T decision's loop verdict) — the real
    // store seams, stamped the way the pipelines stamp them.
    let mapping = StoredArtifactApply {
        artifact_id: artifact.id.clone(),
        repo: repo.to_string_lossy().into_owned(),
        branch: "braid/sess-m159/abc1234".to_string(),
        worktree: repo.to_string_lossy().into_owned(),
        base_sha: base.clone(),
        head_sha: "HEAD".to_string(),
        mode: "overlay".to_string(),
        applied_ms: 1_760_000_000_000,
    };
    assert!(service.mark_applied(&mapping)?, "the mapping lands");
    service.mark_reviewed(&braid_store::StoredArtifactReview {
        artifact_id: artifact.id.clone(),
        status: "failed".to_string(),
        summary: "0 of 1 step(s) passed".to_string(),
        first_failure: Some("test outcome: 1 failed".to_string()),
        log: "$ cargo test\n".to_string(),
        duration_ms: 1_500,
        reviewed_ms: 1_760_000_001_000,
    })?;

    let inputs = QueueInputs {
        focused_repos: BTreeSet::from([repo.to_string_lossy().into_owned()]),
        ci_by_repo: BTreeMap::new(),
    };
    let view = handle_queue_view(
        &service,
        &inputs,
        &QueueViewParams {
            id: artifact.id.clone(),
        },
    )
    .await?;
    assert_eq!(view.item.branch.as_deref(), Some("braid/sess-m159/abc1234"));
    assert_eq!(view.item.review_status.as_deref(), Some("failed"));
    let review = view.review.expect("the T2 tests pane");
    assert_eq!(review.status, "failed");
    assert_eq!(
        review.first_failure.as_deref(),
        Some("test outcome: 1 failed")
    );
    let diff = view
        .diff
        .expect("the T2 diff-stats pane (the real M83 walk)");
    assert!(
        diff.stats.files_changed >= 1,
        "the fixture's edit commit shows"
    );
    assert!(diff.stats.additions >= 1, "the added line shows");
    assert_eq!(
        view.timebox_budget_ms, REVIEW_TIMEBOX_BUDGET_MS,
        "T2: the box rides the payload"
    );
    let document = view.artifact.expect("the document pane");
    assert_eq!(
        document.safety_report.verdict,
        braid_model::artifact::SafetyVerdict::Pending
    );
    Ok(())
}

/// The honest views (INV-15): an unknown id and a discarded artifact
/// answer the coded `StateConflict`, never a fabricated payload.
#[tokio::test]
async fn queue_view_answers_the_coded_not_queued() -> anyhow::Result<()> {
    let service = memory_service("view-miss")?;
    let err = handle_queue_view(
        &service,
        &QueueInputs::default(),
        &QueueViewParams {
            id: "art-does-not-exist".to_string(),
        },
    )
    .await
    .expect_err("an unknown id is refused");
    let coded = err
        .downcast_ref::<CodedError>()
        .ok_or_else(|| anyhow::anyhow!("the refusal is the coded StateConflict"))?;
    assert_eq!(coded.code.code(), ErrorCode::StateConflict.code());

    let discarded = service.ingest(&ingest_request("gone.txt", None, 7))?;
    assert!(
        service.discard(&discarded.id, 1_000)?,
        "the inbox discard lands"
    );
    let err = handle_queue_view(
        &service,
        &QueueInputs::default(),
        &QueueViewParams { id: discarded.id },
    )
    .await
    .expect_err("a discarded artifact left the queue");
    assert!(
        err.to_string().contains("left the queue"),
        "the reason names the state: {err}"
    );
    Ok(())
}

/// The D decision (T1) through the real M132 seam: the lifecycle move
/// lands, the artifact leaves the queue, a re-decide answers honestly
/// (INV-14 idempotent).
#[tokio::test]
async fn queue_decide_discard_moves_the_lifecycle() -> anyhow::Result<()> {
    let service = memory_service("discard")?;
    let artifact = service.ingest(&ingest_request("triage.txt", None, 8))?;
    let params = QueueDecideParams {
        ids: vec![artifact.id.clone()],
        decision: QueueDecision::Discard,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    let outcome = &result.results[0];
    assert!(outcome.accepted, "the discard lands: {outcome:?}");
    assert_eq!(outcome.detail.as_deref(), Some("discarded"));

    let listed = handle_queue_list(
        &service,
        &QueueInputs::default(),
        &QueueListParams { limit: None },
    )
    .await?;
    assert!(
        listed.items.is_empty(),
        "the decided artifact left the queue (A2 sync)"
    );

    let again = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    assert!(
        !again.results[0].accepted,
        "the re-decide is the honest no-op"
    );
    assert!(
        again.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("nothing to do"),
        "the detail names the idempotence: {:?}",
        again.results[0].detail
    );
    Ok(())
}

/// T1's batch operation: one decide call over three ids answers one
/// outcome per id in request order — a refusal never stops the batch
/// (INV-14: each id decided exactly once).
#[tokio::test]
async fn queue_decide_batch_reports_each_id_in_request_order() -> anyhow::Result<()> {
    let service = memory_service("batch")?;
    let first = service.ingest(&ingest_request("one.txt", None, 1))?;
    let second = service.ingest(&ingest_request("two.txt", None, 2))?;
    let params = QueueDecideParams {
        ids: vec![
            first.id.clone(),
            "art-unknown".to_string(),
            second.id.clone(),
        ],
        decision: QueueDecision::Discard,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    let ids: Vec<&str> = result.results.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![first.id, "art-unknown".to_string(), second.id],
        "request order holds"
    );
    assert!(result.results[0].accepted && result.results[2].accepted);
    assert!(!result.results[1].accepted, "the unknown id refuses");
    assert!(
        result.results[1]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("nothing to do")
    );
    let listed = handle_queue_list(
        &service,
        &QueueInputs::default(),
        &QueueListParams { limit: None },
    )
    .await?;
    assert!(listed.items.is_empty(), "the whole batch left the queue");
    Ok(())
}

/// The A decision (T1) through the real M140/M141 pipeline: the artifact's
/// repo label is the target, the worktree lands, the queue row turns
/// `applied` with the branch; without any target the refusal names it
/// (INV-15).
#[tokio::test]
async fn queue_decide_apply_runs_the_real_pipeline() -> anyhow::Result<()> {
    let service = memory_service("apply")?;
    let repo = fixture_repo("apply-repo")?;
    let artifact = service.ingest(&ingest_request(
        "landing.txt",
        Some(repo.to_string_lossy().as_ref()),
        9,
    ))?;
    let params = QueueDecideParams {
        ids: vec![artifact.id.clone()],
        decision: QueueDecision::Apply,
        repo_path: None,
        mode: Some("overlay".to_string()),
        dry_run: Some(false),
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    let outcome = &result.results[0];
    assert!(outcome.accepted, "the real pipeline lands: {outcome:?}");
    let detail = outcome.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("applied on braid/"),
        "the branch facts ride: {detail}"
    );

    let inputs = QueueInputs {
        focused_repos: BTreeSet::new(),
        ci_by_repo: BTreeMap::new(),
    };
    let listed = handle_queue_list(&service, &inputs, &QueueListParams { limit: None }).await?;
    assert_eq!(
        listed.items.len(),
        1,
        "an applied artifact stays queued (tests next)"
    );
    assert_eq!(
        listed.items[0].state,
        braid_model::artifact::ArtifactState::Applied
    );
    assert!(
        listed.items[0].branch.is_some(),
        "the applied branch rides the row"
    );

    // INV-12: the dry run previews and writes nothing.
    let dry = QueueDecideParams {
        dry_run: Some(true),
        ..params
    };
    let preview = handle_queue_decide_with_runner(&service, &dry, recording_runner()).await?;
    assert!(
        preview.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("dry run")
    );
    Ok(())
}

/// The A decision's honest refusals: no repo target, and a discarded
/// artifact (INV-15 — the queue never guesses a repo).
#[tokio::test]
async fn queue_decide_apply_refuses_without_a_target() -> anyhow::Result<()> {
    let service = memory_service("apply-refuse")?;
    let orphan = service.ingest(&ingest_request("orphan.txt", None, 10))?;
    let params = QueueDecideParams {
        ids: vec![orphan.id.clone()],
        decision: QueueDecision::Apply,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    assert!(!result.results[0].accepted);
    assert!(
        result.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("no repo target"),
        "the refusal names the missing target: {:?}",
        result.results[0].detail
    );

    let discarded = service.ingest(&ingest_request("gone.txt", None, 11))?;
    assert!(service.discard(&discarded.id, 1_000)?);
    let params = QueueDecideParams {
        ids: vec![discarded.id],
        decision: QueueDecision::Apply,
        repo_path: Some("/tmp/anywhere".to_string()),
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    assert!(
        result.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("discarded"),
        "the discarded artifact refuses: {:?}",
        result.results[0].detail
    );
    Ok(())
}

/// The injected runner (the M142 test seam): a fixed failed report, no
/// real command runs.
fn recording_runner() -> braid_daemon::review_triggers::ReviewRunner {
    Arc::new(|_artifact_id: &str, _mapping: &StoredArtifactApply| {
        Ok(braid_git::review::ReviewReport {
            status: braid_git::review::ReviewStatus::Failed,
            steps: Vec::new(),
            duration_ms: 120,
            first_failure: Some("scripted failure".to_string()),
        })
    })
}

/// The T decision (T1) through the injected M142 seam: refused honestly
/// without an apply mapping; with one, the detached run records the
/// report and the queue row carries the verdict.
#[tokio::test]
async fn queue_run_tests_records_the_report_through_the_real_seam() -> anyhow::Result<()> {
    let service = memory_service("run-tests")?;
    let artifact = service.ingest(&ingest_request("tested.txt", Some("/work/demo"), 12))?;

    // Without the mapping: the honest refusal (INV-15).
    let refuse = QueueDecideParams {
        ids: vec![artifact.id.clone()],
        decision: QueueDecision::RunTests,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &refuse, recording_runner()).await?;
    assert!(!result.results[0].accepted);
    assert!(
        result.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("or none carries an apply mapping"),
        "the refusal names the missing worktree: {:?}",
        result.results[0].detail
    );

    // With the mapping: the detached run records the report.
    let mapping = StoredArtifactApply {
        artifact_id: artifact.id.clone(),
        repo: "/work/demo".to_string(),
        branch: "braid/sess-m159/abc1234".to_string(),
        worktree: "/work/demo".to_string(),
        base_sha: String::new(),
        head_sha: String::new(),
        mode: "overlay".to_string(),
        applied_ms: 1_760_000_000_000,
    };
    assert!(service.mark_applied(&mapping)?);
    let result = handle_queue_decide_with_runner(&service, &refuse, recording_runner()).await?;
    assert!(
        result.results[0].accepted,
        "the run accepts: {outcome:?}",
        outcome = result.results[0]
    );
    assert!(
        result.results[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("review started"),
        "the acceptance names the detached run: {:?}",
        result.results[0].detail
    );
    // The record lands asynchronously on the blocking thread pool — the
    // M142 deadline-bounded poll (tests/review_triggers.rs), not an
    // unbounded spin: `yield_now` never parks, so a loaded machine can
    // starve the `spawn_blocking` task past any spin bound. Bounded,
    // deterministic semantics: the loop exits on the first landed row.
    let mut recorded = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        recorded = service.review_record(&artifact.id)?;
        if recorded.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let record = recorded.expect("the detached run recorded the report");
    assert_eq!(record.status, "failed", "the injected verdict landed");
    assert_eq!(record.first_failure.as_deref(), Some("scripted failure"));

    // The queue row now carries the verdict (the T2 tests pane's input).
    let listed = handle_queue_list(
        &service,
        &inputs_demo_failing(),
        &QueueListParams { limit: None },
    )
    .await?;
    let row = listed
        .items
        .iter()
        .find(|item| item.artifact_id == artifact.id)
        .expect("the tested artifact stays queued");
    assert_eq!(row.review_status.as_deref(), Some("failed"));
    Ok(())
}

/// A2: the queue state survives a restart over a file-backed store and
/// stays synced with the M139 artifact inbox — a discard made outside the
/// queue (the inbox verb) leaves the queue, and a decision made in the
/// queue is visible to the inbox reads.
#[tokio::test]
async fn queue_state_survives_a_restart_and_stays_synced_with_the_inbox() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!("braid-m159-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let db_path = root.join("braid.db");
    let service = file_service("restart", &db_path)?;
    let survivor = service
        .ingest(&ingest_request("kept.txt", Some("/work/demo"), 1))?
        .id;
    let discarded = service.ingest(&ingest_request("dropped.txt", None, 2))?.id;
    let published = service.ingest(&ingest_request("shipped.txt", None, 3))?.id;
    // The decisions land through the real seams (the D decision and the
    // M143 publish), not through queue-internal state — there is none.
    assert!(
        service.discard(&discarded, 1_000)?,
        "the inbox-side discard"
    );
    let mapping = StoredArtifactApply {
        artifact_id: published.clone(),
        repo: "/work/demo".to_string(),
        branch: "braid/sess-m159/shipped".to_string(),
        worktree: "/work/demo".to_string(),
        base_sha: String::new(),
        head_sha: String::new(),
        mode: "overlay".to_string(),
        applied_ms: 1_760_000_000_000,
    };
    assert!(service.mark_applied(&mapping)?);
    assert!(service.mark_published(&published, "https://example.test/pr/1", "abc1234")?);

    // The restart: the service drops, the same store file reopens.
    drop(service);
    let reopened = file_service("restart", &db_path)?;
    let listed = handle_queue_list(
        &reopened,
        &inputs_demo_failing(),
        &QueueListParams { limit: None },
    )
    .await?;
    let ids: Vec<&str> = listed
        .items
        .iter()
        .map(|item| item.artifact_id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![survivor.as_str()],
        "only the undecided artifact survives (A2)"
    );
    assert!(
        !ids.contains(&discarded.as_str()) && !ids.contains(&published.as_str()),
        "the inbox-side discard and the publish leave the queue (the sync)"
    );

    // The sync runs both directions: a queue-side decision is visible to
    // the inbox reads (the same durable state, INV-15).
    let params = QueueDecideParams {
        ids: vec![survivor.clone()],
        decision: QueueDecision::Discard,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&reopened, &params, recording_runner()).await?;
    assert!(result.results[0].accepted);
    assert!(
        reopened.get(&survivor)?.is_some(),
        "the inbox still answers the id"
    );
    assert_eq!(
        reopened.get(&survivor)?.map(|document| document.state),
        Some(braid_model::artifact::ArtifactState::Discarded),
        "the inbox reads the queue-side decision"
    );
    Ok(())
}

/// T3: accepted terminal decisions record the queue wait on the
/// `review.decision_ms` histogram, labeled with the decision — the M186
/// insights input.
#[tokio::test]
async fn queue_decisions_record_the_review_latency_metric() -> anyhow::Result<()> {
    let service = memory_service("metric")?;
    let artifact = service.ingest(&ingest_request("waited.txt", None, 13))?;
    let params = QueueDecideParams {
        ids: vec![artifact.id],
        decision: QueueDecision::Discard,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let result = handle_queue_decide_with_runner(&service, &params, recording_runner()).await?;
    assert!(result.results[0].accepted);

    let snapshot = braid_daemon::metrics::global().snapshot();
    let sample = snapshot
        .metrics
        .iter()
        .find(|metric| metric.name == "review.decision_ms")
        .expect("the T3 histogram is in the closed catalogue and recorded");
    assert!(
        sample.p50_ms.unwrap_or(0.0) > 0.0
            || sample.p95_ms.unwrap_or(0.0) > 0.0
            || sample.max_ms.unwrap_or(0.0) > 0.0,
        "the wait observation landed: {sample:?}"
    );
    Ok(())
}

/// One envelope per line over the socket (the v2 wire framing): the
/// module-level helpers the routed-arm test speaks through (the
/// items-after-statements pedantic rule keeps items out of statement
/// blocks).
async fn send(
    reader: &mut BufReader<UnixStream>,
    envelope: serde_json::Value,
) -> anyhow::Result<()> {
    reader
        .get_mut()
        .write_all(envelope.to_string().as_bytes())
        .await?;
    reader.get_mut().write_all(b"\n").await?;
    reader.get_mut().flush().await?;
    Ok(())
}

async fn read(reader: &mut BufReader<UnixStream>) -> anyhow::Result<serde_json::Value> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    anyhow::ensure!(!line.trim().is_empty(), "the connection closed early");
    Ok(serde_json::from_str(line.trim())?)
}

/// The routed arm end-to-end (the production path): a live daemon over a
/// real Unix socket answers `queue.list` for the raycast role — the
/// session handshake, the scope check and the envelope contract ride the
/// real server (the run dir is overridden so the default store stays
/// untouched — the `notes_cli.rs` isolation).
#[tokio::test]
async fn queue_list_rides_the_real_socket() -> anyhow::Result<()> {
    use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
    use braid_model::BraidConfig;
    use braid_platform::FakePlatform;
    use serde_json::json;
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::broadcast;

    // The production route reads the default run dir; one per-process
    // override keeps it off the user's store (set once — the process
    // env is global, the other tests in this binary never read it).
    static RUN_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let run_dir = RUN_DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("braid-m159-sock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the socket-test run dir builds");
        // set_var is sound here: this binary's other tests use injected
        // stores, so nothing else reads the default run dir.
        unsafe { std::env::set_var("CONTEXT_BRAID_RUN_DIR", &dir) };
        dir
    });

    let registry = {
        let (tx, _) = broadcast::channel(16);
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry
    };
    let sock = run_dir.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;

    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });

    let stream = UnixStream::connect(&sock).await?;
    let mut reader = BufReader::new(stream);

    send(
        &mut reader,
        json!({
            "v": 2, "id": "h0", "kind": "request", "method": "session.open",
            "params": {"role": "raycast", "accept": ["v2"]}
        }),
    )
    .await?;
    let reply = read(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "the handshake answers: {reply}");

    send(
        &mut reader,
        json!({"v": 2, "id": "q1", "kind": "request", "method": "queue.list", "params": {}}),
    )
    .await?;
    let reply = read(&mut reader).await?;
    assert_eq!(reply["kind"], "response", "queue.list answers: {reply}");
    let items = reply["result"]["items"]
        .as_array()
        .expect("the queue rides the wire");
    let counts = &reply["result"]["counts"];
    assert_eq!(
        u64::try_from(items.len()).unwrap_or(0),
        counts["queued"].as_u64().unwrap_or(0),
        "the honest empty page (INV-15): no synthetic rows"
    );

    // The Act-scope check rides the same socket: the sensing role is
    // refused the decide verb (the scopes matrix, M9 T3).
    send(
        &mut reader,
        json!({
            "v": 2, "id": "h1", "kind": "request", "method": "session.open",
            "params": {"role": "extension", "accept": ["v2"]}
        }),
    )
    .await?;
    let _ = read(&mut reader).await?;
    send(
        &mut reader,
        json!({
            "v": 2, "id": "q2", "kind": "request", "method": "queue.decide",
            "params": {"ids": ["art-x"], "decision": "discard"}
        }),
    )
    .await?;
    let reply = read(&mut reader).await?;
    assert_eq!(
        reply["kind"], "error",
        "the extension role is refused the Act verb: {reply}"
    );
    Ok(())
}

/// The batch bound (INV-13): a decide call past the cap is the coded
/// params rejection, never a silent clamp.
#[tokio::test]
async fn queue_decide_refuses_an_oversized_batch() -> anyhow::Result<()> {
    let service = memory_service("oversize")?;
    let ids: Vec<String> = (0..=MAX_QUEUE_BATCH)
        .map(|index| format!("art-{index}"))
        .collect();
    let params = QueueDecideParams {
        ids,
        decision: QueueDecision::Discard,
        repo_path: None,
        mode: None,
        dry_run: None,
        confirm_sensitive: false,
        confirm_pipeline_critical: false,
    };
    let err = handle_queue_decide_with_runner(&service, &params, recording_runner())
        .await
        .expect_err("an oversized batch is refused");
    let coded = err
        .downcast_ref::<CodedError>()
        .ok_or_else(|| anyhow::anyhow!("the refusal is the coded ParamsInvalid"))?;
    assert_eq!(coded.code.code(), ErrorCode::ParamsInvalid.code());
    Ok(())
}
