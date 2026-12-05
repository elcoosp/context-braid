//! Criterion benches for the M28 rig (`docs/milestones/M28.md`): the soak
//! sampler's gauge capture (the per-sample cost the nightly job pays every
//! 15 s) and the A1 budget evaluation over a synthetic sample list (the
//! per-run report cost). Runs with
//! `cargo bench -p braid-daemon --bench chaos_soak_criterion`.

use braid_daemon::soak::{ProcessSample, SoakBudget, SoakRun};
use criterion::{Criterion, criterion_group, criterion_main};

/// A synthetic soak sample list: 10 min warm-up, then one hour of 15 s
/// samples with mild linear growth — the shape the nightly job produces
/// (integer math keeps the generator deterministic and cast-free).
fn synthetic_run() -> SoakRun {
    let mut run = SoakRun::new();
    for i in 0..=240u32 {
        let at_ms = u64::from(i) * 15_000;
        run.record(ProcessSample {
            at_ms,
            rss_bytes: Some(40_000_000 + u64::from(i) * 8_333),
            open_fds: Some(120 + u64::from(i) / 30),
            thread_count: Some(24),
        });
    }
    run
}

fn bench_sampler_and_budget(c: &mut Criterion) {
    let budget = SoakBudget::roadmap_default();
    let run = synthetic_run();
    c.bench_function("soak/gauge_capture", |b| {
        b.iter(|| ProcessSample::capture(std::hint::black_box(1_000_000)));
    });
    c.bench_function("soak/budget_evaluate_241_samples", |b| {
        b.iter(|| std::hint::black_box(run.evaluate(std::hint::black_box(&budget))));
    });
}

criterion_group!(benches, bench_sampler_and_budget);
criterion_main!(benches);
