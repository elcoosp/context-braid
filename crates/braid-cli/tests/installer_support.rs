//! Shared fixtures for the installer transaction tests (M20) — split from
//! `installer_transaction.rs` for the M1 A3 source budget.

#![cfg(test)]

use braid_cli::installer::layout::InstallLayout;
use braid_cli::installer::registry::browser_registry;
use braid_platform::FakeAppInstallation;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[must_use]
pub fn all_detected_probe() -> FakeAppInstallation {
    let probe = FakeAppInstallation::default();
    let ids: Vec<&str> = browser_registry()
        .iter()
        .flat_map(|target| target.bundle_ids.iter().copied())
        .collect();
    probe.set_installed(&ids);
    probe
}

/// Creates an isolated fake `~/Library` layout plus a source "binary" whose
/// bytes identify the version under test.
pub struct Fixture {
    pub(crate) _home_dir: tempfile::TempDir,
    pub(crate) _exe_dir: tempfile::TempDir,
    pub layout: InstallLayout,
    pub exe: PathBuf,
}

pub const V1: &[u8] = b"contextbraid-fake-binary-v1\n";
pub const V2: &[u8] = b"contextbraid-fake-binary-v2\n";

/// Creates an isolated fake `~/Library` layout plus a source "binary" whose
/// bytes identify the version under test.
///
/// # Errors
///
/// Returns an error when the scratch layout cannot be created or written.
pub fn fixture(tag: &str) -> anyhow::Result<Fixture> {
    let home_dir = tempfile::Builder::new()
        .prefix(&format!("braid-m20-home-{tag}-"))
        .tempdir()?;
    let exe_dir = tempfile::Builder::new()
        .prefix(&format!("braid-m20-src-{tag}-"))
        .tempdir()?;
    let home = home_dir.path().to_path_buf();
    // Mirror the macOS Library layout the milestone's A3 names; the layout
    // is pure path algebra so the test is deterministic on any host.
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = exe_dir.path().join("braid");
    fs::write(&exe, V1)?;
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
    Ok(Fixture {
        _home_dir: home_dir,
        _exe_dir: exe_dir,
        layout,
        exe,
    })
}

#[must_use]
pub fn app_exec(layout: &InstallLayout) -> PathBuf {
    layout.app_bundle().join("Contents/MacOS/braid")
}

/// Asserts the stable paths hold a complete, executable installation.
///
/// # Errors
///
/// Returns an error when any expected artifact is missing or not
/// executable.
pub fn assert_working_installation(layout: &InstallLayout) -> anyhow::Result<()> {
    let bin = layout.braid_bin();
    let exec = app_exec(layout);
    for path in [&bin, &exec] {
        anyhow::ensure!(
            path.exists(),
            "stable install path missing: {}",
            path.display()
        );
        let mode = fs::metadata(path)?.permissions().mode();
        anyhow::ensure!(
            mode & 0o111 != 0,
            "{} is not executable (mode {mode:o})",
            path.display()
        );
    }
    let bundle = layout.app_bundle();
    for required in ["Contents/Info.plist", "Contents/Resources/AppIcon.icns"] {
        anyhow::ensure!(
            bundle.join(required).exists(),
            "bundle is missing {required} — installation would be broken"
        );
    }
    Ok(())
}

/// Deterministic snapshot of every regular file under `root`, keyed by
/// relative path. Idempotency compares two of these maps.
///
/// # Errors
///
/// Returns an error when the tree cannot be read.
pub fn snapshot(root: &Path) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let mut map = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| anyhow::anyhow!("strip_prefix failed: {e}"))?
                    .to_string_lossy()
                    .to_string();
                map.insert(rel, fs::read(&path)?);
            }
        }
    }
    Ok(map)
}
