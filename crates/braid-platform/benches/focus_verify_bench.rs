//! M61 bench (`docs/milestones/M61.md`): the verified-activation hot path —
//! every `focus_tab` jump runs one `run_verified_activation` (frontmost
//! observation + retry engine), so the per-observation cost and the
//! converged path must stay flat regardless of the retry budget (INV-16:
//! budgets are code). Runs with
//! `cargo test -p braid-platform --bench focus_verify_bench`.

use braid_platform::fake::FakePlatform;
use braid_platform::focus::{FocusPolicy, FocusVerifier, run_verified_activation};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_verifier_converged(c: &mut Criterion) {
    c.bench_function("focus_verifier/first-observe-verified", |b| {
        b.iter(|| {
            let mut verifier =
                FocusVerifier::new(black_box(&FocusPolicy::default()), black_box("brave"), 0);
            verifier.observe(black_box(0), black_box("Brave Browser"));
            black_box(verifier.outcome(0))
        });
    });
}

fn bench_verifier_exhausted(c: &mut Criterion) {
    let policy = FocusPolicy {
        verify_budget_ms: 400,
        poll_interval_ms: 80,
        max_attempts: 4,
    };
    c.bench_function("focus_verifier/exhausted-4-attempts", |b| {
        b.iter(|| {
            let mut verifier = FocusVerifier::new(black_box(&policy), black_box("brave"), 0);
            for _ in 0..policy.max_attempts {
                if matches!(
                    verifier.observe(black_box(0), black_box("Finder")),
                    braid_platform::focus::FocusPoll::Exhausted
                ) {
                    break;
                }
            }
            black_box(verifier.outcome(400))
        });
    });
}

fn bench_run_verified_activation(c: &mut Criterion) {
    c.bench_function("run_verified_activation/fake-converged", |b| {
        b.iter_batched(
            || {
                let platform = FakePlatform::new();
                platform.windows.set_frontmost("Brave Browser", "chat");
                platform
            },
            |platform| {
                let mut no_wait = |_ms: u64| {};
                black_box(run_verified_activation(
                    platform.windows.as_ref(),
                    platform.activator.as_ref(),
                    platform.clock.as_ref(),
                    black_box("brave"),
                    black_box(&FocusPolicy::default()),
                    &mut no_wait,
                ))
            },
            criterion::BatchSize::SmallInput,
        );
    });
}

criterion_group!(
    bench_focus,
    bench_verifier_converged,
    bench_verifier_exhausted,
    bench_run_verified_activation
);
criterion_main!(bench_focus);
