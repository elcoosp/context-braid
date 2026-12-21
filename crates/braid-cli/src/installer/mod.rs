//! The installer (`braid install`/`uninstall`) — M20
//! (`docs/milestones/M20.md`): atomic, idempotent, reversible and
//! browser-agnostic.
//!
//! Split so the transaction engine, the path layout and the browser
//! registry are each independently testable:
//!
//! - [`layout`] — the stable path set ([`layout::InstallLayout`]), derived
//!   from four roots so tests can inject a fake `~/Library`.
//! - [`registry`] — the native-messaging browser registry, extension-ID
//!   validation (`^[a-p]{32}$`) and the approval ledger (M20 T2).
//! - [`engine`] — the staged, verified, atomic-swap install pipeline with
//!   rollback and self-heal (M20 T1/T3) and the fault-injection seam the
//!   A1 acceptance test uses.
//! - [`signing`] — the M21 release-signing seam: codesign report
//!   parsing, the release policy (Developer ID + hardened runtime), the
//!   minimal entitlements and the designated requirement.
//!
//! `install_self` and [`uninstall_self`] stay the binary-facing entry
//! points; the core moves to [`engine::run_install`] and
//! [`uninstall_with_layout`], which take an explicit layout and are the
//! integration seam used by `tests/installer_transaction.rs`.

pub mod engine;
pub mod layout;
pub mod login_item;
pub mod migration;
pub mod registry;
pub mod signing;
pub mod update;

pub use engine::{
    FaultInjection, InstallOptions, InstallReport, InstallStep, recover_interrupted_install,
    run_install,
};
pub use layout::InstallLayout;
pub use login_item::{AGENT_PLIST_NAME, DAEMON_LABEL, agent_plist, embedded_agent_plist_path};
pub use migration::{
    LEGACY_AGENT_PLIST_NAME, LEGACY_TMP_LOGS, LEGACY_TMP_ROOT, LegacyArtifacts,
    LegacyMigrationReport, scan_legacy_install,
};
pub use registry::{
    ApprovalLedger, BrowserFamily, BrowserTarget, FIREFOX_ADDON_ID, NM_HOST_NAME, NM_MANIFEST_FILE,
    SHIPPED_EXTENSION_IDS, browser_registry, detected_targets, installed_targets,
    is_valid_extension_id, remove_native_messaging_manifests, write_native_messaging_manifests,
    write_native_messaging_manifests_for,
};
pub use signing::{
    BUNDLE_IDENTIFIER, CodesignProbe, LiveCodesignProbe, ReleaseSignError, SignatureInfo,
    assert_release_ready, designated_requirement, entitlements_plist, parse_codesign_display,
    release_sign_args, verify_release_report,
};

use anyhow::Result;
use std::path::PathBuf;

/// Installs the running binary into the app-support tree (M20 T1: staged,
/// verified, atomic swap with rollback), registers the browser manifests
/// for the detected browsers from the registry + approval ledger (M47
/// T1/T2) and installs the launch agent.
///
/// # Errors
///
/// Returns an error when the engine fails; the previous installation
/// remains intact in that case (M20 A1).
pub fn install_self(ext_ids: &[String]) -> Result<()> {
    let layout = InstallLayout::detect()?;
    let report = run_install(
        &layout,
        &std::env::current_exe()?,
        &InstallOptions {
            ext_ids: ext_ids.to_vec(),
            fault_injection: FaultInjection::Disabled,
            legacy_tmp_root: std::path::PathBuf::from(migration::LEGACY_TMP_ROOT),
        },
        &*braid_platform::default_app_probe(),
    )?;
    println!(
        "installed {} ({} manifest{} for {})",
        report.app_exec.display(),
        report.manifests.len(),
        if report.manifests.len() == 1 { "" } else { "s" },
        report.registered_browsers.join(", ")
    );
    println!(
        "binary {} , previous bundle kept at {} for rollback",
        if report.bin_swapped {
            "swapped"
        } else {
            "unchanged"
        },
        layout.previous_bundle().display()
    );
    println!("ContextBraid installed and started");
    Ok(())
}

/// Removes the installed artifacts with an explicit layout (the testable
/// core of M20 T4). Returns the paths that were removed, in removal order.
///
/// Always removes the launch agent, the native-messaging manifests, the
/// app bundle (and its rollback copy), the binary and caches; `--purge`
/// additionally removes the data directory (store, config, ledger) and
/// the logs.
///
/// # Errors
///
/// Returns an error when a removal fails.
pub fn uninstall_with_layout(layout: &InstallLayout, purge: bool) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    remove_any(&mut removed, layout.launch_agent_plist())?;
    for manifest in remove_native_messaging_manifests(&layout.app_support)? {
        removed.push(manifest);
    }
    remove_any(&mut removed, layout.app_bundle())?;
    remove_any(&mut removed, layout.previous_bundle())?;
    remove_any(&mut removed, layout.staging_dir())?;
    remove_any(&mut removed, layout.braid_bin())?;
    remove_any(&mut removed, layout.host_link())?;
    if layout.cache_dir().exists() {
        std::fs::remove_dir_all(layout.cache_dir())?;
        removed.push(layout.cache_dir());
    }
    if purge {
        if layout.logs_dir().exists() {
            std::fs::remove_dir_all(layout.logs_dir())?;
            removed.push(layout.logs_dir());
        }
        remove_any(&mut removed, layout.base())?;
    }
    Ok(removed)
}

/// Removes a file or directory if it exists, recording it as removed.
fn remove_any(removed: &mut Vec<PathBuf>, path: PathBuf) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        std::fs::remove_dir_all(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    removed.push(path);
    Ok(())
}

/// M20 T4: `braid uninstall [--purge]` — stops the launchd agent, removes
/// the installed artifacts and prints what it removed.
///
/// # Errors
///
/// Returns an error when the launchctl domain cannot be resolved or a
/// removal fails.
pub fn uninstall_self(purge: bool) -> Result<()> {
    let layout = InstallLayout::detect()?;
    #[cfg(target_os = "macos")]
    {
        let uid_out = std::process::Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_string();
        let _ = std::process::Command::new("launchctl")
            .args(["bootout", &format!("gui/{uid}/com.contextbraid.daemon")])
            .status();
    }
    let removed = uninstall_with_layout(&layout, purge)?;
    for path in &removed {
        println!("removed {}", path.display());
    }
    println!(
        "ContextBraid uninstalled{}",
        if purge {
            " (data purged)"
        } else {
            " (daemon stopped)"
        }
    );
    Ok(())
}
