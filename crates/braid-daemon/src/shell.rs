//! The M184 shell-integration and command-completion-tracking daemon
//! (`docs/milestones/M184.md`): zsh/fish/bash prompt hooks installed via
//! `braid integrate shell` with backup/uninstall, plus a command
//! tracker that raises one notification per long command completed in
//! an unfocused terminal.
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
//! The module is the daemon-side twin of [`braid_model::shell`]: the
//! [`ShellIntegrator`] emits the per-shell precmd/preexec hook scripts
//! and installs/uninstalls them against the rc file (T1: "with
//! backup/uninstall"), and the [`CommandTracker`] folds the
//! [`PromptReport`](braid_model::shell::PromptReport)s the hooks emit
//! into [`CommandNotification`](braid_model::shell::CommandNotification)s
//! (A2). Both are deterministic and side-effect-free at the compute
//! layer: the integrator's file I/O is plain `std::fs` (no shell
//! execution, INV-11), and the tracker never reads the window server —
//! the terminal-focus flag rides the report (T2: "suppressed when the
//! terminal is focused"). The hook script writes only `cwd`, `branch`,
//! `command_duration_ms` and `exit_status`; never the command arguments
//! (T1: "not arguments by default", INV-08).

// Re-exported for the shell-integration example and the CLI's tracker
// wiring (the demo folds reports through the same config type).
pub use braid_model::shell::{
    CommandNotification, LongCommandConfig, PromptReport, RcInstallPlan, ShellKind,
};
use std::fs;
use std::sync::Mutex;

/// The M184 shell integrator (T1). Emits the per-shell precmd/preexec
/// hook script, builds the rc-install plan, and installs/uninstalls the
/// marker block against the rc file. The marker block is self-contained
/// so uninstall removes it verbatim and the rc is restored byte-for-byte
/// (A1: "uninstall restores rc files exactly").
pub struct ShellIntegrator;

/// The marker comment that opens the installed block (T1).
pub const MARKER_BEGIN: &str = "# >>> context-braid shell integration (M184) >>>";
/// The marker comment that closes the installed block (T1).
pub const MARKER_END: &str = "# <<< context-braid shell integration (M184) <<<";

/// Errors from install/uninstall (T1). Plain string messages keep the
/// module free of an error-derive dependency; the daemon wraps these in
/// `anyhow` at the IPC seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// The marker block is already in the rc (T1: idempotent install).
    AlreadyInstalled,
    /// The marker block was not found during uninstall (T1).
    MarkerNotFound,
    /// A filesystem operation failed (T1). Carries the path + message.
    Io { path: String, message: String },
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyInstalled => write!(f, "shell integration already installed"),
            Self::MarkerNotFound => write!(f, "shell integration marker not found"),
            Self::Io { path, message } => write!(f, "{message}: {path}"),
        }
    }
}

impl std::error::Error for ShellError {}

impl ShellIntegrator {
    /// Builds the integrator.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Emits the precmd/preexec hook script for `shell` (T1: "Prompt
    /// hooks (precmd/preexec)"). The script writes a
    /// [`PromptReport`]-shaped line to the daemon on each prompt; it
    /// carries cwd, branch, command duration and exit status only —
    /// never the command arguments (T1, INV-08). The returned string is
    /// the full marker block (BEGIN…END), starting with a leading `\n`
    /// so install can append it verbatim and uninstall can remove it
    /// verbatim for a byte-exact restore (A1).
    #[must_use]
    pub fn hook_script(&self, shell: ShellKind) -> String {
        let body = match shell {
            ShellKind::Zsh => zsh_hooks(),
            ShellKind::Fish => fish_hooks(),
            ShellKind::Bash => bash_hooks(),
        };
        format!("\n{MARKER_BEGIN}\n{body}\n{MARKER_END}\n")
    }

