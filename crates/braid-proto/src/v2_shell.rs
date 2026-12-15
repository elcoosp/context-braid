//! The `shell.report` method (M184, `docs/milestones/M184.md`): the
//! prompt-hook entry the zsh/fish/bash integrations report through. Split
//! out of `v2.rs` for the M1 A3 source budget; re-exported through `v2`
//! so the schema projection and the wire stay in one namespace.
//!
//! INV-08: the report carries cwd/branch + duration + exit + focus only —
//! never the command arguments (T1: "not arguments by default").
//! INV-10: the untrusted peer fields are size-bounded and rejected
//! wholesale. T3: the method answers honestly (`notified`) and the CLI
//! caller is silent on failure so a prompt is never blocked.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Field-length budget for one request (INV-10).
pub const MAX_SHELL_REPORT_FIELD_LEN: usize = 2048;

/// `shell.report` params (T1): one prompt-hook observation. `phase` is
/// `preexec` (a command started) or `precmd` (the prompt redrawn — the
/// completion event the tracker folds).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShellReportParams {
    /// The hook phase: `preexec` | `precmd`.
    pub phase: String,
    /// The working directory the command ran in (INV-08: never arguments).
    #[serde(default)]
    pub cwd: String,
    /// The repository branch, best-effort (INV-08: cwd/repo only).
    #[serde(default)]
    pub branch: String,
    /// The command duration in ms (precmd only).
    #[serde(default)]
    pub duration_ms: u64,
    /// The command exit status (precmd only; A2: "with exit status").
    #[serde(default)]
    pub exit_status: i32,
    /// Whether the terminal is focused (T2: the suppression flag rides
    /// the report — the tracker never reads the window server).
    #[serde(default)]
    pub terminal_focused: bool,
}

impl ShellReportParams {
    /// Whether every untrusted field respects the string budgets (INV-10).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.phase.len() <= MAX_SHELL_REPORT_FIELD_LEN
            && self.cwd.len() <= MAX_SHELL_REPORT_FIELD_LEN
            && self.branch.len() <= MAX_SHELL_REPORT_FIELD_LEN
    }
}

/// `shell.report` result (A2/T3): whether the fold raised the long-command
/// notification. Honest absence (`notified: false`) covers below-threshold,
/// focused-suppressed and spurious-precmd shapes alike — the reply is an
/// ack, never a fabricated success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShellReportResult {
    /// Whether one long-command notification was raised.
    pub notified: bool,
}
