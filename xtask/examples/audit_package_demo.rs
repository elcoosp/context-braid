//! M161 A2 demo — how the audit package assembles and verifies.
//!
//! Runs as `cargo run -p xtask --example audit_package_demo`. It builds the
//! audit package into a scratch directory and prints the file tree plus the
//! closure summary — the same verdict the
//! `cargo run -p xtask -- audit-package --check` CI step reaches, laid out
//! so a reviewer can inspect the package without assembling it by hand.
//!
//! The package is generated from the live tree (the M0 catalogue, the M32
//! re-audit, the entitlement plists, the fuzz targets), so this demo drifts
//! with the code exactly the way the gate does.

use std::path::PathBuf;

use anyhow::Context;
use xtask::audit_package::{build_package, verify_package};

fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let out = tempfile::tempdir().context("scratch package directory")?;
    let report = build_package(&root, out.path()).context("the audit package builds")?;
    verify_package(out.path(), &report).context("the built package matches its README")?;

    println!(
        "audit-package demo: assembled into {} (scratch)",
        out.path().display()
    );
    println!(
        "  closure: {} findings — {} closed, {} interim-owned, {} owned-open (S1/S2 open: {})",
        report.findings_total,
        report.findings_closed,
        report.findings_owned_interim,
        report.findings_owned_open,
        report.s1s2_owned_open,
    );
    println!(
        "  reviews: {} entitlement keys documented · {} fuzz targets · {} seam components cited",
        report.entitlements.len(),
        report.fuzz_targets.len(),
        report.seams_cited,
    );
    println!("  contents:");
    for file in [
        "README.md",
        "threat-model.md",
        "audit-prep.md",
        "findings-closure.csv",
        "entitlement-review.csv",
        "sbom-manifest.md",
        "fuzzing-manifest.md",
        "test-accounts.md",
        "report.json",
        "inputs/",
        "inputs/plists/",
    ] {
        println!("    {file}");
    }
    println!("  verify with: cargo run -p xtask -- audit-package --check");
    Ok(())
}
