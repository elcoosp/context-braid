//! M87 demo (`docs/milestones/M87.md`): build the plan's nesting fixture —
//! a parent repository carrying an initialized local submodule and a
//! two-level nested chain — then run the descent-aware discovery and the
//! parent summary, printing the tree the dashboard renders.
//!
//! Run: `cargo run -p braid-git --example nested_repos_demo`

use braid_git::discovery::{RepoRoot, discover};
use braid_git::nested::{ChildKind, child_repos};
use std::process::Command;

fn init_repo(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
    ] {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let out = Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()?;
    anyhow::ensure!(out.status.success(), "git add failed");
    let out = Command::new("git")
        .args(["commit", "-m", "feat: seed"])
        .current_dir(dir)
        .output()?;
    anyhow::ensure!(out.status.success(), "git commit failed");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let root = tempfile::TempDir::new()?;
    let parent = root.path().join("mono");
    let source = root.path().join("lib-src");
    init_repo(&parent)?;
    init_repo(&source)?;

    // T1: an initialized local submodule (offline fixture: the file
    // protocol, allowed explicitly for the demo).
    let out = Command::new("git")
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            "../lib-src",
            "vendor/lib",
        ])
        .current_dir(&parent)
        .output()?;
    anyhow::ensure!(out.status.success(), "submodule add failed");
    let out = Command::new("git")
        .args(["commit", "-m", "chore: add submodule"])
        .current_dir(&parent)
        .output()?;
    anyhow::ensure!(out.status.success(), "git commit failed");

    // The nested chain: mono/services/mid/modules/leaf (A1: three levels
    // of nesting).
    init_repo(&parent.join("services/mid"))?;
    init_repo(&parent.join("services/mid/modules/leaf"))?;

    // T1: discovery lists every level as an independent child entry.
    let report = discover(&[RepoRoot::new(root.path())], &[]);
    println!("discovered {} repositories:", report.repos.len());
    for repo in &report.repos {
        let parent = repo
            .child_of
            .as_deref()
            .map_or_else(|| "-".to_string(), |p| p.display().to_string());
        println!(
            "  {} <- parent: {} · submodule: {} · pinned: {}",
            repo.name, parent, repo.submodule, repo.pinned
        );
    }

    // T2: the parent summary the dashboard renders under `mono`.
    println!("child summary of mono:");
    for child in child_repos(&parent) {
        let kind = match child.kind {
            ChildKind::Submodule => "submodule",
            ChildKind::Nested => "nested",
        };
        println!(
            "  {} [{}] branch={} dirty={}",
            child.name, kind, child.branch, child.dirty
        );
    }
    Ok(())
}
