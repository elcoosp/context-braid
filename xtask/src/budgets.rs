//! The budgets gate (M27, `docs/milestones/M27.md`): "Define numeric
//! performance budgets and fail CI when they regress."
//!
//! - **M27 A1** — "Budgets file exists and is enforced on PRs touching hot
//!   paths." Enforced by `cargo run -p xtask -- budgets --check` against the
//!   metrics the `loadtest` subcommand records, with the plan's ±10 %
//!   tolerance.
//! - **M27 A3** — "Baseline numbers are recorded for v0.5 and referenced by
//!   later milestones." `perf/budgets.toml` carries the ROADMAP §6 targets
//!   plus the recorded v0.5 baselines.
//! - **M128 T1/A1** (`docs/milestones/M128.md`) — "Budgets are recorded in
//!   `perf/budgets.toml` and enforced in CI on a pinned runner." The file
//!   gained the `app` suite (the native app's launch/footprint/idle-CPU/popover
//!   rows); `cargo run -p xtask -- budgets --check-app` enforces it against
//!   `perf/last-appmetrics.json`, the report `scripts/measure-app-metrics.sh`
//!   writes from a standalone app launch on the pinned `macos-15` CI
//!   runner. Each suite gates on its own runner class: the daemon gate
//!   never sees app rows and the app gate never sees daemon rows.
//! - **M128 T2** — "document budget exceptions with owners": a row that
//!   must exceed its budget temporarily carries an `[exceptions.<row>]`
//!   entry (`owner`, `reason`, `until` date). The gate reports the
//!   exception instead of failing while `until` is in the future and fails
//!   naming the owner once it expires. An exception never covers a missing
//!   measurement — an unmeasured row is a broken pipeline, not a budget
//!   exception.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The runner class a budget row belongs to (M128 T1: "Budgets are recorded
/// in `perf/budgets.toml` and enforced in CI on a pinned runner" — budgets
/// are per runner class, so each suite is gated by its own CI job and
/// report file).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Suite {
    /// Daemon metrics from the M27 loadtest (`perf/last-loadtest.json`,
    /// Linux runner class) — the default, so every pre-M128 row stays in
    /// the daemon gate unchanged.
    #[default]
    Daemon,
    /// Native app metrics from the standalone measurement script
    /// (`perf/last-appmetrics.json`, pinned `macos-15` runner class).
    App,
}

/// M128 T2: a documented, owned, expiring exception to one budget row.
#[derive(Debug, Clone, Deserialize)]
pub struct Exception {
    /// Who owns the exception (a handle the gate names on expiry).
    pub owner: String,
    /// Why the row exceeds its budget for now.
    pub reason: String,
    /// The ISO `YYYY-MM-DD` date the exception expires on — inclusive
    /// (the gate still honors it on that date, fails the day after).
    pub until: String,
}

impl Exception {
    /// `true` while the exception may be honored: owner and reason are
    /// documented and `until` has not passed.
    fn is_valid(&self, today: (i64, u32, u32)) -> bool {
        if self.owner.trim().is_empty() || self.reason.trim().is_empty() {
            return false;
        }
        match parse_iso_date(&self.until) {
            Some(until) => until >= today,
            None => false,
        }
    }
}

/// Parses an ISO `YYYY-MM-DD` date into `(year, month, day)`.
fn parse_iso_date(raw: &str) -> Option<(i64, u32, u32)> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    let month: u32 = parts[1].parse().ok()?;
    let day: u32 = parts[2].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

