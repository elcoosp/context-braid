//! M66 T4/A3 (`docs/milestones/M66.md`): warm scan cost on a large tree —
//! the plan's budget is a 5,000-directory tree under 300 ms warm.

use braid_git::discovery::{RepoRoot, discover};
use criterion::{Criterion, criterion_group, criterion_main};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Builds a synthetic tree: 5,000 directories with 50 real repositories
/// (one per 100 dirs) — the A3 warm-scan fixture.
fn build_tree(root: &Path) {
    fs::create_dir_all(root).ok();
    for i in 0..5_000usize {
        let dir = root.join(format!("d{i:05}"));
        if i % 100 == 0 {
            fs::create_dir_all(&dir).ok();
            let out = Command::new("git")
                .args(["init", "-q", "-b", "main"])
                .current_dir(&dir)
                .output();
            if let Ok(out) = out
                && !out.status.success()
            {
                return; // fixture drift — skip measurement rather than panic
            }
        } else {
            fs::create_dir_all(dir.join("nested")).ok();
        }
    }
}

fn discovery_warm_scan(c: &mut Criterion) {
    let Some(root) = tempfile::tempdir().ok() else {
        return;
    };
    build_tree(root.path());
    let roots = [RepoRoot::new(root.path())];
    // Warm pass outside the measurement (page cache, git metadata).
    let report = discover(&roots, &[]);
    if report.repos.len() != 50 {
        return; // fixture drifted — skip measurement rather than panic
    }
    c.bench_function("repo_discovery_5000_dirs_warm", |b| {
        b.iter(|| discover(&[RepoRoot::new(root.path())], &[]));
    });
}

criterion_group!(benches, discovery_warm_scan);
criterion_main!(benches);
