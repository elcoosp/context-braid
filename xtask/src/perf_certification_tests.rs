//! M164 acceptance tests (`docs/milestones/M164.md`) — the reference-machine
//! certification ledger, the A1 gate and the A2 public performance page.
//!
//! The first test in each group encodes the plan's acceptance criterion so
//! a reviewer can verify plan-fidelity against the quoted roadmap line:
//!
//! > **T1.** Run benchmark/soak suites on M-series base, M-series Pro, and
//! > Intel hardware; compare against targets: daemon idle CPU < 0.3 %,
//! > daemon RSS < 60 MB, app RSS < 80 MB, `dashboard.get` p99 < 1 ms,
//! > `sync_tabs` p99 < 5 ms, notification latency p95 < 300 ms from page
//! > state change, cold start to usable < 500 ms.
//! > **A1.** All budgets met on all reference machines; regressions blocked
//! > by CI gates.
//! > **A2.** Public performance page with methodology.
//!
//! The certification clock is driven by an explicit day, so date pins are
//! tested on their boundary without sleeping.

use std::fs;

use crate::budgets::{Budgets, load_budgets};
use crate::perf_certification::{
    LEDGER, METHOD, MachineClass, PAGE, T1_BUDGETS, certify, load_ledger, parse_ledger,
    render_page, run_perf_certification_cli, verify_page,
};
use crate::security_findings::Day;

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask manifest has a parent")
        .to_path_buf()
}

fn budgets_fixture() -> Budgets {
    toml::from_str(
        "frozen = true\n\
         [budgets.daemon_rss_mb]\nbudget = 60.0\nbaseline = \"v0.5\"\n\
         [budgets.dashboard_get_p99_ms]\nbudget = 1.0\nbaseline = \"v0.5\"\n",
    )
    .expect("the fixture budgets parse")
}

fn run(machine: &str, row: &str, value: f64) -> String {
    format!(
        "\n[[run]]\nmachine = \"{machine}\"\nrow = \"{row}\"\nvalue = {value}\nmeasured_on = \"2027-03-01\"\n"
    )
}

/// T1's three reference machines, each with both fixture rows measured.
fn full_ledger_text(certified: bool) -> String {
    let mut text = format!("certified = {certified}\n");
    for (id, class, model) in [
        ("mba-base", "m-series-base", "MacBook Air"),
        ("mbp-pro", "m-series-pro", "MacBook Pro"),
        ("mbp-intel", "intel", "MacBook Pro (Intel)"),
    ] {
        text.push_str(&format!(
            "\n[[machine]]\nid = \"{id}\"\nclass = \"{class}\"\nmodel = \"{model}\"\nos = \"macOS 27\"\n"
        ));
        text.push_str(&run(id, "daemon_rss_mb", 40.0));
        text.push_str(&run(id, "dashboard_get_p99_ms", 0.8));
    }
    text
}

fn parse(text: &str) -> crate::perf_certification::Ledger {
    parse_ledger(text).expect("the fixture ledger parses")
}

fn on(text: &str) -> Day {
    Day::parse(text).expect("fixture date")
}

// ── T1: the reference machines ───────────────────────────────────────────

/// T1 names exactly three hardware classes; the ledger must carry a
/// machine of each before the certification means anything.
#[test]
fn t1_the_ledger_needs_a_machine_of_every_reference_class() {
    let budgets = budgets_fixture();
    let complete = certify(&budgets, &parse(&full_ledger_text(false)), on("2027-03-10"));
    assert!(
        complete.classes_missing.is_empty(),
        "{:?}",
        complete.classes_missing
    );

    let intel_less =
        full_ledger_text(false).replace("class = \"intel\"", "class = \"m-series-pro\"");
    let report = certify(&budgets, &parse(&intel_less), on("2027-03-10"));
    assert_eq!(report.classes_missing, vec![MachineClass::Intel]);
    assert!(
        !report.passes(),
        "A1: without Intel the budgets are not met on all reference machines"
    );
}

