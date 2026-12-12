//! Criterion bench for the M178 rules engine
//! (`docs/milestones/M178.md`): the evaluate hot path (matching a typed
//! event against a ruleset) and the dry-run path, so the engine stays
//! inside the M27 budget as the ruleset grows. Runs with
//! `cargo bench -p braid-daemon --bench rules_engine_criterion`.

use braid_daemon::rules_engine::{RulesEngine, RulesEngineConfig, StoreAudit};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_model::rules::{ActionRef, Rule, Scope, Trigger};
use braid_store::InMemoryStore;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// Builds a ruleset of `n` rules, each on a distinct catalogue kind so
/// every evaluate scans the whole set and matches exactly one rule.
fn ruleset(n: usize) -> Vec<Rule> {
    let kinds = [
        EventKind::SessionStarted,
        EventKind::SessionUpdated,
        EventKind::SessionArchived,
        EventKind::SessionExpired,
        EventKind::TurnStarted,
        EventKind::TurnCompleted,
        EventKind::NeedsAttention,
        EventKind::ArtifactReceived,
        EventKind::ArtifactApplied,
        EventKind::GitDirty,
        EventKind::GitClean,
        EventKind::GitBranchChanged,
        EventKind::CiFailed,
        EventKind::CiPassed,
        EventKind::PrReviewRequested,
        EventKind::PermissionChanged,
        EventKind::ConfigChanged,
    ];
    (0..n)
        .map(|i| Rule {
            id: format!("r{i}"),
            on: Trigger::new(kinds[i % kinds.len()]),
            when: None,
            do_: ActionRef::new("notify", "x"),
            throttle: None,
            scope: Scope::all(),
        })
        .collect()
}

fn engine(n: usize) -> RulesEngine {
    let store = Arc::new(InMemoryStore::new());
    let engine = RulesEngine::new(
        RulesEngineConfig {
            audit: StoreAudit::Disabled,
            ..RulesEngineConfig::default()
        },
        store,
        StoreAudit::Disabled,
    );
    let spans = vec![braid_model::rules::Span::default(); n];
    let report = engine.reload(ruleset(n), &spans);
    assert!(report.accepted, "bench ruleset must validate");
    engine
}

/// One distinct subject per iteration so the idempotency cache never
/// suppresses (the bench measures the match floor, not the cache).
fn distinct_event(i: usize) -> Event {
    Event::new(
        EventKind::ConfigChanged,
        EventSubject::config(&format!("k{i}")),
        T0.saturating_add(i as u64),
    )
}

fn bench_evaluate(c: &mut Criterion) {
    let mut group = c.benchmark_group("rules_engine/evaluate");
    for n in [16usize, 64, 256] {
        let engine = engine(n);
        let mut i = 0usize;
        group.bench_function(n.to_string(), |b| {
            b.iter(|| {
                let ev = distinct_event(i);
                i = i.wrapping_add(1);
                black_box(engine.evaluate(&ev));
            });
        });
    }
    group.finish();
}

fn bench_dry_run(c: &mut Criterion) {
    let engine = engine(64);
    let mut i = 0usize;
    c.bench_function("rules_engine/dry_run_64", |b| {
        b.iter(|| {
            let ev = distinct_event(i);
            i = i.wrapping_add(1);
            black_box(engine.dry_run(&ev));
        });
    });
}

fn bench_reload(c: &mut Criterion) {
    let store = Arc::new(InMemoryStore::new());
    let engine = RulesEngine::new(RulesEngineConfig::default(), store, StoreAudit::Disabled);
    let rules = ruleset(64);
    let spans = vec![braid_model::rules::Span::default(); 64];
    c.bench_function("rules_engine/reload_64", |b| {
        b.iter(|| {
            black_box(engine.reload(rules.clone(), &spans));
        });
    });
}

criterion_group!(benches, bench_evaluate, bench_dry_run, bench_reload);
criterion_main!(benches);
