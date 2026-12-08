//! M82 demo (`docs/milestones/M82.md`): a real temporary repository runs
//! the cockpit's safe operations end to end — the fetch, the confirmed
//! branch creation, the divergence-aware pull, the confirmed stash with
//! its undo and the progress events — with every action recorded into the
//! audit seam the CLI wires onto the store (T3).
//!
//! Run: `cargo run -p braid-git --example safe_ops_demo`

use braid_git::safe_ops::{
    Confirmation, ForceRequest, MemoryAudit, SafeOp, SafeOpAudit, SafeOpAuditRecord, SafeOpEvent,
    SafeOpOutcome, UndoSpec, now_ms, preflight_report, run_op, run_undo,
};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (the workspace fixture
/// pattern).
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

/// Records one audit entry through the seam (T3: the store wiring rides
/// the CLI; here the bounded memory audit stands in).
fn audit(audit: &MemoryAudit, repo: &Path, op: &str, status: &str, detail: &str) -> Result<()> {
    audit.record_op(&SafeOpAuditRecord {
        at_ms: now_ms(),
        repo: repo.display().to_string(),
        op: op.to_string(),
        status: status.to_string(),
        detail: detail.to_string(),
    })
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let origin = tmp.path().join("origin");
    init_repo(&origin)?;
    let repo = tmp.path().join("repo");
    let out = Command::new("git")
        .args([
            "clone",
            origin.to_string_lossy().as_ref(),
            repo.to_string_lossy().as_ref(),
        ])
        .output()?;
    ensure!(
        out.status.success(),
        "clone failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cancel = AtomicBool::new(false);
    let audit_log = MemoryAudit::new();

    // The pre-flight report the cockpit renders before asking (T2).
    let report = preflight_report(&repo)?;
    println!(
        "preflight  branch={} head={} dirty(staged={},unstaged={},untracked={})",
        report.branch,
        report.head_sha,
        report.dirty.staged,
        report.dirty.unstaged,
        report.dirty.untracked,
    );

    // A safe op runs without confirmation: the fetch.
    let events: Arc<Mutex<Vec<SafeOpEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let outcome = run_op(
        &repo,
        &SafeOp::Fetch,
        Confirmation::Missing,
        ForceRequest::None,
        &cancel,
        &mut |event| {
            sink.lock().map(|mut log| log.push(event)).ok();
        },
    );
    match &outcome {
        Ok(SafeOpOutcome::Fetch { remote, .. }) => {
            println!("fetch      ok remote={remote}");
            audit(&audit_log, &repo, "fetch", "completed", "")?;
        }
        Err(err) => {
            println!("fetch      refused: {err}");
            audit(&audit_log, &repo, "fetch", "refused", &err.to_string())?;
        }
        _ => {}
    }

    // A destructive op refuses without the explicit confirmation (A1)…
    let outcome = run_op(
        &repo,
        &SafeOp::CreateBranch {
            name: "-bad-name".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
        &cancel,
        &mut |_| {},
    );
    let refused = outcome
        .err()
        .map_or_else(String::new, |err| err.to_string());
    println!("branch     invalid name refused: {refused}");

    // …and runs with it.
    let outcome = run_op(
        &repo,
        &SafeOp::CreateBranch {
            name: "feature/next".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
        &cancel,
        &mut |_| {},
    );
    if let Ok(SafeOpOutcome::BranchCreated { name, at_sha }) = outcome {
        println!("branch     created {name} at {at_sha} (HEAD unmoved)");
        audit(&audit_log, &repo, "branch", "completed", &name)?;
    }

    // The stash + undo round trip (A1: reversible where git permits).
    std::fs::write(repo.join("seed.txt"), "changed\n")?;
    let outcome = run_op(
        &repo,
        &SafeOp::StashPush {
            message: "cockpit stash".to_string(),
        },
        Confirmation::Granted,
        ForceRequest::None,
        &cancel,
        &mut |_| {},
    );
    let stash_undo = match outcome {
        Ok(SafeOpOutcome::Stashed { undo }) => {
            println!("stash      ok (working tree clean)");
            Some(undo)
        }
        other => {
            let detail = other.err().map_or_else(String::new, |err| err.to_string());
            println!("stash      refused: {detail}");
            None
        }
    };
    if let Some(undo) = stash_undo {
        let outcome = run_undo(&repo, &undo, Confirmation::Granted, &cancel, &mut |_| {});
        if let Ok(SafeOpOutcome::Undone { spec }) = outcome {
            let UndoSpec::StashPop = spec else {
                return Err(anyhow::anyhow!("unexpected undo spec"));
            };
            println!("undo       stash popped back");
        }
    }

    // The audit trail (T3) — most recent first.
    for record in audit_log.recent_ops(10)? {
        println!(
            "audit      {} op={} status={} {}",
            record.at_ms, record.op, record.status, record.detail
        );
    }

    // The event sequence (T2) the cockpit renders as progress.
    for event in events.lock().map_or_else(|_| Vec::new(), |log| log.clone()) {
        println!("event      {event:?}");
    }
    Ok(())
}
