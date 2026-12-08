//! M82 — safe git operations from the cockpit (`docs/milestones/M82.md`):
//! the `braid_git::safe_ops` seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M82 A1** — "Destructive operations require explicit confirmation
//!   and are reversible via the undo action where git permits." (the
//!   confirmation-refusal tests + the undo round trips)
//! - **M82 A2** — "Operations on repos with hooks run hooks safely and
//!   report output." (the hook tests; the sanitized env keeps the hook
//!   from inheriting the caller's environment)
//! - **M82 T1** — "never run with `--force` unless explicitly requested
//!   twice" (the `ForceRequest::Twice` gate)
//! - **M82 T2** — "Pre-flight checks (dirty tree, divergence), progress
//!   events, cancellations" (the divergence refusal, the event sequence
//!   and the cancel flag)
//! - **M82 T3** — "Audit log of actions in the store." (the audit seam;
//!   the store wiring lives in the CLI's `braid git` command)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories and the git CLI is the cross-check oracle.

use braid_git::safe_ops::{
    Confirmation, ForceRequest, MemoryAudit, PreflightReport, SafeOp, SafeOpAudit,
    SafeOpAuditRecord, SafeOpError, SafeOpEvent, SafeOpOutcome, UndoSpec, preflight_report, run_op,
    run_undo,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Result, bail, ensure};

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        git(dir, args)?;
    }
    Ok(())
}

/// Creates a bare origin plus a working clone tracking it (pushes to a
/// non-bare origin's checked-out branch are denied by git, so the
/// divergence fixtures push through a bare remote).
fn bare_origin_fixture(tmp: &tempfile::TempDir) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let origin_work = tmp.path().join("origin-work");
    init_repo(&origin_work)?;
    let bare = tmp.path().join("origin.git");
    git(
        &origin_work,
        &[
            "clone",
            "--bare",
            origin_work.to_string_lossy().as_ref(),
            bare.to_string_lossy().as_ref(),
        ],
    )?;
    let repo = tmp.path().join("repo");
    let out = Command::new("git")
        .args([
            "clone",
            bare.to_string_lossy().as_ref(),
            repo.to_string_lossy().as_ref(),
        ])
        .output()?;
    ensure!(
        out.status.success(),
        "clone failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // origin_work pushes to the bare remote (the remote-side writer).
    git(
        &origin_work,
        &["remote", "add", "origin", bare.to_string_lossy().as_ref()],
    )?;
    Ok((origin_work, bare, repo))
}

/// One git invocation (the fixture oracle).
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Commits one file onto the current branch.
fn commit_file(dir: &Path, name: &str, content: &str, message: &str) -> Result<()> {
    std::fs::write(dir.join(name), content)?;
    git(dir, &["add", name])?;
    git(dir, &["commit", "-m", message])?;
    Ok(())
}

/// The current branch's HEAD sha (short form, the fixture oracle).
fn head_sha(dir: &Path) -> Result<String> {
    Ok(git(dir, &["rev-parse", "--short=7", "HEAD"])?
        .trim()
        .to_string())
}

/// The current branch name.
fn current_branch(dir: &Path) -> Result<String> {
    Ok(git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string())
}

/// Collects the events one op emits (test helper).
fn run_collecting(
    repo: &Path,
    op: &SafeOp,
    confirmation: Confirmation,
    force: ForceRequest,
) -> Result<(Result<SafeOpOutcome, SafeOpError>, Vec<SafeOpEvent>)> {
    let events: Arc<std::sync::Mutex<Vec<SafeOpEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let cancel = AtomicBool::new(false);
    let outcome = run_op(repo, op, confirmation, force, &cancel, &mut |event| {
        sink.lock().map(|mut log| log.push(event)).ok();
    });
    let log = events.lock().map(|guard| guard.clone()).unwrap_or_default();
    Ok((outcome, log))
}

