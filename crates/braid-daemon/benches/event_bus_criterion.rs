//! Criterion bench for the M177 event bus (`docs/milestones/M177.md`):
//! the publish+durable-append hot path and the cursor-replay path, so
//! the typed catalogue + coalescing stay inside the M27 budget as the
//! catalogue grows. Runs with
//! `cargo bench -p braid-daemon --bench event_bus_criterion`.

use braid_daemon::event_bus::{EventBus, EventBusCap, ReplayCursor};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_store::InMemoryStore;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

/// One distinct config-key subject per publish (no coalescing) so the
/// bench measures the publish+durable-append floor, not the dedup path.
fn distinct_event(i: usize) -> Event {
    Event::new(
        EventKind::ConfigChanged,
        EventSubject::config(&format!("k{i}")),
        T0.saturating_add(i as u64),
    )
}

fn bench_publish(c: &mut Criterion) {
    let store = Arc::new(InMemoryStore::new());
    let bus = EventBus::new(
        EventBusCap {
            broadcast: 1024,
            coalesce_ms: 0,
        },
        store,
    );
    let rx = bus.subscribe(); // one subscriber so the broadcast send is real.
    let mut i = 0usize;
    c.bench_function("event_bus/publish_distinct", |b| {
        b.iter(|| {
            let ev = distinct_event(i);
            i = i.wrapping_add(1);
            let _ = bus.publish(&ev);
        });
    });
    black_box(rx);
}

fn bench_replay(c: &mut Criterion) {
    let store = Arc::new(InMemoryStore::new());
    let bus = EventBus::new(EventBusCap::default(), store);
    // Seed 1 000 distinct events.
    for i in 0..1_000 {
        let ev = distinct_event(i);
        let _ = bus.publish(&ev);
    }
    let cursor = ReplayCursor::start();
    c.bench_function("event_bus/replay_1000", |b| {
        b.iter(|| {
            let envelopes = bus.replay(&cursor, 1_024).unwrap_or_default();
            black_box(envelopes.len());
        });
    });
}

/// The coalescing hot path: a flapping source re-fires the same event
/// 1 000 times; the bus must drop the duplicates without touching the
/// store, so this stays near-free.
fn bench_coalesce(c: &mut Criterion) {
    let store = Arc::new(InMemoryStore::new());
    let bus = EventBus::new(EventBusCap::default(), store);
    let event = Event::new(EventKind::GitDirty, EventSubject::repo("braid"), T0);
    c.bench_function("event_bus/coalesce_flap_1000", |b| {
        b.iter(|| {
            for _ in 0..1_000 {
                let _ = bus.publish(&event);
            }
        });
    });
}

criterion_group!(benches, bench_publish, bench_replay, bench_coalesce);
criterion_main!(benches);
