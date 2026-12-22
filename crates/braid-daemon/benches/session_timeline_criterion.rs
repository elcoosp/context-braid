//! Criterion timing bench for the M95 turn-timeline serve path
//! (`docs/milestones/M95.md` T1): the registry projection the
//! `session.timeline` handler answers with — the bounded ring page and
//! the open-turn fold — at the INV-13 cap, plus the DTO map the wire
//! carries. Runs with
//! `cargo bench -p braid-daemon --bench session_timeline_criterion`.

use braid_daemon::agent_sessions::{SessionRegistry, SessionSeed};
use braid_model::session_identity::{SESSION_TURNS_CAP, SessionKind};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn seeded_registry() -> SessionRegistry {
    let mut registry = SessionRegistry::new();
    // One full web session whose ring is at the cap, mid-turn.
    let seed = SessionSeed {
        kind: &SessionKind::Web,
        agent_id: "brave",
        profile: "default",
        conversation: "bench",
        repo: Some("repo"),
        title: Some("bench session"),
    };
    let record_id = registry
        .observe(&seed, 0)
        .map(|record| record.id.clone())
        .expect("the seed observes");
    for turn in 0..SESSION_TURNS_CAP {
        if let Some(record) = registry.summary_mut(&record_id) {
            record.complete_open_turn(
                format!("brave|default|1|1|0|{turn}|1"),
                Some(1_000),
                u64::try_from(turn).unwrap_or(0),
            );
        }
        if let Some(record) = registry.summary_mut(&record_id) {
            record.begin_open_turn(format!("brave|default|1|1|0|{turn}|2"), 10_000);
        }
    }
    registry
}

fn bench_timeline(c: &mut Criterion) {
    let mut group = c.benchmark_group("m95_timeline");

    group.bench_function("ring_page_at_cap", |b| {
        let registry = seeded_registry();
        let id = "web:brave|default|bench";
        b.iter(|| {
            let record = black_box(registry.record(id)).expect("the record");
            let _ = black_box(record.turns.len());
            let _ = black_box(record.open_turn.is_some());
        });
    });

    group.bench_function("ring_page_limited_tail", |b| {
        let registry = seeded_registry();
        let id = "web:brave|default|bench";
        b.iter(|| {
            let record = black_box(registry.record(id)).expect("the record");
            let page: Vec<_> = record.turns.iter().rev().take(5).collect();
            black_box(page.len())
        });
    });

    group.finish();
}

criterion_group!(benches, bench_timeline);
criterion_main!(benches);
