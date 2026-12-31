//! The `cfg(target_os = "macos")` implementations of the capability traits,
//! delegating to the free functions in [`crate::macos`].

use crate::macos::{appkit, ax, cg, libproc, notify, permissions, workspace};
use crate::notify::{AlertKind, NotificationPayload};
use crate::occlusion::{ScreenWindowRect, is_window_unobstructed_on_screen};
use crate::traits::{
    AppActivator, AppInstallationProbe, AxProbe, Clock, EditorWindowDetails, PlatformHandles,
    ProcessTable, SoundPlayer, WindowSystem,
};
use anyhow::Result;
use braid_model::WindowBounds;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// System clock backed by `SystemTime`.
pub struct MacClock;

impl Clock for MacClock {
    fn now_millis(&self) -> u64 {
        u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(u64::MAX)
    }
}

/// No-op sound player: the notification banner carries the daemon-stamped
/// `UNNotificationSound` (M0 H-046 — the old separate `afplay` spawn made
/// every alert play twice; M114 — the stamped per-kind choice rides the
/// banner, still the one sound path). Kept as a handle so the daemon wiring
/// is unchanged.
pub struct MacSoundPlayer;

impl SoundPlayer for MacSoundPlayer {
    fn play_alert_sound(&self, _kind: AlertKind, _sound: &crate::sound::NotificationSound) {
        // Intentionally silent (H-046): one sound path — the banner's own.
    }
}

/// UNUserNotificationCenter-backed notifier: helper socket first, then the
/// `ContextBraid.app` fallback; the daemon-stamped sound rides the banner's
/// own `UNNotificationSound` ([`MacSoundPlayer`] stays the no-op handle).
pub struct MacNotifier {
    sound: MacSoundPlayer,
}

impl crate::traits::Notifier for MacNotifier {
    fn notify(&self, payload: &NotificationPayload) {
        self.sound.play_alert_sound(payload.kind, &payload.sound);
        notify::deliver_agent_alert(payload);
    }

    fn withdraw(&self, withdrawal: &crate::notify::NotificationWithdrawal) {
        // M115 T1: the daemon-side transport here is the M111 one-shot
        // helper — a post-and-exit process cannot remove delivered banners,
        // so the withdrawal rides the subscribed app channel (the
        // AppDeliveryNotifier push); when no app is subscribed this honest
        // log is the state (INV-15: the banners age out by the system, no
        // pretend removal).
        tracing::debug!(
            identifiers = withdrawal.identifiers.len(),
            reason = withdrawal.reason.as_str(),
            "notification withdrawal rides the app channel; the one-shot transport cannot remove delivered banners"
        );
    }
}

/// AX probing against the `ApplicationServices` framework.
pub struct MacAxProbe;

impl AxProbe for MacAxProbe {
    fn focused_window_title(&self, pid: i32) -> Option<String> {
        ax::ax_focused_window_title(pid)
    }

    fn all_window_titles(&self, pid: i32) -> Vec<String> {
        ax::ax_all_window_titles(pid)
    }

    fn accessibility_granted(&self) -> bool {
        ax::accessibility_granted()
    }
}

/// Bundle-id process lookup over `NSRunningApplication`, plus the M53 T1
/// full-table sweep over libproc (`docs/milestones/M53.md`).
pub struct MacProcessTable;

impl ProcessTable for MacProcessTable {
    fn running_pids_for_bundle(&self, bundle_id: &str) -> Vec<i32> {
        appkit::running_pids_for_bundle(bundle_id)
    }

    fn find_running_app_pid(&self, bundle_id: &str) -> Option<i32> {
        appkit::find_running_app_pid(bundle_id)
    }

    fn snapshot(&self) -> Vec<crate::traits::ProcessSample> {
        // The sweep is best-effort: an enumeration failure yields an empty
        // sample list for this poll (the detector just sees a quiet system).
        libproc::snapshot_processes().unwrap_or_default()
    }
}

/// CoreGraphics + AX window enumeration with the shared occlusion math.
pub struct MacWindowSystem;

impl WindowSystem for MacWindowSystem {
    fn capture_onscreen_window_stack(&self) -> Vec<ScreenWindowRect> {
        cg::capture_onscreen_window_stack()
    }

