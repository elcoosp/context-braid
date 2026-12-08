//! M85 demo (`docs/milestones/M85.md`): a real temporary repository runs
//! the health report end to end — a planted secret in the last commit is
//! found by the changed-content scan (T1), the working-tree checks report
//! the untracked large file and the missing ignore (T2), and every
//! finding stays redacted (INV-08/INV-11).
//!
//! Run: `cargo run -p braid-git --example repo_health_demo`

use braid_git::health::{HealthSignalKind, repo_health_report};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn commit_all(dir: &Path, message: &str) -> Result<()> {
    git(dir, &["add", "."])?;
    git(dir, &["commit", "--allow-empty", "-m", message])?;
    Ok(())
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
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
        git(&repo, args)?;
    }

    // The last commit leaks one AWS key (the changed-content scan finds it).
    std::fs::write(
        repo.join("config.env"),
        "aws_key = \"AKIAQ2FBA3VNYFGXB4AH\"\nregion = eu-central-1\n",
    )?;
    commit_all(&repo, "feat: config")?;

    // The working tree carries an untracked 11 MiB artifact — the T2
    // checks report the large file and the missing ignore entry.
    std::fs::write(repo.join("build-output.bin"), vec![0u8; 11 * 1024 * 1024])?;

    let report = repo_health_report(&repo, "", "")?;
    println!(
        "scan       files={} lines={} bytes={} skipped_oversized={}",
        report.stats.files_scanned,
        report.stats.lines_scanned,
        report.stats.bytes_scanned,
        report.stats.skipped_oversized
    );
    for finding in &report.findings {
        println!(
            "finding    rule={} {}:{} preview={:?}",
            finding.rule_id, finding.path, finding.line, finding.preview
        );
    }
    for signal in &report.signals {
        let detail = match &signal.kind {
            HealthSignalKind::UntrackedLargeFile { path, size } => {
                format!("untracked large file {path} ({size} bytes)")
            }
            HealthSignalKind::MissingIgnore { path } => format!("no .gitignore entry for {path}"),
            HealthSignalKind::StaleBranch { name, days } => {
                format!("stale branch {name} ({days}d)")
            }
            HealthSignalKind::LfsMisconfigured { detail } => detail.clone(),
            HealthSignalKind::ConflictMarkers { path, line } => {
                format!("conflict markers in {path}:{line}")
            }
        };
        println!("signal     {detail}");
    }
    Ok(())
}
