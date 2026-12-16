//! Criterion bench for the M186 insights engine
//! (`docs/milestones/M186.md`): the report build over the M185 store rows
//! (the A1 hot path the dashboard and digest drive) and the suggestion
//! pass, so the weekly rollup stays inside the M27 budget as the record
//! count grows. Runs with
//! `cargo bench -p braid-daemon --bench insights_criterion`.

use braid_daemon::analytics::AnalyticsCollector;
use braid_daemon::insights::report_from_collector;
use braid_model::analytics::AnalyticsConfig;
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_model::insights::{SessionFacts, WindowKind, suggestions};
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::BTreeMap;
use std::hint::black_box;

// Wednesday 2026-01-07 12:00 UTC — inside the deterministic test week.
const NOW_MS: u64 = 1_767_571_200_000 + 2 * 86_400_000 + 12 * 3_600_000;

/// Builds a collector with `n` in-window sessions, four turns each.
fn collector(n: usize) -> AnalyticsCollector {
    let c = AnalyticsCollector::new(AnalyticsConfig::enabled());
    for i in 0..n {
        let platform = i % 8;
        let session = format!("web:agent{platform}|s{i}");
        let base = NOW_MS - 86_400_000 + u64::try_from(i % 24).unwrap_or(0) * 3_600_000;
        c.ingest(&Event::new(
            EventKind::SessionStarted,
            EventSubject::session(&session),
            base,
        ));
        for t in 0..4u64 {
            c.ingest(&Event::new(
                EventKind::TurnStarted,
                EventSubject::turn(&session),
                base + t * 60_000,
            ));
            c.ingest(&Event::new(
                EventKind::TurnCompleted,
                EventSubject::turn(&session),
                base + t * 60_000 + 5_000,
            ));
        }
        if i % 3 == 0 {
            c.ingest(&Event::new(
                EventKind::NeedsAttention,
                EventSubject::session(&session),
                base + 300_000,
            ));
        }
    }
    c
}

fn bench_insights(c: &mut Criterion) {
    let mut group = c.benchmark_group("m186_insights");
    for n in [64, 512, 4_096] {
        let c_collector = collector(n);
        let facts: BTreeMap<String, SessionFacts> = (0..n)
            .map(|i| {
                let platform = i % 8;
                (
                    format!("web:agent{platform}|s{i}"),
                    SessionFacts {
                        repo: Some(format!("repo{}", i % 16)),
                        platform: Some(format!("agent{platform}")),
                    },
                )
            })
            .collect();
        group.throughput(criterion::Throughput::Elements(
            u64::try_from(n).unwrap_or(1),
        ));
        group.bench_with_input(criterion::BenchmarkId::new("report", n), &n, |b, _| {
            b.iter(|| {
                let report = report_from_collector(
                    black_box(&c_collector),
                    black_box(&facts),
                    black_box(NOW_MS),
                    WindowKind::Week,
                );
                black_box(report.totals.turns)
            });
        });
        group.bench_with_input(criterion::BenchmarkId::new("suggestions", n), &n, |b, _| {
            b.iter_batched(
                || report_from_collector(&c_collector, &facts, NOW_MS, WindowKind::Week),
                |report| black_box(suggestions(black_box(&report)).len()),
                criterion::BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, bench_insights);
criterion_main!(benches);
