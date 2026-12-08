//! The `braid git` command (M82 T3/T4, `docs/milestones/M82.md`): the
//! audit records land in the store (T3: "Audit log of actions in the
//! store"), the confirmation UX refuses unconfirmed destructive
//! operations (A1) and the force gate rides `--force --force` (T1). The
//! tests run the handler against the in-memory store (M12 T3) and real
//! `git` CLI repositories (workspace fixture convention).

use braid_cli::cli_git::{StoreAudit, run_git_command_with_store, run_git_undo_command_with_store};
use braid_git::safe_ops::SafeOpAudit;
use braid_store::InMemoryStore;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};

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
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn head_branch(dir: &Path) -> Result<String> {
    Ok(git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string())
}

/// One fresh store + adapter pair per test (the in-memory store is the
/// M12 T3 seam).
fn memory_audit() -> (Arc<Mutex<Box<dyn BraidStore>>>, StoreAudit) {
    let store: Arc<Mutex<Box<dyn BraidStore>>> =
        Arc::new(Mutex::new(Box::new(InMemoryStore::new())));
    let audit = StoreAudit::new(Arc::clone(&store));
    (store, audit)
}

use braid_store::BraidStore;

/// **M82 T3** — the audit records round-trip through the store event log
/// (kind `git.safe_op`), newest first, with every field intact.
#[test]
fn store_audit_round_trips_through_the_event_log() -> Result<()> {
    let (_store, audit) = memory_audit();
    audit.record_op(&braid_git::safe_ops::SafeOpAuditRecord {
        at_ms: 1_765_000_000_000,
        repo: "/repo".to_string(),
        op: "fetch".to_string(),
        status: "completed".to_string(),
        detail: String::new(),
    })?;
    audit.record_op(&braid_git::safe_ops::SafeOpAuditRecord {
        at_ms: 1_765_000_000_001,
        repo: "/repo".to_string(),
        op: "push".to_string(),
        status: "refused".to_string(),
        detail: "push needs an explicit confirmation".to_string(),
    })?;
    let recent = audit.recent_ops(10)?;
    ensure!(recent.len() == 2, "both records persisted");
    ensure!(recent[0].op == "push", "most recent first");
    ensure!(recent[0].status == "refused");
    ensure!(recent[0].detail == "push needs an explicit confirmation");
    ensure!(recent[1].op == "fetch");
    Ok(())
}

/// **M82 T4/A1** — `braid git branch feature/x --yes` creates the branch
/// and records the action; the unconfirmed push refuses with the
/// `--yes` guidance and the refusal lands in the audit log.
#[test]
fn git_command_confirms_records_and_refuses() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let repo_arg = format!("--repo={}", repo.display());
    let (store, audit) = memory_audit();

    run_git_command_with_store(
        &[
            repo_arg.clone(),
            "branch".into(),
            "--yes".into(),
            "--name".into(),
            "feature/next".into(),
        ],
        Arc::clone(&store),
    )?;
    ensure!(
        git(&repo, &["branch", "--list", "feature/next"])?.contains("feature/next"),
        "the branch exists"
    );
    ensure!(head_branch(&repo)? == "main", "HEAD did not move");
    let recent = audit.recent_ops(10)?;
    ensure!(recent.len() == 1, "the completed action is audited");
    ensure!(recent[0].op == "branch" && recent[0].status == "completed");

    // The unconfirmed push refuses (A1) — nothing pushed, refusal audited.
    git(
        &repo,
        &["remote", "add", "origin", repo.to_string_lossy().as_ref()],
    )?;
    let unconfirmed =
        run_git_command_with_store(&[repo_arg.clone(), "push".into()], Arc::clone(&store));
    ensure!(unconfirmed.is_err(), "an unconfirmed push refuses");
    let recent = audit.recent_ops(10)?;
    ensure!(recent.len() == 2, "the refusal is audited too");
    ensure!(recent[0].op == "push" && recent[0].status == "refused");
    Ok(())
}

