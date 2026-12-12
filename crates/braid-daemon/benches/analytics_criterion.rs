//! Criterion bench for the M185 analytics collector
//! (`docs/milestones/M185.md`): the ingest hot path (folding typed events
//! into privacy-safe aggregates) and the export hot path (CSV/JSON over N
//! records), so the collector stays inside the M27 budget as the session
//! count grows. Runs with
//! `cargo bench -p braid-daemon --bench analytics_criterion`.

use braid_daemon::analytics::AnalyticsCollector;
use braid_model::analytics::AnalyticsConfig;
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

const T0: u64 = 1_760_000_000_000;

/// One synthetic turn (start + complete) for session `i`.
fn turn_pair(i: usize) -> [Event; 2] {
    let subject = EventSubject::session(&format!("s{i}"));
    let start = i as u64 * 6_000;
    [
        Event::new(EventKind::TurnStarted, subject.clone(), T0 + start),
        Event::new(EventKind::TurnCompleted, subject, T0 + start + 4_500),
    ]
}

fn bench_ingest(c: &mut Criterion) {
    c.bench_function("analytics/ingest_1000_turns", |b| {
        b.iter_with_setup(
            || AnalyticsCollector::new(AnalyticsConfig::enabled()),
            |collector| {
                for i in 0..1_000 {
                    for ev in turn_pair(i) {
                        collector.ingest(&ev);
                    }
                }
                black_box(collector.records().len());
            },
        );
    });
}

fn bench_export(c: &mut Criterion) {
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());
    for i in 0..1_000 {
        for ev in turn_pair(i) {
            collector.ingest(&ev);
        }
    }
    c.bench_function("analytics/export_csv_1000", |b| {
        b.iter(|| {
            let csv = collector.export_csv().unwrap_or_default();
            black_box(csv.len());
        });
    });
    c.bench_function("analytics/export_json_1000", |b| {
        b.iter(|| {
            let json = collector.export_json().unwrap_or_default();
            black_box(json.len());
        });
    });
}

criterion_group!(benches, bench_ingest, bench_export);
criterion_main!(benches);
