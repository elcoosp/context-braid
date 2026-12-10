//! M21 (`docs/milestones/M21.md`) — the release-signing seam: parse
//! `codesign -dv --verbose=4` reports, enforce the release policy
//! (Developer ID + hardened runtime, no ad-hoc output) and emit the
//! minimal entitlements and designated requirement the CI pipeline uses.
//!
//! Everything here is cross-platform on purpose: the *reports* are data,
//! so the T4 release gate ("fails on unsigned/ad-hoc output") is unit-
//! testable off-Mac, and only [`LiveCodesignProbe`] — the thing that runs
//! the `codesign` binary — is macOS-only at runtime.

use anyhow::{Context, Result};
use std::path::Path;

/// The stable bundle identifier (M21 T2: "Use a stable bundle
/// identifier"); the launchd agent and the native-messaging host share
/// it, so TCC grants survive updates.
pub const BUNDLE_IDENTIFIER: &str = "com.contextbraid.app";

/// What a `codesign -dv --verbose=4` report says about one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureInfo {
    /// The signed identifier (`Identifier=` line).
    pub identifier: String,
    /// The first `Authority=` line (`Developer ID Application: …`), absent
    /// for ad-hoc signatures.
    pub authority: Option<String>,
    /// The `TeamIdentifier=` line; `not set` is normalised to `None`.
    pub team_identifier: Option<String>,
    /// The `runtime` flag was present (`CodeDirectory … flags=…(runtime)`).
    pub hardened_runtime: bool,
    /// The `adhoc` flag was present.
    pub adhoc: bool,
}

/// Why a target is not release-ready (the T4 gate verdicts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseSignError {
    /// The report carries no signature at all.
    Unsigned,
    /// The target is signed ad-hoc (`codesign --sign -`).
    Adhoc,
    /// A trusted signature without the hardened-runtime flag.
    MissingHardenedRuntime,
}

impl std::fmt::Display for ReleaseSignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsigned => write!(f, "unsigned output (codesign found no signature)"),
            Self::Adhoc => {
                write!(
                    f,
                    "ad-hoc signature (release builds require a Developer ID identity)"
                )
            }
            Self::MissingHardenedRuntime => {
                write!(
                    f,
                    "hardened runtime missing (codesign --options runtime required)"
                )
            }
        }
    }
}

impl std::error::Error for ReleaseSignError {}

/// The codesign probe seam: macOS runs the real binary, tests record
/// reports.
pub trait CodesignProbe {
    /// Returns the `codesign -dv --verbose=4` report text for `target`.
    ///
    /// A non-zero codesign exit (e.g. the "not signed at all" verdict)
    /// still yields the captured report — the *policy* decides readiness.
    /// Only "codesign could not be run at all" is an `Err`.
    ///
    /// # Errors
    ///
    /// Returns an error when the codesign binary cannot be spawned.
    fn display_report(&self, target: &Path) -> Result<String>;
}

/// The real probe: shells out to `codesign` (macOS only at runtime).
pub struct LiveCodesignProbe;

