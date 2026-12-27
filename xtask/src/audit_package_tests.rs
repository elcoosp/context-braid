//! M161 acceptance tests (`docs/milestones/M161.md`) — the threat model
//! refresh and the audit package.
//!
//! The first test in each group encodes the plan's acceptance criterion so
//! a reviewer can verify plan-fidelity against the quoted roadmap line:
//!
//! > **A1.** Threat model reviewed by two maintainers; every high-risk
//! > threat has a mitigation or accepted-risk note.
//! > **A2.** Audit package builds from a clean checkout following its
//! > README.
//!
//! and the scope they pin:
//!
//! > **T2.** Assemble audit package: architecture docs, build
//! > instructions, SBOMs, previous findings (M0 table) with closure
//! > evidence, fuzz corpora, test accounts.
//! > **T3.** Internal pre-audit pass: run static analyzers (Semgrep,
//! > `cargo geiger`, CodeQL), dependency review, and entitlement review.
//!
//! A1's two-maintainer review is the human leg the M32/M130/M160 gate
//! convention records (no synthetic reviewers in the sandbox); the
//! machine-checkable half of A1 — "every high-risk threat has a
//! mitigation or accepted-risk note" — is pinned by
//! [`verify_threat_model`] here, together with the seam inventory the
//! model cites.

use std::fs;

use crate::audit_package::{
    AuditPackageReport, COMPONENT_SEAMS, build_package, check_audit_package, join_closure,
    parse_m0_findings, parse_reaudit_verdicts, review_entitlements, verify_package,
    verify_threat_model,
};

fn repo_root() -> std::path::PathBuf {
    // `CARGO_MANIFEST_DIR` is `xtask/`; the audit package is a repo-level
    // deliverable, so every test drives the real tree the CI job checks.
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask manifest has a parent")
        .to_path_buf()
}

/// **A2** — "Audit package builds from a clean checkout following its
/// README": the package assembles from the real tree, every file the
/// README lists exists, and the closure evidence carries all 71 M0
/// findings with zero S1/S2 rows left open (the M32 re-audit bar the
/// package re-reports).
#[test]
fn audit_package_builds_and_verifies_from_the_real_tree() {
    let root = repo_root();
    let out = tempfile::tempdir().expect("tempdir");
    let report = build_package(&root, out.path()).expect("the package builds from the real tree");

    assert_eq!(
        report.findings_total, 71,
        "M0 recorded 71 findings; the closure evidence must carry every row"
    );
    assert_eq!(
        report.s1s2_owned_open, 0,
        "M32's gate bar (S1/S2 owned-open = 0) is re-reported by the package"
    );
    assert!(
        report.fuzz_targets.len() >= 7,
        "the nightly matrix drives seven libFuzzer targets; the manifest must list the real ones"
    );
    for row in &report.entitlements {
        assert!(
            row.documented,
            "entitlement {} in {} is not justified by docs/security/entitlements.md",
            row.key, row.file
        );
    }
    assert!(
        !report.analyzer_matrix.is_empty(),
        "T3's pre-audit pass records the analyzer legs (ran / CI-owned / not-run)"
    );

    // The README's own file list is the A2 contract: everything it names
    // must exist in the built package.
    verify_package(out.path(), &report).expect("the built package matches its README");
}

