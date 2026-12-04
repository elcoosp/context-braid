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
    handles.sound.play_alert_sound(AlertKind::ZipReady);
    assert_eq!(fake.sound.played(), vec![AlertKind::ZipReady]);

    // Simulate the user denying notification authorization: nothing reaches
    // the notification centre any more.
    fake.notifier.set_denied(true);
    handles.notifier.notify(&payload(AlertKind::TurnComplete));
    assert_eq!(fake.notifier.recorded().len(), 1);
}

#[test]
fn clock_and_activator_are_scriptable() {
    let fake = FakePlatform::new();
    let handles = fake.handles();

    assert_eq!(handles.clock.now_millis(), 0);
    fake.clock.set_millis(1_760_000_000_000);
    assert_eq!(handles.clock.now_millis(), 1_760_000_000_000);

    handles.activator.open_url_background(
        "raycast://extensions/elcoosp/context-braid-raycast/menu-bar?launchType=background",
    );
    assert_eq!(
        fake.activator.opened_urls(),
        vec!["raycast://extensions/elcoosp/context-braid-raycast/menu-bar?launchType=background"]
    );
}
