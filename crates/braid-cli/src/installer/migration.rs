//! M91 T2 (`docs/milestones/M91.md`) — the legacy launch-agent migration.
//!
//! The v0.2.0 installer (`git 359310b1`) hand-wrote
//! `~/Library/LaunchAgents/com.contextbraid.daemon.plist` with an
//! unthrottled `KeepAlive` and routed the daemon's stdout/stderr to the
//! world-readable `/tmp/braidd.log` and `/tmp/braidd.err.log` — exactly
//! the artifacts the milestone names. Every M91-era install removes them:
//!
//! - the hand-written plist is deleted (the `SMAppService`-managed plist
//!   inside the app bundle replaces it — [`crate::installer::login_item`]);
//! - on macOS the running legacy service is booted out of the launchd GUI
//!   domain (best-effort — a not-loaded service is not an error);
//! - the `/tmp` log artifacts are deleted;
//! - the daemon's durable state under the install base is **never**
//!   touched (A2 "loses no state"), and the socket path is unchanged, so
//!   CLI/Raycast clients keep working through the transition (T2).
//!
//! The migration is idempotent: a second run scans to zero artifacts and
//! reports zero removals.

use crate::installer::layout::InstallLayout;
#[cfg(target_os = "macos")]
use crate::installer::login_item::DAEMON_LABEL;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// The hand-written v0.2.0 launch-agent plist (same file name the new
/// agent uses, but in `~/Library/LaunchAgents/` — the `SMAppService`-managed
/// one lives inside the app bundle).
pub const LEGACY_AGENT_PLIST_NAME: &str = "com.contextbraid.daemon.plist";

/// The `/tmp` stdout/stderr artifacts the v0.2.0 plist routed (git
/// `359310b1`); absolute on every host, so the migration uses the literal
/// root rather than `std::env::temp_dir` (which is per-process on macOS).
pub const LEGACY_TMP_ROOT: &str = "/tmp";

/// The v0.2.0 log file names under [`LEGACY_TMP_ROOT`].
pub const LEGACY_TMP_LOGS: [&str; 2] = ["braidd.log", "braidd.err.log"];

/// What a scan found at a pre-M91 profile (read-only; nothing is removed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyArtifacts {
    /// The hand-written `~/Library/LaunchAgents` plist, when present.
    pub agent_plist: Option<PathBuf>,
    /// The `/tmp` log artifacts that still exist (in
    /// [`LEGACY_TMP_LOGS`] order).
    pub tmp_logs: Vec<PathBuf>,
}

/// What one migration run removed (the honest report the installer prints).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyMigrationReport {
    /// The legacy plist that was detected before removal.
    pub detected: Option<PathBuf>,
    /// The legacy plist was removed by this run.
    pub removed_plist: bool,
    /// The `/tmp` logs removed by this run (paths as removed).
    pub removed_logs: Vec<PathBuf>,
    /// The `launchctl bootout` for the legacy service was attempted
    /// (macOS only; best-effort — the outcome never fails the install).
    pub bootout_attempted: bool,
}

/// Scans a profile for the v0.2.0 launch-agent artifacts without removing
/// anything (the seam `braid doctor` and the tests read).
#[must_use]
pub fn scan_legacy_install(home: &Path, tmp_root: &Path) -> LegacyArtifacts {
    let plist_path = home
        .join("Library/LaunchAgents")
        .join(LEGACY_AGENT_PLIST_NAME);
    let agent_plist = plist_path.exists().then_some(plist_path);
    let tmp_logs = LEGACY_TMP_LOGS
        .iter()
        .map(|name| tmp_root.join(name))
        .filter(|path| path.exists())
        .collect();
    LegacyArtifacts {
        agent_plist,
        tmp_logs,
    }
}

/// Removes the legacy artifacts (T2). Idempotent: a clean profile scans to
/// zero and returns a zero-removal report. Durable state under the install
/// base is never touched (A2). `tmp_root` is the root the v0.2.0 logs were
/// written under — production passes [`LEGACY_TMP_ROOT`]; tests inject a
/// scratch root (the same seam [`InstallOptions`] carries).
///
/// # Errors
///
/// Returns an error when the legacy plist or a `/tmp` log exists but
/// cannot be removed; the removals already completed stay removed.
pub fn migrate_legacy_agent(
    layout: &InstallLayout,
    tmp_root: &Path,
) -> Result<LegacyMigrationReport> {
    let scan = scan_legacy_install(layout.home.as_path(), tmp_root);
    let mut report = LegacyMigrationReport {
        detected: scan.agent_plist.clone(),
        ..LegacyMigrationReport::default()
    };
    if let Some(plist) = &scan.agent_plist {
        // Best-effort bootout of the still-loaded legacy service: a
        // not-loaded service errors, which is fine — the file removal is
        // the part that must succeed. The daemon keeps running in either
        // case, so CLI/Raycast clients see no interruption (T2).
        #[cfg(target_os = "macos")]
        {
            report.bootout_attempted = true;
            let bootout = std::process::Command::new("launchctl")
                .args(["bootout", &format!("gui/{}/{DAEMON_LABEL}", uid())])
                .output();
            if let Ok(out) = bootout {
                tracing::debug!(
                    status = out.status.success(),
                    "legacy daemon bootout attempted (M91 T2)"
                );
            }
        }
        fs::remove_file(plist)
            .with_context(|| format!("removing the legacy plist {}", plist.display()))?;
        report.removed_plist = true;
    }
    for log in &scan.tmp_logs {
        fs::remove_file(log)
            .with_context(|| format!("removing the legacy /tmp log {}", log.display()))?;
        report.removed_logs.push(log.clone());
    }
    Ok(report)
}

