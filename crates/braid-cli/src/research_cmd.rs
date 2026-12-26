//! M129 (`docs/milestones/M129.md`) — the `braid research` surface: the
//! usability-study instrument's CLI seam. The scoring and the ledger
//! rules live in the pure model (`braid_model::research`); this module
//! owns the filesystem edges — reading the response file, the task log
//! and the findings ledger, resolving evidence paths and milestone ids
//! against the repository tree — and the human/JSON rendering.
//!
//! > **T1.** … collect SUS and task success.
//! > **T2.** Synthesize findings; prioritize; fix the top 15 issues.
//! > **A1.** Task success ≥ 90 % and SUS ≥ 80 after the fix pass.
//! > **A2.** Top issues are tracked and closed or scheduled.
//!
//! Everything is local and offline (INV-08): the instrument scores files
//! the moderator collected and never opens a connection. The `findings`
//! verb resolves evidence paths against `--root` (default: the current
//! directory) and owner ids against the roadmap's milestone files, so
//! the shipped ledger is machine-checkable, not prose (A2).

use crate::cli_args::ResearchCommand;
use anyhow::{Context, Result, anyhow};
use braid_model::research::{
    Finding, SusResponse, TaskRecord, findings_problems, score_sus, score_tasks,
};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// The response-file envelope (`--responses`): the roster the moderator
/// collected, one row per participant.
#[derive(serde::Deserialize)]
struct SusRoster {
    /// The collected forms.
    participants: Vec<SusResponse>,
}

/// The task-log envelope (`--log`): the observed attempts.
#[derive(serde::Deserialize)]
struct TaskLog {
    /// The observed task attempts.
    tasks: Vec<TaskRecord>,
}

/// The findings-ledger envelope (`--ledger`): the TOML `[[finding]]`
/// rows.
#[derive(serde::Deserialize)]
struct FindingsLedger {
    /// The ledger rows.
    #[serde(default)]
    finding: Vec<Finding>,
}

/// Dispatches the `braid research` subcommands.
///
/// # Errors
///
/// An unreadable or malformed input file, or a findings ledger that
/// fails validation (the coded problems join into the message).
pub fn dispatch(command: ResearchCommand) -> Result<()> {
    match command {
        ResearchCommand::Sus { responses, json } => {
            let roster = load_json::<SusRoster>(&responses)?;
            let report = score_sus(&roster.participants)
                .map_err(|err| anyhow!("scoring {}: {err}", responses.display()))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).context("the SUS report failed to serialize")?
                );
            } else {
                render_sus(&report);
            }
            Ok(())
        }
        ResearchCommand::Tasks { log, json } => {
            let records = load_json::<TaskLog>(&log)?;
            let report = score_tasks(&records.tasks)
                .map_err(|err| anyhow!("folding {}: {err}", log.display()))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report)
                        .context("the task report failed to serialize")?
                );
            } else {
                render_tasks(&report);
            }
            Ok(())
        }
        ResearchCommand::Findings { ledger, root, json } => {
            let rows = load_toml::<FindingsLedger>(&ledger)?.finding;
            let milestone_exists =
                milestone_exists_fn(&root).context("scanning the roadmap's milestone rows")?;
            let problems =
                findings_problems(&rows, |path| root.join(path).exists(), milestone_exists);
            if json {
                let payload = serde_json::json!({
                    "findings": rows.len(),
                    "problems": problems.iter().map(std::string::ToString::to_string).collect::<Vec<_>>(),
                });
                println!("{payload}");
            } else {
                render_findings(&rows, &problems);
            }
            if problems.is_empty() {
                Ok(())
            } else {
                // The coded problems ride the error line too (stderr),
                // so a failing CI step shows them without scrolling the
                // stdout report.
                Err(anyhow!(
                    "the findings ledger failed validation ({} problems): {}",
                    problems.len(),
                    problems
                        .iter()
                        .map(std::string::ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                ))
            }
        }
    }
}

/// Reads and parses a JSON document.
///
/// # Errors
///
/// An unreadable file or a document that does not parse (with the serde
/// path, so a truncated roster names the offending row).
fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text)
        .with_context(|| format!("{} is not the expected JSON document", path.display()))
}

