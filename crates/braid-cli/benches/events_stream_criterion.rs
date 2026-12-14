//! Criterion bench for the M199 event streaming surface
//! (`docs/milestones/M199.md`): the follow-loop hot path — the durable
//! replay (`replay_since`), the wire encoders (NDJSON + SSE) and a full
//! non-follow `stream_events` drain — so the streaming route stays
//! inside the M27 budget. Runs with
//! `cargo bench -p braid-cli --bench events_stream_criterion`.

use braid_cli::cli_events::{
    EventFeed, EventStreamFormat, EventStreamOptions, StoreEventFeed, encode_envelope,
    matches_filters, stream_events,
};
use braid_model::event_catalogue::{Event, EventEnvelope, EventKind, EventSubject};
use braid_store::{BraidStore, InMemoryStore};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Builds a feed holding `count` catalogue events (the §4 target scale
/// for one day of a busy cockpit, with headroom).
fn feed_with(count: usize) -> Arc<StoreEventFeed> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let feed = Arc::new(StoreEventFeed::new(store));
    let kinds = [
        EventKind::SessionStarted,
        EventKind::TurnStarted,
        EventKind::TurnCompleted,
        EventKind::GitDirty,
        EventKind::NeedsAttention,
    ];
    for index in 0..count {
        let stamp = u64::try_from(index)
            .unwrap_or(u64::MAX)
            .saturating_add(1_760_000_000_000);
        // The bench bus is in-memory: a publish cannot fail.
        let _published = feed.bus().publish(&Event::new(
            kinds[index % kinds.len()],
            EventSubject::session(&format!("s{}", index % 64)),
            stamp,
        ));
    }
    feed
}

/// One thousand synthetic envelopes (the encode sample).
fn envelopes(count: usize) -> Vec<EventEnvelope> {
    (0..count)
        .map(|index| {
            EventEnvelope::new(
                i64::try_from(index).unwrap_or(i64::MAX).saturating_add(1),
                Event::new(
                    EventKind::TurnCompleted,
                    EventSubject::session("s1"),
                    1_760_000_000_000 + index as u64,
                ),
            )
        })
        .collect()
}

/// The NDJSON encoder hot path (every streamed line goes through it).
fn bench_ndjson_encode(c: &mut Criterion) {
    let sample = envelopes(1_000);
    c.bench_function("m199/ndjson_encode_1000", |b| {
        b.iter(|| {
            for envelope in black_box(&sample) {
                black_box(encode_envelope(envelope, EventStreamFormat::Ndjson));
            }
        });
    });
}

/// The SSE encoder hot path (frame + `id:` resume marker).
fn bench_sse_encode(c: &mut Criterion) {
    let sample = envelopes(1_000);
    c.bench_function("m199/sse_encode_1000", |b| {
        b.iter(|| {
            for envelope in black_box(&sample) {
                black_box(encode_envelope(envelope, EventStreamFormat::Sse));
            }
        });
    });
}

/// The T1 filter grammar (client-narrowed streams evaluate it per
/// envelope).
fn bench_matches_filters(c: &mut Criterion) {
    let sample = envelopes(1_000);
    let filters = vec!["turn.completed".to_string(), "ci".to_string()];
    c.bench_function("m199/matches_filters_1000", |b| {
        b.iter(|| {
            for envelope in black_box(&sample) {
                black_box(matches_filters(envelope, &filters));
            }
        });
    });
}

/// The durable replay (every reconnect and follow tick starts here).
fn bench_replay_since(c: &mut Criterion) {
    let feed = feed_with(1_000);
    c.bench_function("m199/replay_since_1000", |b| {
        b.iter(|| {
            black_box(feed.replay_since(0, usize::MAX).unwrap_or_default());
        });
    });
}

/// A full non-follow `stream_events` drain (replay + filter + encode +
/// write) into an in-memory sink — the A1 reconnect path end to end.
fn bench_stream_drain(c: &mut Criterion) {
    let feed = feed_with(1_000);
    let options = EventStreamOptions::default();
    let stop = AtomicBool::new(false);
    c.bench_function("m199/stream_drain_1000", |b| {
        b.iter(|| {
            let mut sink = Vec::<u8>::new();
            let drained = stream_events(black_box(feed.as_ref()), &options, &mut sink, &stop)
                .unwrap_or_default();
            black_box(drained);
            sink
        });
    });
}

criterion_group!(
    benches,
    bench_ndjson_encode,
    bench_sse_encode,
    bench_matches_filters,
    bench_replay_since,
    bench_stream_drain,
);
criterion_main!(benches);