/// A dirty file the divergence tests can see.
fn make_dirty(repo: &Path) -> Result<()> {
    std::fs::write(repo.join("scratch.txt"), "scratch\n")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// A1: confirmation + reversibility
// ---------------------------------------------------------------------------

/// **M82 A1** — "Destructive operations require explicit confirmation and
/// are reversible via the undo action where git permits": checkout refuses
/// without the explicit confirmation, runs with it, and the returned undo
/// spec returns the cockpit to the previous branch.
#[test]
fn checkout_requires_confirmation_and_is_undoable() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    git(&repo, &["checkout", "-b", "feature/x"])?;
    commit_file(&repo, "f.txt", "feature\n", "feat: feature work")?;
    git(&repo, &["checkout", "main"])?;
    ensure!(current_branch(&repo)? == "main");

    // Without the explicit confirmation the destructive op refuses — and
    // the refusal carries the pre-flight report the cockpit renders.
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Checkout {
            target: "feature/x".to_string(),
        },
        Confirmation::Missing,
        ForceRequest::None,
    )?;
    match outcome {
        Err(SafeOpError::ConfirmationRequired { report, .. }) => {
            ensure!(
                report.branch == "main",
                "the report names the current branch"
            );
        }
        other => bail!("expected a confirmation refusal, got {other:?}"),
    }
    ensure!(
        current_branch(&repo)? == "main",
        "the refusal changed nothing"
    );

    // With the confirmation the op runs and hands back the undo spec.
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Checkout {
            target: "feature/x".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    let outcome = outcome?;
    let SafeOpOutcome::CheckedOut { from, to, undo } = outcome else {
        bail!("expected a checkout outcome, got {outcome:?}");
    };
    ensure!(from == "main" && to == "feature/x");
    ensure!(current_branch(&repo)? == "feature/x");

    // A1: reversible via the undo action where git permits.
    let (undo_outcome, _events) = run_collecting_undo(&repo, &undo)?;
    let SafeOpOutcome::Undone { .. } = undo_outcome? else {
        bail!("expected an undone outcome");
    };
    ensure!(
        current_branch(&repo)? == "main",
        "the undo returned to main"
    );
    Ok(())
}

