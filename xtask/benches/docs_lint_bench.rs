//! Docs-accuracy gate bench (M30 T1 — `docs/milestones/M30.md`): the cost of
//! running the full [`DocsLintRunner`] rule set over the real workspace.
//!
//! Runs with `cargo bench -p xtask --bench docs_lint_bench` (or
//! `cargo test -p xtask --bench docs_lint_bench -- --bench`).
//!
//! The gate re-reads the same docs the reviewer reads on every CI run, so the
//! bench pins the steady-state cost a contributor pays locally before push —
//! the docs must not grow expensive enough to discourage running `just check`.

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use xtask::docs_lint::{DocsLintRunner, LintCtx};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf)
}

fn bench_docs_lint(c: &mut Criterion) {
    let root = repo_root();
    let runner = DocsLintRunner::new();
    c.bench_function("docs_lint_runner", |b| {
        b.iter(|| {
            let ctx = LintCtx { root: &root };
            let findings = runner.run(&ctx);
            black_box(findings);
        });
    });
}

criterion_group!(benches, bench_docs_lint);
criterion_main!(benches);
