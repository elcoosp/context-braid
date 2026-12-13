//! Criterion bench for the M193 rate-limit seam
//! (`docs/milestones/M193.md`): the banner parse + schedule fold cost —
//! the per-sync-burst scan the sync path pays.
//! Runs with `cargo bench -p braid-daemon --bench rate_limit_criterion`.

use braid_daemon::rate_limit::RateLimitGuard;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

const T0: u64 = 1_797_157_800_000;

fn bench_rate_limit(c: &mut Criterion) {
    let mut group = c.benchmark_group("rate_limit");
    // The T1 parse over a banner-carrying text (the per-tab scan cost).
    group.bench_function("parse_limit_banner/banner", |b| {
        b.iter(|| {
            black_box(braid_model::rate_limit::parse_limit_banner(
                black_box("claude"),
                black_box("You've hit your usage limit. Try again at 3:00 PM."),
                black_box(T0),
                black_box(0),
            ))
        });
    });
    // The no-banner scan (the common path: no match, no fold).
    group.bench_function("observe_text/no_banner", |b| {
        let guard = RateLimitGuard::new();
        b.iter(|| {
            black_box(guard.observe_text(
                black_box("claude"),
                black_box("the refactor is ready for review"),
                black_box(T0),
                black_box(0),
            ))
        });
    });
    // The fold + once-semantics sweep.
    group.bench_function("due_resets/one_pending", |b| {
        let guard = RateLimitGuard::new();
        let _ = guard.observe_text("claude", "usage limit, try again at 11:31 AM", T0, 0);
        b.iter(|| {
            let _ = guard.observe_text("claude", "usage limit, try again at 11:31 AM", T0, 0);
            black_box(guard.due_resets(black_box(T0 + 59_000)))
        });
    });
    group.finish();
}

criterion_group!(benches, bench_rate_limit);
criterion_main!(benches);
