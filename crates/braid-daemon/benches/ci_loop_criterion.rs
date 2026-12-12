//! Criterion bench for the M182 CI-failure-to-agent loop
//! (`docs/milestones/M182.md`): the ingest + guard + confirm hot paths so
//! the loop stays inside the M27 budget as the branch set grows. Runs
//! with `cargo bench -p braid-daemon --bench ci_loop_criterion`.

use braid_daemon::ci_loop::{CiLoop, MockAgentComposer};
use braid_model::ci_loop::{CiFailureContext, CiLoopConfig, FailedCheck};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

const T0: u64 = 1_760_000_000_000;
const COOLDOWN: u64 = 5 * 60 * 1000;

fn pack(branch: &str) -> CiFailureContext {
    CiFailureContext::new(
        branch,
        "abc123",
        vec![
            FailedCheck::new("tests", "https://ci/run/1"),
            FailedCheck::new("lint", "https://ci/run/2"),
        ],
        "diff --git a/src/lib.rs",
        "error: test failed",
    )
}

fn bench_ingest_allowed(c: &mut Criterion) {
    // The common path: a failing CI event on a registered branch, the
    // guard allows it, the proposal is built.
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/x", "session:s1@claude");
    let ctx = pack("feat/x");
    c.bench_function("ci_loop/ingest_allowed", |b| {
        b.iter(|| {
            // Each iteration consumes one attempt; reset so the guard
            // never exhausts the cap mid-bench.
            loop_.record_fix_success("feat/x");
            black_box(loop_.ingest_failure(black_box("feat/x"), black_box(&ctx), black_box(T0)));
        });
    });
}

fn bench_ingest_denied_by_guard(c: &mut Criterion) {
    // The guard-deny path: the branch has burned its allowance, the
    // guard short-circuits before the pack is assembled.
    let loop_ = CiLoop::new(CiLoopConfig::new(1, COOLDOWN));
    loop_.register_branch_session("feat/y", "session:s2@claude");
    let _ = loop_.ingest_failure("feat/y", &pack("feat/y"), T0);
    let ctx = pack("feat/y");
    c.bench_function("ci_loop/ingest_denied", |b| {
        b.iter(|| {
            black_box(loop_.ingest_failure(black_box("feat/y"), black_box(&ctx), black_box(T0)));
        });
    });
}

fn bench_confirm_deliver(c: &mut Criterion) {
    // The confirm path: a proposal is delivered to the mock composer
    // (A1: "inserted into the mock agent composer after confirmation").
    let loop_ = CiLoop::new(CiLoopConfig::new(3, COOLDOWN));
    loop_.register_branch_session("feat/z", "session:s3@claude");
    if let Some(proposal) = loop_.ingest_failure("feat/z", &pack("feat/z"), T0) {
        c.bench_function("ci_loop/confirm_deliver", |b| {
            b.iter(|| {
                let mut composer = MockAgentComposer::new();
                black_box(loop_.confirm(black_box(&proposal), &mut composer, black_box(T0)));
            });
        });
    }
}

criterion_group!(
    benches,
    bench_ingest_allowed,
    bench_ingest_denied_by_guard,
    bench_confirm_deliver
);
criterion_main!(benches);
