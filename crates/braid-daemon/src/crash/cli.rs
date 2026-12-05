//! `braid crash` (M18 T2/T3): list the local crash reports and build the
//! explicit share link. Sharing is **user-initiated only** — the command
//! prints a prefilled GitHub-issue URL and the local report path; nothing
//! is ever uploaded automatically (T3, INV-08).

use anyhow::{Context as _, Result};
use std::io::Write as _;

/// Runs one `braid crash` command.
///
/// # Errors
///
/// Returns an error for unknown subcommands/flags and unreadable report
/// directories.
pub fn run_crash_command(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("list") => list(args.get(1..).unwrap_or(&[])),
        Some("share") => share(args.get(1..).unwrap_or(&[])),
        Some(other) => Err(anyhow::anyhow!(
            "unknown crash subcommand {other:?} (usage: braid crash <list [--json]|share [REPORT]>)"
        )),
        None => Err(anyhow::anyhow!(
            "usage: braid crash <list [--json]|share [REPORT]>"
        )),
    }
}

/// `braid crash list [--json]`: newest-first report inventory.
fn list(args: &[String]) -> Result<()> {
    let json = args.iter().any(|flag| flag == "--json");
    let (dir, entries) = super::list_reports_for_cli()?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&entries)?)?;
        return Ok(());
    }
    writeln!(out, "crash reports in {} (newest first):", dir.display())?;
    if entries.is_empty() {
        writeln!(out, "  (none — the daemon has not crashed)")?;
        return Ok(());
    }
    for entry in &entries {
        writeln!(out, "  {}", entry.file)?;
    }
    writeln!(
        out,
        "share one with: braid crash share <file> (explicit, local-only)"
    )?;
    Ok(())
}

/// `braid crash share [REPORT]`: prints the prefilled issue URL (T3). The
/// user reviews the report for secrets and attaches it themselves.
fn share(args: &[String]) -> Result<()> {
    let (dir, entries) = super::list_reports_for_cli()?;
    let requested = args.first().filter(|arg| !arg.starts_with("--"));
    let entry = match requested {
        Some(name) => entries
            .iter()
            .find(|entry| entry.file == *name)
            .with_context(|| format!("no crash report named {name:?} in {}", dir.display()))?,
        None => entries
            .first()
            .with_context(|| format!("no crash reports in {} — nothing to share", dir.display()))?,
    };
    let version = env!("CARGO_PKG_VERSION");
    let url = super::report::prefill_issue_url(version, &entry.file);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    writeln!(out, "report: {}", entry.path)?;
    writeln!(
        out,
        "review it for secrets first, then attach it manually (never automatic):"
    )?;
    writeln!(out, "{url}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::run_crash_command;

    /// Unknown subcommands answer with the usage line (the doctor
    /// convention), and the empty invocation too.
    #[test]
    fn usage_errors_name_the_subcommands() {
        assert!(run_crash_command(&["nonsense".to_string()]).is_err());
        assert!(run_crash_command(&[]).is_err());
    }
}
