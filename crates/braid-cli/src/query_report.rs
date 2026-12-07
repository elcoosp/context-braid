//! Mechanical M1 A3 split: the `braid agent report` surface (M54 T2) moved
//! verbatim out of `query.rs` so both files stay under the 600-line source
//! budget (`braid-model/tests/source_file_budget.rs`). The public paths are
//! unchanged: `query.rs` re-exports these items from here.

use crate::cli::CliError;
use crate::query::{DaemonClient, op};
use anyhow::{Result, anyhow};
use braid_proto::v2::{AspProgress, AspReportParams, AspReportResult, AspState};
use std::path::Path;

/// One parsed `braid agent report` invocation (M54 T2) — the borrow view of
/// the clap flags, turned into the wire payload in [`agent_report`].
#[derive(Debug, Clone, Copy)]
pub struct AgentReport<'a> {
    pub state: AspState,
    pub agent: &'a str,
    pub session: &'a str,
    pub repo: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub title: Option<&'a str>,
    /// The `done/total` progress readout, when given.
    pub progress: Option<&'a str>,
    pub label: Option<&'a str>,
    pub url: Option<&'a str>,
    /// M58 T2: the workspace branch the companion publishes.
    pub branch: Option<&'a str>,
    /// M58 T2: the editor window focus state.
    pub focused: Option<bool>,
}

/// Parses the `done/total` progress flag (`docs/asp.md` §3); counts are
/// validated daemon-side (E3004) — the CLI only splits the pair.
///
/// # Errors
///
/// Returns a usage error when the flag is not `done/total` with two
/// integers.
pub fn parse_progress(raw: &str) -> Result<AspProgress> {
    let (done, total) = raw
        .split_once('/')
        .ok_or_else(|| anyhow!("--progress must be done/total (e.g. 3/9), got '{raw}'"))?;
    let done: u32 = done
        .trim()
        .parse()
        .map_err(|_| anyhow!("--progress done count is not an integer: '{done}'"))?;
    let total: u32 = total
        .trim()
        .parse()
        .map_err(|_| anyhow!("--progress total count is not an integer: '{total}'"))?;
    Ok(AspProgress {
        done,
        total,
        label: None,
    })
}

/// `braid agent report` (M54 T2): one `asp.report` over the daemon socket —
/// the seam the shell helpers (`examples/asp`) and the M55 hook mapper call.
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable or the
/// report is refused (coded `E3004`/`E4005`).
pub fn agent_report(socket: &Path, report: AgentReport<'_>) -> Result<(), CliError> {
    op(|| {
        let progress = report.progress.map(parse_progress).transpose()?;
        let label = report.label.map(str::to_string);
        let progress = progress.map(|mut progress| {
            progress.label = label;
            progress
        });
        let params = AspReportParams {
            state: report.state,
            agent: report.agent.to_string(),
            session_id: report.session.to_string(),
            repo: report.repo.map(str::to_string),
            cwd: report.cwd.map(str::to_string),
            title: report.title.map(str::to_string),
            progress,
            url: report.url.map(str::to_string),
            branch: report.branch.map(str::to_string),
            focused: report.focused,
        };
        let mut client = DaemonClient::connect(socket)?;
        let result: AspReportResult = client.request("asp.report", &params)?;
        println!(
            "agent {} session {} reported; heartbeat within {} s",
            result.session_id,
            report.agent,
            result.expires_in_ms / 1_000,
        );
        Ok(())
    })
}