/// Today as `(year, month, day)` from the system clock (UTC days).
fn today_tuple() -> (i64, u32, u32) {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0i64, |d| d.as_secs().cast_signed() / 86_400);
    // Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// One budget row of `perf/budgets.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct Budget {
    /// The ROADMAP §6 / recorded target this metric must not exceed (times
    /// the gate tolerance). Serialized as `budget` in `perf/budgets.toml`.
    #[serde(rename = "budget")]
    pub limit: f64,
    /// ±10 % tolerance on a pinned runner class (M27 T3); any value is
    /// accepted so later rows can tighten it per metric.
    #[serde(default = "default_tolerance")]
    pub tolerance: f64,
    /// `false` for metrics whose enforcement lands with a later milestone
    /// or an audit (M128 popover: accessibility-trusted runner; energy: the
    /// M128 T3 Instruments audit) — the number is recorded, not gated.
    #[serde(default = "default_true")]
    pub enforce: bool,
    /// Where the number comes from / when it was recorded.
    #[serde(default)]
    pub baseline: Option<String>,
    /// The runner class the row is gated on (M128 T1/A1): `daemon` (the
    /// default) rides `budgets --check` against the loadtest report, `app`
    /// rides `budgets --check-app` against the app metrics report.
    #[serde(default)]
    pub suite: Suite,
}

fn default_tolerance() -> f64 {
    0.10
}

fn default_true() -> bool {
    true
}

/// The parsed `[budgets.*]` table. The field is `rows` in code (the
/// `Budgets.budgets` name the TOML table implies trips
/// `clippy::struct_field_names` since the M128 exceptions table joined);
/// the serde rename keeps the file contract `[budgets.*]` untouched.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Budgets {
    #[serde(rename = "budgets")]
    pub rows: std::collections::BTreeMap<String, Budget>,
    /// M32 T4 (`docs/milestones/M32.md`): "Record the baseline performance
    /// budget file and freeze it for Phase B comparisons." `frozen = true`
    /// turns the file into a recorded-baseline contract — the gate refuses
    /// a frozen file while any row lacks its `baseline` provenance, so the
    /// Phase B comparison always has a measured reference point.
    #[serde(default)]
    pub frozen: bool,
    /// M128 T2: the `[exceptions.<row>]` table — documented, owned,
    /// expiring exceptions the gate honors while `until` is in the future.
    #[serde(default)]
    pub exceptions: std::collections::BTreeMap<String, Exception>,
}

/// The metrics a gate run checks, from the suite's report file
/// (`perf/last-loadtest.json` for the daemon suite, `perf/last-appmetrics.json`
/// for the app suite).
#[derive(Debug, Clone, Deserialize)]
pub struct Metrics {
    /// One measured metric per budget row: `dashboard_get_p99_ms`,
    /// `sync_tabs_ack_p99_ms`, `daemon_rss_mb` (daemon suite);
    /// `app_cold_launch_ms`, `app_footprint_mb`, `app_idle_cpu_percent` (app suite).
    pub metrics: std::collections::BTreeMap<String, f64>,
    /// Runner class the numbers were captured on (budgets are per class).
    #[serde(default)]
    pub runner: Option<String>,
}

/// Loads `perf/budgets.toml` (M27 A1: the file exists and parses).
///
/// # Errors
///
/// Fails when the file is missing or does not parse.
pub fn load_budgets(repo_root: &Path) -> Result<Budgets> {
    let path = repo_root.join("perf/budgets.toml");
    let raw =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("parsing {}", path.display()))
}

/// Loads the recorded metrics file.
///
/// # Errors
///
/// Fails when the file is missing or does not parse.
pub fn load_metrics(path: &Path) -> Result<Metrics> {
    let raw =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))
}

/// The outcome for one budget row.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Measured value within budget × (1 + tolerance).
    Pass,
    /// Row recorded but not gated yet (later milestone owns enforcement).
    NotEnforced,
    /// Row has no measurement — the gate cannot verify it.
    Missing,
    /// Measured value exceeded the tolerated budget.
    Exceeded { budget: f64, measured: f64 },
}

/// Checks one measured metric against its budget (M27 T3: fail on regression
/// beyond the ±10 % tolerance).
#[must_use]
pub fn check_row(budget: &Budget, measured: Option<f64>) -> Verdict {
    if !budget.enforce {
        return Verdict::NotEnforced;
    }
    let Some(measured) = measured else {
        return Verdict::Missing;
    };
    let limit = budget.limit * (1.0 + budget.tolerance);
    if measured <= limit && measured >= 0.0 {
        Verdict::Pass
    } else {
        Verdict::Exceeded {
            budget: budget.limit,
            measured,
        }
    }
}

