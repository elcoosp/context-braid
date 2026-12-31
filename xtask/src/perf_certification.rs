//! The reference-machine performance certification gate (M164,
//! `docs/milestones/M164.md`).
//!
//! - **T1** — "Run benchmark/soak suites on M-series base, M-series Pro,
//!   and Intel hardware; compare against targets." `perf/certification.toml`
//!   is the ledger: one `[[machine]]` per reference machine and one
//!   `[[run]]` per (machine, budget row) measurement. [`certify`] compares
//!   every run against its row in `perf/budgets.toml` (budget × (1 +
//!   tolerance)) and fails closed unless every reference class has a
//!   machine.
//! - **A1** — "All budgets met on all reference machines; regressions
//!   blocked by CI gates." A recorded regression fails the gate whether or
//!   not the ledger is signed off. `certified = true` is the T1 sign-off:
//!   it demands a run for every budget row on every reference machine and
//!   fails closed on an unmeasured pair. Every row is certified, including
//!   the rows the PR gates only record (`enforce = false`): this is the row
//!   where they are proven, on the hardware that can measure them. The CI
//!   step `cargo run -p xtask -- perf-certify --check` is the gate.
//! - **A2** — "Public performance page with methodology."
//!   `docs/performance.md` is rendered from the ledger and the budgets file
//!   ([`render_page`], written by `--write-page`) and drift-pinned by the
//!   gate, so a hand-edited number cannot ship.
//!
//! The seam is a plain library module in the `xtask` lib target (the
//! `security_findings` convention): the verb in `main.rs`, the CI step,
//! the example, the bench and the acceptance tests share one
//! implementation. The certification day is an input so the date pins are
//! tested deterministically.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::budgets::Budgets;
use crate::security_findings::Day;

/// The committed certification ledger.
pub const LEDGER: &str = "perf/certification.toml";
/// The public performance page (A2).
pub const PAGE: &str = "docs/performance.md";
/// The methodology heading the page must carry (A2).
pub const METHOD: &str = "## Methodology";

/// The budget rows T1's target list names, in the row's order: "daemon
/// idle CPU < 0.3 %, daemon RSS < 60 MB, app footprint < 80 MB, `dashboard.get`
/// p99 < 1 ms, `sync_tabs` p99 < 5 ms, notification latency p95 < 300 ms
/// from page state change, cold start to usable < 500 ms".
pub const T1_BUDGETS: [&str; 7] = [
    "daemon_idle_cpu_percent",
    "daemon_rss_mb",
    "app_footprint_mb",
    "dashboard_get_p99_ms",
    "sync_tabs_ack_p99_ms",
    "notification_visible_tab_p95_ms",
    "app_cold_launch_ms",
];

/// T1's reference hardware classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub enum MachineClass {
    /// "M-series base" — the base Apple silicon CPU/GPU and RAM tier.
    #[serde(rename = "m-series-base")]
    MseriesBase,
    /// "M-series Pro" — the Pro Apple silicon tier.
    #[serde(rename = "m-series-pro")]
    MseriesPro,
    /// "Intel" — the last Intel Mac tier.
    #[serde(rename = "intel")]
    Intel,
}

impl MachineClass {
    /// The three classes in T1's order.
    pub const ALL: [Self; 3] = [Self::MseriesBase, Self::MseriesPro, Self::Intel];

    /// The class as T1 names it (the page's column heading).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::MseriesBase => "M-series base",
            Self::MseriesPro => "M-series Pro",
            Self::Intel => "Intel",
        }
    }
}

/// One reference machine of the ledger (`[[machine]]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// The id a `[[run]]` cites (`machine = "<id>"`), unique in the ledger.
    pub id: String,
    /// The T1 hardware class.
    pub class: MachineClass,
    /// The hardware as a reader would recognise it.
    pub model: String,
    /// The OS the certification ran on.
    pub os: String,
}

/// One measurement (`[[run]]`): `value` in the budget row's unit (the
/// row's suffix: `_ms`, `_mb`, `_percent`, …).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// The `[[machine]]` the number was measured on.
    pub machine: String,
    /// The `perf/budgets.toml` row the number compares against.
    pub row: String,
    /// The measured value.
    pub value: f64,
    /// The day of the measurement (`YYYY-MM-DD`, never in the future).
    pub measured_on: String,
}

/// The ledger file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ledger {
    /// The T1 sign-off: once `true`, every budget row must have a run on
    /// every reference machine (A1).
    pub certified: bool,
    /// The reference machines.
    pub machine: Vec<Machine>,
    /// The measurements.
    pub run: Vec<Run>,
}