/// T1's target list maps onto budget rows — every number the row names has
/// a row in `perf/budgets.toml` (notification latency included).
#[test]
fn t1_every_named_target_is_a_budget_row() {
    let budgets = load_budgets(&repo_root()).expect("perf/budgets.toml loads");
    for row in T1_BUDGETS {
        assert!(
            budgets.rows.contains_key(row),
            "T1 target `{row}` has no budget row"
        );
    }
    let rss = &budgets.rows["daemon_rss_mb"];
    assert!(
        (rss.limit - 60.0).abs() < f64::EPSILON,
        "T1: daemon RSS < 60 MB"
    );
    let idle = &budgets.rows["daemon_idle_cpu_percent"];
    assert!(
        (idle.limit - 0.3).abs() < f64::EPSILON,
        "T1: idle CPU < 0.3 %"
    );
}

// ── A1: all budgets met on all reference machines ──────────────────────

/// A1 on the tolerance edge: a measurement at `budget × (1 + tolerance)`
/// passes; one just past it is a regression naming the machine and row.
#[test]
fn a1_a_regression_on_any_reference_machine_fails_the_certification() {
    let budgets = budgets_fixture();
    let remeasured = full_ledger_text(false).replace(
        &run("mbp-pro", "dashboard_get_p99_ms", 0.8),
        &run("mbp-pro", "dashboard_get_p99_ms", 1.1),
    );
    let edge = certify(&budgets, &parse(&remeasured), on("2027-03-10"));
    assert!(
        edge.regressions.is_empty(),
        "1.1 ms is budget 1 ms + the 10 % tolerance"
    );

    let text = full_ledger_text(false).replace(
        &run("mbp-pro", "dashboard_get_p99_ms", 0.8),
        &run("mbp-pro", "dashboard_get_p99_ms", 1.11),
    );
    let report = certify(&budgets, &parse(&text), on("2027-03-10"));
    assert_eq!(
        report.regressions,
        vec!["mbp-pro/dashboard_get_p99_ms".to_owned()]
    );
    assert!(!report.passes());
}

/// A1's second half — "regressions blocked by CI gates" — holds while the
/// ledger is still collecting: a recorded regression never hides behind the
/// `certified = false` flag.
#[test]
fn a1_a_recorded_regression_fails_even_before_the_ledger_is_certified() {
    let budgets = budgets_fixture();
    let text = full_ledger_text(false).replace(
        &run("mba-base", "daemon_rss_mb", 40.0),
        &run("mba-base", "daemon_rss_mb", 70.0),
    );
    let report = certify(&budgets, &parse(&text), on("2027-03-10"));
    assert_eq!(report.regressions.len(), 1);
    assert!(!report.certified);
    assert!(!report.passes());
}

/// A certified ledger is the T1 sign-off: flipping `certified = true` with
/// any (machine, row) pair unmeasured is not a certification.
#[test]
fn a1_a_certified_ledger_measures_every_budget_on_every_machine() {
    let budgets = budgets_fixture();
    let certified = certify(&budgets, &parse(&full_ledger_text(true)), on("2027-03-10"));
    assert!(certified.missing.is_empty(), "{:?}", certified.missing);
    assert!(
        certified.passes(),
        "A1: every budget met on every reference machine"
    );

    let text = full_ledger_text(true).replace(&run("mbp-intel", "dashboard_get_p99_ms", 0.8), "");
    let report = certify(&budgets, &parse(&text), on("2027-03-10"));
    assert_eq!(
        report.missing,
        vec!["mbp-intel/dashboard_get_p99_ms".to_owned()]
    );
    assert!(!report.passes());
}

/// The certification measures every budget row — including the rows the
/// PR gates only record (`enforce = false`): M164 is where they are proven.
#[test]
fn a1_recorded_not_enforced_rows_are_certified_too() {
    let budgets: Budgets = toml::from_str(
        "[budgets.app_popover_open_ms]\nbudget = 100.0\nenforce = false\nbaseline = \"target\"\n",
    )
    .expect("parses");
    let mut text = full_ledger_text(true);
    for id in ["mba-base", "mbp-pro", "mbp-intel"] {
        text.push_str(&run(id, "app_popover_open_ms", 120.0));
    }
    let report = certify(&budgets, &parse(&text), on("2027-03-10"));
    assert_eq!(
        report.regressions.len(),
        3,
        "the popover budget is certified, not just recorded"
    );
}

