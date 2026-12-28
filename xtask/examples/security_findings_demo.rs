//! M162 demo — how the security-findings triage reads the register.
//!
//! Runs as `cargo run -p xtask --example security_findings_demo`. It loads
//! the committed register and prints the triage on three clocks: the day
//! the M161 pre-audit opened its rows, today (the CI verdict), and a day a
//! year later — so a reviewer can see the SLA clock move without editing
//! the register.

use xtask::security_findings::{Day, load_register, repo_root, triage};

fn main() -> anyhow::Result<()> {
    let root = repo_root()?;
    let register = load_register(&root)?;
    for (label, day) in [
        ("opened-day", Day::parse("2026-12-27")?),
        ("today", Day::today()?),
        ("a year later", Day::parse("2027-12-29")?),
    ] {
        let report = triage(&register, day);
        println!(
            "{label:>12} ({}): {} findings, {} fixed, verdict {}",
            day.render(),
            report.total,
            report.fixed,
            if report.passes() { "PASS" } else { "FAIL" }
        );
        for failure in report.failures() {
            println!("    {failure}");
        }
    }
    Ok(())
}
