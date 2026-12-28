//! The M16 T2 executable remedies: only safe, filesystem-level repairs run
//! under `--fix` (A3: idempotent by construction — a chmod to the same mode
//! twice is one change). M47 adds the manifest repair (A2): regenerating
//! the installed browsers' manifests from the approval ledger against the
//! current host link is byte-deterministic, so a repeated `--fix` writes
//! the same files.

use super::{CheckResult, CheckStatus, DoctorContext, remedy_is_fixable};
use anyhow::{Context as _, Result};
use braid_platform::nm;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// One auto-repair `--fix` applied (M165 T2 "with user-visible logs").
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Repair {
    /// The doctor check the repair answers.
    pub check_id: String,
    /// The machine-readable action name (`chmod`, `recreate_dir`,
    /// `regenerate_manifests`).
    pub action: &'static str,
    /// The human-readable detail (the path acted on).
    pub detail: String,
}

/// Applies every safe fix for the non-passing checks, then reports what
/// changed. Fixable classes today: the run directory and the log directory
/// permissions (M16 T2 "executable where safe") and the native-messaging
/// manifests (M47 T3/A2: regenerate from the ledger + registry).
///
/// # Errors
///
/// Returns an error when a chmod or a directory creation fails (the doctor
/// surfaces it instead of silently claiming a fix).
pub fn apply(context: &DoctorContext, results: &[CheckResult]) -> Result<Vec<Repair>> {
    let mut repairs = Vec::new();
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
            "run.permissions" => fix_run_dir(context, &mut repairs)?,
            "logs.permissions" => fix_log_permissions(context, &mut repairs)?,
            "host.manifests" => fix_host_manifests(context, &mut repairs)?,
            _ => {}
        }
    }
    Ok(repairs)
}

/// M165 T2 "re-create sockets/dirs": the private run directory (the
/// daemon socket's parent) is recreated at 0700 when it is missing, and
/// its mode is restored when it drifted. Recreating is idempotent: the
/// second `--fix` finds the directory present and at mode, and reports
/// nothing.
fn fix_run_dir(context: &DoctorContext, repairs: &mut Vec<Repair>) -> Result<()> {
    let dir = run_dir(context);
    if !dir.is_dir() {
        fs::create_dir_all(&dir)
            .with_context(|| format!("creating the run directory {}", dir.display()))?;
        chmod_private(&dir, 0o700)?;
        repairs.push(Repair {
            check_id: "run.permissions".to_string(),
            action: "recreate_dir",
            detail: format!(
                "recreated the private run directory {} at 0700",
                dir.display()
            ),
        });
        return Ok(());
    }
    if chmod_if_needed(&dir, 0o700)? {
        repairs.push(Repair {
            check_id: "run.permissions".to_string(),
            action: "chmod",
            detail: format!("restored 0700 on {}", dir.display()),
        });
    }
    Ok(())
}

/// The run directory holding the daemon socket.
pub(crate) fn run_dir(context: &DoctorContext) -> PathBuf {
    PathBuf::from(&context.config.daemon.socket_path)
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// `chmod` to an exact mode — the essence of idempotency. Returns whether
/// the mode changed.
fn chmod_private(path: &Path, mode: u32) -> Result<bool> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    if meta.permissions().mode() & 0o777 == mode {
        return Ok(false);
    }
    let mut perms = meta.permissions();
    perms.set_mode(mode);
    fs::set_permissions(path, perms)?;
    Ok(true)
}

fn chmod_if_needed(path: &Path, mode: u32) -> Result<bool> {
    chmod_private(path, mode)
}

fn fix_log_permissions(context: &DoctorContext, repairs: &mut Vec<Repair>) -> Result<()> {
    if !context.log_dir.is_dir() {
        return Ok(());
    }
    if chmod_private(&context.log_dir, 0o700)? {
        repairs.push(Repair {
            check_id: "logs.permissions".to_string(),
            action: "chmod",
            detail: format!("restored 0700 on {}", context.log_dir.display()),
        });
    }
    for entry in fs::read_dir(&context.log_dir)?.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_file() && chmod_private(&path, 0o600)? {
            repairs.push(Repair {
                check_id: "logs.permissions".to_string(),
                action: "chmod",
                detail: format!("restored 0600 on {}", path.display()),
            });
        }
    }
    Ok(())
}

/// M47 A2/T3 repair: regenerate the manifests for the detected browsers
/// from the approval ledger, pointing at the current host link. When the
/// host binary itself is missing there is nothing to point at — the repair
/// is skipped and the check stays failed with its honest evidence (the
/// remedy is a reinstall).
fn fix_host_manifests(context: &DoctorContext, repairs: &mut Vec<Repair>) -> Result<()> {
    let app_support = nm::app_support_root(&context.home_dir);
    let host = nm::host_link(&app_support);
    if !host.exists() {
        return Ok(());
    }
    let mut ledger = nm::ApprovalLedger::load(&nm::ledger_path(&app_support));
    ledger.approve(nm::SHIPPED_EXTENSION_IDS)?;
    let targets = nm::detected_targets(context.handles.apps.as_ref());
    let written = nm::write_native_messaging_manifests_for(&app_support, &host, &ledger, &targets)?;
    for path in &written {
        repairs.push(Repair {
            check_id: "host.manifests".to_string(),
            action: "regenerate_manifests",
            detail: format!("regenerated {}", path.display()),
        });
    }
    Ok(())
}
