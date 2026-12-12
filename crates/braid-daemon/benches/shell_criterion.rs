//! Criterion bench for the M184 shell-integration + command-tracking
//! hot paths (`docs/milestones/M184.md`): the precmd/preexec fold
//! (A1: "Prompt overhead measured < 5 ms p95") and the hook-script
//! generation the integrator emits per install. Runs with
//! `cargo bench -p braid-daemon --bench shell_criterion`.

use braid_daemon::shell::{CommandTracker, ShellIntegrator};
use braid_model::shell::{LongCommandConfig, PromptReport, ShellKind};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

const THIRTY_S: u64 = 30_000;

fn preexec() -> PromptReport {
    PromptReport::preexec("/home/z/repo", "feat/auth", false)
}

fn precmd(duration_ms: u64) -> PromptReport {
    PromptReport::precmd("/home/z/repo", "feat/auth", duration_ms, 0, false)
}

fn bench_precmd_fold(c: &mut Criterion) {
    // A1: "Prompt overhead measured < 5 ms p95". The per-prompt hot
    // path the hook adds: one preexec + one precmd fold.
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    let pre = preexec();
    let post = precmd(THIRTY_S);
    c.bench_function("shell/precmd_fold", |b| {
        b.iter(|| {
            tracker.on_preexec(black_box(&pre));
            black_box(tracker.on_precmd(black_box(&post)));
        });
    });
}

fn bench_precmd_fold_no_notify(c: &mut Criterion) {
    // The common path: a short command (below threshold) — the fold
    // runs but emits no notification.
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    let pre = preexec();
    let post = precmd(500);
    c.bench_function("shell/precmd_fold_no_notify", |b| {
        b.iter(|| {
            tracker.on_preexec(black_box(&pre));
            black_box(tracker.on_precmd(black_box(&post)));
        });
    });
}

fn bench_hook_script(c: &mut Criterion) {
    // The install-path hot path: generating the marker block for each
    // shell kind (run once per `braid integrate shell`).
    let integ = ShellIntegrator::new();
    c.bench_function("shell/hook_script_zsh", |b| {
        b.iter(|| black_box(integ.hook_script(black_box(ShellKind::Zsh))));
    });
}

criterion_group!(
    benches,
    bench_precmd_fold,
    bench_precmd_fold_no_notify,
    bench_hook_script
);
criterion_main!(benches);