/// The launchd GUI-domain uid (`id -u`) for the bootout target (macOS).
#[cfg(target_os = "macos")]
fn uid() -> String {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_or_else(
            |_| "501".to_string(),
            |out| String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::layout::InstallLayout;

    /// A fake `~/Library` layout over a scratch dir (the M20 fixture
    /// pattern, inline — the acceptance tests build on the shared
    /// `installer_support` fixtures).
    fn scratch(tag: &str) -> (tempfile::TempDir, InstallLayout) {
        let dir = tempfile::Builder::new()
            .prefix(&format!("braid-m91-mig-{tag}-"))
            .tempdir()
            .expect("scratch dir");
        let home = dir.path().to_path_buf();
        let layout = InstallLayout::for_roots(
            home.clone(),
            home.join("Library/Application Support"),
            home.join("Library/Caches"),
            home.join("Library/Logs"),
        );
        (dir, layout)
    }

    /// M91 T2: the scan names the exact v0.2.0 artifact family and never
    /// removes anything (read-only seam).
    #[test]
    fn scan_names_the_v0_2_artifact_family_without_touching_it() {
        let (_home, layout) = scratch("scan");
        let tmp_root = layout.home.join("tmp");
        fs::create_dir_all(&tmp_root).expect("tmp");
        assert_eq!(
            scan_legacy_install(&layout.home, &tmp_root),
            LegacyArtifacts {
                agent_plist: None,
                tmp_logs: Vec::new(),
            },
            "a clean profile scans to nothing"
        );

        let plist = layout
            .home
            .join("Library/LaunchAgents")
            .join(LEGACY_AGENT_PLIST_NAME);
        fs::create_dir_all(plist.parent().expect("parent")).expect("launch agents");
        fs::write(&plist, "legacy bytes").expect("plist");
        fs::write(tmp_root.join("braidd.log"), "log").expect("log");
        fs::write(tmp_root.join("braidd.err.log"), "err").expect("err");

        let scan = scan_legacy_install(&layout.home, &tmp_root);
        assert_eq!(scan.agent_plist, Some(plist.clone()));
        assert_eq!(scan.tmp_logs.len(), 2);
        assert!(plist.exists(), "the scan must not remove the plist");
        assert!(
            tmp_root.join("braidd.log").exists(),
            "the scan must not remove the logs"
        );
    }

    /// M91 T2/A2: the migration removes exactly the legacy artifacts and
    /// never the durable state under the base dir; a second run is a
    /// no-op with a zero-removal report (idempotency).
    #[test]
    fn migration_removes_legacy_artifacts_and_preserves_state_idempotently() {
        let (_home, layout) = scratch("migrate");
        let tmp_root = layout.home.join("tmp");
        fs::create_dir_all(&tmp_root).expect("tmp");
        let plist = layout
            .home
            .join("Library/LaunchAgents")
            .join(LEGACY_AGENT_PLIST_NAME);
        fs::create_dir_all(plist.parent().expect("parent")).expect("launch agents");
        fs::write(&plist, "legacy bytes").expect("plist");
        fs::write(tmp_root.join("braidd.log"), "log").expect("log");
        fs::write(tmp_root.join("braidd.err.log"), "err").expect("err");
        // Durable daemon state the migration must never touch (A2).
        let state = layout.base().join("store/state.db");
        fs::create_dir_all(state.parent().expect("parent")).expect("state dir");
        fs::write(&state, "durable").expect("state");

        let first = migrate_legacy_agent(&layout, &tmp_root).expect("first migration");
        assert_eq!(first.detected, Some(plist.clone()));
        assert!(first.removed_plist);
        assert_eq!(first.removed_logs.len(), 2);
        assert!(!plist.exists(), "legacy plist removed");
        assert!(!tmp_root.join("braidd.log").exists());
        assert!(!tmp_root.join("braidd.err.log").exists());
        assert_eq!(fs::read_to_string(&state).expect("state"), "durable");

        let second = migrate_legacy_agent(&layout, &tmp_root).expect("second migration");
        assert_eq!(
            second,
            LegacyMigrationReport::default(),
            "the second migration finds nothing left"
        );
    }
}
