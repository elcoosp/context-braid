//! M162 acceptance tests (`docs/milestones/M162.md`) — the T2 SLA triage
//! and the A1/A2 disclosure pins.
//!
//! The first test in each group encodes the plan's acceptance criterion so
//! a reviewer can verify plan-fidelity against the quoted roadmap line:
//!
//! > **T2.** Triage findings with severity SLAs (critical 72 h, high 14
//! > d); fix, add regression tests, re-test.
//! > **A1.** No unresolved critical/high findings; all mediums have
//! > mitigation or dated plan.
//! > **A2.** Public summary and `SECURITY.md` updated.
//!
//! The SLA clock is driven by an explicit triage day, so every window is
//! tested on its boundary without sleeping.

use std::fs;

use crate::security_findings::{
    AUDIT_SUMMARY, CRITICAL_SLA, Day, HIGH_SLA, LEDGER, Register, SECURITY_MD, Severity, Status,
    check_security_findings, parse_register, triage, verify_audit_summary, verify_security_md,
};

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask manifest has a parent")
        .to_path_buf()
}

fn row(id: &str, severity: Severity, status: Status, opened: &str) -> String {
    let severity = match severity {
        Severity::Critical => "critical",
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    };
    let status = match status {
        Status::Open => "open",
        Status::Planned => "planned",
        Status::Mitigated => "mitigated",
        Status::Accepted => "accepted",
        Status::Fixed => "fixed",
    };
    format!(
        "[[finding]]\nid = \"{id}\"\ntitle = \"fixture\"\nseverity = \"{severity}\"\n\
         source = \"test\"\nstatus = \"{status}\"\nopened = \"{opened}\"\n"
    )
}

fn register(rows: &[String]) -> Register {
    parse_register(&rows.join("\n")).expect("the fixture register parses")
}

fn day(text: &str) -> Day {
    Day::parse(text).expect("fixture date")
}

/// The day arithmetic the SLA clock rides: leap years, month ends and
/// round-tripping.
#[test]
fn day_parses_validates_and_round_trips() {
    assert_eq!(day("1970-01-01").render(), "1970-01-01");
    assert_eq!(day("2024-02-29").render(), "2024-02-29");
    assert_eq!(day("2026-12-29").0 - day("2026-12-27").0, 2);
    for bad in [
        "2023-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-12-32",
        "2026-1-05",
        "2026/12/29",
    ] {
        assert!(Day::parse(bad).is_err(), "{bad} must not parse");
    }
}

/// **T2** — "severity SLAs (critical 72 h, high 14 d)": a fix inside the
/// window closes the row (SEC-001, exactly 14 days; SEC-003, exactly 72 h);
/// one day past it is a breach.
#[test]
fn sla_windows_close_on_their_boundary() {
    assert_eq!(CRITICAL_SLA.as_secs(), 72 * 60 * 60);
    assert_eq!(HIGH_SLA.as_secs(), 14 * 24 * 60 * 60);
    let inside = format!(
        "{}fixed = \"2026-12-10\"\nregression_test = \"xtask/src/lib.rs\"\n",
        row("SEC-001", Severity::High, Status::Fixed, "2026-11-26")
    );
    let late = format!(
        "{}fixed = \"2026-12-11\"\nregression_test = \"xtask/src/lib.rs\"\n",
        row("SEC-002", Severity::High, Status::Fixed, "2026-11-26")
    );
    let report = triage(&register(&[inside, late]), day("2026-12-29"));
    assert_eq!(report.sla_breaches, vec!["SEC-002".to_owned()]);
    assert_eq!(report.fixed, 2);
    let critical = format!(
        "{}fixed = \"2026-12-30\"\nregression_test = \"xtask/src/lib.rs\"\n",
        row("SEC-003", Severity::Critical, Status::Fixed, "2026-12-27")
    );
    assert!(triage(&register(&[critical]), day("2027-01-01")).passes());
    let critical_late = format!(
        "{}fixed = \"2026-12-31\"\nregression_test = \"xtask/src/lib.rs\"\n",
        row("SEC-003", Severity::Critical, Status::Fixed, "2026-12-27")
    );
    assert_eq!(
        triage(&register(&[critical_late]), day("2027-01-01")).sla_breaches,
        vec!["SEC-003".to_owned()]
    );
}

/// **T2** — "fix, add regression tests": a fixed row without its fix date
/// or whose fix precedes the finding is invalid, never silently closed.
#[test]
fn fixed_rows_need_a_sane_fix_date() {
    let today = day("2026-12-29");
    let no_date = row("SEC-001", Severity::Low, Status::Fixed, "2026-12-01");
    let backwards = format!(
        "{}fixed = \"2026-11-30\"\n",
        row("SEC-002", Severity::Low, Status::Fixed, "2026-12-01")
    );
    let report = triage(&register(&[no_date, backwards]), today);
    assert_eq!(report.invalid_rows.len(), 2);
    assert!(!report.passes());
}

/// **A1** — "No unresolved critical/high findings": an open or merely
/// planned critical/high row fails the triage and is named.
#[test]
fn unresolved_critical_or_high_rows_fail_the_triage() {
    let today = day("2026-12-29");
    let rows = [
        row("SEC-001", Severity::Critical, Status::Open, "2026-12-28"),
        format!(
            "{}plan_date = \"2027-01-15\"\nowner = \"M176\"\n",
            row("SEC-002", Severity::High, Status::Planned, "2026-12-28")
        ),
        row("SEC-003", Severity::Low, Status::Open, "2026-12-28"),
    ];
    let report = triage(&register(&rows), today);
    assert_eq!(report.open_critical_high, ["SEC-001", "SEC-002"]);
    assert!(!report.passes());
    assert!(
        report
            .failures()
            .iter()
            .any(|line| line.contains("SEC-002 (A1)"))
    );
}

