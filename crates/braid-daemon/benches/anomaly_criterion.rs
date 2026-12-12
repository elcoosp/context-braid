//! Criterion bench for the M191 anomaly detector
//! (`docs/milestones/M191.md`): the ingest + classify hot path so the
//! detector stays inside the M27 budget as the session set grows.
//! Runs with `cargo bench -p braid-daemon --bench anomaly_criterion`.

use braid_daemon::anomaly::AnomalyDetector;
use braid_model::anomaly::{AnomalySignal, Sensitivity};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

const T0: u64 = 1_760_000_000_000;

fn bench_ingest_clean(c: &mut Criterion) {
    // The common path: ingesting a benign session event with no
    // signals (no verdict).
    let det = AnomalyDetector::new(Sensitivity::Medium);
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s1@claude"),
        T0,
    );
    c.bench_function("anomaly/ingest_clean", |b| {
        b.iter(|| {
            black_box(det.ingest(black_box(&ev), black_box(T0)));
        });
    });
}

fn bench_ingest_with_signals(c: &mut Criterion) {
    // The classify path: a session with repeated errors.
    let det = AnomalyDetector::new(Sensitivity::Medium);
    let _ = det.ingest(
        &Event::new(
            EventKind::SessionStarted,
            EventSubject::session("s2@claude"),
            T0,
        ),
        T0,
    );
    for _ in 0..3 {
        det.record_signal("s2@claude", AnomalySignal::RepeatedError, T0);
    }
    let ev = Event::new(
        EventKind::SessionUpdated,
        EventSubject::session("s2@claude"),
        T0,
    );
    c.bench_function("anomaly/ingest_classify", |b| {
        b.iter(|| {
            black_box(det.ingest(black_box(&ev), black_box(T0)));
        });
    });
}

criterion_group!(benches, bench_ingest_clean, bench_ingest_with_signals);
criterion_main!(benches);
