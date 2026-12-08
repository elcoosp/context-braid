//! M83 (`docs/milestones/M83.md`): the diff-service hot path (INV-16) —
//! A1 "Diffing a 5 k-file change set returns stats in < 500 ms". The
//! fixture is a real 5 k-file repository (workspace convention) with every
//! file edited between the two trees; the stats path never loads all
//! content into memory. A bench never panics (workspace lints deny
//! `expect`/`panic!`) and skips measurement silently if setup fails.

use braid_git::diff::{DiffRequest, DiffService};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::process::Command;
use tempfile::TempDir;

const FILES: u32 = 5_000;

/// Builds the 5 k-file fixture: one commit with every file, one commit
/// with every file edited. Returns the repository path and the base rev.
fn fixture_5k() -> Option<(TempDir, String)> {
    let root = TempDir::new().ok()?;
    let dir = root.path().join("repo");
    std::fs::create_dir_all(dir.join("src")).ok()?;
    for index in 0..FILES {
        std::fs::write(
            dir.join(format!("src/file-{index:04}.txt")),
            format!("line one {index}\nline two\n"),
        )
        .ok()?;
    }
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: 5k files"],
    ];
    for args in steps {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
    }
    for index in 0..FILES {
        std::fs::write(
            dir.join(format!("src/file-{index:04}.txt")),
            format!("line one {index}\nline two\nline three\n"),
        )
        .ok()?;
    }
    let out = Command::new("git")
        .args(["commit", "--allow-empty", "-a", "-m", "feat: 5k edits"])
        .current_dir(&dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let base = Command::new("git")
        .args(["rev-parse", "HEAD~1"])
        .current_dir(&dir)
        .output()
        .ok()?;
    let base = String::from_utf8_lossy(&base.stdout).trim().to_string();
    if base.is_empty() {
        return None;
    }
    Some((root, base))
}

fn bench_diff_5k_stats(c: &mut Criterion) {
    let Some((root, base)) = fixture_5k() else {
        return;
    };
    let repo = root.path().join("repo");
    let request = DiffRequest::default();
    // A fresh service per iteration measures the compute path (A1), never
    // the (tree, tree) cache hit (T3) — that one is nanoseconds.
    c.bench_function("m83_diff_5k_stats", |b| {
        b.iter(|| {
            let moved = DiffService::new()
                .diff_trees(&repo, &base, "HEAD", request)
                .is_ok_and(|result| result.stats.files_changed > 0);
            black_box(moved);
        });
    });
}

criterion_group!(benches, bench_diff_5k_stats);
criterion_main!(benches);