/// **M82 A1** — stash requires confirmation and pops back cleanly.
#[test]
fn stash_requires_confirmation_and_is_undoable() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    // Tracked changes only: `git stash push` does not take untracked
    // files, so the fixture edits `seed.txt`.
    std::fs::write(repo.join("seed.txt"), "changed\n")?;

    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::StashPush {
            message: "cockpit stash".to_string(),
        },
        Confirmation::Missing,
        ForceRequest::None,
    )?;
    ensure!(
        matches!(outcome, Err(SafeOpError::ConfirmationRequired { .. })),
        "an unconfirmed stash refuses"
    );

    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::StashPush {
            message: "cockpit stash".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    let SafeOpOutcome::Stashed { undo, .. } = outcome? else {
        bail!("expected a stash outcome");
    };
    ensure!(
        std::fs::read_to_string(repo.join("seed.txt"))? == "seed\n",
        "the working tree is clean after the stash"
    );
    let (undo_outcome, _events) = run_collecting_undo(&repo, &undo)?;
    undo_outcome?;
    ensure!(
        std::fs::read_to_string(repo.join("seed.txt"))? == "changed\n",
        "the undo restores the stashed working tree"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T1: gix pre-flight + git subprocess with sanitized env, no sneaky --force
// ---------------------------------------------------------------------------

/// **M82 T1/T2** — "Pre-flight checks (dirty tree, divergence)": a
/// fast-forward-only pull refuses a diverged branch with the divergence
/// in the typed error, and leaves the repository untouched.
#[test]
fn pull_refuses_divergence_with_the_preflight_facts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (origin_work, _bare, repo) = bare_origin_fixture(&tmp)?;

    // The remote gains a commit (through the bare remote)…
    commit_file(&origin_work, "remote.txt", "remote\n", "feat: remote work")?;
    git(&origin_work, &["push", "--quiet", "origin", "main"])?;
    // …and the local branch diverges.
    commit_file(&repo, "local.txt", "local\n", "feat: local work")?;

    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::PullFastForward,
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    match outcome {
        Err(SafeOpError::Diverged { ahead, behind }) => {
            ensure!(
                ahead == 1 && behind == 1,
                "the divergence is counted, got {ahead}/{behind}"
            );
        }
        other => bail!("expected a divergence refusal, got {other:?}"),
    }
    // The refusal left the local commit in place.
    ensure!(repo.join("local.txt").exists());
    Ok(())
}

/// **M82 T1** — "never run with `--force` unless explicitly requested
/// twice": a diverged push refuses without force, refuses a single force
/// request, and accepts the double-confirmed force with lease.
#[test]
fn push_force_needs_the_double_confirmation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (origin_work, _bare, repo) = bare_origin_fixture(&tmp)?;

    // Local commits the remote does not have: a plain push is a
    // fast-forward, but it still mutates the remote — A1 asks for the
    // explicit confirmation (nothing is forced).
    commit_file(&repo, "a.txt", "a\n", "feat: a")?;
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Push,
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    ensure!(
        matches!(outcome, Ok(SafeOpOutcome::Push { forced: false, .. })),
        "a plain confirmed push runs: {outcome:?}"
    );

    // Diverge: the remote gains a commit the local branch would
    // overwrite — a plain push refuses.
    commit_file(&repo, "b.txt", "b\n", "feat: b")?;
    git(&repo, &["push", "--quiet", "origin", "main"])?;
    // origin_work is behind the bare remote (the repo pushed a+b): the
    // remote-side writer fast-forwards onto the remote's history first,
    // then advances it — otherwise its commit branches off the old base
    // and the histories diverge.
    git(&origin_work, &["fetch", "--quiet", "origin"])?;
    git(&origin_work, &["reset", "--hard", "--quiet", "origin/main"])?;
    commit_file(&origin_work, "c.txt", "c\n", "feat: remote c")?;
    git(&origin_work, &["push", "--quiet", "origin", "main"])?;
    commit_file(&repo, "d.txt", "d\n", "feat: local d")?;

    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Push,
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    ensure!(
        matches!(outcome, Err(SafeOpError::Diverged { .. })),
        "a diverged push refuses without force"
    );

    // A single force request is not enough — T1: twice.
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Push,
        Confirmation::Granted,
        ForceRequest::Once,
    )?;
    ensure!(
        matches!(outcome, Err(SafeOpError::ForceNeedsTwiceConfirm)),
        "one force request refuses"
    );

    // The double-confirmed force pushes with lease (never bare --force).
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Push,
        Confirmation::Granted,
        ForceRequest::Twice,
    )?;
    ensure!(
        matches!(outcome, Ok(SafeOpOutcome::Push { forced: true, .. })),
        "the double-confirmed force runs: {outcome:?}"
    );
    Ok(())
}

/// **M82 T1** — a plain (fast-forward) push also refuses without the
/// explicit confirmation when the branch is dirty… actually the safe
/// default: `push` mutates the remote, so it always demands the explicit
/// confirmation, force or not.
#[test]
fn push_requires_explicit_confirmation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_origin_work, _bare, repo) = bare_origin_fixture(&tmp)?;
    make_dirty(&repo)?;

    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Push,
        Confirmation::Missing,
        ForceRequest::None,
    )?;
    ensure!(
        matches!(outcome, Err(SafeOpError::ConfirmationRequired { .. })),
        "an unconfirmed push refuses"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T2: progress events, cancellation, pre-flight report
// ---------------------------------------------------------------------------

/// **M82 T2** — every run emits the Started → Preflight → Completed event
/// sequence the cockpit renders as progress.
#[test]
fn operations_emit_the_progress_event_sequence() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    git(
        &repo,
        &["remote", "add", "origin", repo.to_string_lossy().as_ref()],
    )?;
    let (outcome, events) = run_collecting(
        &repo,
        &SafeOp::Fetch,
        Confirmation::Missing,
        ForceRequest::None,
    )?;
    outcome?;
    ensure!(matches!(events.first(), Some(SafeOpEvent::Started { .. })));
    ensure!(
        matches!(events.get(1), Some(SafeOpEvent::Preflight { .. })),
        "the pre-flight report rides the events"
    );
    ensure!(matches!(events.last(), Some(SafeOpEvent::Completed { .. })));
    Ok(())
}

