//! M31 A2 demo — how the version-parity gate reasons.
//!
//! Runs as `cargo run -p xtask --example version_check_demo`. It builds the
//! default [`VersionChecker`] source set over the real workspace and prints
//! one line per divergence (or `ok` when every component matches the Cargo
//! workspace version) — the same verdict the
//! `cargo run -p xtask -- version-check` CI step reaches, laid out so the
//! Cargo / package.json / store-listing sources are visible to reviewers.
//!
//! The reference version is read live from `Cargo.toml`, so this demo drifts
//! with the release PR exactly the way the gate does.

use std::path::PathBuf;

use xtask::version_check::VersionChecker;

fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let divergences = VersionChecker::new().check(&root)?;
    if divergences.is_empty() {
        println!("version-check: ok — every component version matches the Cargo workspace version");
        return Ok(());
    }
    println!(
        "version-check: {} divergence(s) (M31 A2):",
        divergences.len()
    );
    for divergence in &divergences {
        println!(
            "  {} ({}): found `{}`, expected `{}`",
            divergence.source, divergence.file, divergence.found, divergence.expected
        );
    }
    Ok(())
}
