//! M20 example — a safe dry run of the Installer 2.0 engine
//! (`docs/milestones/M20.md`).
//!
//! Runs the real transactional pipeline (`run_install`: binary swap,
//! bundle staging, prebuilt icon, atomic exchange swap with rollback copy,
//! registry-driven manifests, approval ledger) against an entirely
//! synthetic `~/Library` layout in a temp directory, then prints the
//! resulting installation tree. Nothing on the host is touched: no daemon,
//! no launchd, no browser, no home directory.
//!
//! Run with `cargo run -p braid-cli --example installer_dry_run`.

use braid_cli::installer::{InstallLayout, InstallOptions, run_install};
use braid_platform::FakeAppInstallation;
use std::fs;

fn main() -> anyhow::Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("braid-m20-dry-run-")
        .tempdir()?;
    let home = dir.path().join("home");
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = dir.path().join("braid");
    fs::write(&exe, b"contextbraid-dry-run-binary\n")?;

    // M47 T1: the dry run scripts the installation probe — Arc and Vivaldi
    // are "present", so the manifests register for them (plus Zen, whose
    // bundle id is unverified and cannot be detected).
    let apps = FakeAppInstallation::default();
    apps.set_installed(&["company.thebrowser.Browser", "com.vivaldi.Vivaldi"]);

    println!(
        "installing into a synthetic layout rooted at {}",
        home.display()
    );
    let report = run_install(&layout, &exe, &InstallOptions::default(), &apps)?;
    println!("bin swapped: {}", report.bin_swapped);
    println!("bundle swapped: {}", report.bundle_swapped);
    println!("rollback copy at {}", layout.previous_bundle().display());
    println!("manifests written: {}", report.manifests.len());
    println!(
        "registered browsers: {}",
        report.registered_browsers.join(", ")
    );

    println!("\ninstallation tree:");
    let mut stack = vec![layout.base()];
    while let Some(path) = stack.pop() {
        let depth = path
            .strip_prefix(&home)
            .map_or(0, |rel| rel.components().count());
        let indent = "  ".repeat(depth.saturating_sub(1));
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().to_string());
        if path.is_dir() {
            println!("{indent}{name}/");
            for entry in fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
        } else {
            let size = fs::metadata(&path).map_or(0, |meta| meta.len());
            println!("{indent}{name} ({size} bytes)");
        }
    }
    Ok(())
}
