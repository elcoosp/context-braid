//! M60 (`docs/milestones/M60.md`) — the permission manager and the
//! privilege-ordered window discovery engine, tested with the fake platform.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M60 A1** — "With permissions revoked, the app shows precise guidance
//!   and keeps working in reduced mode (tests with the fake platform)."
//! - **M60 A2** — "Minimized and other-Space editor windows are discovered
//!   when AX is granted."
//! - **M60 A3** — "No unbounded AX call can block longer than 250 ms."
//!
//! Harness conventions: deterministic fakes only (no sleeps except the
//! scripted probe delay that exercises the A3 timeout machinery itself).

use braid_platform::permissions::{
    PermissionKind, PermissionManager, PermissionSnapshot, PermissionState,
};
use braid_platform::window_discovery::{
    SkipReason, WindowConfidence, WindowDiscovery, WindowSource,
};
use braid_platform::{Clock, FakePlatform, PermissionObserver, PermissionProbe};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// A manager over the fake probe + clock (the `Arc::clone` helper pins the
/// concrete type, so the dyn coercion happens here once).
fn manager(fake: &FakePlatform) -> PermissionManager {
    PermissionManager::new(
        Arc::clone(&fake.permissions) as Arc<dyn PermissionProbe>,
        Arc::clone(&fake.clock) as Arc<dyn Clock>,
    )
}

/// A recorded permission transition from the observer seam.
struct RecordingObserver {
    events: Mutex<Vec<(PermissionKind, PermissionState, PermissionState)>>,
}

impl RecordingObserver {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
        })
    }

    fn recorded(&self) -> Vec<(PermissionKind, PermissionState, PermissionState)> {
        match self.events.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }
}

impl PermissionObserver for RecordingObserver {
    fn permission_changed(&self, kind: PermissionKind, old: PermissionState, new: PermissionState) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push((kind, old, new));
        }
    }
}

/// Creates `count` repository directories (each with a `.git` marker) under
/// a temp dir, returning the root path.
fn repos_with(count: usize) -> TempDir {
    let dir = TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    for i in 0..count {
        let repo = dir.path().join(format!("repo-{i}"));
        fs::create_dir_all(repo.join(".git")).unwrap_or_else(|_err| std::process::exit(1));
    }
    dir
}

// ---------------------------------------------------------------------------
// T1: the permission manager (state, observers, re-check, deep links).
// ---------------------------------------------------------------------------

#[test]
fn refresh_probes_all_kinds_and_reports_honest_unknown() {
    let fake = FakePlatform::new();
    let manager = manager(&fake);

    // An unset probe kind is `Unknown` — never guessed (INV-15).
    let snap = manager.refresh();
    assert_eq!(
        snap.state(PermissionKind::Accessibility),
        PermissionState::Unknown
    );
    assert_eq!(
        snap.state(PermissionKind::ScreenRecording),
        PermissionState::Unknown
    );

    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    let snap = manager.refresh();
    assert_eq!(
        snap.state(PermissionKind::Accessibility),
        PermissionState::Granted
    );
    assert_eq!(
        snap.state(PermissionKind::ScreenRecording),
        PermissionState::Denied
    );
}

#[test]
fn refresh_notifies_observers_only_on_transitions() {
    let fake = FakePlatform::new();
    let manager = manager(&fake);
    let observer = RecordingObserver::new();
    manager.register_observer(Arc::clone(&observer) as Arc<dyn PermissionObserver>);

    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    let _ = manager.refresh();
    let _ = manager.refresh(); // No transition: no duplicate event (M60 T1 observers).
    assert_eq!(observer.recorded().len(), 0);

    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);
    let snap = manager.refresh();
    assert_eq!(
        snap.state(PermissionKind::Accessibility),
        PermissionState::Denied
    );
    let events = observer.recorded();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0],
        (
            PermissionKind::Accessibility,
            PermissionState::Granted,
            PermissionState::Denied
        )
    );
}

#[test]
fn snapshot_reflects_last_refresh_without_reprobing() {
    let fake = FakePlatform::new();
    let manager = manager(&fake);
    assert!(manager.snapshot().is_none()); // Honest: never probed yet.

    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    let _ = manager.refresh();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);

    // The cached snapshot still shows the refreshed state (UIs read without
    // probing); the next refresh() observes the revocation.
    let cached = manager.snapshot().unwrap_or_else(|| std::process::exit(1));
    assert_eq!(
        cached.state(PermissionKind::Accessibility),
        PermissionState::Granted
    );
    assert_eq!(
        manager.refresh().state(PermissionKind::Accessibility),
        PermissionState::Denied
    );
}

