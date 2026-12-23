//! Scriptable `FakePlatform` regression test.
//!
//! Pins the roadmap acceptance criterion from `docs/milestones/M2.md`:
//!
//! > **A3.** A test can simulate "window occluded", "Accessibility revoked"
//! > and "notification denied" without a Mac.
//!
//! Every scenario below drives the capability traits through
//! `FakePlatform::handles()` exactly the way the daemon does, so the
//! platform-independent test subset runs on any OS.

use braid_model::WindowBounds;
use braid_platform::occlusion::ScreenWindowRect;
use braid_platform::{AlertKind, FakePlatform, NotificationPayload};

fn payload(kind: AlertKind) -> NotificationPayload {
    NotificationPayload {
        repo_name: "demo".into(),
        browser: "brave".into(),
        window_id: 1,
        tab_id: 42,
        url: "https://z.ai".into(),
        kind,
        raw_title: "Fix the flake".into(),
        ..NotificationPayload::default()
    }
}

#[test]
fn window_occluded_simulates_visible_and_hidden_tabs() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    // Frontmost, unobstructed brave window.
    fake.windows.set_onscreen_stack(vec![ScreenWindowRect {
        owner_low: "brave browser".into(),
        left: 0.0,
        top: 0.0,
        width: 800.0,
        height: 600.0,
    }]);
    assert!(handles.windows.is_window_unobstructed_on_screen(
        "brave",
        Some(WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 800.0,
            height: 600.0,
        }),
    ));

    // Another window fully covers it: the daemon must treat the tab as hidden.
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
    assert!(!handles.windows.is_window_unobstructed_on_screen(
        "brave",
        Some(WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 800.0,
            height: 600.0,
        }),
    ));
}

#[test]
fn accessibility_revoked_degrades_ax_probing() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    fake.ax.set_window_titles(7, vec!["Zed — demo".into()]);
    assert_eq!(
        handles.ax.all_window_titles(7),
        vec!["Zed — demo".to_string()]
    );

    fake.ax.revoke_accessibility();
    assert!(!handles.ax.accessibility_granted());
    assert_eq!(handles.ax.all_window_titles(7).len(), 0);
    assert!(handles.ax.focused_window_title(7).is_none());
}

#[test]
fn notification_denied_suppresses_delivery_but_keeps_sound() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    assert_eq!(fake.notifier.recorded().len(), 0);
    handles.notifier.notify(&payload(AlertKind::ZipReady));
    assert_eq!(fake.notifier.recorded().len(), 1);

    // The sound capability is scriptable on its own (the macOS notifier
    // composes `MacSoundPlayer` internally; the daemon never calls it).
    // M114: the daemon-stamped choice rides the call, and a `Silent` stamp
    // is recorded exactly like the other choices (the gate, not the
    // player, decides what is audible).
    handles.sound.play_alert_sound(
        AlertKind::ZipReady,
        &braid_platform::NotificationSound::Named("Submarine.aiff".to_string()),
    );
    assert_eq!(
        fake.sound.played(),
        vec![(
            AlertKind::ZipReady,
            braid_platform::NotificationSound::Named("Submarine.aiff".to_string())
        )]
    );

    // Simulate the user denying notification authorization: nothing reaches
    // the notification centre any more.
    fake.notifier.set_denied(true);
    handles.notifier.notify(&payload(AlertKind::TurnComplete));
    assert_eq!(fake.notifier.recorded().len(), 1);
}

#[test]
fn clock_is_scriptable() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    assert_eq!(handles.clock.now_millis(), 0);
    fake.clock.set_millis(1_760_000_000_000);
    assert_eq!(handles.clock.now_millis(), 1_760_000_000_000);

    // M107 T3 (`docs/milestones/M107.md`): the `AppActivator` no longer
    // models URL opening — the `open -g raycast://…` menu-bar refresh hack
    // (and this suite's recording of it) is deleted; the menu bar refreshes
    // itself through the M8 subscription.
}
