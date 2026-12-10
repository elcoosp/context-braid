//! M21 release-signing benchmark (`docs/milestones/M21.md` T4, INV-16):
//! the cost of the post-build gate — parsing a `codesign -dv --verbose=4`
//! report and evaluating the release policy — and of the signing-invocation
//! construction. The gate runs once per released artifact in CI; it must
//! stay far below the runner's per-step cost, and the parse cost is the
//! same code the installer's verify step uses per install.
//!
//! Runs with `cargo test -p braid-cli --bench release_signing_bench`.

use braid_cli::installer::signing::{
    assert_release_ready, entitlements_plist, parse_codesign_display, release_sign_args,
    verify_release_report,
};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::path::Path;

/// A realistic Developer ID + hardened-runtime report (the accepted
/// verdict).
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

fn bench_release_gate(c: &mut Criterion) {
    let mut group = c.benchmark_group("release_signing");
    group.bench_function("parse_codesign_display", |b| {
        b.iter(|| {
            // `panic`/`expect` stay denied outside tests; the const report
            // always parses, so the `if let` measures the real path.
            if let Some(info) = parse_codesign_display(black_box(SIGNED_RELEASE_REPORT)) {
                black_box(info);
            }
        });
    });
    group.bench_function("verify_release_report_gate", |b| {
        b.iter(|| {
            if let Ok(info) = verify_release_report(black_box(SIGNED_RELEASE_REPORT)) {
                black_box(info);
            }
        });
    });
    group.bench_function("policy_eval", |b| {
        b.iter_batched(
            || parse_codesign_display(SIGNED_RELEASE_REPORT).unwrap_or_else(policy_eval_fixture),
            |info| {
                // Deliberate discard: the verdict is measured, not
                // propagated (M29 T2).
                let _ = black_box(assert_release_ready(black_box(&info)));
            },
            BatchSize::SmallInput,
        );
    });
    group.bench_function("sign_args_and_entitlements", |b| {
        b.iter(|| {
            let args = release_sign_args(
                black_box("Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)"),
                Path::new("/tmp/staging/contextbraid.entitlements.plist"),
            );
            let plist = entitlements_plist();
            black_box((args, plist));
        });
    });
    group.finish();
}

/// The bench fixture falls back to an explicit default instead of
/// panicking (`panic`/`unreachable` stay denied outside tests).
fn policy_eval_fixture() -> braid_cli::installer::signing::SignatureInfo {
    braid_cli::installer::signing::SignatureInfo {
        identifier: braid_cli::installer::signing::BUNDLE_IDENTIFIER.to_string(),
        authority: Some("Developer ID Application: ContextBraid Ltd (Q1W2E3R4T5)".to_string()),
        team_identifier: Some("Q1W2E3R4T5".to_string()),
        hardened_runtime: true,
        adhoc: false,
    }
}

criterion_group!(release_signing_benches, bench_release_gate);
criterion_main!(release_signing_benches);