/// Collects the per-row verdicts for one suite without deciding the gate.
/// The suite filter is the M128 T1 runner-class contract: the daemon gate
/// (`budgets --check`) only ever sees `suite = daemon` rows, the app gate
/// (`budgets --check-app`) only `suite = app` rows — an app row can never
/// fail the Linux loadtest leg with a missing measurement and a daemon row
/// can never fail the macOS app leg.
#[must_use]
pub fn verdicts_for_suite(
    budgets: &Budgets,
    metrics: &Metrics,
    suite: Suite,
) -> Vec<(String, Verdict)> {
    budgets
        .rows
        .iter()
        .filter(|(_, budget)| budget.suite == suite)
        .map(|(name, budget)| {
            let verdict = check_row(budget, metrics.metrics.get(name).copied());
            (name.clone(), verdict)
        })
        .collect()
}

/// Runs one suite's gate: every enforced row of that suite must have a
/// passing measurement, and an exceeded row is only excused by a valid,
/// unexpired `[exceptions.<row>]` entry (M128 T2). Returns the per-row
/// verdicts for reporting.
///
/// # Errors
///
/// Fails when any enforced row of the suite is `Exceeded` (without a valid
/// exception, or with an expired/undocumented one) or `Missing` (A1: the
/// gate fails CI on regression).
pub fn run_suite_gate(
    budgets: &Budgets,
    metrics: &Metrics,
    suite: Suite,
) -> Result<Vec<(String, Verdict)>> {
    let today = today_tuple();
    let verdicts: Vec<(String, Verdict)> = verdicts_for_suite(budgets, metrics, suite);
    let mut failures: Vec<String> = verdicts
        .iter()
        .filter_map(|(name, verdict)| match verdict {
            Verdict::Exceeded { budget, measured } => match budgets.exceptions.get(name) {
                Some(exc) if exc.is_valid(today) => None,
                // An expired or undocumented exception still names its
                // owner in the failure (M128 T2: exceptions have owners,
                // so the review lands with a person).
                Some(exc) => Some(format!(
                    "{name}: measured {measured} exceeds budget {budget} (+tolerance) — \
                     exception by {} expired or undocumented (until `{}`, reason: {})",
                    exc.owner, exc.until, exc.reason
                )),
                None => Some(format!(
                    "{name}: measured {measured} exceeds budget {budget} (+tolerance)"
                )),
            },
            Verdict::Missing => Some(format!("{name}: no measurement recorded")),
            _ => None,
        })
        .collect();
    // M32 T4: a frozen budgets file is a recorded-baseline file. Every row
    // must cite where its baseline number comes from — a frozen row without
    // a baseline is not comparable, so the Phase B reference would be a
    // number nobody measured. The check stays file-global: both gates carry
    // the same freeze contract.
    if budgets.frozen {
        for (name, budget) in &budgets.rows {
            if budget
                .baseline
                .as_deref()
                .is_none_or(|baseline| baseline.trim().is_empty())
            {
                failures.push(format!(
                    "{name}: frozen file (M32 T4) requires a non-empty `baseline` on every row"
                ));
            }
        }
    }
    if !failures.is_empty() {
        bail!("budget gate failed (M27 A1):\n  {}", failures.join("\n  "));
    }
    Ok(verdicts)
}

/// Runs the daemon suite's gate (M27 A1 — `budgets --check`): every
/// enforced daemon row must have a passing measurement, and an exceeded row
/// is only excused by a valid, unexpired `[exceptions.<row>]` entry (M128
/// T2).
///
/// # Errors
///
/// Fails when any enforced daemon row is `Exceeded` (without a valid
/// exception) or `Missing`.
pub fn run_gate(budgets: &Budgets, metrics: &Metrics) -> Result<Vec<(String, Verdict)>> {
    run_suite_gate(budgets, metrics, Suite::Daemon)
}