    fn capture_all_window_stack(&self) -> Vec<crate::window_discovery::CgWindow> {
        cg::capture_all_windows()
    }

    fn is_window_unobstructed_on_screen(
        &self,
        browser: &str,
        bounds: Option<WindowBounds>,
    ) -> bool {
        let stack = self.capture_onscreen_window_stack();
        is_window_unobstructed_on_screen(&stack, browser, bounds)
    }

    fn frontmost_app_and_window(&self) -> (String, String) {
        cg::frontmost_app_and_window()
    }

    fn editor_window_details(&self, repos_root: &Path, favorite: &str) -> Vec<EditorWindowDetails> {
        workspace::list_editor_window_details(repos_root, favorite)
    }

    fn list_editor_windows(&self, repos_root: &Path, favorite: &str) -> Vec<std::path::PathBuf> {
        workspace::list_editor_windows(repos_root, favorite)
    }
}

/// Activation and opening via `LaunchServices` (`open`) and AX raising.
pub struct MacAppActivator;

impl AppActivator for MacAppActivator {
    fn activate_browser_app(&self, browser: &str) {
        workspace::activate_browser_app(browser);
    }

    fn focus_specific_editor_window(&self, favorite: &str, repo_name: &str) {
        workspace::focus_specific_editor_window(favorite, repo_name);
    }

    fn open_in_favorite_editor(&self, favorite: &str, repo_path: &Path) -> Result<()> {
        workspace::open_in_favorite_editor(favorite, repo_path)
    }

    fn open_editor_command(&self, argv: &[String], repo_path: &Path) -> Result<()> {
        appkit::open_editor_command(argv, repo_path)
    }

    fn open_in_terminal(&self, repo_path: &str) {
        workspace::open_in_terminal(repo_path);
    }

    fn capture_terminal_query(&self, argv: &[String]) -> Result<String> {
        workspace::capture_terminal_query(argv)
    }

    fn focus_terminal_session(&self, argv: &[String]) -> Result<()> {
        workspace::focus_terminal_session(argv)
    }
}

/// Installed-application lookup through `LaunchServices` (`NSWorkspace`,
/// M47 T1 `docs/milestones/M47.md`).
pub struct MacAppInstallation;

impl AppInstallationProbe for MacAppInstallation {
    fn installed_apps(&self, bundle_ids: &[&str]) -> Vec<String> {
        workspace::installed_apps(bundle_ids)
    }

    fn executables_on_path(&self, names: &[&str]) -> Vec<String> {
        workspace::executables_on_path(names)
    }
}

/// Honest tri-state TCC answers (`AXIsProcessTrusted` +
/// `CGPreflightScreenCaptureAccess`, M60 T1) — the probe lives in
/// [`crate::macos::permissions`] and slots straight into the bundle.
pub use crate::macos::permissions::MacPermissionProbe;

/// Assembles the macOS [`PlatformHandles`] bundle.
#[must_use]
pub fn macos_platform() -> PlatformHandles {
    PlatformHandles {
        windows: std::sync::Arc::new(MacWindowSystem),
        activator: std::sync::Arc::new(MacAppActivator),
        ax: std::sync::Arc::new(MacAxProbe),
        notifier: std::sync::Arc::new(MacNotifier {
            sound: MacSoundPlayer,
        }),
        sound: std::sync::Arc::new(MacSoundPlayer),
        processes: std::sync::Arc::new(MacProcessTable),
        clock: std::sync::Arc::new(MacClock),
        fs_watcher: std::sync::Arc::new(MacFsWatcher),
        apps: std::sync::Arc::new(MacAppInstallation),
        permissions: std::sync::Arc::new(permissions::MacPermissionProbe),
    }
}

/// FSEvents-backed watcher arrives with the watching git engine (M67); until
/// then the macOS watcher reports the missing capability instead of silently
/// doing nothing.
pub struct MacFsWatcher;

impl crate::traits::FsWatcher for MacFsWatcher {
    fn watch(&self, _path: &Path) -> Result<crate::traits::WatcherHandle> {
        Err(anyhow::anyhow!(
            "filesystem watching is not wired on macOS yet (lands with docs/milestones/M67.md)"
        ))
    }

    fn take_events(&self, _handle: &crate::traits::WatcherHandle) -> Vec<crate::traits::FsEvent> {
        Vec::new()
    }
}
