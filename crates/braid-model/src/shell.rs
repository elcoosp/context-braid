//! The M184 shell-integration and command-completion-tracking model
//! (`docs/milestones/M184.md`): the prompt-report shape, the rc-install
//! plan, the long-command threshold config and the command-completion
//! notification the daemon's shell integrator + command tracker emit.
//!
//! > **T1.** Prompt hooks (precmd/preexec) installed via `braid
//! > integrate shell` with backup/uninstall; report cwd/repo and
//! > command duration (not arguments by default).
//! > **T2.** `braid run` and automatic long-command notifications above
//! > a configurable threshold, suppressed when the terminal is focused.
//! > **T3.** Minimal overhead (< 5 ms per prompt) and robust when the
//! > daemon is down.
//!
//! > **A1.** Prompt overhead measured < 5 ms p95; uninstall restores rc
//! > files exactly.
//! > **A2.** A 30 s command in an unfocused terminal produces one
//! > notification with exit status.
//!
//! This module is pure domain: the [`ShellKind`] rc grammars, the
//! [`PromptReport`] the precmd/preexec hooks emit (T1: "report cwd/repo
//! and command duration (not arguments by default)" — no command
//! arguments ever leave the shell, INV-08), the [`LongCommandConfig`]
//! threshold + focus suppression (T2), the [`RcInstallPlan`] the
//! integrator installs and uninstalls against (T1: "with
//! backup/uninstall"), and the [`CommandNotification`] the tracker
//! raises (A2: "one notification with exit status"). It must never
//! depend on the Tokio runtime, Apple frameworks or the process sensor
//! (the crate boundary from `docs/milestones/M1.md`).
//!
//! ## Privacy posture (T1)
//!
//! A [`PromptReport`] carries the `cwd`, the resolved `branch`, the
//! `command_duration_ms` and the `exit_status` — never the command
//! arguments (T1: "not arguments by default"). The hook script the
//! integrator emits writes exactly those fields; the daemon never
//! reads the shell history or the command line.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The shell kind whose rc grammar the integrator targets (T1: "Prompt
/// hooks (precmd/preexec) installed via `braid integrate shell`").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    /// Zsh (`~/.zshrc`, `precmd`/`preexec` hooks).
    Zsh,
    /// Fish (`~/.config/fish/config.fish`, `_braid_preexec`/`fish_prompt`).
    Fish,
    /// Bash (`~/.bashrc`, `PROMPT_COMMAND`/`trap DEBUG`).
    Bash,
}

impl ShellKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Bash => "bash",
        }
    }

    /// The default rc path for the shell (T1: the file the integrator
    /// installs into). `$HOME` is resolved by the caller (the daemon).
    #[must_use]
    pub fn default_rc(self) -> &'static str {
        match self {
            Self::Zsh => ".zshrc",
            Self::Fish => ".config/fish/config.fish",
            Self::Bash => ".bashrc",
        }
    }
}

/// One prompt report from a precmd/preexec hook (T1: "report cwd/repo
/// and command duration (not arguments by default)"). The hook emits
/// one of these per prompt; the daemon's [`CommandTracker`] folds them
/// into command-completion notifications. `command_duration_ms` is `0`
/// on a `preexec` (the command just started); the matching `precmd`
/// carries the elapsed duration. `exit_status` is `None` on `preexec`
/// and `Some(code)` on `precmd` (T1: "command completion").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PromptReport {
    /// The working directory at the prompt (T1: "report cwd/repo").
    pub cwd: String,
    /// The resolved git branch, empty when not in a repo (T1: "repo").
    pub branch: String,
    /// The command duration in milliseconds (T1: "command duration").
    /// `0` on `preexec`, the elapsed ms on `precmd`.
    pub command_duration_ms: u64,
    /// The exit status of the last command (T1: "command completion").
    /// `None` on `preexec`, `Some(code)` on `precmd`.
    pub exit_status: Option<i32>,
    /// Whether the terminal that owns this prompt is focused (T2:
    /// "suppressed when the terminal is focused"). The platform sensor
    /// sets this; the tracker never reads the window server.
    pub terminal_focused: bool,
}

impl PromptReport {
    /// Builds a precmd report (the command just completed).
    #[must_use]
    pub fn precmd(
        cwd: &str,
        branch: &str,
        command_duration_ms: u64,
        exit_status: i32,
        terminal_focused: bool,
    ) -> Self {
        Self {
            cwd: cwd.to_string(),
            branch: branch.to_string(),
            command_duration_ms,
            exit_status: Some(exit_status),
            terminal_focused,
        }
    }

    /// Builds a preexec report (a command just started). The duration
    /// is `0` and the exit status is `None`.
    #[must_use]
    pub fn preexec(cwd: &str, branch: &str, terminal_focused: bool) -> Self {
        Self {
            cwd: cwd.to_string(),
            branch: branch.to_string(),
            command_duration_ms: 0,
            exit_status: None,
            terminal_focused,
        }
    }

