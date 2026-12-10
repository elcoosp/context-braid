//! M21 T3/T4 (`docs/milestones/M21.md`) — the release-train helpers:
//!
//! - `release-verify` — the post-build gate: parses the
//!   `codesign -dv --verbose=4` report of a built artifact and **fails on
//!   unsigned or ad-hoc output** (the milestone's exact wording). CI runs
//!   it after signing and before notarization; `--from-report` feeds a
//!   captured report for offline checks (and the tests), sharing the same
//!   policy as the installer.
//! - `release-bundle` — assembles the distributable `ContextBraid.app`
//!   from the universal binary through the installer's own staging code
//!   (T3: "CI job produces `ContextBraid.app` (zip + dmg)").
//! - `release-entitlements` — materialises the minimal, justified
//!   entitlements plist (A3) the signing step consumes.

use anyhow::{Context, Result};
use braid_cli::installer::engine::stage_bundle;
use braid_cli::installer::signing::{
    CodesignProbe as _, LiveCodesignProbe, entitlements_plist, verify_release_report,
};
use std::path::{Path, PathBuf};

/// The CLI entry: `release-verify <artifact>` or
/// `release-verify --from-report <file>`.
///
/// # Errors
///
/// Returns an error when the artifact is not release-ready or the probe
/// fails — the non-zero exit is what fails the CI build.
pub fn run_release_verify_cli(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("--from-report") => {
            let path = args
                .get(1)
                .context("usage: release-verify --from-report <codesign-report.txt>")?;
            let report = std::fs::read_to_string(path)
                .with_context(|| format!("reading the recorded report {path}"))?;
            verdict(&report, &format!("report {path}"))
        }
        Some(path) if !path.starts_with('-') => {
            let report = LiveCodesignProbe
                .display_report(&PathBuf::from(path))
                .with_context(|| format!("probing {path} with codesign -dv"))?;
            verdict(&report, path)
        }
        _ => {
            anyhow::bail!("usage: release-verify <artifact> | release-verify --from-report <file>")
        }
    }
}

/// The CLI entry: `release-bundle --bin <universal-binary> --out <dir>`
/// assembles `<out>/ContextBraid.app` with the installer's staging code,
/// so CI ships exactly the bundle layout `braid install` would build.
///
/// # Errors
///
/// Returns an error when the binary is missing or the bundle cannot be
/// staged.
pub fn run_release_bundle_cli(args: &[String]) -> Result<()> {
    let mut bin: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--bin" => bin = Some(PathBuf::from(rest.next().context("--bin needs a path")?)),
            "--out" => out = Some(PathBuf::from(rest.next().context("--out needs a dir")?)),
            other => anyhow::bail!("unknown release-bundle flag: {other}"),
        }
    }
    let bin = bin.context("usage: release-bundle --bin <universal-binary> --out <dir>")?;
    let out = out.context("usage: release-bundle --bin <universal-binary> --out <dir>")?;
    let staged = out.join("ContextBraid.app");
    stage_bundle(&staged, &bin)
        .with_context(|| format!("staging {} from {}", staged.display(), bin.display()))?;
    println!(
        "staged {} (T3) — sign it with `codesign --options runtime --entitlements <plist>`",
        staged.display()
    );
    Ok(())
}

/// The CLI entry: `release-entitlements --out <file>` writes the minimal
/// entitlements plist (M21 A3) pinned against
/// `docs/security/entitlements.md`.
///
/// # Errors
///
/// Returns an error when the output path cannot be written.
pub fn run_release_entitlements_cli(args: &[String]) -> Result<()> {
    match args.iter().position(|arg| arg == "--out") {
        Some(pos) => {
            let path = Path::new(
                args.get(pos + 1)
                    .context("usage: release-entitlements --out <file>")?,
            );
            std::fs::write(path, entitlements_plist())
                .with_context(|| format!("writing {}", path.display()))?;
            println!("wrote {} (M21 A3 minimal entitlements)", path.display());
            Ok(())
        }
        None => anyhow::bail!("usage: release-entitlements --out <file>"),
    }
}

/// Prints the parsed signature and the gate verdict; fails closed.
fn verdict(report: &str, label: &str) -> Result<()> {
    let info = verify_release_report(report).map_err(|err| {
        anyhow::anyhow!(
            "M21 T4 release gate FAILED for {label}: {err} (unsigned/ad-hoc output must not ship)"
        )
    })?;
    println!(
        "M21 T4 release gate passed for {label}: identifier {} authority {} team {} hardened-runtime {}",
        info.identifier,
        info.authority.as_deref().unwrap_or("-"),
        info.team_identifier.as_deref().unwrap_or("-"),
        info.hardened_runtime
    );
    Ok(())
}
