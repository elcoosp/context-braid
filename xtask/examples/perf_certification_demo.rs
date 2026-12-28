//! M164 demo — how the performance certification reads the ledger.
//!
//! Runs as `cargo run -p xtask --example perf_certification_demo`. It loads
//! the committed budgets file and certification ledger and prints the
//! verdict as CI sees it, then the verdict the same ledger would get once
//! signed off (`certified = true`) — so a reviewer can see what the T1
//! hardware runs still have to fill in, without editing the ledger.

use xtask::budgets::load_budgets;
use xtask::perf_certification::{certify, load_ledger, repo_root};
use xtask::security_findings::Day;

fn main() -> anyhow::Result<()> {
    let root = repo_root()?;
    let budgets = load_budgets(&root)?;
    let ledger = load_ledger(&root)?;
    let today = Day::today()?;
    for (label, signed_off) in [("collecting", false), ("signed off", true)] {
        let mut viewed = ledger.clone();
        viewed.certified = signed_off;
        let report = certify(&budgets, &viewed, today);
        println!(
            "{label:>11} ({}): {} reference machines, {} measurements, verdict {}",
            today.render(),
            report.machines,
            report.runs,
            if report.passes() { "PASS" } else { "FAIL" }
        );
        for failure in report.failures() {
            println!("    {failure}");
        }
    }
    println!(
        "the certified ledger needs {} runs: {} budget rows × {} reference machines",
        budgets.rows.len() * ledger.machine.len(),
        budgets.rows.len(),
        ledger.machine.len()
    );
    Ok(())
}
