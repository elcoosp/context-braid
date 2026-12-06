//! M67 demo (`docs/milestones/M67.md`): create a repository, snapshot it
//! twice (second call is a cache hit), edit a file and snapshot again, then
//! print the engine statistics.
//!
//! Run: `cargo run -p braid-git --example git_engine_demo`

use braid_git::engine::GitEngine;
use std::process::Command;

fn main() -> anyhow::Result<()> {
    let root = tempfile::TempDir::new()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("README.md"), "# demo\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }

    let engine = GitEngine::new();
    let first = engine.snapshot(&repo)?;
    println!(
        "first snapshot: branch={} head={}",
        first.branch, first.head_sha
    );
    let _ = engine.snapshot(&repo)?; // cache hit

    std::fs::write(repo.join("README.md"), "# edited\n")?;
    let second = engine.snapshot(&repo)?;
    println!(
        "after edit: unstaged={} untracked={}",
        second.dirty.unstaged, second.dirty.untracked
    );

    let stats = engine.stats();
    println!(
        "engine stats: recomputes={} cache_hits={}",
        stats.recomputes, stats.cache_hits
    );
    Ok(())
}