/// **M82 T1** — the force gate rides the CLI surface: one `--force`
/// refuses, `--force --force` is accepted (the divergence fixture uses a
/// bare remote so the lease push really runs).
#[test]
fn git_command_force_gate_needs_two_requests() -> Result<()> {
    let tmp = tempfile::tempdir()?;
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
    git(
        &origin_work,
        &["remote", "add", "origin", bare.to_string_lossy().as_ref()],
    )?;
    let repo = tmp.path().join("repo");
    let out = Command::new("git")
        .args([
            "clone",
            bare.to_string_lossy().as_ref(),
            repo.to_string_lossy().as_ref(),
        ])
        .output()?;
    ensure!(out.status.success(), "clone failed");

    std::fs::write(repo.join("a.txt"), "a\n")?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-m", "feat: a"])?;
    git(&repo, &["push", "--quiet", "origin", "main"])?;

    // Diverge: the remote gains a commit, the local branch another one.
    git(&origin_work, &["fetch", "--quiet", "origin"])?;
    git(&origin_work, &["reset", "--hard", "--quiet", "origin/main"])?;
    std::fs::write(origin_work.join("c.txt"), "c\n")?;
    git(&origin_work, &["add", "."])?;
    git(&origin_work, &["commit", "-m", "feat: remote c"])?;
    git(&origin_work, &["push", "--quiet", "origin", "main"])?;
    std::fs::write(repo.join("d.txt"), "d\n")?;
    git(&repo, &["add", "."])?;
    git(&repo, &["commit", "-m", "feat: local d"])?;

    let repo_arg = format!("--repo={}", repo.display());
    let (store, audit) = memory_audit();

    // One force request is not enough (T1).
    let once = run_git_command_with_store(
        &[
            repo_arg.clone(),
            "push".into(),
            "--yes".into(),
            "--force".into(),
        ],
        Arc::clone(&store),
    );
    ensure!(once.is_err(), "one --force refuses");
    ensure!(
        audit.recent_ops(10)?[0].status == "refused",
        "the single-force refusal is audited"
    );

    // The double request pushes with lease.
    run_git_command_with_store(
        &[
            repo_arg.clone(),
            "push".into(),
            "--yes".into(),
            "--force".into(),
            "--force".into(),
        ],
        Arc::clone(&store),
    )?;
    ensure!(
        audit.recent_ops(10)?[0].op.contains("force-with-lease"),
        "the forced push is audited with its lease marker"
    );
    let remote_head = git(&bare, &["rev-parse", "--short=7", "main"])?
        .trim()
        .to_string();
    let local_head = git(&repo, &["rev-parse", "--short=7", "HEAD"])?
        .trim()
        .to_string();
    ensure!(remote_head == local_head, "the lease push landed");
    Ok(())
}

/// **M82 A1** — the undo command runs the spec the operation returned:
/// the stash pop round-trips through the CLI with the same confirmation
/// and audit rules.
#[test]
fn git_undo_command_pops_the_stash_back() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    std::fs::write(repo.join("seed.txt"), "changed\n")?;
    let repo_arg = format!("--repo={}", repo.display());
    let (store, audit) = memory_audit();

    run_git_command_with_store(
        &[
            repo_arg.clone(),
            "stash".into(),
            "--yes".into(),
            "--message".into(),
            "cockpit".into(),
        ],
        Arc::clone(&store),
    )?;
    ensure!(
        std::fs::read_to_string(repo.join("seed.txt"))? == "seed\n",
        "the stash cleaned the tree"
    );

    // Without --yes the undo refuses (A1: the undo is destructive too).
    let unconfirmed = run_git_undo_command_with_store(
        &[repo_arg.clone(), "--stash-pop".into()],
        Arc::clone(&store),
    );
    ensure!(unconfirmed.is_err(), "an unconfirmed undo refuses");

    run_git_undo_command_with_store(
        &[
            repo_arg.clone(),
            "--stash-pop".to_string(),
            "--yes".to_string(),
        ],
        Arc::clone(&store),
    )?;
    ensure!(
        std::fs::read_to_string(repo.join("seed.txt"))? == "changed\n",
        "the undo restored the stashed change"
    );
    ensure!(
        audit.recent_ops(10)?[0].op.contains("undo"),
        "the undo is audited"
    );
    Ok(())
}

/// A missing operation or an unknown word is a usage error, not a panic.
#[test]
fn git_command_usage_errors_stay_typed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;
    let repo_arg = format!("--repo={}", repo.display());
    let (store, _audit) = memory_audit();
    let empty = run_git_command_with_store(std::slice::from_ref(&repo_arg), Arc::clone(&store));
    ensure!(empty.is_err(), "no operation refuses");
    let unknown = run_git_command_with_store(
        &[repo_arg.clone(), "rebase".into(), "--yes".into()],
        Arc::clone(&store),
    );
    ensure!(unknown.is_err(), "an unsupported operation refuses");
    let bad_name = run_git_command_with_store(
        &[
            repo_arg.clone(),
            "branch".into(),
            "--yes".into(),
            "--name".into(),
            "-bad".into(),
        ],
        Arc::clone(&store),
    );
    ensure!(bad_name.is_err(), "an invalid branch name refuses");
    Ok(())
}
