//! M129 (`docs/milestones/M129.md`): the research scorer's hot paths —
//! `braid research sus` folds the whole collected roster in one call, so
//! the bench pins the roster-scale cost (a full 12-participant study and
//! a synthetic 10 000-row roster bound the instrument's ceiling), and
//! `braid research tasks` folds the collected task log (slice 5). A bench
//! never panics (workspace lints deny `expect`/`panic!`).

use braid_model::research::{PROTOCOL_TASKS, SusResponse, TaskRecord, score_sus, score_tasks};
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

/// The task fold's hot path (T1: "collect … task success"): one record per
/// participant per protocol task — the real study's log shape.
fn bench_fold_study_task_log(c: &mut Criterion) {
    let records: Vec<TaskRecord> = (0..ROSTER)
        .flat_map(|participant| {
            PROTOCOL_TASKS.iter().map(move |task| TaskRecord {
                participant: format!("p{}", participant + 1),
                task: (*task).to_string(),
                success: participant % 3 != 2,
                seconds: Some(u64::try_from(60 + participant * 17).unwrap_or(u64::MAX)),
                errors: u32::try_from(participant % 4).unwrap_or(u32::MAX),
            })
        })
        .collect();
    c.bench_function("tasks/log-study", |b| {
        b.iter(|| std::hint::black_box(score_tasks(std::hint::black_box(&records))));
    });
}

criterion_group!(
    research_benches,
    bench_score_study_roster,
    bench_score_synthetic_ceiling,
    bench_fold_study_task_log
);
criterion_main!(research_benches);
