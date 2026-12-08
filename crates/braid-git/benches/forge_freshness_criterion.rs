//! M88 (`docs/milestones/M88.md`): the freshness hot paths — the classify
//! read the dashboard pays per snapshot assembly (every field, every
//! poll), the reason mapping a failed refresh pays, and the payload
//! conversion the wire rides. A bench never panics (workspace lints deny
//! `expect`/`panic!`); the tracker is driven directly, no network.

use braid_git::forge::ForgeError;
use braid_git::forge_freshness::{Field, FreshnessTracker, payloads};
use criterion::{Criterion, criterion_group, criterion_main};
use std::time::Duration;

fn bench_freshness(c: &mut Criterion) {
    // The plan windows; classification only reads instants, so the real
    // TTLs cost the same as injected ones.
    let tracker = FreshnessTracker::new(
        Duration::from_secs(120),
        Duration::from_secs(15),
        Duration::from_secs(600),
    );
    tracker.record_success("bench/repo-live", Field::Receipts);
    tracker.record_failure(
        "bench/repo-degraded",
        Field::Receipts,
        &anyhow::Error::new(ForgeError::RateLimit {
            retry_after_secs: Some(120),
        }),
    );

    c.bench_function("m88_classify_live_field", |b| {
        b.iter(|| {
            tracker
                .classify("bench/repo-live", Field::Receipts)
                .state()
                .len()
        });
    });
    c.bench_function("m88_classify_unavailable_field", |b| {
        b.iter(|| {
            tracker
                .classify("bench/repo-degraded", Field::Receipts)
                .state()
                .len()
        });
    });
    c.bench_function("m88_payload_conversion", |b| {
        b.iter(|| payloads("bench/repo-degraded").len());
    });
    c.bench_function("m88_backoff_gate", |b| {
        b.iter(|| tracker.refresh_due("bench/repo-degraded", Field::BranchCi));
    });
}

criterion_group!(benches, bench_freshness);
criterion_main!(benches);
