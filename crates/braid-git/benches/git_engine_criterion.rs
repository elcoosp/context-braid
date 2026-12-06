//! M67 A1/T3 (`docs/milestones/M67.md`): the cached snapshot cost vs a
//! recompute after an edit. The fixture uses `git` CLI repos (workspace
//! convention) and skips measurement silently if setup fails — a bench
//! never panics (workspace lints deny `expect`/`panic!`).

use braid_git::engine::GitEngine;
use criterion::{Criterion, criterion_group, criterion_main};
use std::process::Command;
use tempfile::TempDir;

fn fixture_repo() -> Option<TempDir> {
    let root = TempDir::new().ok()?;
    let dir = root.path().join("repo");
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(dir.join("seed.txt"), "seed\n").ok()?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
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
    Some(root)
}

fn engine_cache_and_recompute(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    let repo = root.path().join("repo");
    let engine = GitEngine::new();
    if engine.snapshot(&repo).is_err() {
        return;
    }
    c.bench_function("git_engine_cached_snapshot", |b| {
        b.iter(|| engine.snapshot(&repo).ok());
    });
    c.bench_function("git_engine_recompute_after_invalidate", |b| {
        b.iter(|| {
            engine.invalidate(&repo);
            engine.snapshot(&repo).ok();
        });
    });
}

criterion_group!(benches, engine_cache_and_recompute);
criterion_main!(benches);
