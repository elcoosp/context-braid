//! M21 (`docs/milestones/M21.md`) — Developer ID signing, hardened runtime
//! and notarization.
//!
//! The acceptance criteria quoted in each test doc-comment are verbatim
//! from the milestone file so reviewers can verify plan-fidelity. The
//! signing seam is cross-platform: the codesign *reports* are parsed and
//! the release policy evaluated as pure logic, so the release gate is
//! testable off-Mac; only the probe itself (running the `codesign`
//! binary) is macOS-only.

use braid_cli::installer::signing::{
    BUNDLE_IDENTIFIER, ReleaseSignError, assert_release_ready, designated_requirement,
    entitlements_plist, parse_codesign_display, release_sign_args, verify_release_report,
};
use std::fs;
/// A recorded `codesign -dv --verbose=4` report of a properly signed,
/// hardened-runtime Developer ID bundle (T1: "sign with hardened runtime
/// and minimal entitlements").
const SIGNED_RELEASE_REPORT: &str = "\
Executable=/tmp/dist/ContextBraid.app/Contents/MacOS/braid
Identifier=com.contextbraid.app
Format=Mach-O universal (x86_64 arm64)
CodeDirectory v=20500 size=1543 flags=0x10000(runtime) links=0x0
Hash choices=runtime
SignatureSize=4462
Authority=Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
Timestamp=Dec 10, 2026 at 08:00:00
Info.plist entries=8
TeamIdentifier=Q1W2E3R4T5
Runtime Version=15.0.0
Sealed Resources version=3 rules=13 files=7
Designated => identifier \"com.contextbraid.app\" and anchor apple generic and certificate leaf[subject.CN] = \"Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)\"
";

/// A recorded `codesign -dv --verbose=4` report of the M0-era ad-hoc
/// signing (`codesign --sign -`, the behaviour M21 replaces).
const ADHOC_REPORT: &str = "\
Executable=/tmp/dist/ContextBraid.app/Contents/MacOS/braid
Identifier=com.contextbraid.app
Format=Mach-O universal (x86_64 arm64)
CodeDirectory v=20500 size=1543 flags=0x2(adhoc) links=0x0
Signature=adhoc
TeamIdentifier=not set
Sealed Resources version=3 rules=13 files=7
";

/// M21 T4 — "Add a post-build verification step that fails on
/// unsigned/ad-hoc output."
#[test]
fn release_gate_rejects_adhoc_output() {
    let info = parse_codesign_display(ADHOC_REPORT).expect("adhoc report parses");
    assert!(info.adhoc, "the adhoc flag is detected");
    assert!(
        info.authority.is_none(),
        "ad-hoc signatures have no Authority"
    );
    let err = assert_release_ready(&info).expect_err("ad-hoc output must fail the release gate");
    assert!(matches!(err, ReleaseSignError::Adhoc));
    assert!(
        verify_release_report(ADHOC_REPORT).is_err(),
        "the one-shot gate fails on the ad-hoc report"
    );
}

/// M21 T4 — the gate also fails when the target carries no signature at
/// all (the `codesign -dv` failure text is recorded verbatim from the
/// post-build step).
#[test]
fn release_gate_rejects_unsigned_output() {
    let unsigned_report = "code object is not signed at all";
    assert!(parse_codesign_display(unsigned_report).is_none());
    let err = verify_release_report(unsigned_report)
        .expect_err("unsigned output must fail the release gate");
    assert!(matches!(err, ReleaseSignError::Unsigned));
}

/// M21 T1 — "sign with hardened runtime": a Developer ID signature
/// without the `runtime` flag is not release-ready even though it is
/// trusted.
#[test]
fn release_gate_rejects_missing_hardened_runtime() {
    let report = SIGNED_RELEASE_REPORT.replace("flags=0x10000(runtime)", "flags=0x0(none)");
    let info = parse_codesign_display(&report).expect("report parses");
    let err = assert_release_ready(&info)
        .expect_err("a Developer ID signature without the runtime flag must fail the gate");
    assert!(matches!(err, ReleaseSignError::MissingHardenedRuntime));
}

/// M21 T1/T2 — the happy path: Developer ID authority, stable bundle
/// identifier and the hardened-runtime flag all present.
#[test]
fn release_gate_accepts_hardened_developer_id_output() {
    let info = parse_codesign_display(SIGNED_RELEASE_REPORT).expect("report parses");
    assert_eq!(info.identifier, BUNDLE_IDENTIFIER);
    assert_eq!(
        info.authority.as_deref(),
        Some("Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)")
    );
    assert_eq!(info.team_identifier.as_deref(), Some("Q1W2E3R4T5"));
    assert!(info.hardened_runtime);
    assert!(!info.adhoc);
    assert_release_ready(&info).expect("release-ready");
    verify_release_report(SIGNED_RELEASE_REPORT).expect("one-shot gate accepts");
}

/// M21 T2 — "Use a stable bundle identifier and designated requirement":
/// the emitted designated requirement pins `com.contextbraid.app` and the
/// Developer ID certificate chain.
#[test]
fn designated_requirement_pins_the_stable_bundle_identifier() {
    let dr = designated_requirement("Q1W2E3R4T5");
    assert!(dr.contains(BUNDLE_IDENTIFIER), "DR pins the bundle id");
    assert!(
        dr.contains("anchor apple generic"),
        "DR anchors to the Apple-generic certificate chain"
    );
    assert!(
        dr.contains("Developer ID Application"),
        "DR pins the Developer ID leaf certificate"
    );
}

/// M21 A3 — "Entitlements list is minimal and justified in
/// `docs/security/entitlements.md`": the emitted entitlements plist is
/// byte-identical to the reference block documented (and justified)
/// there, so the code cannot drift from the reviewable justification.
#[test]
fn entitlements_plist_matches_the_documented_reference() {
    let doc = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/security/entitlements.md"
    ))
    .expect("docs/security/entitlements.md exists (A3)");
    let start = doc
        .find("<?xml")
        .expect("the documented entitlements reference block");
    let end = doc.find("</plist>").expect("the reference block closes");
    let documented = doc[start..end + "</plist>".len()].trim();
    assert_eq!(
        entitlements_plist().trim(),
        documented,
        "the emitted entitlements must stay identical to the justified reference"
    );
}

/// M21 T1/T2 — the signing invocation hardens the runtime and attaches
/// the minimal entitlements for a release identity, while the documented
/// ad-hoc fallback (`BRAID_CODESIGN_IDENTITY=-`, local dev) keeps the
/// M0 behaviour. The entitlements path is supplied by the caller: the
/// engine materialises [`entitlements_plist`] next to the staged bundle
/// before signing.
#[test]
fn signing_args_hardens_the_runtime_for_release_identities() {
    let entitlements = std::path::Path::new("/tmp/staging/contextbraid.entitlements.plist");

    let adhoc = release_sign_args("-", entitlements);
    assert!(!adhoc.contains(&"--options".to_string()));
    assert!(!adhoc.contains(&"--entitlements".to_string()));

    let release = release_sign_args(
        "Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)",
        entitlements,
    );
    assert!(release.contains(&"--options".to_string()));
    assert!(release.contains(&"runtime".to_string()));
    let entitlement_pos = release
        .iter()
        .position(|arg| arg == "--entitlements")
        .expect("release signing attaches the entitlements file");
    assert_eq!(
        release[entitlement_pos + 1],
        entitlements.to_string_lossy(),
        "the caller-supplied entitlements path rides the invocation"
    );
}