#[test]
fn snapshots_carry_probe_time_and_report_changed_kinds() {
    let fake = FakePlatform::new();
    let manager = manager(&fake);
    fake.clock.set_millis(1_000);
    let first = manager.refresh();
    assert_eq!(first.checked_at_ms(), 1_000);

    fake.clock.advance(5_000);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    let second = manager.refresh();
    assert_eq!(second.checked_at_ms(), 6_000);
    assert_eq!(
        second.changed_since(&first),
        vec![PermissionKind::ScreenRecording]
    );
}

#[test]
fn remediation_names_the_right_settings_pane() {
    let access = PermissionManager::remediation(PermissionKind::Accessibility);
    assert_eq!(
        access.deep_link,
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
    );
    let screen = PermissionManager::remediation(PermissionKind::ScreenRecording);
    assert_eq!(
        screen.deep_link,
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    );
    // The guidance keys are doctor remedy catalogue keys (M16 T2 shape).
    assert_eq!(access.guidance_key, "remedy.tcc.accessibility");
    assert_eq!(screen.guidance_key, "remedy.tcc.screen_capture");
}

// ---------------------------------------------------------------------------
// T2: the privilege-ordered discovery engine.
// ---------------------------------------------------------------------------

/// A discovery engine over the fake platform with `favorite` = vscode and
/// pid 42 running; the home scan is pointed at a non-existent directory so
/// storage-file results stay deterministic on every machine.
fn discovery(fake: &FakePlatform) -> WindowDiscovery {
    fake.processes.set_pids("com.microsoft.VSCode", vec![42]);
    let mut engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(250));
    engine.set_home(PathBuf::from("/nonexistent-braid-test-home"));
    engine
}

#[test]
fn m60_a1_reduced_mode_keeps_working_with_precise_guidance() {
    // **M60 A1** (quoted above): everything revoked → discovery degrades to
    // the permission-free source and the skipped sources name the exact
    // permission + remediation instead of silently returning empty.
    let repos = repos_with(2);
    let fake = FakePlatform::new();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    let engine = discovery(&fake);

    let report = engine.discover(repos.path(), "vscode");

    // Reduced mode: only the storage-file source can still answer.
    assert_eq!(report.windows.len(), 0);
    let denied: Vec<_> = report
        .skipped
        .iter()
        .filter(|s| matches!(s.reason, SkipReason::PermissionDenied(_)))
        .collect();
    assert_eq!(
        denied.len(),
        3,
        "AX and both CG strategies skip: {report:?}"
    );
    assert!(report.skipped.iter().any(|s| s.reason
        == SkipReason::PermissionDenied(PermissionKind::Accessibility)
        && s.source == WindowSource::Accessibility));
    assert!(report.skipped.iter().any(|s| {
        s.source == WindowSource::CoreGraphicsOnScreen
            && s.reason == SkipReason::PermissionDenied(PermissionKind::ScreenRecording)
    }));
    // Precise guidance: the report carries the manager's remediation keys.
    assert_eq!(
        report.remediation_keys(),
        vec![
            "remedy.tcc.accessibility".to_string(),
            "remedy.tcc.screen_capture".to_string()
        ]
    );
}

#[test]
fn workspace_files_source_wins_with_high_confidence() {
    // VS Code-family storage.json beats every probe-based source (M60 T2
    // privilege order: "workspace/storage files" first).
    let repos = repos_with(2);
    let first_repo = repos.path().join("repo-0");
    let storage_dir = repos
        .path()
        .join("storage-home/Library/Application Support/Code/User/globalStorage");
    fs::create_dir_all(&storage_dir).unwrap_or_else(|_err| std::process::exit(1));
    let folder_uri = format!("file://{}", first_repo.display());
    let doc = format!(r#"{{"windowsState":{{"openedWindows":[{{"folder":"{folder_uri}"}}]}}}}"#);
    fs::write(storage_dir.join("storage.json"), doc).unwrap_or_else(|_err| std::process::exit(1));

    let fake = FakePlatform::new();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    let mut engine = discovery(&fake);
    engine.set_home(repos.path().join("storage-home"));
    fake.ax
        .set_window_titles(42, vec!["repo-1 — Visual Studio Code".to_string()]);

    let report = engine.discover(repos.path(), "vscode");
    assert_eq!(report.windows.len(), 2);
    let first = &report.windows[0];
    assert_eq!(first.source, WindowSource::WorkspaceFiles);
    assert_eq!(first.confidence, WindowConfidence::High);
    assert!(first.repo_path.ends_with("repo-0"));
    // The AX-sourced duplicate repo-1 keeps its own (lower-privilege) source.
    let second = &report.windows[1];
    assert_eq!(second.source, WindowSource::Accessibility);
    assert_eq!(second.confidence, WindowConfidence::Medium);
}

#[test]
fn m60_a2_minimized_and_other_space_windows_are_discovered() {
    // **M60 A2** (quoted above): the CG-all source finds windows the
    // on-screen stack hides.
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Granted);
    let engine = discovery(&fake);

    fake.windows
        .set_all_windows(vec![braid_platform::window_discovery::CgWindow {
            pid: 42,
            owner: "Code".into(),
            title: "repo-0 — Visual Studio Code (Minimized)".into(),
            on_screen: false,
        }]);

    let report = engine.discover(repos.path(), "vscode");
    assert!(
        report
            .windows
            .iter()
            .any(|w| w.source == WindowSource::CoreGraphicsAll && w.repo_path.ends_with("repo-0"))
    );
}

