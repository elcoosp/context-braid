//! M60 (`docs/milestones/M60.md`) — the permission manager and the
//! privilege-ordered window discovery engine, demonstrated over the
//! deterministic [`FakePlatform`]. Run with:
//!
//! ```text
//! cargo run -p braid-platform --example permission_discovery_demo
//! ```
//!
//! The demo scripts a machine where Accessibility is granted, Screen
//! Recording is revoked mid-session, VS Code runs two repositories (one
//! visible via AX, one minimized), and a VS Code-family storage.json
//! declares a third. The manager reports the transitions, and discovery
//! degrades exactly per the M60 contract: every skipped strategy names its
//! permission, and each discovered window carries its `source` and
//! `confidence`.

use braid_platform::permissions::{
    PermissionKind, PermissionManager, PermissionObserver, PermissionState,
};
use braid_platform::window_discovery::{CgWindow, SkipReason, WindowDiscovery};
use braid_platform::{Clock, FakePlatform, PermissionProbe};
use std::fs;
use std::sync::Arc;
use std::time::Duration;

/// Prints every permission transition (the M60 T1 observer seam).
struct PrintObserver;

impl PermissionObserver for PrintObserver {
    fn permission_changed(&self, kind: PermissionKind, old: PermissionState, new: PermissionState) {
        println!("observer: {kind:?} {old:?} → {new:?}");
    }
}

fn main() -> anyhow::Result<()> {
    let repos = tempfile::tempdir()?;
    for name in ["braid-core", "braid-cli"] {
        fs::create_dir_all(repos.path().join(name).join(".git"))?;
    }
    // A VS Code-family storage.json in the scripted home (M60 T2 source 1).
    let home = repos.path().join("home");
    let storage_dir = home.join("Library/Application Support/Code/User/globalStorage");
    fs::create_dir_all(&storage_dir)?;
    let folder = format!("file://{}", repos.path().join("braid-core").display());
    fs::write(
        storage_dir.join("storage.json"),
        format!(r#"{{"windowsState":{{"openedWindows":[{{"folder":"{folder}"}}]}}}}"#),
    )?;

    let fake = FakePlatform::new();
    fake.clock.set_millis(1_796_371_200_000);
    fake.processes.set_pids("com.microsoft.VSCode", vec![4242]);
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    fake.ax
        .set_window_titles(4242, vec!["braid-cli — Visual Studio Code".to_string()]);

    // T1: the manager probes, timestamps, and notifies observers.
    let manager = PermissionManager::new(
        Arc::clone(&fake.permissions) as Arc<dyn PermissionProbe>,
        Arc::clone(&fake.clock) as Arc<dyn Clock>,
    );
    manager.register_observer(Arc::new(PrintObserver));
    let snapshot = manager.refresh();
    for kind in [
        PermissionKind::Accessibility,
        PermissionKind::ScreenRecording,
    ] {
        println!("{:?}: {:?}", kind, snapshot.state(kind));
    }

    // The app-activation re-check: the user grants Screen Recording in the
    // System Settings pane the remediation deep link opens, then revokes it
    // again before the next discovery pass.
    fake.clock.advance(1_500);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Granted);
    let _ = manager.refresh();
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    let _ = manager.refresh();
    println!(
        "snapshot age: {} ms",
        fake.clock.now_millis() - snapshot.checked_at_ms()
    );

    // T2: privilege-ordered discovery with Screen Recording denied — both
    // CG strategies must show up in the honest skip list (M60 A1).
    let mut engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(250));
    engine.set_home(home);
    fake.windows.set_all_windows(vec![CgWindow {
        pid: 4242,
        owner: "code".into(),
        title: "braid-cli — Visual Studio Code (Minimized)".into(),
        on_screen: false,
    }]);
    let report = engine.discover(repos.path(), "vscode");

    println!("\ndiscovered windows:");
    for window in &report.windows {
        println!(
            "  {:?} / {:?}: {}",
            window.source,
            window.confidence,
            window.repo_path.display()
        );
    }
    if report.skipped.is_empty() {
        println!("skipped strategies: none");
    } else {
        println!("skipped strategies:");
        for skip in &report.skipped {
            let reason = match &skip.reason {
                SkipReason::PermissionDenied(kind) => format!("{kind:?} denied"),
                SkipReason::PermissionUnknown(kind) => format!("{kind:?} unknown"),
                SkipReason::ProbeTimeout { after_ms } => {
                    format!("AX probe timed out after {after_ms} ms")
                }
                SkipReason::EditorNotRunning => "editor not running".to_string(),
            };
            println!("  {:?}: {}", skip.source, reason);
        }
    }
    println!("\nremediation keys: {:?}", report.remediation_keys());
    Ok(())
}
