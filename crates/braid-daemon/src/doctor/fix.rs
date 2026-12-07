//! The M16 T2 executable remedies: only safe, filesystem-level repairs run
//! under `--fix` (A3: idempotent by construction — a chmod to the same mode
//! twice is one change). M47 adds the manifest repair (A2): regenerating
//! the installed browsers' manifests from the approval ledger against the
//! current host link is byte-deterministic, so a repeated `--fix` writes
//! the same files.

use super::{CheckResult, CheckStatus, DoctorContext, remedy_is_fixable};
use anyhow::Result;
use braid_platform::nm;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Applies every safe fix for the non-passing checks, then reports what
/// changed. Fixable classes today: the run directory and the log directory
/// permissions (M16 T2 "executable where safe") and the native-messaging
/// manifests (M47 T3/A2: regenerate from the ledger + registry).
///
/// # Errors
///
/// Returns an error when a chmod fails (the doctor surfaces it instead of
/// silently claiming a fix).
pub fn apply(context: &DoctorContext, results: &[CheckResult]) -> Result<()> {
    for check in results {
        if check.status == CheckStatus::Pass {
            continue;
        }
        let Some(remedy) = check.remedy_id.as_deref() else {
            continue;
        };
        if !remedy_is_fixable(remedy) {
            continue;
        }
        match check.id.as_str() {
            "run.permissions" => chmod_private(&run_dir(context), 0o700)?,
            "logs.permissions" => fix_log_permissions(context)?,
            "host.manifests" => fix_host_manifests(context)?,
            _ => {}
        }
    }
    Ok(())
}

/// The run directory holding the daemon socket.
pub(crate) fn run_dir(context: &DoctorContext) -> PathBuf {
    PathBuf::from(&context.config.daemon.socket_path)
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// `chmod` to an exact mode — the essence of idempotency.
fn chmod_private(path: &Path, mode: u32) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms)?;
    Ok(())
}

fn fix_log_permissions(context: &DoctorContext) -> Result<()> {
    if !context.log_dir.is_dir() {
        return Ok(());
    }
    chmod_private(&context.log_dir, 0o700)?;
    for entry in fs::read_dir(&context.log_dir)?.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_file() {
            chmod_private(&path, 0o600)?;
        }
    }
    Ok(())
}

/// M47 A2/T3 repair: regenerate the manifests for the detected browsers
/// from the approval ledger, pointing at the current host link. When the
/// host binary itself is missing there is nothing to point at — the repair
/// is skipped and the check stays failed with its honest evidence (the
/// remedy is a reinstall).
fn fix_host_manifests(context: &DoctorContext) -> Result<()> {
    let app_support = nm::app_support_root(&context.home_dir);
    let host = nm::host_link(&app_support);
    if !host.exists() {
        return Ok(());
    }
    let mut ledger = nm::ApprovalLedger::load(&nm::ledger_path(&app_support));
    ledger.approve(nm::SHIPPED_EXTENSION_IDS)?;
    let targets = nm::detected_targets(context.handles.apps.as_ref());
    nm::write_native_messaging_manifests_for(&app_support, &host, &ledger, &targets)?;
    Ok(())
}