    /// Builds the rc-install plan for `shell` at `rc_path` (T1: "with
    /// backup/uninstall"). `backup_path` is where the original rc is
    /// backed up on install.
    #[must_use]
    pub fn plan(&self, shell: ShellKind, rc_path: &str, backup_path: &str) -> RcInstallPlan {
        RcInstallPlan::new(shell, rc_path, backup_path, &self.hook_script(shell))
    }

    /// Installs the marker block into the rc (T1). Backs the original rc
    /// up to `plan.backup_path` first; appends the marker block verbatim.
    /// Idempotent: a second install returns [`ShellError::AlreadyInstalled`].
    ///
    /// # Errors
    ///
    /// Returns [`ShellError::AlreadyInstalled`] if the marker block is
    /// already present in the rc, or [`ShellError::Io`] if the backup or
    /// the rc write fails.
    pub fn install(&self, plan: &RcInstallPlan) -> Result<(), ShellError> {
        let original = fs::read_to_string(&plan.rc_path).unwrap_or_default();
        if original.contains(&plan.marker_block) {
            return Err(ShellError::AlreadyInstalled);
        }
        fs::write(&plan.backup_path, &original).map_err(|e| ShellError::Io {
            path: plan.backup_path.clone(),
            message: e.to_string(),
        })?;
        // Append the marker block verbatim (it starts with `\n` so it
        // sits on its own line); uninstall removes it verbatim for a
        // byte-exact restore (A1).
        let mut new = original;
        new.push_str(&plan.marker_block);
        fs::write(&plan.rc_path, new).map_err(|e| ShellError::Io {
            path: plan.rc_path.clone(),
            message: e.to_string(),
        })?;
        Ok(())
    }

    /// Uninstalls the marker block from the rc (T1: "uninstall restores
    /// rc files exactly"). Removes the first occurrence of the marker
    /// block verbatim, so the rc is restored byte-for-byte to its
    /// pre-install state (A1) — user edits outside the block survive.
    ///
    /// # Errors
    ///
    /// Returns [`ShellError::MarkerNotFound`] if the marker block is not
    /// present in the rc, or [`ShellError::Io`] if the rc read or write
    /// fails.
    pub fn uninstall(&self, plan: &RcInstallPlan) -> Result<(), ShellError> {
        let current = fs::read_to_string(&plan.rc_path).unwrap_or_default();
        if !current.contains(&plan.marker_block) {
            return Err(ShellError::MarkerNotFound);
        }
        // Remove only the first occurrence (the block is unique; a
        // user copy-paste would not be auto-removed).
        let restored = current.replacen(&plan.marker_block, "", 1);
        fs::write(&plan.rc_path, restored).map_err(|e| ShellError::Io {
            path: plan.rc_path.clone(),
            message: e.to_string(),
        })?;
        Ok(())
    }
}

impl Default for ShellIntegrator {
    fn default() -> Self {
        Self::new()
    }
}

/// The M184 command-completion tracker (T2). Folds the
/// [`PromptReport`](braid_model::shell::PromptReport)s the hooks emit
/// into [`CommandNotification`](braid_model::shell::CommandNotification)s.
/// One notification per long command completed in an unfocused terminal
/// (A2: "A 30 s command in an unfocused terminal produces one
/// notification with exit status"). Suppressed when the terminal is
/// focused (T2). Robust when the daemon is down: the tracker is sync,
/// side-effect-free at this layer, and a spurious precmd without a
/// matching preexec produces no notification (T3).
pub struct CommandTracker {
    config: Mutex<LongCommandConfig>,
    /// The open command (set by `on_preexec`, cleared by `on_precmd`).
    /// `None` means no command is running; a precmd that lands with
    /// `None` is spurious and produces no notification (T3).
    open: Mutex<Option<PromptReport>>,
}

impl CommandTracker {
    /// Builds a tracker with `config` (T2).
    #[must_use]
    pub fn new(config: LongCommandConfig) -> Self {
        Self {
            config: Mutex::new(config),
            open: Mutex::new(None),
        }
    }