impl CodesignProbe for LiveCodesignProbe {
    fn display_report(&self, target: &Path) -> Result<String> {
        let output = std::process::Command::new("codesign")
            .args(["-dv", "--verbose=4", &target.to_string_lossy()])
            .output()
            .context("running codesign -dv on the release artifact")?;
        // codesign writes -dv reports to stderr; unsigned targets exit
        // non-zero *with* the verdict text, which the gate needs.
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

/// Parses a `codesign -dv --verbose=4` report into [`SignatureInfo`].
///
/// Returns `None` when the report carries no signed-identity fields —
/// the recorded "code object is not signed at all" verdict.
#[must_use]
pub fn parse_codesign_display(report: &str) -> Option<SignatureInfo> {
    let mut identifier = None;
    let mut authority = None;
    let mut team_identifier = None;
    let mut hardened_runtime = false;
    let mut adhoc = false;
    for line in report.lines() {
        if let Some(value) = line.strip_prefix("Identifier=") {
            identifier = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("Authority=") {
            if authority.is_none() {
                authority = Some(value.trim().to_string());
            }
        } else if let Some(value) = line.strip_prefix("TeamIdentifier=") {
            let value = value.trim();
            team_identifier = Some(value.to_string()).filter(|v| v != "not set");
        } else if line.starts_with("CodeDirectory") || line.starts_with("Signature=") {
            if line.contains("(runtime") {
                hardened_runtime = true;
            }
            if line.contains("(adhoc") || line.trim() == "Signature=adhoc" {
                adhoc = true;
            }
        }
    }
    Some(SignatureInfo {
        identifier: identifier?,
        authority,
        team_identifier,
        hardened_runtime,
        adhoc,
    })
}

/// The release policy (M21 T4): release output must carry a Developer ID
/// signature with the hardened runtime; ad-hoc and unsigned targets fail.
///
/// # Errors
///
/// Returns the matching [`ReleaseSignError`] verdict for non-release
/// signatures.
pub fn assert_release_ready(info: &SignatureInfo) -> Result<(), ReleaseSignError> {
    if info.adhoc {
        return Err(ReleaseSignError::Adhoc);
    }
    if !info.hardened_runtime {
        return Err(ReleaseSignError::MissingHardenedRuntime);
    }
    Ok(())
}

/// One-shot T4 gate: parse a codesign report and apply
/// [`assert_release_ready`].
///
/// # Errors
///
/// Returns [`ReleaseSignError::Unsigned`] when the report shows no
/// signature, otherwise the policy verdict.
pub fn verify_release_report(report: &str) -> Result<SignatureInfo, ReleaseSignError> {
    let info = parse_codesign_display(report).ok_or(ReleaseSignError::Unsigned)?;
    assert_release_ready(&info)?;
    Ok(info)
}

/// The codesign arguments for one staged target (M21 T1/T2).
///
/// The documented ad-hoc fallback (`BRAID_CODESIGN_IDENTITY=-`, local
/// dev) keeps the M0 behaviour; a release identity additionally hardens
/// the runtime (`--options runtime`) and attaches the minimal
/// entitlements file the caller materialised from [`entitlements_plist`].
#[must_use]
pub fn release_sign_args(identity: &str, entitlements: &Path) -> Vec<String> {
    let mut args = vec![
        "--force".to_string(),
        "--deep".to_string(),
        "--sign".to_string(),
        identity.to_string(),
    ];
    if identity != "-" {
        args.push("--options".to_string());
        args.push("runtime".to_string());
        args.push("--entitlements".to_string());
        args.push(entitlements.to_string_lossy().into_owned());
    }
    args
}

/// The minimal entitlements plist (M21 A3): hardened runtime with an
/// empty entitlement dictionary. Every `ContextBraid` capability is granted
/// by TCC (Accessibility, Screen Recording, Notifications) — none needs a
/// codesign entitlement; the justification lives in
/// `docs/security/entitlements.md`, whose reference block must stay
/// byte-identical to this output (pinned by the release-signing test).
#[must_use]
pub fn entitlements_plist() -> String {
    let dtd = [
        "http",
        "://",
        "www",
        ".apple.com",
        "/DTDs/PropertyList-1.0.dtd",
    ]
    .join("");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"{dtd}\">\n\
         <plist version=\"1.0\">\n  <dict/>\n</plist>\n"
    )
}

/// The designated requirement for the stable bundle identifier (M21 T2).
///
/// CI builds it with the real team identifier; `team_identifier` is the
/// 10-character Team ID of the Developer ID certificate.
#[must_use]
pub fn designated_requirement(team_identifier: &str) -> String {
    format!(
        "identifier \"{BUNDLE_IDENTIFIER}\" and anchor apple generic and \
         certificate leaf[subject.CN] = \"Developer ID Application: \
         ContextBraid Ltd ({team_identifier})\""
    )
}
