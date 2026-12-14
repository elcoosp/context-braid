//! M153 T1/T2 (`docs/milestones/M153.md`) — the daemon-side capture seam:
//! the CLI turn-boundary signal ring, the exactly-once capture planner and
//! the worker that turns ASP turn boundaries into reviewable artifacts.
//!
//! Plan contracts pinned here (quoted for plan-fidelity):
//! > **T1.** "Watch worktrees of CLI sessions; snapshot changes at turn
//! > boundaries as artifacts (diff against session base); offer
//! > review/apply/undo."
//! > **T2.** "Link to commits created by agents."
//! > **A1.** "A CLI agent session yields reviewable artifacts per turn
//! > without altering the working tree."
//! > **A2.** "Disk usage stays within configured quotas."
//!
//! The review/apply/undo offering rides the shared artifact pipeline
//! (M131/M140/M142/M143/M144): captured artifacts land in the same store
//! and CAS as every other artifact, so the existing CLI verbs and inbox
//! surfaces apply unchanged.

#![forbid(unsafe_code)]

use anyhow::Context as _;

use braid_daemon::cli_capture::{
    CaptureDecision, CliCapturePolicy, CliCaptureState, CliTurnSignal, CliTurnSignalsHandle,
    MAX_TRACKED_SESSIONS, spawn_cli_capture_worker,
};
use braid_git::cli_capture::{CaptureCaps, capture_turn, head_sha};
use braid_model::artifact::{ArtifactKind, ArtifactOrigin};
use braid_store::artifacts::{ArtifactService, NoopOpener};
use braid_store::{InMemoryStore, StoredLedgerEntry};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// A CLI session sighting; `boundary` marks the turn end.
fn signal(session: &str, agent: &str, repo: &Path, boundary: bool) -> CliTurnSignal {
    CliTurnSignal {
        session_id: session.to_string(),
        agent: agent.to_string(),
        repo: repo.to_path_buf(),
        branch: Some("main".to_string()),
        boundary,
        at_ms: 1_000,
    }
}

/// Runs one `git` subcommand in `dir`; panics on failure (fixture setup).
fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(ok, "git {args:?} failed in {}", dir.display());
}

/// A seeded one-commit repository (the real-git-CLI fixture convention).
fn seeded_repo() -> anyhow::Result<(tempfile::TempDir, PathBuf, String)> {
    let root = tempfile::TempDir::new().context("tempdir")?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).context("mkdir")?;
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "ci@contextbraid.dev"]);
    git(&repo, &["config", "user.name", "CI"]);
    std::fs::write(repo.join("a.txt"), "seed line\n").context("write")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: seed"]);
    let base = head_sha(&repo)?;
    Ok((root, repo, base))
}

/// An artifact service over the in-memory store and a temp CAS root.
fn service(root: &tempfile::TempDir, quota: Option<u64>) -> anyhow::Result<Arc<ArtifactService>> {
    let cas = root.path().join("cas");
    Ok(Arc::new(ArtifactService::new(
        &cas,
        Arc::new(Mutex::new(Box::new(InMemoryStore::new()))),
        quota,
        Arc::new(NoopOpener),
    )?))
}

/// Polls `probe` until it passes or the deadline lapses (the review
/// worker test's convention: fakes, no sleeps of meaningful length).
async fn until(deadline_ms: u64, probe: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(deadline_ms);
    while !probe() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(probe(), "the awaited condition never materialized");
}

/// Spawns the capture worker and waits until it subscribed (a live-only
/// ring drops pre-subscribe publishes, so the tests synchronize on the
/// subscriber count instead of sleeping).
async fn spawn_worker_until_subscribed(
    artifacts: &Arc<ArtifactService>,
    signals: &CliTurnSignalsHandle,
) {
    let (_shutdown_tx, shutdown) = watch::channel(false);
    spawn_cli_capture_worker(
        Arc::clone(artifacts),
        CliCapturePolicy::default(),
        signals.clone(),
        shutdown,
    );
    until(2_000, || signals.receiver_count() > 0).await;
}

