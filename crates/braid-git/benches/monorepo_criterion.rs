//! M86 (`docs/milestones/M86.md`): the monorepo detection costs — the
//! uncached manifest walk (T1) and the cached answer the per-poll
//! assembly consumes (A2's "< 20 ms per repo (cached)" budget). The
//! fixtures are real directory trees built once per bench; setup failures
//! exit early (`std::process::exit(1)`), the timed routines never panic
//! (workspace lints deny `expect`/`panic!`).

use braid_git::monorepo::{detect_workspaces, repo_intel, sub_project_payloads};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::fs;
use std::hint::black_box;
use std::path::Path;

/// Builds a pnpm-style monorepo: root manifest plus `count` package
/// members (the realistic shape the daemon polls).
fn build_pnpm_repo(root: &Path, count: usize) {
    fs::create_dir_all(root).unwrap_or_else(|_err| std::process::exit(1));
    fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\n",
    )
    .unwrap_or_else(|_err| std::process::exit(1));
    for index in 0..count {
        let package = root.join(format!("packages/pkg-{index}"));
        fs::create_dir_all(&package).unwrap_or_else(|_err| std::process::exit(1));
        fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"@shop/pkg-{index}","scripts":{{"test":"vitest run"}}}}"#),
        )
        .unwrap_or_else(|_err| std::process::exit(1));
    }
}

fn bench_cold_detection(c: &mut Criterion) {
    let root = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    build_pnpm_repo(root.path(), 24);
    let mut group = c.benchmark_group("monorepo_detect_cold");
    group.bench_function("24 packages, uncached", |b| {
        // A cold answer per iteration: the setup clones the fixture tree
        // to a fresh path (excluded from the timing), so the per-repo
        // detection cache never serves the answer.
        b.iter_batched(
            || {
                let fresh = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
                build_pnpm_repo(fresh.path(), 24);
                fresh
            },
            |fresh| black_box(detect_workspaces(black_box(fresh.path()))),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_cached_detection(c: &mut Criterion) {
    let root = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    build_pnpm_repo(root.path(), 24);
    let _ = detect_workspaces(root.path()); // prime the cache (A2)
    let mut group = c.benchmark_group("monorepo_detect_cached");
    group.bench_function("24 packages, cached", |b| {
        b.iter(|| black_box(detect_workspaces(black_box(root.path()))));
    });
    group.finish();
}

fn bench_payload_and_intel_conversion(c: &mut Criterion) {
    let root = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    build_pnpm_repo(root.path(), 24);
    let report = detect_workspaces(root.path());
    let mut group = c.benchmark_group("monorepo_convert");
    group.bench_function("24 payloads", |b| {
        b.iter(|| black_box(sub_project_payloads(black_box(&report))));
    });
    group.bench_function("intel bridge", |b| {
        b.iter(|| black_box(repo_intel(black_box("shop"), black_box(&report))));
    });
    group.finish();
}

criterion_group!(
    monorepo_benches,
    bench_cold_detection,
    bench_cached_detection,
    bench_payload_and_intel_conversion,
);
criterion_main!(monorepo_benches);
