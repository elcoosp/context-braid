//! M87 (`docs/milestones/M87.md`): the nested-repository hot paths — the
//! descent-aware discovery walk over a fixture with a submodule and a
//! three-level nesting chain, and the parent summary scan (`child_repos`)
//! the dashboard pays per fingerprint miss. The fixture uses `git` CLI
//! repos (workspace convention) and skips measurement silently if setup
//! fails — a bench never panics (workspace lints deny `expect`/`panic!`).

use braid_git::discovery::{RepoRoot, discover};
use braid_git::nested::child_repos;
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn init_repo(dir: &Path) -> Option<()> {
    std::fs::create_dir_all(dir).ok()?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
    }
    std::fs::write(dir.join("seed.txt"), "seed\n").ok()?;
    let out = Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let out = Command::new("git")
        .args(["commit", "-m", "feat: seed"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(())
}

/// Parent + registered submodule + a nested repo two levels deep — the
/// A1 fixture shape.
fn fixture_with_nesting() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let parent = root.path().join("mono");
    let source = root.path().join("lib-src");
    init_repo(&parent)?;
    init_repo(&source)?;
    let rel = "../lib-src";
    let out = Command::new("git")
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            rel,
            "vendor/lib",
        ])
        .current_dir(&parent)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let out = Command::new("git")
        .args(["commit", "-m", "chore: add submodule"])
        .current_dir(&parent)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    init_repo(&parent.join("services/mid"))?;
    init_repo(&parent.join("services/mid/modules/leaf"))?;
    Some(root)
}

fn bench_nested_discovery(c: &mut Criterion) {
    let Some(root) = fixture_with_nesting() else {
        return;
    };
    let parent = root.path().join("mono");
    c.bench_function("m87_discovery_descends_nested_repos", |b| {
        b.iter(|| {
            let report = discover(&[RepoRoot::new(root.path())], &[]);
            report.repos.len() + report.issues.len()
        });
    });
    c.bench_function("m87_child_repos_parent_summary", |b| {
        b.iter(|| child_repos(&parent).len());
    });
}

criterion_group!(benches, bench_nested_discovery);
criterion_main!(benches);