#[test]
fn screen_recording_unknown_skips_cg_honestly() {
    // INV-15: unknown is not idle — an unprobed Screen Recording state skips
    // the CG sources with `PermissionUnknown`, never guesses empty.
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    let engine = discovery(&fake);
    let report = engine.discover(repos.path(), "vscode");
    assert!(report.skipped.iter().any(|s| {
        matches!(
            s.reason,
            SkipReason::PermissionUnknown(PermissionKind::ScreenRecording)
        )
    }));
}

#[test]
fn m60_a3_unbounded_ax_call_cannot_block_longer_than_the_bound() {
    // **M60 A3** (quoted above): a wedged AX probe falls through to the CG
    // sources after the injected bound instead of blocking forever.
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    fake.processes.set_pids("com.microsoft.VSCode", vec![42]);
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Granted);
    fake.ax.set_delay_millis(1_000); // The wedged call.
    fake.ax
        .set_window_titles(42, vec!["repo-0 — should never arrive".to_string()]);

    let started = Instant::now();
    let engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(50));
    let report = engine.discover(repos.path(), "vscode");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(250),
        "discovery must not block past the AX bound, took {elapsed:?}"
    );
    assert!(report.skipped.iter().any(|s| matches!(
        s.reason,
        SkipReason::ProbeTimeout { .. } if s.source == WindowSource::Accessibility
    )));
    // The wedged title never leaks into the results.
    assert!(
        report
            .windows
            .iter()
            .all(|w| w.source != WindowSource::Accessibility)
    );
}

#[test]
fn editor_not_running_skips_ax_without_permissions() {
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    // AX granted but no editor process: the honest skip is
    // `EditorNotRunning`, not an empty guess (INV-15).
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    let engine = discovery(&fake);
    fake.processes.set_pids("com.microsoft.VSCode", vec![]);
    let report = engine.discover(repos.path(), "vscode");
    assert!(report.skipped.iter().any(
        |s| s.reason == SkipReason::EditorNotRunning && s.source == WindowSource::Accessibility
    ));
}

#[test]
fn unknown_accessibility_skips_ax_honestly() {
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    // No probe answer scripted: AX state is Unknown — skip, never guess.
    let engine = discovery(&fake);
    let report = engine.discover(repos.path(), "vscode");
    assert!(report.skipped.iter().any(|s| {
        s.source == WindowSource::Accessibility
            && s.reason == SkipReason::PermissionUnknown(PermissionKind::Accessibility)
    }));
}

#[test]
fn revoked_ax_falls_through_to_granted_cg_on_screen() {
    // Privilege order with partial degradation: AX denied, Screen Recording
    // granted → the on-screen CG source answers with Low confidence.
    let repos = repos_with(1);
    let fake = FakePlatform::new();
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Granted);
    let engine = discovery(&fake);

    fake.windows
        .set_all_windows(vec![braid_platform::window_discovery::CgWindow {
            pid: 42,
            owner: "Code".into(),
            title: "repo-0 — Visual Studio Code".into(),
            on_screen: true,
        }]);

    let report = engine.discover(repos.path(), "vscode");
    assert!(
        report
            .windows
            .iter()
            .any(|w| w.source == WindowSource::CoreGraphicsOnScreen
                && w.confidence == WindowConfidence::Low
                && w.repo_path.ends_with("repo-0"))
    );
}

#[test]
fn snapshot_type_is_exported_for_daemon_uis() {
    // The daemon UIs consume the manager's snapshot through the public API
    // (M60 T1: "surface states to UIs and doctor").
    let snap = PermissionSnapshot::default();
    assert_eq!(
        snap.state(PermissionKind::Accessibility),
        PermissionState::Unknown
    );
}

#[test]
fn discovery_report_defaults_to_clean() {
    let report = braid_platform::window_discovery::DiscoveryReport::default();
    assert_eq!(report.windows.len(), 0);
    assert_eq!(report.skipped.len(), 0);
    assert_eq!(report.remediation_keys().len(), 0);
}