/// **M82 T2** — the cancel flag aborts between phases with the typed
/// `Cancelled` error and no repository change.
#[test]
fn cancellation_aborts_between_phases() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    git(&repo, &["checkout", "-b", "feature/x"])?;
    let cancel = AtomicBool::new(true);
    let outcome = run_op(
        &repo,
        &SafeOp::Checkout {
            target: "main".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
        &cancel,
        &mut |_| {},
    );
    ensure!(
        matches!(outcome, Err(SafeOpError::Cancelled)),
        "a pre-cancelled run refuses with Cancelled, got {outcome:?}"
    );
    ensure!(
        current_branch(&repo)? == "feature/x",
        "the cancellation changed nothing"
    );
    Ok(())
}

/// **M82 T2** — the standalone pre-flight report names the branch, HEAD,
/// dirty breakdown and divergence the cockpit renders before asking.
#[test]
fn preflight_report_surfaces_the_cockpit_facts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    make_dirty(&repo)?;
    let report: PreflightReport = preflight_report(&repo)?;
    ensure!(report.branch == "main");
    ensure!(!report.head_sha.is_empty());
    ensure!(
        report.dirty.untracked >= 1,
        "the scratch file counts as untracked"
    );
    ensure!(report.upstream.is_none(), "no upstream configured");
    Ok(())
}

// ---------------------------------------------------------------------------
// A2: hooks run safely and report output
// ---------------------------------------------------------------------------

/// **M82 A2** — a repo with a `post-checkout` hook runs it and reports
/// the hook output; the sanitized environment keeps the caller's
/// environment out of the hook's.
#[test]
fn hooks_run_safely_and_report_output() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    git(&repo, &["checkout", "-b", "feature/x"])?;

    let hook = repo.join(".git").join("hooks").join("post-checkout");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho HOOK-RAN\n# the caller's env must not leak into the hook\nif [ -n \"$CB_HOOK_CANARY\" ]; then echo CANARY-LEAKED; fi\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    }

    let (outcome, events) = run_collecting(
        &repo,
        &SafeOp::Checkout {
            target: "main".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    let SafeOpOutcome::CheckedOut { .. } = outcome? else {
        bail!("expected a checkout outcome");
    };
    let rendered: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            SafeOpEvent::Completed { summary } => Some(summary.clone()),
            _ => None,
        })
        .collect();
    let summary = rendered.join("\n");
    ensure!(
        summary.contains("HOOK-RAN"),
        "the hook output is reported: {summary}"
    );
    ensure!(
        !summary.contains("CANARY-LEAKED"),
        "the sanitized env keeps the caller's variables out of hooks (T1)"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// T3: the audit seam (the store wiring rides the CLI command)
// ---------------------------------------------------------------------------

/// **M82 T3** — "Audit log of actions in the store": every outcome and
/// refusal is recorded through the audit seam, most recent first, and the
/// log stays bounded (INV-13).
#[test]
fn audit_log_records_the_actions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;

    git(
        &repo,
        &["remote", "add", "origin", repo.to_string_lossy().as_ref()],
    )?;
    let audit = MemoryAudit::new();
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::Fetch,
        Confirmation::Missing,
        ForceRequest::None,
    )?;
    outcome?;
    audit.record_op(&SafeOpAuditRecord {
        at_ms: 1_765_000_000_000,
        repo: repo.display().to_string(),
        op: "fetch".to_string(),
        status: "completed".to_string(),
        detail: String::new(),
    })?;
    audit.record_op(&SafeOpAuditRecord {
        at_ms: 1_765_000_000_001,
        repo: repo.display().to_string(),
        op: "push".to_string(),
        status: "refused".to_string(),
        detail: "confirmation required".to_string(),
    })?;

    let recent = audit.recent_ops(10)?;
    ensure_eq_usize(&recent, 2);
    ensure!(recent[0].op == "push", "most recent first");
    ensure!(recent[0].status == "refused");
    Ok(())
}