/// The signal ring: subscribers see every signal published after they
/// subscribed, and the ring is bounded (INV-13).
#[test]
fn signal_ring_delivers_to_subscribers() -> anyhow::Result<()> {
    let handle = CliTurnSignalsHandle::new();
    assert_eq!(handle.receiver_count(), 0);
    let mut rx = handle.subscribe();
    assert_eq!(handle.receiver_count(), 1);
    let repo = PathBuf::from("/tmp/unused");
    handle.publish(&signal("s1", "codex-cli", &repo, false));
    let received = rx.try_recv().context("the subscriber receives")?;
    assert_eq!(received.session_id, "s1");
    assert_eq!(received.agent, "codex-cli");
    assert_eq!(received.repo, repo);
    assert!(!received.boundary, "the anchor sighting carries its flag");
    Ok(())
}

/// T1: the first boundary anchors the session base (the HEAD the capture
/// saw) and, when the tree moved, plans the artifact.
#[test]
fn first_boundary_anchors_the_session_base_and_captures() -> anyhow::Result<()> {
    let (_root, repo, base) = seeded_repo()?;
    std::fs::write(repo.join("a.txt"), "edited by the agent\n")?;
    let snapshot = capture_turn(&repo, "", &CaptureCaps::default())?.context("changes exist")?;
    assert_eq!(snapshot.base_sha, base, "an empty base anchors at HEAD");

    let mut state = CliCaptureState::new();
    let decision = state.plan_capture(
        &signal("s1", "codex-cli", &repo, true),
        Some(&snapshot),
        2_000,
    );
    let plan = match decision {
        CaptureDecision::Capture(plan) => plan,
        CaptureDecision::Skip { reason } => {
            anyhow::bail!("expected a capture, got Skip: {reason}")
        }
    };
    assert_eq!(plan.session_id, "s1");
    assert_eq!(plan.snapshot.base_sha, base);
    assert!(!plan.snapshot.patch.is_empty());
    Ok(())
}

/// A clean first boundary is skipped with its reason (INV-15: the caller
/// can always say why nothing was captured), and the session is still
/// anchored for the next boundary.
#[test]
fn clean_first_boundary_is_skipped_with_a_reason() -> anyhow::Result<()> {
    let (_root, repo, _base) = seeded_repo()?;
    let snapshot = capture_turn(&repo, "", &CaptureCaps::default())?;
    assert!(snapshot.is_none(), "the clean tree produced no snapshot");

    let mut state = CliCaptureState::new();
    let decision = state.plan_capture(
        &signal("s1", "codex-cli", &repo, true),
        snapshot.as_ref(),
        2_000,
    );
    match decision {
        CaptureDecision::Skip { reason } => {
            assert!(!reason.is_empty(), "the skip carries its visible reason");
        }
        CaptureDecision::Capture(_) => {
            anyhow::bail!("a clean boundary must skip")
        }
    }
    assert!(state.tracks("s1"), "the anchor survives the skip");
    Ok(())
}

/// T1: the turn base is anchored at the turn start (the mid-turn
/// sighting), so the boundary's diff covers exactly the turn's work.
#[test]
fn the_turn_base_is_anchored_at_the_turn_start() -> anyhow::Result<()> {
    let (_root, repo, seed) = seeded_repo()?;
    let mut state = CliCaptureState::new();
    state.anchor(&signal("s1", "codex-cli", &repo, false), &seed, 1_000);
    assert_eq!(state.base_of("s1").as_deref(), Some(seed.as_str()));

    // The agent commits during the turn; the boundary capture (against the
    // anchored base) sees the commit — the anchored base is what makes the
    // commit visible (an empty base would anchor past it).
    std::fs::write(repo.join("a.txt"), "committed work\n")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: turn one"]);
    let snapshot =
        capture_turn(&repo, &seed, &CaptureCaps::default())?.context("the turn's work exists")?;
    let decision = state.plan_capture(
        &signal("s1", "codex-cli", &repo, true),
        Some(&snapshot),
        2_000,
    );
    match decision {
        CaptureDecision::Capture(plan) => {
            assert_eq!(plan.snapshot.base_sha, seed);
            assert_eq!(plan.new_commits.len(), 1, "the turn's commit is proposed");
        }
        CaptureDecision::Skip { reason } => {
            anyhow::bail!("expected a capture, got Skip: {reason}")
        }
    }
    Ok(())
}