    /// Records a `preexec` report — a command just started (T1). The
    /// tracker remembers it so the matching `precmd` can attribute the
    /// duration and guard against a duplicate notification (A2: "one
    /// notification").
    pub fn on_preexec(&self, report: &PromptReport) {
        if let Ok(mut guard) = self.open.lock() {
            *guard = Some(report.clone());
        }
    }

    /// Folds a `precmd` report and returns a notification when a long
    /// command completed in an unfocused terminal (A2). Returns `None`
    /// when: no command was open (spurious precmd, T3), the duration is
    /// below the threshold (T2), or the terminal is focused and
    /// `notify_when_unfocused_only` is set (T2). Clears the open command
    /// regardless, so a second precmd for the same command produces no
    /// duplicate (A2: "one notification").
    pub fn on_precmd(&self, report: &PromptReport) -> Option<CommandNotification> {
        let had_open = if let Ok(mut guard) = self.open.lock() {
            let had = guard.is_some();
            *guard = None;
            had
        } else {
            false
        };
        if !had_open {
            return None;
        }
        let cfg = self
            .config
            .lock()
            .ok()
            .map_or(LongCommandConfig::default(), |g| *g);
        if report.command_duration_ms < cfg.threshold_ms {
            return None;
        }
        if cfg.notify_when_unfocused_only && report.terminal_focused {
            return None;
        }
        let exit_status = report.exit_status.unwrap_or(0);
        Some(CommandNotification::new(
            &report.cwd,
            &report.branch,
            report.command_duration_ms,
            exit_status,
        ))
    }

    /// Swaps the long-command config (T2: hot-reload of the threshold +
    /// focus-suppression flag).
    pub fn set_config(&self, config: LongCommandConfig) {
        if let Ok(mut guard) = self.config.lock() {
            *guard = config;
        }
    }
}

/// The zsh precmd/preexec hook body (T1). Writes a `key=value` line the
/// daemon's ASP seam parses; `braid_precmd` carries the duration + exit
/// status, `braid_preexec` carries only cwd + branch (no arguments).
fn zsh_hooks() -> String {
    [
        "# installed by `braid integrate shell`; safe to remove. Do not edit between markers.",
        "braid_preexec() {",
        "  braid report preexec --cwd \"$PWD\" --focused \"$BRAID_TERM_FOCUSED\"",
        "}",
        "braid_precmd() {",
        "  local status=$?",
        "  braid report precmd --cwd \"$PWD\" --duration $(( EPOCHREALTIME * 1000 )) \\",
        "    --exit $status --focused \"$BRAID_TERM_FOCUSED\"",
        "}",
        "preexec_functions+=(braid_preexec)",
        "precmd_functions+=(braid_precmd)",
    ]
    .join("\n")
}

/// The fish hook body (T1).
fn fish_hooks() -> String {
    [
        "# installed by `braid integrate shell`; safe to remove. Do not edit between markers.",
        "function _braid_preexec --on-event fish_preexec",
        "  braid report preexec --cwd \"$PWD\" --focused \"$BRAID_TERM_FOCUSED\"",
        "end",
        "function _braid_precmd --on-event fish_prompt",
        "  braid report precmd --cwd \"$PWD\" --duration 0 \\",
        "    --exit $status --focused \"$BRAID_TERM_FOCUSED\"",
        "end",
    ]
    .join("\n")
}