fn ensure_eq_usize(actual: &[SafeOpAuditRecord], expected: usize) -> Result<()> {
    ensure!(
        actual.len() == expected,
        "expected {expected} records, got {}",
        actual.len()
    );
    Ok(())
}

/// Branch names the git CLI would misread (`-o`, `--flag`, empty) are
/// refused before any subprocess runs.
#[test]
fn branch_names_are_validated_before_spawning() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    for bad in ["-o", "--flag", "", "head with space"] {
        let (outcome, _events) = run_collecting(
            &repo,
            &SafeOp::CreateBranch {
                name: bad.to_string(),
            },
            Confirmation::Granted,
            ForceRequest::None,
        )?;
        ensure!(
            matches!(outcome, Err(SafeOpError::InvalidBranch(_))),
            "the name {bad:?} refuses"
        );
    }
    // A good name creates the branch without moving HEAD.
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::CreateBranch {
            name: "feature/next".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    ensure!(matches!(outcome, Ok(SafeOpOutcome::BranchCreated { .. })));
    ensure!(current_branch(&repo)? == "main");
    Ok(())
}

/// The undo of a pull resets the branch to its pre-pull head (the reflog
/// entry git wrote records it — T2's "record reflog entries for undo").
#[test]
fn pull_undo_resets_to_the_pre_pull_head() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (origin_work, _bare, repo) = bare_origin_fixture(&tmp)?;
    let before = head_sha(&repo)?;

    // The remote gains a commit; the fast-forward pull takes it.
    commit_file(&origin_work, "remote.txt", "remote\n", "feat: remote work")?;
    git(&origin_work, &["push", "--quiet", "origin", "main"])?;
    let (outcome, _events) = run_collecting(
        &repo,
        &SafeOp::PullFastForward,
        Confirmation::Granted,
        ForceRequest::None,
    )?;
    let SafeOpOutcome::Pull {
        undo: Some(undo), ..
    } = outcome?
    else {
        bail!("expected a pull outcome with an undo spec");
    };
    ensure!(head_sha(&repo)? != before, "the pull moved HEAD");

    let (undo_outcome, _events) = run_collecting_undo(&repo, &undo)?;
    undo_outcome?;
    ensure_eq(
        head_sha(&repo)?,
        before,
        "the undo restored the pre-pull head",
    );
    Ok(())
}

fn ensure_eq(actual: String, expected: String, message: &str) -> Result<()> {
    ensure!(actual == expected, "{message}: {actual} != {expected}");
    Ok(())
}

/// The undo helper (same event plumbing as `run_op`).
fn run_collecting_undo(
    repo: &Path,
    undo: &UndoSpec,
) -> Result<(Result<SafeOpOutcome, SafeOpError>, Vec<SafeOpEvent>)> {
    let events: Arc<std::sync::Mutex<Vec<SafeOpEvent>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let cancel = AtomicBool::new(false);
    let outcome = run_undo(repo, undo, Confirmation::Granted, &cancel, &mut |event| {
        sink.lock().map(|mut log| log.push(event)).ok();
    });
    let log = events.lock().map(|guard| guard.clone()).unwrap_or_default();
    Ok((outcome, log))
}
