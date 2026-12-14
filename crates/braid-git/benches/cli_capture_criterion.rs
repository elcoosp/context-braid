//! M153 (`docs/milestones/M153.md`) — the turn-capture hot path (INV-16):
//! every ASP turn boundary runs one `capture_turn` (status + diff + rev-list
//! over the session base). The fixture uses `git` CLI repositories and a
//! realistic 40-file working-tree change (workspace convention) and skips
//! measurement silently if setup fails — a bench never panics (workspace
//! lints deny `expect`/`panic!`).

use braid_git::cli_capture::{CaptureCaps, capture_turn};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// How many files the fixture dirties (a realistic mid-size agent turn).
const DIRTY_FILES: usize = 40;

/// Runs one `git` subcommand in `dir`; `true` on success.
fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// A seeded repository with `DIRTY_FILES` modified tracked files and one
/// untracked addition.
fn fixture_repo() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).ok()?;
    if !git(&repo, &["init", "-b", "main"]) {
        return None;
    }
    if !git(&repo, &["config", "user.email", "ci@contextbraid.dev"]) {
        return None;
    }
    if !git(&repo, &["config", "user.name", "CI"]) {
        return None;
    }
    for index in 0..DIRTY_FILES {
        let name = format!("src{index}.txt");
        if std::fs::write(repo.join(&name), format!("seed {index}\n")).is_err() {
            return None;
        }
    }
    if !git(&repo, &["add", "."]) || !git(&repo, &["commit", "-m", "feat: seed"]) {
        return None;
    }
    for index in 0..DIRTY_FILES {
        let name = format!("src{index}.txt");
        if std::fs::write(repo.join(&name), format!("edited by the agent {index}\n")).is_err() {
            return None;
        }
    }
    if std::fs::write(repo.join("untracked.txt"), "new file\n").is_err() {
        return None;
    }
    Some(root)
}

fn bench_capture_turn(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    let repo = root.path().join("repo");
    let base = match Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output()
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        Err(_) => return,
    };
    c.bench_function("m153_capture_turn", |b| {
        b.iter(|| {
            let _ = capture_turn(&repo, &base, &CaptureCaps::default());
        });
    });
}

criterion_group!(benches, bench_capture_turn);
criterion_main!(benches);
