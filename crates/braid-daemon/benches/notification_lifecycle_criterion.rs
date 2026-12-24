//! M115 bench (`docs/milestones/M115.md`, INV-16): the lifecycle ledger's
//! hot paths — record, tab/repo/session match and transient expiry — the
//! per-delivery and per-trigger cost the withdrawal triggers add to the
//! burst.

use braid_daemon::notification_lifecycle::{LiveNotification, NotificationLedger};
use braid_model::notify_policy::NotificationKind;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn live(epoch: u64) -> LiveNotification {
    LiveNotification {
        identifier: format!("session|web:chrome|default|conv-{epoch}|1|1"),
        session_id: Some("web:chrome|default|conv-1".to_string()),
        repo: "demo".to_string(),
        browser: "chrome".to_string(),
        window_id: 301,
        tab_id: 402,
        kind: NotificationKind::NeedsAttention,
        minted_ms: 1_000 + epoch,
    }
}

fn bench_ledger(c: &mut Criterion) {
    let mut group = c.benchmark_group("notification_lifecycle");
    group.bench_function("record_256_bounded", |b| {
        b.iter_batched(
            NotificationLedger::default,
            |mut ledger| {
                for epoch in 0..256u64 {
                    ledger.record(black_box(live(epoch)));
                }
            },
            BatchSize::SmallInput,
        );
    });
    group.bench_function("match_by_tab_among_256", |b| {
        let mut ledger = NotificationLedger::default();
        for epoch in 0..256u64 {
            ledger.record(live(epoch));
        }
        b.iter(|| black_box(ledger.identifiers_for_tab("chrome", 301, 402)));
    });
    group.bench_function("expire_transient_among_256", |b| {
        b.iter_batched(
            || {
                let mut ledger = NotificationLedger::default();
                for epoch in 0..256u64 {
                    ledger.record(live(epoch));
                }
                ledger
            },
            |mut ledger| black_box(ledger.expire_transient(2_000_000, 600_000)),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_ledger);
criterion_main!(benches);
