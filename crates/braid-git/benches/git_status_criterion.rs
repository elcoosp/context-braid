//! Criterion bench for the git status engine (M27 T1,
//! `docs/milestones/M27.md`: "… git status on synthetic repos
//! (small/large/monorepo)"). Every iteration gets a freshly created
//! synthetic repository in `iter_batched` setup (excluded from the timing),
//! so the 4-second stats cache can never serve a cached answer — the timed
//! routine is always the uncached pipeline. Runs with
//! `cargo bench -p braid-git --bench git_status_criterion`.

use braid_git::status::git_repo_stats;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::cell::Cell;
use std::hint::black_box;
use std::path::PathBuf;

/// The three synthetic shapes the plan names (M27 T1): small, large and a
/// monorepo with nested packages.
const SHAPES: [(&str, usize, usize); 3] = [
    // (label, top-level files, nested dirs × files-per-dir)
    ("small", 20, 0),
    ("large", 2_000, 0),
    ("monorepo", 40, 4),
];

/// Creates a fresh synthetic repository at `root` (a unique directory per
/// call, so the stats cache is always cold).
fn create_synthetic_repo(root: &PathBuf, files: usize, nested: usize) -> PathBuf {
    let counter = root.read_dir().map(|rd| rd.count()).unwrap_or(0);
    let repo = root.join(format!("it-{counter}"));
    std::fs::create_dir_all(&repo).unwrap_or_else(|_err| std::process::exit(1));
    if let Err(init_error) = gix::init(&repo) {
        // Setup failure, not a measured path: fail loudly and early.
        eprintln!(
            "git_status_criterion: gix::init failed for {}: {init_error}",
            repo.display()
        );
        std::process::exit(1);
    }
    for i in 0..files {
        std::fs::write(repo.join(format!("file_{i}.rs")), "fn main() {}\n")
            .unwrap_or_else(|_err| std::process::exit(1));
    }
    for package in 0..nested {
        let pkg = repo.join(format!("packages/pkg-{package}/src"));
        std::fs::create_dir_all(&pkg).unwrap_or_else(|_err| std::process::exit(1));
        for i in 0..500 {
            std::fs::write(pkg.join(format!("mod_{i}.rs")), "pub fn f() {}\n")
                .unwrap_or_else(|_err| std::process::exit(1));
        }
    }
    repo
}

fn bench_git_status(c: &mut Criterion) {
    let mut group = c.benchmark_group("git_status");
    // Fresh-repo setup dominates wall time for the large shapes; keep the
    // sample count modest so the bench stays runnable in CI.
    group.sample_size(10);

    let scratch = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    for (label, files, nested) in SHAPES {
        let root = scratch.path().join(label).to_path_buf();
        group.bench_function(label, |b| {
            b.iter_batched(
                || create_synthetic_repo(&root, files, nested),
                |repo| {
                    black_box(git_repo_stats(&repo).dirty);
                },
                BatchSize::PerIteration,
            );
        });
    }

    group.finish();
}

criterion_group!(benches, bench_git_status);
criterion_main!(benches);
