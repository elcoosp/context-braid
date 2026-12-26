//! M129 (`docs/milestones/M129.md`): the research scorer's hot path —
//! `braid research sus` folds the whole collected roster in one call, so
//! the bench pins the roster-scale cost (a full 12-participant study and
//! a synthetic 10 000-row roster bound the instrument's ceiling). A bench
//! never panics (workspace lints deny `expect`/`panic!`).

use braid_model::research::{SusResponse, score_sus};
use criterion::{Criterion, criterion_group, criterion_main};

/// The plan's real roster size (T1: "Recruit 8–12 developers").
const ROSTER: usize = 12;
/// The synthetic ceiling the instrument must not choke on (the ledger
/// scale a longitudinal study could reach).
const CEILING: usize = 10_000;

/// One deterministic mixed form (no randomness in a bench).
fn form(seed: usize) -> [u8; 10] {
    let mut answers = [0u8; 10];
    for (index, answer) in answers.iter_mut().enumerate() {
        *answer = u8::try_from((seed + index) % 5).map_or(1, |v| v + 1);
    }
    answers
}

fn build_roster(n: usize) -> Vec<SusResponse> {
    (0..n)
        .map(|index| SusResponse {
            participant: format!("p{}", index + 1),
            answers: form(index),
        })
        .collect()
}

fn bench_score_study_roster(c: &mut Criterion) {
    let roster = build_roster(ROSTER);
    c.bench_function("sus/roster-12", |b| {
        b.iter(|| std::hint::black_box(score_sus(std::hint::black_box(&roster))));
    });
}

fn bench_score_synthetic_ceiling(c: &mut Criterion) {
    let roster = build_roster(CEILING);
    c.bench_function("sus/roster-10000", |b| {
        b.iter(|| std::hint::black_box(score_sus(std::hint::black_box(&roster))));
    });
}

criterion_group!(
    research_benches,
    bench_score_study_roster,
    bench_score_synthetic_ceiling
);
criterion_main!(research_benches);
