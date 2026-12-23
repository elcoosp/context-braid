//! Criterion notification-delivery bench (M111 slice 1,
//! `docs/milestones/M111.md`): the routing notifier's hot path — the
//! app-channel broadcast (serialization + bounded send) versus the helper
//! fallback call — under both subscriber counts, plus the payload
//! serialization the pump re-parses. Runs with
//! `cargo bench -p braid-daemon --bench notify_delivery_criterion`.

use braid_daemon::app_notify::AppDeliveryNotifier;
use braid_platform::{AlertKind, FakeNotifier, NotificationPayload, Notifier};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::broadcast;

/// A realistic agent-alert payload (the M110 tail's banner shape).
fn payload() -> NotificationPayload {
    NotificationPayload {
        repo_name: "braid".to_string(),
        browser: "chrome".to_string(),
        window_id: 301,
        tab_id: 402,
        url: "https://chat.example/c/abc123".to_string(),
        kind: AlertKind::NeedsAttention,
        raw_title: "agent — needs your attention".to_string(),
        ..NotificationPayload::default()
    }
}

fn bench_delivery_routing(c: &mut Criterion) {
    let mut group = c.benchmark_group("notify-delivery-routing");

    // App channel: a subscriber is live, so the delivery serializes and
    // broadcasts (the pump's parse cost is measured separately below).
    let (push_tx, _keep_rx) = broadcast::channel::<String>(64);
    let helper_channel = Arc::new(FakeNotifier::default());
    let subscribed = Arc::new(AtomicUsize::new(1));
    let channel_notifier = AppDeliveryNotifier::new(
        Arc::clone(&helper_channel) as Arc<dyn Notifier>,
        push_tx.clone(),
        Arc::clone(&subscribed),
    );
    group.bench_function("app-channel-broadcast", |b| {
        b.iter(|| {
            channel_notifier.notify(std::hint::black_box(&payload()));
        });
    });

    // Helper fallback: no subscriber, so the platform notifier fires (the
    // fake records — the real macOS path does the socket write here).
    let (push_tx, _keep_rx) = broadcast::channel::<String>(64);
    let helper_fallback = Arc::new(FakeNotifier::default());
    let none_subscribed = Arc::new(AtomicUsize::new(0));
    let fallback_notifier = AppDeliveryNotifier::new(
        Arc::clone(&helper_fallback) as Arc<dyn Notifier>,
        push_tx,
        Arc::clone(&none_subscribed),
    );
    group.bench_function("helper-fallback", |b| {
        b.iter(|| {
            fallback_notifier.notify(std::hint::black_box(&payload()));
        });
    });
    group.finish();

    let mut group = c.benchmark_group("notify-delivery-payload");
    // The wire payload the pump re-parses per subscribed connection.
    let push = braid_daemon::app_notify::NotifyDeliveryPush {
        kind: braid_daemon::app_notify::NOTIFY_DELIVER_PAYLOAD_TYPE,
        payload: payload(),
    };
    let line = serde_json::to_string(&push).expect("serialization cannot fail");
    group.bench_function("push-serialize", |b| {
        b.iter(|| {
            std::hint::black_box(serde_json::to_string(&push).expect("serialize"));
        });
    });
    group.bench_function("push-parse", |b| {
        b.iter(|| {
            std::hint::black_box(
                serde_json::from_str::<serde_json::Value>(std::hint::black_box(&line))
                    .expect("parse"),
            );
        });
    });
    group.finish();
    let _ = subscribed.load(Ordering::Acquire);
}

criterion_group!(benches, bench_delivery_routing);
criterion_main!(benches);
