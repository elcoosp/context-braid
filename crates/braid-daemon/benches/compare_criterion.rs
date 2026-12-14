//! Criterion bench for the M187 outcome-linked comparison
//! (`docs/milestones/M187.md`, INV-16): the pure engine's stats pass
//! over 5,000 sample rows (the per-agent rollup at scale) and the
//! daemon join over 2,000 artifact facts, so the comparison stays
//! inside the M27 budget as the session count grows. Runs with
//! `cargo bench -p braid-daemon --bench compare_criterion`.

use braid_daemon::compare::{ArtifactFacts, outcome_samples};
use braid_model::analytics::AnalyticsRecord;
use braid_model::compare::{MIN_SAMPLE_SIZE, OutcomeSample, compare, export_csv};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// One synthetic sample row for agent `i` (deterministic — A2).
fn sample_row(i: usize) -> OutcomeSample {
    let received = MIN_SAMPLE_SIZE + u64::try_from(i % 90).unwrap_or(0);
    let applied = received / 2;
    OutcomeSample {
        agent_id: format!("agent-{}", i % 25),
        repo: None,
        task_tag: None,
        turns: received * 2,
        turn_duration_total_ms: received * 2 * 1_250,
        artifacts_received: received,
        artifacts_applied: applied,
        review_passed: applied,
        review_failed: received - applied,
        prs_opened: applied,
        prs_merged: applied / 2,
    }
}

/// One synthetic fact row (deterministic — A2).
fn fact_row(i: usize) -> ArtifactFacts {
    let applied = !i.is_multiple_of(3);
    ArtifactFacts {
        session_id: Some(format!("web:agent-{}|default|conv-{i}", i % 25)),
        repo: Some(format!("repo-{}", i % 8)),
        applied,
        review: Some(if i.is_multiple_of(4) {
            braid_daemon::compare::ReviewVerdict::Failed
        } else {
            braid_daemon::compare::ReviewVerdict::Passed
        }),
        published: applied,
        merged: applied && i.is_multiple_of(6),
        collector_counted_receipt: true,
    }
}

/// The engine's stats pass over 5,000 rows (T1).
fn bench_compare(c: &mut Criterion) {
    let rows: Vec<OutcomeSample> = (0..5_000).map(sample_row).collect();
    c.bench_function("compare/stats_5000_rows", |b| {
        b.iter(|| {
            let stats = compare(black_box(&rows));
            export_csv(black_box(&stats)).len()
        });
    });
}

/// The daemon join over 2,000 facts + 200 records (T1).
fn bench_join(c: &mut Criterion) {
    let facts: Vec<ArtifactFacts> = (0..2_000).map(fact_row).collect();
    let records: Vec<AnalyticsRecord> = (0..200)
        .map(|i| {
            let mut record = AnalyticsRecord::new(format!("web:agent-{i}|default|conv-{i}"), 1_000);
            record.fold_turn_completed(4_500, 2_000);
            record.fold_artifact_received(2_100);
            record
        })
        .collect();
    c.bench_function("compare/join_2000_facts", |b| {
        b.iter(|| outcome_samples(black_box(&records), black_box(&facts)).len());
    });
}

criterion_group!(benches, bench_compare, bench_join);
criterion_main!(benches);
