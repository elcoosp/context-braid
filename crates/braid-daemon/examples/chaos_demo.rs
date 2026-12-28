//! M28 example — the chaos rig demo (`docs/milestones/M28.md`).
//!
//! Runs every registered chaos scenario (the eight M28 T2 faults plus the
//! M165 run-dir auto-repair) against live in-process daemons over
//! the platform fakes, prints the A2 recovery table, and exits non-zero if
//! any scenario misses the recovery bound without surfacing a doctor
//! remedy. This is the runnable wire-up of the same API the nightly soak
//! job and `cargo run -p xtask -- chaos` use:
//!
//! ```text
//! cargo run -p braid-daemon --example chaos_demo
//! ```

use braid_daemon::chaos::{RECOVERY_BOUND, all_scenarios, run_scenario};

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let outcomes = runtime.block_on(async {
        let mut outcomes = Vec::new();
        for scenario in all_scenarios() {
            let outcome = run_scenario(scenario.as_ref()).await?;
            outcomes.push((scenario.name().to_string(), outcome));
        }
        anyhow::Ok(outcomes)
    })?;

    println!("M28 chaos rig — recovery bound {RECOVERY_BOUND:?} per scenario");
    println!("{:<22} {:>14}  detail", "scenario", "recovery");
    let mut failed = 0;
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
        println!("{name:<22} {status:>14}  {}", outcome.detail);
    }
    if failed > 0 {
        anyhow::bail!("{failed} scenario(s) missed the A2 contract");
    }
    println!("all scenarios green");
    Ok(())
}