/// The certification's verdict: T1 and A1 as counted lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertificationReport {
    /// The ledger's sign-off flag.
    pub certified: bool,
    /// Reference machines in the ledger.
    pub machines: usize,
    /// Measurements in the ledger.
    pub runs: usize,
    /// T1 classes without a machine.
    pub classes_missing: Vec<MachineClass>,
    /// `machine/row` pairs measured past budget × (1 + tolerance).
    pub regressions: Vec<String>,
    /// A1 — `machine/row` pairs a certified ledger never measured.
    pub missing: Vec<String>,
    /// Rows that do not match the ledger's shape (unknown machine or row,
    /// a negative value, a duplicate, a misshapen or future date).
    pub invalid: Vec<String>,
}

impl CertificationReport {
    /// T1 plus A1, as one verdict.
    #[must_use]
    pub fn passes(&self) -> bool {
        self.classes_missing.is_empty()
            && self.regressions.is_empty()
            && self.missing.is_empty()
            && self.invalid.is_empty()
    }

    /// Every failing rule, one line each, naming the row.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for class in &self.classes_missing {
            lines.push(format!(
                "no reference machine of class `{}` (T1: M-series base, M-series Pro, Intel)",
                class.name()
            ));
        }
        for id in &self.invalid {
            lines.push(format!("invalid ledger row {id}"));
        }
        for id in &self.regressions {
            lines.push(format!(
                "regression {id}: measured past budget × (1 + tolerance) (A1)"
            ));
        }
        for id in &self.missing {
            lines.push(format!("certified ledger has no run for {id} (A1)"));
        }
        lines
    }
}

fn pair(machine: &str, row: &str) -> String {
    format!("{machine}/{row}")
}

/// T1 + A1 — the certification. Rows that do not match the ledger's shape
/// are reported under `invalid` and never repaired or compared.
#[must_use]
pub fn certify(budgets: &Budgets, ledger: &Ledger, today: Day) -> CertificationReport {
    let mut report = CertificationReport {
        certified: ledger.certified,
        machines: ledger.machine.len(),
        ..CertificationReport::default()
    };
    let machines: BTreeMap<&str, &Machine> = ledger
        .machine
        .iter()
        .map(|machine| (machine.id.as_str(), machine))
        .collect();
    for class in MachineClass::ALL {
        if !ledger.machine.iter().any(|machine| machine.class == class) {
            report.classes_missing.push(class);
        }
    }
    for machine in &ledger.machine {
        if machine.id.trim().is_empty()
            || machine.model.trim().is_empty()
            || machine.os.trim().is_empty()
        {
            report
                .invalid
                .push(format!("{}: an empty id, model or os", machine.id));
        }
    }
    // One verdict per (machine, row): the first run of a pair decides, a
    // second is a duplicate.
    let mut seen: Vec<String> = Vec::new();
    for run in &ledger.run {
        let id = pair(&run.machine, &run.row);
        if seen.contains(&id) {
            report.invalid.push(format!("{id}: a duplicate run"));
            continue;
        }
        seen.push(id.clone());
        let machine = machines.get(run.machine.as_str()).copied();
        let budget = budgets.rows.get(&run.row);
        let mut why = None;
        if machine.is_none() {
            why = Some("unknown machine".to_owned());
        } else if budget.is_none() {
            why = Some("unknown budget row".to_owned());
        } else if !run.value.is_finite() || run.value < 0.0 {
            why = Some(format!("value {} is not a non-negative number", run.value));
        } else {
            match Day::parse(&run.measured_on) {
                Ok(day) if day > today => {
                    why = Some(format!(
                        "measured_on {} is after the certification day",
                        run.measured_on
                    ));
                }
                Ok(_) => {}
                Err(err) => why = Some(format!("measured_on: {err}")),
            }
        }
        match (why, budget) {
            (Some(why), _) => report.invalid.push(format!("{id}: {why}")),
            (None, Some(budget)) if run.value > budget.limit * (1.0 + budget.tolerance) => {
                report.regressions.push(id);
            }
            _ => {}
        }
    }
    if ledger.certified {
        for machine in &ledger.machine {
            for row in budgets.rows.keys() {
                let id = pair(&machine.id, row);
                if !seen.contains(&id) {
                    report.missing.push(id);
                }
            }
        }
    }
    report
}

/// Parses the ledger.
///
/// # Errors
///
/// Returns an error when the text is not a well-formed ledger.
pub fn parse_ledger(text: &str) -> Result<Ledger> {
    toml::from_str(text).context("the certification ledger does not parse")
}

