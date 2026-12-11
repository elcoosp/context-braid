//! Version-parity gate bench (M31 A2 — `docs/milestones/M31.md`): the cost of
//! reading every component version source and running the consensus rule over
//! the real workspace.
//!
//! Runs with `cargo bench -p xtask --bench version_check_bench` (or
//! `cargo test -p xtask --bench version_check_bench -- --bench`).
//!
//! The gate runs on every PR (the release-parity check), so the bench pins the
//! steady-state cost of reading the manifests — it must stay cheap enough that
//! a contributor never waits on it locally.

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use xtask::version_check::VersionChecker;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf)
}

fn bench_version_check(c: &mut Criterion) {
    let root = repo_root();
    let checker = VersionChecker::new();
    c.bench_function("version_check", |b| {
        b.iter(|| {
            let divergences = checker.check(&root).unwrap_or_default();
            black_box(divergences);
        });
    });
}

criterion_group!(benches, bench_version_check);
criterion_main!(benches);
