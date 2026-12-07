//! `xtask soak` / `xtask chaos` — the M28 rig commands
//! (`docs/milestones/M28.md`).
//!
//! - `cargo run -p xtask -- chaos` runs every T2 chaos scenario against a
//!   live in-process daemon over the platform fakes and prints the A2
//!   recovery report; exit code 1 when any scenario misses the recovery
//!   bound and surfaces no doctor remedy.
//!
//! - `cargo run -p xtask -- soak [--minutes N] [--tabs K]` runs a wall-clock
//!   soak with synthetic tabs, samples RSS/fds/threads every 15 s and
//!   enforces the A1 budget (> 5 %/h growth after warm-up). The nightly
//!   job runs the long form; a short run is enough to smoke the rig.

use anyhow::{Context as _, Result, bail};
use braid_daemon::chaos::{all_scenarios, run_scenario};
use braid_daemon::soak::{ProcessSample, SoakBudget, SoakRun};
use braid_model::TabContextPayload;
use std::time::Duration;

/// `xtask chaos` — runs the full chaos registry.
///
/// # Errors
///
/// Returns an error for harness construction failures; scenario failures
/// turn into exit code 1 with the report on stderr.
pub fn run_chaos_cli(_args: &[String]) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;
    let outcomes = runtime.block_on(run_all_scenarios())?;
    let mut failed = 0;
    println!("{:<22} {:>12}  detail", "scenario", "recovery");
    for (name, outcome) in &outcomes {
        let status = if outcome.is_green() {
            match outcome.recovered_within {
                Some(within) => format!("{within:?}"),
                None => "doctor remedy".to_string(),
            }
        } else {
            failed += 1;
            "FAILED".to_string()
        };
        println!("{name:<22} {status:>12}  {}", outcome.detail);
    }
    if failed > 0 {
        bail!("{failed} chaos scenarios missed the A2 contract");
    }
    println!("chaos ok: every scenario recovered (or surfaced a precise doctor remedy)");
    Ok(())
}

async fn run_all_scenarios() -> Result<Vec<(String, braid_daemon::chaos::RecoveryOutcome)>> {
    let mut outcomes = Vec::new();
    for scenario in all_scenarios() {
        let outcome = run_scenario(scenario.as_ref()).await?;
        outcomes.push((scenario.name().to_string(), outcome));
    }
    Ok(outcomes)
}

/// `xtask soak` — the wall-clock soak with the A1 growth budget.
///
/// # Errors
///
/// Returns an error for harness failures or budget violations (exit 1).
pub fn run_soak_cli(args: &[String]) -> Result<()> {
    let mut minutes = 5u64;
    let mut tabs = 40usize;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--minutes" => {
                minutes = rest
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("--minutes needs a number")?;
            }
            "--tabs" => {
                tabs = rest
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("--tabs needs a number")?;
            }
            other => bail!("unknown soak flag `{other}` (supported: --minutes, --tabs)"),
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;
    let violations = runtime.block_on(run_soak(minutes, tabs))?;
    if violations.is_empty() {
        println!("soak ok: {minutes} min with {tabs} synthetic tabs stayed inside the A1 budget");
        return Ok(());
    }
    eprintln!("soak: budget violations (M28 A1):");
    for violation in &violations {
        eprintln!(
            "  {}: {:.1}%/h (budget {:.1}%/h)",
            violation.metric,
            violation.growth_per_hour * 100.0,
            violation.budget * 100.0
        );
    }
    std::process::exit(1);
}

async fn run_soak(minutes: u64, tabs: usize) -> Result<Vec<braid_daemon::soak::SoakViolation>> {
    let harness = braid_daemon::chaos::ChaosHarness::start("xtask-soak").await?;
    let budget = SoakBudget::roadmap_default();
    let mut run = SoakRun::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(minutes * 60);
    let sample_every = Duration::from_secs(15);
    let mut last_sample = std::time::Instant::now();
    let mut churn_cycles = 0u64;
    while std::time::Instant::now() < deadline {
        if last_sample.elapsed() >= sample_every {
            last_sample = std::time::Instant::now();
            run.record(ProcessSample::capture(wall_millis()));
        }
        // Synthetic tabs/repos/editors (M28 T1): rotate a bounded tab fleet
        // through status updates so state churn stays representative without
        // growing (INV-13).
        let batch: Vec<TabContextPayload> = (0..tabs)
            .map(|i| {
                let mut payload =
                    braid_daemon::chaos::probe_tab(i64::from(u16::try_from(i % 512).unwrap_or(0)));
                payload.updated_at_ms = wall_millis();
                payload
            })
            .collect();
        // Soak churn is fire-and-forget: a rejected burst must not stop the run.
        let _ = harness
            .registry()
            .sync_tabs(batch, braid_daemon::session::DEFAULT_PROFILE.to_string())
            .await;
        churn_cycles += 1;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    run.record(ProcessSample::capture(wall_millis()));
    let violations = run.evaluate(&budget);
    println!(
        "soak: {} samples, {churn_cycles} churn cycles over {minutes} min",
        run.samples().len()
    );
    harness.shutdown().await?;
    Ok(violations)
}

fn wall_millis() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(0)
}
