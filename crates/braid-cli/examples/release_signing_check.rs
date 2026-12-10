//! The M21 release-signing demo (`docs/milestones/M21.md`): replays three
//! recorded `codesign -dv --verbose=4` verdicts through the T4 release
//! gate — exactly what `cargo xtask release-verify` decides in CI — and
//! prints the signing invocation the installer builds for each identity.
//!
//! Run: `cargo run -p braid-cli --example release_signing_check`

use braid_cli::installer::signing::{
    designated_requirement, entitlements_plist, release_sign_args, verify_release_report,
};
use std::path::Path;

const SIGNED_RELEASE: &str = "\
Executable=/tmp/dist/ContextBraid.app/Contents/MacOS/braid
Identifier=com.contextbraid.app
Format=Mach-O universal (x86_64 arm64)
CodeDirectory v=20500 size=1543 flags=0x10000(runtime) links=0x0
Authority=Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)
TeamIdentifier=Q1W2E3R4T5
";

const ADHOC: &str = "\
Executable=/tmp/dist/ContextBraid.app/Contents/MacOS/braid
Identifier=com.contextbraid.app
CodeDirectory v=20500 size=1543 flags=0x2(adhoc)
Signature=adhoc
TeamIdentifier=not set
";

const UNSIGNED: &str = "code object is not signed at all";

fn verdict(label: &str, report: &str) {
    print!("{label}: ");
    match verify_release_report(report) {
        Ok(info) => println!(
            "RELEASE-READY (authority {}, hardened runtime {})",
            info.authority.as_deref().unwrap_or("-"),
            info.hardened_runtime
        ),
        Err(err) => println!("REJECTED by the M21 T4 gate — {err}"),
    }
}

fn main() {
    verdict("signed Developer ID + runtime", SIGNED_RELEASE);
    verdict("ad-hoc (M0-era `codesign --sign -`)", ADHOC);
    verdict("unsigned", UNSIGNED);

    println!();
    println!("signing invocation (ad-hoc, local dev):");
    println!(
        "  codesign {}",
        release_sign_args("-", Path::new("<entitlements>")).join(" ")
    );
    println!("signing invocation (release identity):");
    println!(
        "  codesign {}",
        release_sign_args(
            "Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)",
            Path::new("/tmp/staging/contextbraid.entitlements.plist"),
        )
        .join(" ")
    );
    println!();
    println!(
        "designated requirement pins {} (M21 T2):\n  {}",
        braid_cli::installer::signing::BUNDLE_IDENTIFIER,
        designated_requirement("Q1W2E3R4T5")
    );
    println!();
    println!(
        "entitlements (M21 A3, empty set — justified in docs/security/entitlements.md):\n{}",
        entitlements_plist()
    );
}