/// **A1** — "all mediums have mitigation or dated plan": a bare open
/// medium fails; a mitigated one, a planned one dated today or later and
/// a fixed one pass; a plan that already passed is invalid.
#[test]
fn mediums_need_a_mitigation_or_a_live_plan() {
    let today = day("2026-12-29");
    let open = row("SEC-001", Severity::Medium, Status::Open, "2026-12-01");
    let mitigated = format!(
        "{}mitigation = \"loopback bind\"\n",
        row("SEC-002", Severity::Medium, Status::Mitigated, "2026-12-01")
    );
    let planned_today = format!(
        "{}plan_date = \"2026-12-29\"\nowner = \"M176\"\n",
        row("SEC-003", Severity::Medium, Status::Planned, "2026-12-01")
    );
    let planned_expired = format!(
        "{}plan_date = \"2026-12-28\"\nowner = \"M176\"\n",
        row("SEC-004", Severity::Medium, Status::Planned, "2026-12-01")
    );
    let planned_unowned = format!(
        "{}plan_date = \"2027-01-15\"\n",
        row("SEC-005", Severity::Medium, Status::Planned, "2026-12-01")
    );
    let accepted_unowned = format!(
        "{}mitigation = \"residual\"\n",
        row("SEC-006", Severity::Low, Status::Accepted, "2026-12-01")
    );
    let empty_mitigation = format!(
        "{}mitigation = \"\"\n",
        row("SEC-007", Severity::Medium, Status::Mitigated, "2026-12-01")
    );
    let good = triage(&register(&[mitigated, planned_today]), today);
    assert!(good.passes(), "{good:?}");
    let bad = triage(
        &register(&[
            open,
            planned_expired,
            planned_unowned,
            accepted_unowned,
            empty_mitigation,
        ]),
        today,
    );
    assert_eq!(bad.mediums_without_mitigation_or_plan, ["SEC-001"]);
    assert_eq!(bad.invalid_rows.len(), 4, "{:?}", bad.invalid_rows);
    assert!(
        bad.failures()
            .iter()
            .any(|line| line.contains("already passed"))
    );
}

/// The register's shape rules: unique `SEC-` ids and an opening day that
/// is not in the future.
#[test]
fn duplicate_ids_and_future_rows_are_invalid() {
    let today = day("2026-12-29");
    let one = row("SEC-001", Severity::Low, Status::Open, "2026-12-01");
    let future = row("SEC-002", Severity::Low, Status::Open, "2026-12-30");
    let report = triage(&register(&[one.clone(), one, future]), today);
    assert_eq!(report.invalid_rows.len(), 2, "{:?}", report.invalid_rows);
}

/// **A2** — "`SECURITY.md` updated": the policy publishes both SLA
/// windows, the register and the public summary.
#[test]
fn security_md_must_publish_the_sla_table_and_the_register() {
    let good = format!(
        "# Security\nReport per 72 hours for critical, 14 days for high. \
         Register: {LEDGER}. Summary: {AUDIT_SUMMARY}.\n"
    );
    assert!(verify_security_md(&good).is_ok());
    for missing in ["72 hours", "14 days", LEDGER, AUDIT_SUMMARY] {
        let text = good.replace(missing, "…");
        let err = verify_security_md(&text).expect_err("a dropped pin fails");
        assert!(err.to_string().contains(missing), "{err}");
    }
    let real = fs::read_to_string(repo_root().join(SECURITY_MD)).expect("SECURITY.md");
    assert!(verify_security_md(&real).is_ok());
}

/// **T3 / A2** — "Public summary": every public disposition is carried,
/// and an unresolved critical/high row is not disclosed by id.
#[test]
fn audit_summary_carries_public_rows_and_withholds_open_ones() {
    let rows = [
        row("SEC-001", Severity::Low, Status::Open, "2026-12-01"),
        format!(
            "{}mitigation = \"loopback bind\"\n",
            row("SEC-002", Severity::Medium, Status::Mitigated, "2026-12-01")
        ),
        format!(
            "{}owner = \"M138\"\nmitigation = \"residual\"\n",
            row("SEC-003", Severity::Low, Status::Accepted, "2026-12-01")
        ),
        row("SEC-004", Severity::Critical, Status::Open, "2026-12-28"),
    ];
    let register = register(&rows);
    let good = "SEC-002 is mitigated; SEC-003 is accepted.";
    assert_eq!(
        verify_audit_summary(good, &register).expect("public rows carried"),
        ["SEC-002", "SEC-003"]
    );
    let missing =
        verify_audit_summary("SEC-002 only.", &register).expect_err("a dropped public row fails");
    assert!(missing.to_string().contains("SEC-003"), "{missing}");
    let leak = format!("{good} SEC-004 is open.");
    let err = verify_audit_summary(&leak, &register).expect_err("no early disclosure");
    assert!(err.to_string().contains("SEC-004"), "{err}");
    // A withheld open medium/low id is not a disclosure violation.
    assert!(verify_audit_summary(&format!("{good} SEC-001 noted."), &register).is_ok());
}

/// The real tree passes the gate: the committed register triages green at
/// today's clock, `SECURITY.md` and the summary are pinned — the verdict
/// the `cargo run -p xtask -- security-findings --check` CI step reaches.
#[test]
fn the_committed_register_passes_the_gate() {
    let report = check_security_findings(&repo_root()).expect("the committed register is green");
    assert!(
        report.total >= 6,
        "the register carries the M161 pre-audit rows"
    );
    assert!(
        report.fixed >= 1,
        "the entitlement-documentation finding is fixed"
    );
    assert!(report.passes());
}