/// Ledger shape: an unknown machine, an unknown row, a negative value, a
/// duplicate run and a future date are invalid rows — never repaired.
#[test]
fn invalid_ledger_rows_are_reported_never_repaired() {
    let budgets = budgets_fixture();
    let mut text = full_ledger_text(false);
    text.push_str(&run(" Commodore", "daemon_rss_mb", 1.0));
    text.push_str(&run("mba-base", "not_a_budget", 1.0));
    text.push_str(&run("mba-base", "daemon_rss_mb", -1.0));
    text.push_str(
        &run("mba-base", "dashboard_get_p99_ms", 0.5).replace("2027-03-01", "2099-01-01"),
    );
    let report = certify(&budgets, &parse(&text), on("2027-03-10"));
    assert_eq!(report.invalid.len(), 4, "{:?}", report.invalid);
    assert!(!report.passes());
}

// ── A2: the public performance page ────────────────────────────────────

/// A2: the page carries the methodology and one cell per (budget, machine);
/// an unmeasured cell is a dash, never a number.
#[test]
fn a2_the_page_carries_the_methodology_and_every_budget_row() {
    let budgets = budgets_fixture();
    let ledger = parse(&full_ledger_text(false));
    let page = render_page(&budgets, &ledger);
    assert!(page.contains(METHOD), "the page carries the methodology");
    for needle in [
        "daemon_rss_mb",
        "dashboard_get_p99_ms",
        "40.000",
        "0.800",
        "M-series base",
        "Intel",
    ] {
        assert!(page.contains(needle), "the page lacks `{needle}`");
    }
    verify_page(&page, &budgets, &ledger).expect("a freshly rendered page verifies");

    let unmeasured =
        full_ledger_text(false).replacen(&run("mbp-intel", "dashboard_get_p99_ms", 0.8), "", 1);
    let page = render_page(&budgets, &parse(&unmeasured));
    assert!(page.contains("—"), "an unmeasured cell is a dash");
}

/// A2 drift: a stale committed page (a number edited by hand) fails the pin.
#[test]
fn a2_a_stale_committed_page_fails_the_drift_pin() {
    let budgets = budgets_fixture();
    let ledger = parse(&full_ledger_text(false));
    let stale = render_page(&budgets, &ledger).replace("40.000", "41.000");
    assert!(verify_page(&stale, &budgets, &ledger).is_err());
}

// ── the real seam: the verb on the committed tree ──────────────────────

/// The verb test writes a scratch line into the committed page and
/// restores it, so it must not run while the freshness test reads the
/// page: both take this lock.
static PAGE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The committed ledger names the three reference machines and the
/// committed page is the one the ledger renders.
#[test]
fn the_committed_ledger_and_page_pass_the_gate() {
    let _guard = PAGE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = repo_root();
    let budgets = load_budgets(&root).expect("perf/budgets.toml loads");
    let ledger = load_ledger(&root).unwrap_or_else(|err| panic!("{LEDGER} does not load: {err}"));
    assert!(
        !ledger.certified,
        "the hardware runs have not happened; the ledger collects"
    );
    assert_eq!(ledger.machine.len(), 3);
    let committed = fs::read_to_string(root.join(PAGE)).expect("docs/performance.md is committed");
    verify_page(&committed, &budgets, &ledger).expect("the committed page is fresh");
    assert!(committed.contains(METHOD));
}

/// `cargo run -p xtask -- perf-certify --check` is the CI gate (A1 "blocked
/// by CI gates"): it exits Ok on the committed tree and fails on drift.
#[test]
fn the_verb_runs_the_gate() {
    let _guard = PAGE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    run_perf_certification_cli(&["--check".to_owned()])
        .expect("the committed tree passes the gate");

    let root = repo_root();
    let page = fs::read_to_string(root.join(PAGE)).expect("committed page");
    fs::write(root.join(PAGE), format!("{page}hand-edited\n")).expect("scratch page");
    let verdict = run_perf_certification_cli(&["--check".to_owned()]);
    fs::write(root.join(PAGE), &page).expect("page restored");
    assert!(verdict.is_err(), "a drifted page fails the gate");
    run_perf_certification_cli(&["--check".to_owned()]).expect("restored tree passes again");
}