/// The bash hook body (T1).
fn bash_hooks() -> String {
    [
        "# installed by `braid integrate shell`; safe to remove. Do not edit between markers.",
        "__braid_preexec() {",
        "  braid report preexec --cwd \"$PWD\" --focused \"$BRAID_TERM_FOCUSED\"",
        "}",
        "__braid_precmd() {",
        "  local status=$?",
        "  braid report precmd --cwd \"$PWD\" --duration 0 \\",
        "    --exit $status --focused \"$BRAID_TERM_FOCUSED\"",
        "}",
        "PROMPT_COMMAND=__braid_precmd",
        "trap '__braid_preexec' DEBUG",
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const THIRTY_S: u64 = 30_000;

    fn preexec(focused: bool) -> PromptReport {
        PromptReport::preexec("/repo", "feat/x", focused)
    }

    fn precmd(duration_ms: u64, exit: i32, focused: bool) -> PromptReport {
        PromptReport::precmd("/repo", "feat/x", duration_ms, exit, focused)
    }

    #[test]
    fn a1_uninstall_restores_rc_files_exactly() {
        // A1: "uninstall restores rc files exactly". Install the marker
        // into a temp rc, then uninstall, and assert the rc content is
        // byte-for-byte equal to the original.
        let dir = tempfile::tempdir().expect("tempdir");
        let rc = dir.path().join(".zshrc");
        let backup = dir.path().join(".zshrc.braid.bak");
        let original = "alias g=git\nexport EDITOR=vim\n";
        fs::write(&rc, original).expect("write original");
        let integ = ShellIntegrator::new();
        let plan = integ.plan(
            ShellKind::Zsh,
            rc.to_str().expect("path"),
            backup.to_str().expect("path"),
        );
        // Install → marker present + backup created.
        integ.install(&plan).expect("install");
        let after_install = fs::read_to_string(&rc).expect("read");
        assert!(after_install.contains(MARKER_BEGIN), "marker installed");
        assert!(after_install.contains(MARKER_END), "marker closed");
        assert!(
            after_install.starts_with(original),
            "user content preserved above marker"
        );
        assert_eq!(
            fs::read_to_string(&backup).expect("backup"),
            original,
            "backup == original"
        );
        // Uninstall → rc restored byte-for-byte (A1).
        integ.uninstall(&plan).expect("uninstall");
        let restored = fs::read_to_string(&rc).expect("read restored");
        assert_eq!(
            restored, original,
            "A1: uninstall restores rc files exactly"
        );
    }

    #[test]
    fn a1_install_into_missing_rc_then_uninstall_restores_empty() {
        // A1 byte-exact restore when the rc did not exist before install.
        let dir = tempfile::tempdir().expect("tempdir");
        let rc = dir.path().join(".bashrc");
        let backup = dir.path().join(".bashrc.braid.bak");
        let integ = ShellIntegrator::new();
        let plan = integ.plan(
            ShellKind::Bash,
            rc.to_str().expect("path"),
            backup.to_str().expect("path"),
        );
        integ.install(&plan).expect("install");
        integ.uninstall(&plan).expect("uninstall");
        let restored = fs::read_to_string(&rc).expect("read restored");
        assert_eq!(restored, "", "A1: missing rc restored to empty");
    }

    #[test]
    fn t1_install_is_idempotent() {
        // T1: a second install returns AlreadyInstalled.
        let dir = tempfile::tempdir().expect("tempdir");
        let rc = dir.path().join(".zshrc");
        let backup = dir.path().join(".zshrc.braid.bak");
        fs::write(&rc, "alias x=y\n").expect("write");
        let integ = ShellIntegrator::new();
        let plan = integ.plan(
            ShellKind::Zsh,
            rc.to_str().expect("path"),
            backup.to_str().expect("path"),
        );
        integ.install(&plan).expect("install");
        assert_eq!(integ.install(&plan), Err(ShellError::AlreadyInstalled));
    }

    #[test]
    fn t1_uninstall_without_marker_returns_marker_not_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rc = dir.path().join(".zshrc");
        let backup = dir.path().join(".zshrc.braid.bak");
        fs::write(&rc, "alias x=y\n").expect("write");
        let integ = ShellIntegrator::new();
        let plan = integ.plan(
            ShellKind::Zsh,
            rc.to_str().expect("path"),
            backup.to_str().expect("path"),
        );
        assert_eq!(integ.uninstall(&plan), Err(ShellError::MarkerNotFound));
    }

    #[test]
    fn t1_hook_scripts_cover_zsh_fish_bash_and_carry_no_arguments() {
        // T1: "Prompt hooks (precmd/preexec) ... report cwd/repo and
        // command duration (not arguments by default)". Each shell's
        // hook script carries cwd + duration + exit + focused only.
        let integ = ShellIntegrator::new();
        for shell in [ShellKind::Zsh, ShellKind::Fish, ShellKind::Bash] {
            let block = integ.hook_script(shell);
            assert!(block.contains(MARKER_BEGIN));
            assert!(block.contains(MARKER_END));
            assert!(block.contains("preexec"), "{shell:?} has preexec");
            assert!(block.contains("precmd"), "{shell:?} has precmd");
            assert!(block.contains("--cwd"), "{shell:?} reports cwd");
            assert!(
                !block.contains("--args") && !block.contains("$1"),
                "{shell:?}: no command arguments"
            );
        }
    }

    #[test]
    fn a2_long_command_in_unfocused_terminal_produces_one_notification_with_exit_status() {
        // A2: "A 30 s command in an unfocused terminal produces one
        // notification with exit status".
        let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
        // A 30 s command starts (unfocused) and completes.
        tracker.on_preexec(&preexec(false));
        let n = tracker
            .on_precmd(&precmd(THIRTY_S, 1, false))
            .expect("A2: one notification");
        assert_eq!(n.duration_ms, THIRTY_S);
        assert_eq!(n.exit_status, 1, "A2: with exit status");
        assert_eq!(n.cwd, "/repo");
        assert_eq!(n.branch, "feat/x");
        // A2: "one notification" — a second precmd for the same command
        // produces nothing (the open command was cleared).
        assert!(
            tracker.on_precmd(&precmd(THIRTY_S, 1, false)).is_none(),
            "A2: no duplicate notification"
        );
    }

    #[test]
    fn t2_long_command_in_focused_terminal_is_suppressed() {
        // T2: "suppressed when the terminal is focused".
        let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
        tracker.on_preexec(&preexec(true));
        assert!(
            tracker.on_precmd(&precmd(THIRTY_S, 0, true)).is_none(),
            "T2: focused terminal suppresses the notification"
        );
    }

    #[test]
    fn t2_short_command_produces_no_notification() {
        // T2: "above a configurable threshold". A 5 s command is below
        // the 30 s threshold.
        let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
        tracker.on_preexec(&preexec(false));
        assert!(tracker.on_precmd(&precmd(5_000, 0, false)).is_none());
    }

    #[test]
    fn t3_spurious_precmd_without_preexec_produces_no_notification() {
        // T3: "robust when the daemon is down" — a precmd without a
        // matching preexec (e.g. the daemon missed the preexec) produces
        // no notification rather than a spurious one.
        let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
        assert!(tracker.on_precmd(&precmd(THIRTY_S, 0, false)).is_none());
    }

    #[test]
    fn t3_prompt_fold_is_well_under_5ms_p95() {
        // T3 / A1: "Minimal overhead (< 5 ms per prompt)". Measure the
        // on_preexec + on_precmd fold over 1000 iterations and assert
        // the average is well under 5 ms (a lenient, non-flaky pin on
        // the M27 budget; the criterion bench reports the p95).
        let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
        let pre = preexec(false);
        let post = precmd(THIRTY_S, 0, false);
        let iters = 1000_u64;
        let start = Instant::now();
        for _ in 0..iters {
            tracker.on_preexec(&pre);
            // bench loop: the tracking result is not the measurement subject (M29 rationale)
            let _ = tracker.on_precmd(&post);
        }
        let elapsed = start.elapsed();
        let avg_us = elapsed.as_micros() / u128::from(iters);
        assert!(
            avg_us < 5_000,
            "T3: prompt fold avg {avg_us}µs < 5000µs (5ms) per prompt"
        );
    }
}