    /// Whether this report is a precmd (the command completed).
    #[must_use]
    pub fn is_precmd(&self) -> bool {
        self.exit_status.is_some()
    }
}

/// The long-command notification config (T2: "automatic long-command
/// notifications above a configurable threshold, suppressed when the
/// terminal is focused"). `threshold_ms` is the minimum duration that
/// triggers a notification; `notify_when_unfocused_only` suppresses the
/// notification when the owning terminal is focused (T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LongCommandConfig {
    /// The minimum command duration that triggers a notification (T2:
    /// "above a configurable threshold"). Default 10 s; A2 uses 30 s.
    pub threshold_ms: u64,
    /// Whether to suppress the notification when the terminal is
    /// focused (T2: "suppressed when the terminal is focused").
    pub notify_when_unfocused_only: bool,
}

impl LongCommandConfig {
    /// Builds a config.
    #[must_use]
    pub fn new(threshold_ms: u64, notify_when_unfocused_only: bool) -> Self {
        Self {
            threshold_ms,
            notify_when_unfocused_only,
        }
    }
}

impl Default for LongCommandConfig {
    /// The T2 default: 10 s threshold, suppress when focused.
    fn default() -> Self {
        Self {
            threshold_ms: 10_000,
            notify_when_unfocused_only: true,
        }
    }
}

/// The rc-install plan (T1: "installed via `braid integrate shell`
/// with backup/uninstall"). The integrator builds one of these per
/// shell, writes the marker block into `rc_path` (backing the original
/// up to `backup_path`), and on uninstall removes exactly the marker
/// block so the rc is restored byte-for-byte (A1: "uninstall restores
/// rc files exactly").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RcInstallPlan {
    /// The shell kind the plan targets (T1).
    pub shell: ShellKind,
    /// The absolute rc path the marker is written into (T1).
    pub rc_path: String,
    /// The absolute backup path for the original rc (T1: "backup").
    pub backup_path: String,
    /// The marker block (BEGIN…END) the integrator writes (T1). The
    /// block is self-contained so uninstall can remove it verbatim.
    pub marker_block: String,
}

impl RcInstallPlan {
    /// Builds a plan.
    #[must_use]
    pub fn new(shell: ShellKind, rc_path: &str, backup_path: &str, marker_block: &str) -> Self {
        Self {
            shell,
            rc_path: rc_path.to_string(),
            backup_path: backup_path.to_string(),
            marker_block: marker_block.to_string(),
        }
    }
}

/// One command-completion notification (A2: "one notification with exit
/// status"). The tracker raises this when a command ran past the
/// threshold in an unfocused terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandNotification {
    /// The working directory the command ran in.
    pub cwd: String,
    /// The git branch, empty when not in a repo.
    pub branch: String,
    /// The command duration in milliseconds (A2: "A 30 s command").
    pub duration_ms: u64,
    /// The exit status of the command (A2: "with exit status").
    pub exit_status: i32,
}

impl CommandNotification {
    /// Builds a notification.
    #[must_use]
    pub fn new(cwd: &str, branch: &str, duration_ms: u64, exit_status: i32) -> Self {
        Self {
            cwd: cwd.to_string(),
            branch: branch.to_string(),
            duration_ms,
            exit_status,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1_prompt_report_carries_cwd_branch_duration_not_arguments() {
        // T1: "report cwd/repo and command duration (not arguments by
        // default)". The report never carries command arguments.
        let pre = PromptReport::preexec("/repo", "feat/x", false);
        assert_eq!(pre.cwd, "/repo");
        assert_eq!(pre.branch, "feat/x");
        assert_eq!(pre.command_duration_ms, 0);
        assert!(pre.exit_status.is_none());
        assert!(!pre.is_precmd());

        let post = PromptReport::precmd("/repo", "feat/x", 30_000, 0, false);
        assert_eq!(post.command_duration_ms, 30_000);
        assert_eq!(post.exit_status, Some(0));
        assert!(post.is_precmd());
    }

    #[test]
    fn t2_default_config_threshold_and_focus_suppression() {
        // T2: "above a configurable threshold, suppressed when the
        // terminal is focused".
        let cfg = LongCommandConfig::default();
        assert!(cfg.threshold_ms > 0);
        assert!(cfg.notify_when_unfocused_only);
    }

    #[test]
    fn t1_shell_kind_default_rc_paths() {
        // T1: the integrator installs into the shell's rc file.
        assert_eq!(ShellKind::Zsh.default_rc(), ".zshrc");
        assert_eq!(ShellKind::Fish.default_rc(), ".config/fish/config.fish");
        assert_eq!(ShellKind::Bash.default_rc(), ".bashrc");
    }

    #[test]
    fn a2_command_notification_carries_exit_status() {
        // A2: "one notification with exit status".
        let n = CommandNotification::new("/repo", "feat/x", 30_000, 1);
        assert_eq!(n.exit_status, 1);
        assert_eq!(n.duration_ms, 30_000);
    }
}
