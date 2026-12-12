//! Criterion bench for the M192 proactive-suggestions advisor
//! (`docs/milestones/M192.md`): the propose (admit) hot path so the
//! fatigue math stays inside the M27 budget as the candidate stream
//! grows. Runs with
//! `cargo bench -p braid-daemon --bench suggestions_criterion`.

use braid_daemon::suggestions::SuggestionAdvisor;
use braid_model::suggestions::{
    FatigueConfig, SuggestionCandidate, SuggestionKind, SuggestionOutcome, SuggestionSource,
    VecCandidateSource,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;
const DAY_MS: u64 = 86_400_000;

/// A scripted source: one candidate per M192 T2 kind.
fn daily_source() -> VecCandidateSource {
    VecCandidateSource::new(
        SuggestionKind::initial_set()
            .iter()
            .map(|&k| SuggestionCandidate::new(k, "t", "explain"))
            .collect(),
    )
}

fn bench_propose_fresh_week(c: &mut Criterion) {
    // The common path: a fresh week, four candidates, the global cap
    // admits two.
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
    c.bench_function("suggestions/propose_fresh", |b| {
        b.iter(|| {
            black_box(advisor.propose(black_box(T0)));
        });
    });
}

fn bench_propose_cooldown_suppressed(c: &mut Criterion) {
    // The A1 cooldown path: after a dismissal, the second pass is
    // suppressed by the per-kind cooldown.
    let advisor = SuggestionAdvisor::new(FatigueConfig::default());
    advisor.add_source(Arc::new(daily_source()) as Arc<dyn SuggestionSource>);
    let first = advisor.propose(T0);
    for s in &first {
        advisor.record_outcome(s.kind, SuggestionOutcome::Dismissed, T0);
    }
    c.bench_function("suggestions/propose_cooldown", |b| {
        b.iter(|| {
            black_box(advisor.propose(black_box(T0 + DAY_MS)));
        });
    });
}

criterion_group!(
    benches,
    bench_propose_fresh_week,
    bench_propose_cooldown_suppressed
);
criterion_main!(benches);
