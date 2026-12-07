//! Installer engine benchmark (M20, `docs/milestones/M20.md` T1/A2): the
//! cost of the atomic bundle swap — the window launchd `KeepAlive` cares
//! about — and the cost of an idempotent reinstall. Runs with
//! `cargo test -p braid-cli --bench install_engine_bench`.
//!
//! The swap must stay in the microsecond-to-millisecond range: the daemon
//! service is not restarted by the swap, but `launchctl`/`codesign` hang
//! off the same install path on macOS, so a slow swap risks observable
//! hiccups during upgrade. These numbers seed M27's budget work.

use braid_cli::installer::{InstallLayout, InstallOptions, run_install};
use braid_platform::FakeAppInstallation;
use std::fs;
use std::hint::black_box;
use std::time::Instant;

fn scratch(tag: &str) -> anyhow::Result<(tempfile::TempDir, InstallLayout, std::path::PathBuf)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("braid-m20-bench-{tag}-"))
        .tempdir()?;
    let home = dir.path().join("home");
    let layout = InstallLayout::for_roots(
        home.clone(),
        home.join("Library/Application Support"),
        home.join("Library/Caches"),
        home.join("Library/Logs"),
    );
    let exe = dir.path().join("braid");
    fs::write(&exe, b"contextbraid-bench-binary\n")?;
    Ok((dir, layout, exe))
}

/// The probe the bench installs with: every registry bundle id detected, so
/// the manifest step covers the whole table (the heaviest install shape).
fn all_detected_probe() -> FakeAppInstallation {
    use braid_cli::installer::browser_registry;
    let probe = FakeAppInstallation::default();
    let ids: Vec<&str> = browser_registry()
        .iter()
        .flat_map(|target| target.bundle_ids.iter().copied())
        .collect();
    probe.set_installed(&ids);
    probe
}

/// A small but real bundle payload (the executable plus a handful of
/// resource files) so staging/swap costs include multiple syscalls.
fn run_install_once(
    layout: &InstallLayout,
    exe: &std::path::Path,
    probe: &FakeAppInstallation,
) -> anyhow::Result<()> {
    run_install(layout, exe, &InstallOptions::default(), probe)?;
    Ok(())
}

const RUNS: u32 = 25;
const SWAPS: u32 = 100;

fn main() -> anyhow::Result<()> {
    let probe = all_detected_probe();
    // Warm-up + swap measurement: N consecutive installs measure the
    // steady-state swap (binary swap + staging + exchange + manifests).
    let (_dir, layout, exe) = scratch("swap")?;
    let mut total = std::time::Duration::ZERO;
    for index in 0..=RUNS {
        let start = Instant::now();
        run_install_once(&layout, &exe, &probe)?;
        let elapsed = start.elapsed();
        if index > 0 {
            total += elapsed;
        }
    }
    let swap_avg = total / RUNS;
    println!("install-engine: full idempotent reinstall avg {swap_avg:?} over {RUNS} runs");

    // Measured swaps: full engine runs over a warm layout (staging +
    // exchange + rename trio).
    let (_dir2, layout2, exe2) = scratch("exchange")?;
    run_install_once(&layout2, &exe2, &probe)?;
    let mut swap_total = std::time::Duration::ZERO;
    for _ in 0..SWAPS {
        let start = Instant::now();
        run_install_once(&layout2, black_box(&exe2), &probe)?;
        swap_total += start.elapsed();
    }
    println!(
        "install-engine: {SWAPS} measured swaps avg {:?} each",
        swap_total / SWAPS
    );

    // M47 T1: the detection-scoped manifest write (the probe narrows the
    // table to two browsers) — the cost must stay flat in the number of
    // *registered* targets, not the registry size.
    let (_dir3, layout3, exe3) = scratch("scope")?;
    let scoped = FakeAppInstallation::default();
    scoped.set_installed(&["company.thebrowser.Browser", "com.vivaldi.Vivaldi"]);
    run_install_once(&layout3, &exe3, &scoped)?;
    let mut scoped_total = std::time::Duration::ZERO;
    for _ in 0..SWAPS {
        let start = Instant::now();
        run_install_once(&layout3, black_box(&exe3), &scoped)?;
        scoped_total += start.elapsed();
    }
    println!(
        "install-engine: {SWAPS} scoped-probe installs (2 browsers) avg {:?} each",
        scoped_total / SWAPS
    );
    Ok(())
}