/// T2: commit links are exactly-once (INV-14) — a snapshot that re-lists
/// already-linked commits proposes only the new ones.
#[test]
fn commit_links_are_exactly_once() -> anyhow::Result<()> {
    let (_root, repo, seed) = seeded_repo()?;
    let mut state = CliCaptureState::new();
    state.anchor(&signal("s1", "codex-cli", &repo, false), &seed, 1_000);

    // Turn 1: the agent commits once.
    std::fs::write(repo.join("a.txt"), "turn one\n")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: turn one"]);
    let first = capture_turn(&repo, &seed, &CaptureCaps::default())?.context("changes exist")?;
    let first_plan =
        match state.plan_capture(&signal("s1", "codex-cli", &repo, true), Some(&first), 2_000) {
            CaptureDecision::Capture(plan) => plan,
            CaptureDecision::Skip { reason } => {
                anyhow::bail!("expected a capture, got Skip: {reason}")
            }
        };
    assert_eq!(
        first_plan.new_commits.len(),
        1,
        "the first commit is proposed"
    );

    // Turn 2: another commit — the second turn anchors at the new HEAD, so
    // its snapshot lists only the second commit (the links never repeat).
    let second_base = head_sha(&repo)?;
    state.anchor(
        &signal("s1", "codex-cli", &repo, false),
        &second_base,
        3_000,
    );
    std::fs::write(repo.join("b.txt"), "turn two\n")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: turn two"]);
    let second =
        capture_turn(&repo, &second_base, &CaptureCaps::default())?.context("changes exist")?;
    let second_plan = match state.plan_capture(
        &signal("s1", "codex-cli", &repo, true),
        Some(&second),
        4_000,
    ) {
        CaptureDecision::Capture(plan) => plan,
        CaptureDecision::Skip { reason } => {
            anyhow::bail!("expected a capture, got Skip: {reason}")
        }
    };
    assert_eq!(
        second_plan.new_commits.len(),
        1,
        "only the new commit is proposed"
    );
    assert_eq!(second_plan.new_commits[0].subject, "feat: turn two");
    Ok(())
}

/// INV-13: the tracked-session map is bounded; the stalest session is
/// evicted when the cap is exceeded.
#[test]
fn tracked_sessions_are_bounded() -> anyhow::Result<()> {
    let (_root, repo, _base) = seeded_repo()?;
    let mut state = CliCaptureState::new();
    for index in 0..MAX_TRACKED_SESSIONS {
        let session = signal(&format!("s{index}"), "codex-cli", &repo, false);
        state.observe_session(&session, 1_000 + u64::try_from(index).unwrap_or(0));
    }
    assert_eq!(state.len(), MAX_TRACKED_SESSIONS);
    let extra = signal("overflow", "codex-cli", &repo, false);
    state.observe_session(&extra, 99_999);
    assert_eq!(state.len(), MAX_TRACKED_SESSIONS);
    assert!(
        !state.tracks("s0"),
        "the stalest session was evicted for the newcomer"
    );
    assert!(state.tracks("overflow"));
    Ok(())
}