/// CLI entry: `cargo run -p xtask -- budgets --check [--metrics <path>]`
/// gates the daemon suite against the loadtest report (default
/// `perf/last-loadtest.json`), and `cargo run -p xtask -- budgets
/// --check-app [--metrics <path>]` gates the app suite against the
/// standalone measurement report (default `perf/last-appmetrics.json` —
/// M128 T1/A1).
///
/// # Errors
///
/// Fails (exit 1) when any enforced budget of the selected suite is
/// exceeded (without a valid exception) or unmeasured — the M27 A1 / M128
/// A1 CI gates.
pub fn run_budgets_cli(args: &[String]) -> Result<()> {
    let mut check: Option<Suite> = None;
    let mut metrics_path = PathBuf::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--check" => check = Some(Suite::Daemon),
            "--check-app" => check = Some(Suite::App),
            "--metrics" => {
                metrics_path = PathBuf::from(rest.next().context("--metrics needs a path")?);
            }
            other => {
                bail!("unknown budgets flag `{other}` (supported: --check, --check-app, --metrics)")
            }
        }
    }
    let Some(suite) = check else {
        println!("budgets: nothing to do (pass --check or --check-app; accepted flags: --metrics)");
        return Ok(());
    };
    if metrics_path.as_os_str().is_empty() {
        metrics_path = PathBuf::from(match suite {
            Suite::Daemon => "perf/last-loadtest.json",
            Suite::App => "perf/last-appmetrics.json",
        });
    }
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask manifest has no parent")?
        .to_path_buf();
    let metrics_file = if metrics_path.is_absolute() {
        metrics_path
    } else {
        repo_root.join(&metrics_path)
    };
    let budgets = load_budgets(&repo_root)?;
    let metrics = load_metrics(&metrics_file)?;
    let verdicts = match suite {
        Suite::Daemon => run_gate(&budgets, &metrics)?,
        Suite::App => run_suite_gate(&budgets, &metrics, suite)?,
    };
    let today = today_tuple();
    for (name, verdict) in &verdicts {
        let budget = &budgets.rows[name];
        match verdict {
            Verdict::Pass => println!(
                "ok    {name}: within {:.3} (+{:.0}%){}",
                budget.limit,
                budget.tolerance * 100.0,
                budget
                    .baseline
                    .as_deref()
                    .map_or_else(String::new, |b| format!(" (baseline: {b})"))
            ),
            Verdict::NotEnforced => println!("rec   {name}: recorded, not enforced yet"),
            // M128 T2: an exceeded row behind a valid exception reports
            // instead of failing — the run_suite_gate decision already
            // accepted it.
            Verdict::Exceeded { budget, measured } => {
                let exc = budgets.exceptions.get(name);
                if let Some(exc) = exc.filter(|exc| exc.is_valid(today)) {
                    println!(
                        "exc   {name}: {measured} > {budget} — exception by {} until {}: {}",
                        exc.owner, exc.until, exc.reason
                    );
                } else {
                    println!("FAIL  {name}: {measured} > {budget}");
                }
            }
            Verdict::Missing => println!("MISS  {name}: no measurement"),
        }
    }
    if budgets.frozen {
        println!(
            "budgets: file is frozen for Phase B comparisons (M32 T4) — every row carries its baseline provenance"
        );
    }
    match suite {
        Suite::Daemon => println!(
            "budgets check ok: every enforced daemon budget holds within tolerance (M27 A1)"
        ),
        Suite::App => println!(
            "app budgets check ok: every enforced app budget holds within tolerance (M128 A1)"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M27 A1, pinning the plan line: "Budgets file exists and is enforced"
    /// — the file is present at `perf/budgets.toml` and parses into rows.
    #[test]
    fn budgets_file_exists_and_parses() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .ok_or_else(|| anyhow::anyhow!("no parent"))?;
        let budgets = load_budgets(root)?;
        for required in [
            "dashboard_get_p99_ms",
            "sync_tabs_ack_p99_ms",
            "daemon_rss_mb",
        ] {
            assert!(
                budgets.rows.contains_key(required),
                "budget row missing: {required}"
            );
        }
        Ok(())
    }

    /// M27 T3: the gate passes within the ±10 % tolerance and fails beyond
    /// it — the exact enforcement shape the plan pins.
    #[test]
    fn gate_passes_within_tolerance_and_fails_beyond() -> Result<()> {
        let parsed: Budgets =
            toml::from_str("[budgets.dashboard_get_p99_ms]\nbudget = 1.0\ntolerance = 0.10\n")?;
        let ok = Metrics {
            metrics: [("dashboard_get_p99_ms".to_string(), 1.09)]
                .into_iter()
                .collect(),
            runner: None,
        };
        assert!(run_gate(&parsed, &ok).is_ok(), "1.09 ≤ 1.1 passes");
        let too_much = Metrics {
            metrics: [("dashboard_get_p99_ms".to_string(), 1.11)]
                .into_iter()
                .collect(),
            runner: None,
        };
        assert!(run_gate(&parsed, &too_much).is_err(), "1.11 > 1.1 fails");
        Ok(())
    }

    /// A missing measurement fails the gate for enforced rows but not for
    /// record-only rows (M28/M128 own those).
    #[test]
    fn missing_measurements_fail_only_enforced_rows() -> Result<()> {
        let parsed: Budgets = toml::from_str(
            "[budgets.dashboard_get_p99_ms]\nbudget = 1.0\n[budgets.content_script_ms_per_mutation]\nbudget = 1.0\nenforce = false\n",
        )?;
        let empty = Metrics {
            metrics: std::collections::BTreeMap::new(),
            runner: None,
        };
        let verdicts = verdicts_for_suite(&parsed, &empty, Suite::Daemon);
        assert_eq!(verdicts.len(), 2);
        let by_name = |name: &str| {
            verdicts
                .iter()
                .find(|(row, _)| row == name)
                .map(|(_, verdict)| verdict.clone())
        };
        assert_eq!(by_name("dashboard_get_p99_ms"), Some(Verdict::Missing));
        assert_eq!(
            by_name("content_script_ms_per_mutation"),
            Some(Verdict::NotEnforced)
        );
        Ok(())
    }

    /// M32 T4 (`docs/milestones/M32.md`): "Record the baseline performance
    /// budget file and freeze it for Phase B comparisons." A frozen file is
    /// a *recorded-baseline* file: `frozen = true` fails the gate while any
    /// row still lacks its `baseline` provenance, so Phase B can never
    /// inherit a budget nobody measured. The plan line the test pins:
    ///
    /// > "Record the baseline performance budget file and freeze it for
    /// > Phase B comparisons."
    #[test]
    fn frozen_file_requires_a_baseline_on_every_row() -> Result<()> {
        let metrics = Metrics {
            metrics: [("dashboard_get_p99_ms".to_string(), 0.5)]
                .into_iter()
                .collect(),
            runner: None,
        };
        let missing_baseline: Budgets =
            toml::from_str("frozen = true\n[budgets.dashboard_get_p99_ms]\nbudget = 1.0\n")?;
        let err = run_gate(&missing_baseline, &metrics)
            .expect_err("a frozen row without a baseline is not comparable");
        assert!(
            err.to_string().contains("M32 T4"),
            "the failure names the freeze rule: {err:#}"
        );
        let recorded: Budgets = toml::from_str(
            "frozen = true\n[budgets.dashboard_get_p99_ms]\nbudget = 1.0\nbaseline = \"v0.5 recorded 0.0998 ms\"\n",
        )?;
        assert!(
            run_gate(&recorded, &metrics).is_ok(),
            "a frozen file whose rows all carry baselines passes"
        );
        Ok(())
    }

    /// Regression guard for the freeze rule: an *unfrozen* file keeps the
    /// M27 behavior — rows without baselines are legal there (M27 recorded
    /// the targets before the measurements existed).
    #[test]
    fn unfrozen_file_allows_rows_without_baselines() -> Result<()> {
        let parsed: Budgets = toml::from_str("[budgets.dashboard_get_p99_ms]\nbudget = 1.0\n")?;
        assert!(!parsed.frozen, "frozen defaults to false");
        let metrics = Metrics {
            metrics: [("dashboard_get_p99_ms".to_string(), 0.5)]
                .into_iter()
                .collect(),
            runner: None,
        };
        assert!(run_gate(&parsed, &metrics).is_ok());
        Ok(())
    }

    /// M128 T1/A1, pinning the plan line: "Budgets are recorded in
    /// `perf/budgets.toml` and enforced in CI on a pinned runner." The
    /// four app rows exist with the `app` suite and carry exactly the
    /// budgets the plan pins — M128 T1: "CI gates against budgets (idle
    /// CPU < 0.3 %, app footprint < 80 MB, cold launch < 500 ms, popover open
    /// < 100 ms)" (the ROADMAP §6 app rows) — and the popover row is
    /// recorded-only until an accessibility-trusted runner measures it.
    #[test]
    fn m128_app_rows_are_recorded_with_the_app_suite() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .ok_or_else(|| anyhow::anyhow!("no parent"))?;
        let budgets = load_budgets(root)?;
        let expected: &[(&str, f64)] = &[
            ("app_cold_launch_ms", 500.0),
            ("app_footprint_mb", 80.0),
            ("app_idle_cpu_percent", 0.3),
            ("app_popover_open_ms", 100.0),
        ];
        for (name, limit) in expected {
            let row = budgets
                .rows
                .get(*name)
                .ok_or_else(|| anyhow::anyhow!("M128 app budget row missing: {name}"))?;
            assert_eq!(row.suite, Suite::App, "{name} must gate on the app suite");
            assert_eq!(row.limit, *limit, "{name} budget must pin the plan target");
            assert!(
                row.baseline
                    .as_deref()
                    .is_some_and(|b| !b.trim().is_empty()),
                "{name}: the frozen file (M32 T4) requires baseline provenance"
            );
        }
        assert!(
            !budgets.rows["app_popover_open_ms"].enforce,
            "popover stays recorded-not-enforced until a trusted runner measures it"
        );
        for name in [
            "app_cold_launch_ms",
            "app_footprint_mb",
            "app_idle_cpu_percent",
        ] {
            assert!(
                budgets.rows[name].enforce,
                "{name} is enforced in CI on the pinned runner (M128 A1)"
            );
        }
        Ok(())
    }

    /// M128 T1/A1, pinning the runner-class contract: the app gate enforces
    /// the app suite (an exceeded app row fails, a row within the ±10 %
    /// tolerance passes) and never sees daemon rows, while the daemon gate
    /// ignores the app suite — a missing app measurement must not fail the
    /// Linux loadtest leg and vice versa.
    #[test]
    fn app_gate_enforces_app_rows_and_each_suite_ignores_the_other() -> Result<()> {
        let parsed: Budgets = toml::from_str(
            "frozen = true\n\
             [budgets.app_footprint_mb]\nsuite = \"app\"\nbudget = 80.0\nbaseline = \"ROADMAP §6 target\"\n\
             [budgets.dashboard_get_p99_ms]\nbudget = 1.0\nbaseline = \"v0.5 recorded\"\n",
        )?;
        let report = |rss: f64, dashboard: f64| Metrics {
            metrics: [
                ("app_footprint_mb".to_string(), rss),
                ("dashboard_get_p99_ms".to_string(), dashboard),
            ]
            .into_iter()
            .collect(),
            runner: Some("macos-15-github-hosted".to_string()),
        };
        // The app gate: within budget → ok; beyond budget → fail.
        assert!(run_suite_gate(&parsed, &report(72.0, 0.9), Suite::App).is_ok());
        let exceeded = run_suite_gate(&parsed, &report(96.0, 0.9), Suite::App)
            .expect_err("96 MB > 80 MB (+10 %) must fail the app gate");
        assert!(
            exceeded.to_string().contains("app_footprint_mb"),
            "{exceeded:#}"
        );
        // The app gate ignores daemon rows: no dashboard measurement at all
        // still passes it (the suite filter, not the absence, decides).
        let app_only = Metrics {
            metrics: [("app_footprint_mb".to_string(), 72.0)]
                .into_iter()
                .collect(),
            runner: None,
        };
        assert!(run_suite_gate(&parsed, &app_only, Suite::App).is_ok());
        // The daemon gate ignores app rows: the M128 rows ride their own
        // macOS leg, never the Linux loadtest leg.
        assert!(run_gate(&parsed, &report(96.0, 0.9)).is_ok());
        Ok(())
    }

    /// M128 T2, pinning the plan line: "document budget exceptions with
    /// owners" — an exceeded row behind a valid `[exceptions.<row>]` entry
    /// (`owner`, `reason`, future `until`) is reported, not fatal; the same
    /// row fails once the exception expired or when owner/reason are
    /// undocumented.
    #[test]
    fn exception_excuses_a_row_only_while_documented_and_unexpired() -> Result<()> {
        let parsed: Budgets = toml::from_str(
            "[budgets.app_footprint_mb]\nsuite = \"app\"\nbudget = 80.0\n\
             [exceptions.app_footprint_mb]\nowner = \"@perf-owner\"\nreason = \"M140 overlay regression, fix in flight\"\nuntil = \"2999-12-31\"\n",
        )?;
        let exceeded = Metrics {
            metrics: [("app_footprint_mb".to_string(), 96.0)]
                .into_iter()
                .collect(),
            runner: None,
        };
        assert!(
            run_suite_gate(&parsed, &exceeded, Suite::App).is_ok(),
            "a valid exception is honored while `until` is in the future"
        );
        let expired: Budgets = toml::from_str(
            "[budgets.app_footprint_mb]\nsuite = \"app\"\nbudget = 80.0\n\
             [exceptions.app_footprint_mb]\nowner = \"@perf-owner\"\nreason = \"M140 overlay regression, fix in flight\"\nuntil = \"2020-01-01\"\n",
        )?;
        let err = run_suite_gate(&expired, &exceeded, Suite::App)
            .expect_err("an expired exception fails the gate");
        assert!(
            err.to_string().contains("@perf-owner"),
            "the failure names the owner (M128 T2): {err:#}"
        );
        let undocumented: Budgets = toml::from_str(
            "[budgets.app_footprint_mb]\nsuite = \"app\"\nbudget = 80.0\n\
             [exceptions.app_footprint_mb]\nowner = \"\"\nreason = \"\"\nuntil = \"2999-12-31\"\n",
        )?;
        assert!(
            run_suite_gate(&undocumented, &exceeded, Suite::App).is_err(),
            "an exception without owner and reason is not documented"
        );
        Ok(())
    }

    /// M128 T2 guard: an exception never covers a missing measurement — an
    /// unmeasured row is a broken pipeline, not a budget exception.
    #[test]
    fn exception_does_not_cover_a_missing_measurement() -> Result<()> {
        let parsed: Budgets = toml::from_str(
            "[budgets.app_footprint_mb]\nsuite = \"app\"\nbudget = 80.0\n\
             [exceptions.app_footprint_mb]\nowner = \"@perf-owner\"\nreason = \"fix in flight\"\nuntil = \"2999-12-31\"\n",
        )?;
        let empty = Metrics {
            metrics: std::collections::BTreeMap::new(),
            runner: None,
        };
        let err = run_suite_gate(&parsed, &empty, Suite::App)
            .expect_err("a missing measurement fails even behind an exception");
        assert!(err.to_string().contains("no measurement"), "{err:#}");
        Ok(())
    }

    /// The ISO date parser behind the `until` field: exact calendar dates
    /// parse, garbage and out-of-range fields do not (an unparseable
    /// `until` can never excuse a failure).
    #[test]
    fn parse_iso_date_accepts_only_real_dates() {
        assert_eq!(parse_iso_date("2026-12-25"), Some((2026, 12, 25)));
        assert_eq!(parse_iso_date(" 2026-1-9 "), Some((2026, 1, 9)));
        assert_eq!(parse_iso_date("2026-13-01"), None);
        assert_eq!(parse_iso_date("2026-00-10"), None);
        assert_eq!(parse_iso_date("2026-12-00"), None);
        assert_eq!(parse_iso_date("2026/12/25"), None);
        assert_eq!(parse_iso_date("tomorrow"), None);
        let (year, month, day) = today_tuple();
        assert!(
            year >= 2026,
            "today parses to a sane civil date: {year}-{month}-{day}"
        );
    }
}