/// Reads and parses a TOML document.
///
/// # Errors
///
/// An unreadable file or a document that does not parse.
fn load_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text)
        .with_context(|| format!("{} is not the expected TOML document", path.display()))
}

/// Builds the owner-existence check: a milestone id owns a finding only
/// when `docs/milestones/<id>.md` exists under the root (the ROADMAP §9
/// row is the authority). A root without a milestones directory — a
/// reviewer pointing `--root` at a fixture, say — yields the empty
/// set: every owner then reads as unknown (fail-closed, INV-15) and the
/// coded problems name the ids instead of the scan aborting.
fn milestone_exists_fn(root: &Path) -> Result<impl Fn(&str) -> bool> {
    let milestones = root.join("docs").join("milestones");
    let mut known = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(&milestones) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(id) = name.strip_suffix(".md")
                && (id.starts_with('M') || id.starts_with('H'))
            {
                known.insert(id.to_string());
            }
        }
    }
    Ok(move |owner: &str| known.contains(owner))
}

/// The localized report title.
fn research_title(key: &str) -> String {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    rust_i18n::t!(key, locale = locale.as_str()).to_string()
}

/// Renders the human SUS report: per-participant scores, the roster mean
/// and the plan-bar verdict (A1).
fn render_sus(report: &braid_model::research::SusReport) {
    let mut out = String::new();
    out.push_str(&research_title("research.sus.title"));
    out.push('\n');
    for score in &report.participants {
        let _ = writeln!(out, "  {} {:.1}", score.participant, score.score); // in-memory String: infallible (M29 T2)
    }
    // in-memory String: infallible (M29 T2).
    let _ = write!(
        out,
        "  {}: {:.1} (n = {})",
        research_title("research.sus.mean"),
        report.mean,
        report.n
    );
    // in-memory String: infallible (M29 T2).
    let _ = write!(
        out,
        "  SUS ≥ 80 (A1): {}",
        if report.meets_plan_bar { "yes" } else { "no" }
    );
    print!("{out}");
    // A best-effort report print: a failed flush is not user-actionable (M29 T2).
    let _ = std::io::stdout().flush();
}

/// Renders the human task report: per-task completion, means and the
/// overall verdict (A1).
fn render_tasks(report: &braid_model::research::TaskReport) {
    let mut out = String::new();
    out.push_str(&research_title("research.tasks.title"));
    out.push('\n');
    for task in &report.tasks {
        // in-memory String: infallible (M29 T2).
        let _ = write!(
            out,
            "  {}: {}/{} ({:.1}%)",
            task.task,
            task.successes,
            task.attempts,
            task.completion_rate * 100.0
        );
        if let Some(seconds) = task.mean_seconds {
            let _ = writeln!(out, ", mean {seconds:.0}s"); // in-memory String: infallible (M29 T2)
        }
        let _ = writeln!(out, ", errors {:.1}", task.mean_errors); // in-memory String: infallible (M29 T2)
    }
    // in-memory String: infallible (M29 T2).
    let _ = write!(
        out,
        "  overall: {:.1}% — task success ≥ 90 % (A1): {}",
        report.overall_rate * 100.0,
        if report.meets_task_bar { "yes" } else { "no" }
    );
    print!("{out}");
    // A best-effort report print: a failed flush is not user-actionable (M29 T2).
    let _ = std::io::stdout().flush();
}

/// Renders the human findings report: the row count, the status mix and
/// every coded problem (A2).
fn render_findings(rows: &[Finding], problems: &[braid_model::research::FindingProblem]) {
    let mut out = String::new();
    out.push_str(&research_title("research.findings.title"));
    out.push('\n');
    let statuses = ["fixed", "scheduled", "open"];
    for status in statuses {
        let count = rows.iter().filter(|row| row.status == status).count();
        let _ = writeln!(out, "  {status}: {count}"); // in-memory String: infallible (M29 T2)
    }
    if problems.is_empty() {
        out.push_str("  ");
        out.push_str(&research_title("research.findings.ok"));
        out.push('\n');
    } else {
        for problem in problems {
            let _ = writeln!(out, "  {problem}"); // in-memory String: infallible (M29 T2)
        }
    }
    print!("{out}");
    // A best-effort report print: a failed flush is not user-actionable (M29 T2).
    let _ = std::io::stdout().flush();
}