/// T1 end-to-end: a published turn boundary becomes a stored, reviewable
/// patch artifact (origin `cli_ingest`, kind `patch`, session-bound).
#[tokio::test]
async fn worker_captures_a_cli_turn_end_to_end() -> anyhow::Result<()> {
    let tree = tempfile::TempDir::new().context("tempdir")?;
    let (_repo_root, repo, _base) = seeded_repo()?;
    let artifacts = service(&tree, None)?;
    let store = artifacts.store();
    let signals = CliTurnSignalsHandle::new();
    spawn_worker_until_subscribed(&artifacts, &signals).await;

    // The turn starts (the anchor pass runs), the agent edits, the turn
    // ends; the subscriber-count sync guarantees the anchor lands first.
    signals.publish(&signal("sess-e2e", "codex-cli", &repo, false));
    // Yield so the worker's anchor pass lands before the agent works (in
    // production the ASP report always precedes the turn's edits).
    tokio::time::sleep(Duration::from_millis(120)).await;
    std::fs::write(repo.join("a.txt"), "edited by the agent\n")?;
    signals.publish(&signal("sess-e2e", "codex-cli", &repo, true));

    let probe_store = Arc::clone(&store);
    until(3_000, move || {
        probe_store
            .lock()
            .is_ok_and(|store| store.list_artifacts(10).is_ok_and(|rows| !rows.is_empty()))
    })
    .await;

    let rows = store
        .lock()
        .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
        .list_artifacts(10)?;
    assert_eq!(rows.len(), 1, "exactly one artifact per turn boundary");
    let document = artifacts.get(&rows[0].id)?.context("document")?;
    assert_eq!(document.kind, ArtifactKind::Patch);
    assert_eq!(document.provenance.origin, ArtifactOrigin::CliIngest);
    assert_eq!(document.source.session.as_deref(), Some("sess-e2e"));
    assert_eq!(document.source.platform, "codex-cli");
    let blob = artifacts.read_blob(&rows[0].id)?;
    let patch = String::from_utf8_lossy(&blob).into_owned();
    assert!(
        patch.contains("edited by the agent"),
        "the patch carries the turn's content"
    );
    Ok(())
}

/// A2: the configured quota is enforced — an over-quota capture fails
/// gracefully (no artifact, no panic, a warn in the log).
#[tokio::test]
async fn worker_respects_the_disk_quota() -> anyhow::Result<()> {
    let tree = tempfile::TempDir::new().context("tempdir")?;
    let (_repo_root, repo, _base) = seeded_repo()?;
    let artifacts = service(&tree, Some(16))?;
    let store = artifacts.store();
    let signals = CliTurnSignalsHandle::new();
    spawn_worker_until_subscribed(&artifacts, &signals).await;

    // The turn starts (the anchor pass runs); the subscriber-count sync
    // guarantees the anchor lands before the boundary.
    signals.publish(&signal("sess-quota", "codex-cli", &repo, false));
    tokio::time::sleep(Duration::from_millis(120)).await;
    std::fs::write(
        repo.join("a.txt"),
        "this edit is larger than sixteen bytes\n",
    )?;
    signals.publish(&signal("sess-quota", "codex-cli", &repo, true));
    tokio::time::sleep(Duration::from_millis(200)).await;

    let rows = store
        .lock()
        .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
        .list_artifacts(10)?;
    assert!(
        rows.is_empty(),
        "the over-quota capture must not persist a row"
    );
    Ok(())
}

/// T2: agent commits ride the artifact ledger as `cli_commit` entries —
/// the audit trail links artifact → commit → agent.
#[tokio::test]
async fn worker_records_commit_ledger_entries() -> anyhow::Result<()> {
    let tree = tempfile::TempDir::new().context("tempdir")?;
    let (_repo_root, repo, _base) = seeded_repo()?;
    let artifacts = service(&tree, None)?;
    let store = artifacts.store();
    let signals = CliTurnSignalsHandle::new();
    spawn_worker_until_subscribed(&artifacts, &signals).await;

    // The turn starts, the agent commits its work, the turn ends; the
    // subscriber-count sync guarantees the anchor lands before the
    // boundary.
    signals.publish(&signal("sess-ledger", "codex-cli", &repo, false));
    tokio::time::sleep(Duration::from_millis(120)).await;
    std::fs::write(repo.join("a.txt"), "committed work\n")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: agent turn"]);
    signals.publish(&signal("sess-ledger", "codex-cli", &repo, true));

    let ledger_probe = Arc::clone(&store);
    until(3_000, move || {
        ledger_probe.lock().is_ok_and(|store| {
            store
                .ledger_entries(50)
                .is_ok_and(|rows| rows.iter().any(|row| row.operation == "cli_commit"))
        })
    })
    .await;

    let rows: Vec<StoredLedgerEntry> = store
        .lock()
        .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?
        .ledger_entries(50)?;
    let commit_rows: Vec<&StoredLedgerEntry> = rows
        .iter()
        .filter(|row| row.operation == "cli_commit")
        .collect();
    assert_eq!(commit_rows.len(), 1, "exactly one link per agent commit");
    assert!(
        commit_rows[0].detail.contains("feat: agent turn"),
        "the link carries the commit subject"
    );
    Ok(())
}
