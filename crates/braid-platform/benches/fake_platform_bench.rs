//! Timing benchmark for the platform seam (`docs/milestones/M2.md`): fake
//! notification round trip and the 4x4 occlusion sampling used to suppress
//! focused-tab alerts. Runs with `cargo test -p braid-platform --benches`.

use braid_platform::occlusion::{ScreenWindowRect, is_window_unobstructed_on_screen};
use braid_platform::{AlertKind, FakePlatform, NotificationPayload};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let fake = FakePlatform::new();
    let handles = fake.handles();
    let payload = NotificationPayload {
        repo_name: "bench".into(),
        browser: "brave".into(),
        window_id: 1,
        tab_id: 2,
        url: "https://z.ai".into(),
        kind: AlertKind::TurnComplete,
        raw_title: "Benchmark payload".into(),
        ..NotificationPayload::default()
    };

    let rounds = 20_000;
    let started = Instant::now();
    for _ in 0..rounds {
        handles.notifier.notify(black_box(&payload));
        let recorded = fake.notifier.recorded().len();
        black_box(recorded);
        fake.notifier.clear();
    }
    let notify_elapsed = started.elapsed();

    let stack = vec![
        ScreenWindowRect {
            owner_low: "zed".into(),
            left: 0.0,
            top: 0.0,
            width: 1_440.0,
            height: 900.0,
        },
        ScreenWindowRect {
            owner_low: "brave browser".into(),
            left: 0.0,
            top: 0.0,
            width: 720.0,
            height: 900.0,
        },
    ];
    let bounds = braid_model::WindowBounds {
        left: 0.0,
        top: 0.0,
        width: 720.0,
        height: 900.0,
    };
    let started = Instant::now();
    let mut unobstructed = 0usize;
    for _ in 0..rounds {
        if black_box(is_window_unobstructed_on_screen(
            black_box(&stack),
            "brave",
            Some(bounds),
        )) {
            unobstructed += 1;
        }
    }
    let occlusion_elapsed = started.elapsed();

    println!(
        "fake_notify_roundtrip: {rounds} deliveries in {notify_elapsed:?} (~{} ns/delivery) | occlusion_16_samples: {rounds} checks in {occlusion_elapsed:?} (~{} ns/check, {unobstructed} unobstructed)",
        notify_elapsed.as_nanos() / u128::try_from(rounds).unwrap_or(u128::MAX),
        occlusion_elapsed.as_nanos() / u128::try_from(rounds).unwrap_or(u128::MAX),
    );
}
