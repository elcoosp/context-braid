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

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};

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
    /// (M28 soak rig, M128 UI budgets) — the number is recorded, not gated.
    #[serde(default = "default_true")]
    pub enforce: bool,
    /// Where the number comes from / when it was recorded.
    #[serde(default)]
    pub baseline: Option<String>,
}

fn default_tolerance() -> f64 {
    0.10
}

fn default_true() -> bool {
    true
}

/// The parsed `[budgets.*]` table.
#[derive(Debug, Clone, Deserialize)]
pub struct Budgets {
    pub budgets: std::collections::BTreeMap<String, Budget>,
    /// M32 T4 (`docs/milestones/M32.md`): "Record the baseline performance
    /// budget file and freeze it for Phase B comparisons." `frozen = true`
    /// turns the file into a recorded-baseline contract — the gate refuses
    /// a frozen file while any row lacks its `baseline` provenance, so the
    /// Phase B comparison always has a measured reference point.
    #[serde(default)]
    pub frozen: bool,
}

/// The metrics the loadtest records (`perf/last-loadtest.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct Metrics {
    /// One measured metric per budget row: `dashboard_get_p99_ms`,
    /// `sync_tabs_ack_p99_ms`, `daemon_rss_mb`.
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

/// Collects the per-row verdicts without deciding the gate.
#[must_use]
pub fn verdicts(budgets: &Budgets, metrics: &Metrics) -> Vec<(String, Verdict)> {
    budgets
        .budgets
        .iter()
        .map(|(name, budget)| {
            let verdict = check_row(budget, metrics.metrics.get(name).copied());
            (name.clone(), verdict)
        })
        .collect()
}

/// Runs the whole gate: every enforced budget must have a passing
/// measurement. Returns the per-row verdicts for reporting.
///
/// # Errors
///
/// Fails when any enforced row is `Exceeded` or `Missing` (A1: the gate
/// fails CI on regression).
pub fn run_gate(budgets: &Budgets, metrics: &Metrics) -> Result<Vec<(String, Verdict)>> {
    let verdicts: Vec<(String, Verdict)> = verdicts(budgets, metrics);
    let mut failures: Vec<String> = verdicts
        .iter()
        .filter_map(|(name, verdict)| match verdict {
            Verdict::Exceeded { budget, measured } => Some(format!(
                "{name}: measured {measured} exceeds budget {budget} (+tolerance)"
            )),
            Verdict::Missing => Some(format!("{name}: no measurement recorded")),
            _ => None,
        })
        .collect();
    // M32 T4: a frozen budgets file is a recorded-baseline file. Every row
    // must cite where its baseline number comes from — a frozen row without
    // a baseline is not comparable, so the Phase B reference would be a
    // number nobody measured.
    if budgets.frozen {
        for (name, budget) in &budgets.budgets {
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

/// CLI entry: `cargo run -p xtask -- budgets --check [--metrics <path>]`.
/// The metrics file comes from `loadtest` (default `perf/last-loadtest.json`
/// at the repo root).
///
/// # Errors
///
/// Fails (exit 1) when any enforced budget is exceeded or unmeasured —
/// the M27 A1 CI gate.
pub fn run_budgets_cli(args: &[String]) -> Result<()> {
    let mut check = false;
    let mut metrics_path = PathBuf::from("perf/last-loadtest.json");
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--metrics" => {
                metrics_path = PathBuf::from(rest.next().context("--metrics needs a path")?);
            }
            other => bail!("unknown budgets flag `{other}` (supported: --check, --metrics)"),
        }
    }
    if !check {
        println!("budgets: nothing to do (pass --check; accepted flags: --metrics)");
        return Ok(());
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
    let verdicts = run_gate(&budgets, &metrics)?;
    for (name, verdict) in &verdicts {
        let budget = &budgets.budgets[name];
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
            Verdict::Missing => println!("MISS  {name}: no measurement"),
            Verdict::Exceeded { budget, measured } => {
                println!("FAIL  {name}: {measured} > {budget}");
            }
        }
    }
    if budgets.frozen {
        println!(
            "budgets: file is frozen for Phase B comparisons (M32 T4) — every row carries its baseline provenance"
        );
    }
    println!("budgets check ok: every enforced budget holds within tolerance (M27 A1)");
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
                budgets.budgets.contains_key(required),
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
        let verdicts = verdicts(&parsed, &empty);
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
}
