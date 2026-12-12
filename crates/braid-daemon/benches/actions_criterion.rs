//! Criterion bench for the M179 action library
//! (`docs/milestones/M179.md`): the resolve+gate+execute hot path (run
//! one action reference through the safety and capability gates) so the
//! library stays inside the M27 budget as the catalogue grows. Runs
//! with `cargo bench -p braid-daemon --bench actions_criterion`.

use braid_daemon::actions::{ActionContext, ActionLibrary};
use braid_model::rules::ActionRef;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_run_safe(c: &mut Criterion) {
    // The common path: a safe, capability-free action (notify) resolves,
    // passes the safety + capability gates, and executes.
    let lib = ActionLibrary::builtin();
    let ctx = ActionContext::new();
    let action = ActionRef::new("notify", "CI failed");
    c.bench_function("actions/run_safe_notify", |b| {
        b.iter(|| {
            black_box(lib.run(black_box(&action), black_box("rule-1"), black_box(&ctx)));
        });
    });
}

fn bench_run_restricted_denied(c: &mut Criterion) {
    // The A2 gate path: a restricted action denied without enablement
    // (the gate is the hot path for untrusted rule packs).
    let lib = ActionLibrary::builtin();
    let ctx = ActionContext::new().with("shell");
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    c.bench_function("actions/run_restricted_denied", |b| {
        b.iter(|| {
            black_box(lib.run(black_box(&action), black_box("rule-1"), black_box(&ctx)));
        });
    });
}

fn bench_run_restricted_enabled(c: &mut Criterion) {
    // The enabled path: a restricted action enabled per-rule runs.
    let lib = ActionLibrary::builtin();
    lib.enable_for_rule("rule-1");
    let ctx = ActionContext::new().with("shell");
    let action = ActionRef::new("run_shell", "/usr/bin/true");
    c.bench_function("actions/run_restricted_enabled", |b| {
        b.iter(|| {
            black_box(lib.run(black_box(&action), black_box("rule-1"), black_box(&ctx)));
        });
    });
}

fn bench_specs(c: &mut Criterion) {
    // The UI gallery path: list every spec.
    let lib = ActionLibrary::builtin();
    c.bench_function("actions/specs_gallery", |b| {
        b.iter(|| {
            black_box(lib.specs());
        });
    });
}

criterion_group!(
    benches,
    bench_run_safe,
    bench_run_restricted_denied,
    bench_run_restricted_enabled,
    bench_specs
);
criterion_main!(benches);
