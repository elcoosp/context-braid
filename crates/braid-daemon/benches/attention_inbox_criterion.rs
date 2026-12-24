//! M116 bench (`docs/milestones/M116.md`, INV-16): the attention inbox's
//! hot paths — raise, the shared inbox ordering, the tab-matched
//! auto-resolve and the maintenance sweep — the per-delivery and
//! per-trigger cost the queue adds to the burst.

use braid_daemon::attention_inbox::AttentionInbox;
use braid_model::attention::{AttentionItem, AttentionState};
use braid_model::notify_policy::NotificationKind;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn item(epoch: u64) -> AttentionItem {
    AttentionItem {
        id: format!("session|web:chrome|default|conv-{epoch}|1|1"),
        session: Some("web:chrome|default|conv-1".to_string()),
        reason: NotificationKind::NeedsAttention,
        repo: "demo".to_string(),
        browser: "chrome".to_string(),
        window_id: 301,
        tab_id: 402,
        title: "agent".to_string(),
        since_ms: 1_000 + epoch,
        state: AttentionState::New,
        snooze_until_ms: 0,
        updated_ms: 1_000 + epoch,
    }
}

fn bench_inbox(c: &mut Criterion) {
    let mut group = c.benchmark_group("attention_inbox");
    group.bench_function("raise_1024_bounded", |b| {
        b.iter_batched(
            AttentionInbox::default,
            |mut inbox| {
                for epoch in 0..1024u64 {
                    inbox.raise(black_box(item(epoch)));
                }
            },
            BatchSize::SmallInput,
        );
    });
    group.bench_function("active_sorted_among_1024", |b| {
        let mut inbox = AttentionInbox::default();
        for epoch in 0..1024u64 {
            inbox.raise(item(epoch));
        }
        b.iter(|| black_box(inbox.active_sorted()));
    });
    group.bench_function("resolve_for_tab_among_1024", |b| {
        b.iter_batched(
            || {
                let mut inbox = AttentionInbox::default();
                for epoch in 0..1024u64 {
                    inbox.raise(item(epoch));
                }
                inbox
            },
            |mut inbox| black_box(inbox.resolve_for_tab("chrome", 301, 402, 2_000_000)),
            BatchSize::SmallInput,
        );
    });
    group.bench_function("sweep_due_snooze_among_1024", |b| {
        b.iter_batched(
            || {
                let mut inbox = AttentionInbox::default();
                for epoch in 0..1024u64 {
                    let mut parked = item(epoch);
                    parked.snooze_until_ms = 2_600_000;
                    inbox.raise(parked);
                }
                inbox
            },
            |mut inbox| black_box(inbox.sweep(2_600_001)),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_inbox);
criterion_main!(benches);