/// Loads the committed ledger under `root`.
///
/// # Errors
///
/// Returns an error when the file cannot be read or does not parse.
pub fn load_ledger(root: &Path) -> Result<Ledger> {
    let text =
        fs::read_to_string(root.join(LEDGER)).with_context(|| format!("reading {LEDGER}"))?;
    parse_ledger(&text)
}

/// The page's methodology: how each suite's number is produced, and which
/// rows the certification measures by hand because no instrument exists.
pub const METHOD_TEXT: &str = "\
## Methodology

Every number on this page is a measurement recorded in
`perf/certification.toml` (one `[[run]]` per reference machine and budget
row) and compared against the budget it names in `perf/budgets.toml`
(ROADMAP §6 targets) with the row's tolerance. The page is rendered from
those two files by `cargo run -p xtask -- perf-certify --write-page`, and
the local page gate (`cargo run -p xtask -- perf-certify --check`, run
before a release) fails when a hand-edited number ships.

1. **Reference machines.** One machine of each T1 class: M-series base
   (base Apple silicon, base RAM), M-series Pro, and Intel. The `model`
   and `os` of each machine are recorded in the ledger with its runs.
2. **Daemon latency and RSS** (`dashboard_get_p99_ms`,
   `sync_tabs_ack_p99_ms`, `daemon_rss_mb`): the release-build load
   generator, `cargo run --release -p xtask -- loadtest --clients 8 --ops
   200`, on an idle machine with the production configuration. p99 is
   taken over all client samples; RSS is the daemon's resident size after
   the run.
3. **App cold start and footprint** (`app_cold_launch_ms`, `app_footprint_mb`,
   `app_idle_cpu_percent`): the standalone app measured by
   `scripts/measure-app-metrics.sh` (`app_cold_launch_ms` is the
   `App.init` → menu-bar-startup-complete window; the footprint row is
   `vmmap` Physical footprint; idle CPU is a 20 s `ps` CPU-time delta).
4. **Long-run rows** (`daemon_idle_cpu_percent`, `wakeups_per_second`):
   the M28 soak rig's idle sampling over a 72 h run with the production
   repository and tab load (50 repos, 20 tabs).
5. **Suite benches** (`repo_scan_5000_dirs_warm_ms`,
   `stream_hash_256mb_ms`, `apply_10k_files_ms`, `patch_500_hunks_ms`,
   `storage_plan_1k_items_ms`, `content_script_ms_per_mutation`): the
   named criterion bench, release build, median of the criterion samples.
6. **Rows without an instrument** (`notification_visible_tab_p95_ms`,
   `app_popover_open_ms`): measured by hand with the step-timed
   Instruments trace — the page-state-change event to the posted
   notification (p95 over 20 turns), and the keyboard open of the menu-bar
   popover (median of 20 opens). The gate records these runs like any
   other; a procedure that can be automated later replaces step 6 without
   changing the ledger.

A dash (`—`) is a pair nobody has measured yet. The page is certified
only once every cell carries a number within budget; until then the status
line reads *collecting*.";

/// A2 — the public performance page, rendered from the budgets file and
/// the ledger. The output is a pure function of its inputs (no clock), so
/// the drift pin is byte-for-byte.
#[must_use]
pub fn render_page(budgets: &Budgets, ledger: &Ledger) -> String {
    let columns: Vec<(MachineClass, &Machine)> = MachineClass::ALL
        .iter()
        .filter_map(|class| {
            ledger
                .machine
                .iter()
                .find(|machine| machine.class == *class)
                .map(|machine| (*class, machine))
        })
        .collect();
    let mut page = String::new();
    page.push_str("# Performance\n\n");
    page.push_str(
        "ContextBraid's performance budgets and the numbers measured on the\n\
         M164 reference machines (M-series base, M-series Pro, Intel). A cell\n\
         within budget is the measurement; a regression is marked `✗`; a dash\n\
         is unmeasured. Targets are the ROADMAP §6 numbers.\n\n",
    );
    page.push_str(&format!(
        "**Status:** {} — {} reference machines, {} measurements.\n\n",
        if ledger.certified {
            "certified"
        } else {
            "collecting"
        },
        ledger.machine.len(),
        ledger.run.len()
    ));
    let mut cells: BTreeMap<(String, String), f64> = BTreeMap::new();
    for run in &ledger.run {
        cells
            .entry((run.machine.clone(), run.row.clone()))
            .or_insert(run.value);
    }
    page.push_str("| Budget row | Target |");
    for (class, machine) in &columns {
        page.push_str(&format!(" {} (`{}`) |", class.name(), machine.id));
    }
    page.push('\n');
    page.push_str("|---|---|");
    page.push_str(&"---|".repeat(columns.len()));
    page.push('\n');
    for (name, budget) in &budgets.rows {
        let limit = budget.limit;
        page.push_str(&format!("| `{name}` | {limit:.3} |"));
        for (_, machine) in &columns {
            match cells.get(&(machine.id.clone(), name.clone())) {
                Some(value) if *value > budget.limit * (1.0 + budget.tolerance) => {
                    page.push_str(&format!(" {value:.3} ✗ |"));
                }
                Some(value) => page.push_str(&format!(" {value:.3} |")),
                None => page.push_str(" — |"),
            }
        }
        page.push('\n');
    }
    page.push('\n');
    page.push_str(METHOD_TEXT);
    page.push('\n');
    page
}