/// **T3** — "entitlement review": the review is fail-closed — an
/// entitlement key no security doc justifies is a finding, not a silent
/// pass. Exercised on a fixture plist so the refusal does not depend on
/// the (currently clean) real tree.
#[test]
fn entitlement_review_fails_closed_on_an_undocumented_key() {
    let fixture = tempfile::tempdir().expect("tempdir");
    let docs = fixture.path().join("docs/security");
    fs::create_dir_all(&docs).expect("docs dir");
    fs::write(
        docs.join("entitlements.md"),
        "# Entitlements\n\n| Key | Justification |\n|---|---|\n| com.apple.security.application-groups | documented |\n",
    )
    .expect("doc");
    let plists = fixture.path().join("apps/ContextBraid/ContextBraid");
    fs::create_dir_all(&plists).expect("plist dir");
    fs::write(
        plists.join("ContextBraid.entitlements"),
        "<plist><dict><key>com.apple.security.undocumented</key><true/></dict></plist>",
    )
    .expect("plist");
    // The review fails closed on a missing committed plist, so the
    // fixture carries the other two with their real, documented key.
    for rel in [
        "safari-app/ContextBraid/ContextBraid.entitlements",
        "safari-app/ContextBraidExtension/ContextBraidExtension.entitlements",
    ] {
        let path = fixture.path().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("safari dirs");
        fs::write(
            &path,
            "<plist><dict><key>com.apple.security.application-groups</key><array><string>group.com.contextbraid</string></array></dict></plist>",
        )
        .expect("safari plist");
    }

    let rows = review_entitlements(fixture.path()).expect("the review reads the fixture tree");
    let undocumented: Vec<_> = rows.iter().filter(|row| !row.documented).collect();
    assert_eq!(
        undocumented.len(),
        1,
        "exactly the planted key is undocumented"
    );
    assert_eq!(
        undocumented[0].key, "com.apple.security.undocumented",
        "the finding names the offending key"
    );
}

/// **T2** — "previous findings (M0 table) with closure evidence": the
/// closure matrix is the join of the M0 catalogue with the M32 re-audit
/// verdicts; a missing verdict is a build failure naming the row, never a
/// silently dropped finding.
#[test]
fn findings_closure_joins_every_m0_row_to_its_reaudit_verdict() {
    let m0 =
        "| ID | Sev | Fix (summary) |\n|---|---|---|\n| H-001 | S1 | fix |\n| H-002 | S2 | fix |\n";
    let reaudit = "| Finding | Sev | Conf | Recorded disposition | Verdict at this gate |\n|---|---|---|---|---|\n| H-001 | S1 | C | M0 | closed — owner M0 |\n| H-002 | S2 | C | M0 (M74) | owned-open: M74(not-started) |\n";
    let rows = join_closure(
        &parse_m0_findings(m0).expect("m0 parse"),
        &parse_reaudit_verdicts(reaudit).expect("reaudit parse"),
    )
    .expect("the join covers every row");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "H-001");
    assert_eq!(rows[0].severity, "S1");
    assert_eq!(rows[0].owners, vec!["M0".to_string()]);

    let short = "| Finding | Sev | Conf | Recorded disposition | Verdict at this gate |\n|---|---|---|---|---|\n| H-001 | S1 | C | M0 | closed — owner M0 |\n";
    let err = join_closure(
        &parse_m0_findings(m0).expect("m0 parse"),
        &parse_reaudit_verdicts(short).expect("reaudit parse"),
    )
    .expect_err("a missing re-audit verdict fails the join");
    assert!(
        err.to_string().contains("H-002"),
        "the failure names the uncovered finding: {err}"
    );
}

/// **A2** — the `--check` mode is the CI gate: it rebuilds the package and
/// fails when any promised file is missing, so the package cannot rot
/// after it lands.
#[test]
fn check_mode_fails_when_a_package_file_is_removed() {
    let root = repo_root();
    let out = tempfile::tempdir().expect("tempdir");
    let report: AuditPackageReport = build_package(&root, out.path()).expect("the package builds");
    fs::remove_file(out.path().join("findings-closure.csv")).expect("remove one file");
    let err = verify_package(out.path(), &report).expect_err("the check catches the gap");
    assert!(
        err.to_string().contains("findings-closure.csv"),
        "the failure names the missing file: {err}"
    );
}

/// **T1** — the threat model is grounded: every seam the model cites
/// exists in the tree and the model carries the STRIDE/LINDDUN sections
/// plus a high-risk register where each row names a mitigation or an
/// accepted-risk owner (the machine-checkable half of A1).
#[test]
fn seam_inventory_exists_and_is_cited_in_the_threat_model() {
    let root = repo_root();
    let cited = verify_threat_model(&root).expect("the threat model matches the inventory");
    assert!(
        cited >= COMPONENT_SEAMS.len(),
        "every inventory component is cited; got {cited} cited components"
    );
}

/// **A2** — the check mode runs end-to-end on the real tree (the exact
/// command the CI step runs).
#[test]
fn check_mode_runs_green_on_the_real_tree() {
    check_audit_package(&repo_root()).expect("the CI gate passes on the delivery tree");
}
