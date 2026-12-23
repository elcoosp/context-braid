//! Example: drive the daemon's platform seam with `FakePlatform` — record a
//! notification, simulate a covered (occluded) tab, revoke Accessibility and
//! deny notifications, printing what a test would observe.
//!
//! Run with `cargo run -p braid-platform --example fake_platform`.

use braid_platform::occlusion::ScreenWindowRect;
use braid_platform::{AlertKind, FakePlatform, NotificationPayload};

fn main() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    // 1. A completed agent turn in an unobstructed tab.
    fake.windows.set_onscreen_stack(vec![ScreenWindowRect {
        owner_low: "brave browser".into(),
        left: 0.0,
        top: 0.0,
        width: 800.0,
        height: 600.0,
    }]);
    handles.notifier.notify(&NotificationPayload {
        repo_name: "context-braid".into(),
        browser: "brave".into(),
        window_id: 1,
        tab_id: 42,
        url: "https://z.ai".into(),
        kind: AlertKind::TurnComplete,
        raw_title: "Agent finished".into(),
        ..NotificationPayload::default()
    });
    let unobstructed = handles.windows.is_window_unobstructed_on_screen(
        "brave",
        Some(braid_model::WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 800.0,
            height: 600.0,
        }),
    );
    println!(
        "turn 1: unobstructed={unobstructed} delivered={}",
        fake.notifier.recorded().len()
    );

    // 2. The tab is covered by an editor window: the daemon would suppress.
    fake.windows.set_onscreen_stack(vec![
        ScreenWindowRect {
            owner_low: "zed".into(),
            left: 0.0,
            top: 0.0,
            width: 900.0,
            height: 700.0,
        },
        ScreenWindowRect {
            owner_low: "brave browser".into(),
            left: 0.0,
            top: 0.0,
            width: 800.0,
            height: 600.0,
        },
    ]);
    let unobstructed = handles.windows.is_window_unobstructed_on_screen(
        "brave",
        Some(braid_model::WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 800.0,
            height: 600.0,
        }),
    );
    println!(
        "turn 2: unobstructed={unobstructed} delivered={}",
        fake.notifier.recorded().len()
    );

    // 3. Permissions degrade: AX revoked, notifications denied.
    fake.ax.revoke_accessibility();
    fake.notifier.set_denied(true);
    handles.notifier.notify(&NotificationPayload {
        repo_name: "context-braid".into(),
        browser: "brave".into(),
        window_id: 1,
        tab_id: 43,
        url: "https://z.ai".into(),
        kind: AlertKind::NeedsAttention,
        raw_title: "Waiting for you".into(),
        ..NotificationPayload::default()
    });
    println!(
        "turn 3: ax_granted={} delivered={}",
        handles.ax.accessibility_granted(),
        fake.notifier.recorded().len()
    );
}