/// A2 — the committed page must be the one the budgets and the ledger
/// render.
///
/// # Errors
///
/// Returns an error when the committed text differs from a fresh render.
pub fn verify_page(committed: &str, budgets: &Budgets, ledger: &Ledger) -> Result<()> {
    let rendered = render_page(budgets, ledger);
    if committed.trim_end() == rendered.trim_end() {
        return Ok(());
    }
    bail!(
        "{PAGE} is not the page the ledger renders — regenerate it with \
         `cargo run -p xtask -- perf-certify --write-page` (A2)"
    );
}

/// The CI gate: T1 + A1 at today's clock plus the A2 page pin.
///
/// # Errors
///
/// Returns an error when the certification does not pass or the page
/// drifted.
pub fn check_certification(root: &Path) -> Result<CertificationReport> {
    let budgets = crate::budgets::load_budgets(root)?;
    let ledger = load_ledger(root)?;
    let report = certify(&budgets, &ledger, Day::today()?);
    if !report.passes() {
        bail!(
            "performance certification failed:\n  {}",
            report.failures().join("\n  ")
        );
    }
    let page = fs::read_to_string(root.join(PAGE)).with_context(|| format!("reading {PAGE}"))?;
    verify_page(&page, &budgets, &ledger)?;
    Ok(report)
}

/// The repo root the verb and the example operate on.
///
/// # Errors
///
/// Returns an error when the xtask manifest has no parent directory.
pub fn repo_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("the xtask manifest has no parent directory")
}

/// The `perf-certify` verb: `--check` (the CI gate), `--write-page`
/// (regenerate `docs/performance.md`), or no flag (the verdict, printed
/// row by row).
///
/// # Errors
///
/// Returns the gate's error when the committed ledger does not pass.
pub fn run_perf_certification_cli(args: &[String]) -> Result<()> {
    let root = repo_root()?;
    let check = args.iter().any(|arg| arg == "--check");
    let write = args.iter().any(|arg| arg == "--write-page");
    for arg in args {
        if !matches!(arg.as_str(), "--check" | "--write-page") {
            bail!("unknown perf-certify flag `{arg}` (supported: --check, --write-page)");
        }
    }
    let budgets = crate::budgets::load_budgets(&root)?;
    let ledger = load_ledger(&root)?;
    let today = Day::today()?;
    let report = certify(&budgets, &ledger, today);
    if write {
        fs::write(root.join(PAGE), render_page(&budgets, &ledger))
            .with_context(|| format!("writing {PAGE}"))?;
        println!("wrote {PAGE}");
        if !check {
            return Ok(());
        }
    }
    for machine in &ledger.machine {
        println!(
            "{} [{:>13}] {} — {}",
            machine.id,
            machine.class.name(),
            machine.model,
            machine.os
        );
    }
    let mut by_machine: BTreeMap<&str, Vec<&Run>> = BTreeMap::new();
    for run in &ledger.run {
        by_machine
            .entry(run.machine.as_str())
            .or_default()
            .push(run);
    }
    for (machine, runs) in &by_machine {
        for run in runs {
            println!(
                "run   {machine}/{}: {} ({})",
                run.row, run.value, run.measured_on
            );
        }
    }
    for failure in report.failures() {
        println!("FAIL  {failure}");
    }
    println!(
        "perf-certify: {} reference machines, {} measurements, ledger {} — verdict {}",
        report.machines,
        report.runs,
        if report.certified {
            "certified"
        } else {
            "collecting"
        },
        if report.passes() { "PASS" } else { "FAIL" }
    );
    if !check {
        return Ok(());
    }
    if !report.passes() {
        bail!(
            "performance certification failed:\n  {}",
            report.failures().join("\n  ")
        );
    }
    let page = fs::read_to_string(root.join(PAGE)).with_context(|| format!("reading {PAGE}"))?;
    verify_page(&page, &budgets, &ledger)?;
    println!(
        "perf-certify check ok: every recorded run is within budget on every reference machine (A1) and {PAGE} is fresh (A2)"
    );
    Ok(())
}
