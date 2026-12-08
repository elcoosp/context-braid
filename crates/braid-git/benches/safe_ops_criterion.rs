//! M82 (`docs/milestones/M82.md`): the safe-operations pre-flight cost
//! (INV-16) — the cockpit renders the dirty/divergence facts before every
//! confirmation, so the report is the hot path every op pays. The fixture
//! uses `git` CLI repos (workspace convention) and skips measurement
//! silently if setup fails — a bench never panics (workspace lints deny
//! `expect`/`panic!`).

use braid_git::safe_ops::preflight_report;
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

fn bench_safe_ops_preflight(c: &mut Criterion) {
    let Some(root) = fixture_repo() else {
        return;
    };
    let repo = root.path().join("repo");
    if preflight_report(&repo).is_err() {
        return;
    }
    // The pre-flight report the cockpit renders before every
    // confirmation (T2): fingerprint, dirty breakdown, divergence.
    c.bench_function("m82_preflight_report", |b| {
        b.iter(|| preflight_report(&repo).map(|report| report.branch.is_empty()));
    });
}

criterion_group!(benches, bench_safe_ops_preflight);
criterion_main!(benches);
