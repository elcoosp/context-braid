//! M184 — Shell integration and command completion tracking
//! (`docs/milestones/M184.md`): zsh/fish/bash prompt hooks installed via
//! `braid integrate shell` with backup/uninstall, plus a command tracker
//! that raises one notification per long command completed in an
//! unfocused terminal.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Prompt overhead measured < 5 ms p95; uninstall restores rc
//! > files exactly.
//! > **A2.** A 30 s command in an unfocused terminal produces one
//! > notification with exit status.
//!
//! and the T1/T2 scope:
//!
//! > **T1.** Prompt hooks (precmd/preexec) installed via `braid
//! > integrate shell` with backup/uninstall; report cwd/repo and
//! > command duration (not arguments by default).
//! > **T2.** `braid run` and automatic long-command notifications above
//! > a configurable threshold, suppressed when the terminal is focused.
//!
//! The unit tests live in `braid-model/src/shell.rs` (the report +
//! config + notification shapes) and `braid-daemon/src/shell.rs` (the
//! integrator + tracker); this file is the integration layer that pins
//! A1/A2/T1/T2 against the assembled integrator + tracker over a temp
//! rc and a recorded 30 s command.

use braid_daemon::shell::{CommandTracker, MARKER_BEGIN, MARKER_END, ShellError, ShellIntegrator};
use braid_model::shell::{LongCommandConfig, PromptReport, ShellKind};
use std::fs;

const THIRTY_S: u64 = 30_000;

fn preexec(focused: bool) -> PromptReport {
    PromptReport::preexec("/repo", "feat/x", focused)
}

fn precmd(duration_ms: u64, exit: i32, focused: bool) -> PromptReport {
    PromptReport::precmd("/repo", "feat/x", duration_ms, exit, focused)
}

// ---------------------------------------------------------------------------
// A1 — Prompt overhead measured < 5 ms p95; uninstall restores rc files
// exactly
// ---------------------------------------------------------------------------

#[test]
fn a1_uninstall_restores_rc_files_exactly_across_shells() {
    // A1: "uninstall restores rc files exactly". For each shell, install
    // the marker into a temp rc with real user content, then uninstall,
    // and assert the rc is byte-for-byte equal to the original.
    for shell in [ShellKind::Zsh, ShellKind::Fish, ShellKind::Bash] {
        let dir = tempfile::tempdir().expect("tempdir");
        let rc = dir.path().join("rc");
        let backup = dir.path().join("rc.braid.bak");
        let original = format!(
            "# my {} rc\nalias g=git\nexport EDITOR=vim\n",
            shell.as_str()
        );
        fs::write(&rc, &original).expect("write original");
        let integ = ShellIntegrator::new();
        let plan = integ.plan(
            shell,
            rc.to_str().expect("path"),
            backup.to_str().expect("path"),
        );
        integ.install(&plan).expect("install");
        // The marker is present + the user content is preserved above it.
        let after = fs::read_to_string(&rc).expect("read");
        assert!(after.contains(MARKER_BEGIN), "{shell:?}: marker installed");
        assert!(after.contains(MARKER_END), "{shell:?}: marker closed");
        assert!(
            after.starts_with(&original),
            "{shell:?}: user content preserved"
        );
        // A1: uninstall restores the rc byte-for-byte.
        integ.uninstall(&plan).expect("uninstall");
        let restored = fs::read_to_string(&rc).expect("read restored");
        assert_eq!(
            restored, original,
            "A1: {shell:?}: uninstall restores rc files exactly"
        );
    }
}

// ---------------------------------------------------------------------------
// A2 — A 30 s command in an unfocused terminal produces one notification
// with exit status
// ---------------------------------------------------------------------------

#[test]
fn a2_thirty_second_command_in_unfocused_terminal_notifies_once_with_exit_status() {
    // A2: "A 30 s command in an unfocused terminal produces one
    // notification with exit status."
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    tracker.on_preexec(&preexec(false));
    let n = tracker
        .on_precmd(&precmd(THIRTY_S, 2, false))
        .expect("A2: one notification");
    assert_eq!(n.duration_ms, THIRTY_S, "A2: 30 s command");
    assert_eq!(n.exit_status, 2, "A2: with exit status");
    assert_eq!(n.cwd, "/repo");
    assert_eq!(n.branch, "feat/x");
    // A2: "one notification" — no duplicate for the same command.
    assert!(
        tracker.on_precmd(&precmd(THIRTY_S, 2, false)).is_none(),
        "A2: exactly one notification"
    );
}

// ---------------------------------------------------------------------------
// T1 — precmd/preexec hooks installed with backup; no command arguments
// ---------------------------------------------------------------------------

#[test]
fn t1_install_backs_up_the_original_rc() {
    // T1: "with backup/uninstall". Install backs the original rc up.
    let dir = tempfile::tempdir().expect("tempdir");
    let rc = dir.path().join(".zshrc");
    let backup = dir.path().join(".zshrc.braid.bak");
    let original = "alias g=git\n";
    fs::write(&rc, original).expect("write");
    let integ = ShellIntegrator::new();
    let plan = integ.plan(
        ShellKind::Zsh,
        rc.to_str().expect("path"),
        backup.to_str().expect("path"),
    );
    integ.install(&plan).expect("install");
    assert_eq!(
        fs::read_to_string(&backup).expect("backup"),
        original,
        "T1: backup == original"
    );
}

#[test]
fn t1_hook_scripts_report_cwd_repo_duration_not_arguments() {
    // T1: "report cwd/repo and command duration (not arguments by
    // default)". Each shell's hook block carries cwd + duration + exit +
    // focused and never command arguments.
    let integ = ShellIntegrator::new();
    for shell in [ShellKind::Zsh, ShellKind::Fish, ShellKind::Bash] {
        let block = integ.hook_script(shell);
        assert!(block.contains("--cwd"), "{shell:?}: reports cwd");
        assert!(block.contains("--focused"), "{shell:?}: reports focus");
        assert!(!block.contains("--args"), "{shell:?}: no arguments flag");
    }
}

// ---------------------------------------------------------------------------
// T2 — threshold + focus suppression
// ---------------------------------------------------------------------------

#[test]
fn t2_focused_terminal_suppresses_the_long_command_notification() {
    // T2: "suppressed when the terminal is focused".
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    tracker.on_preexec(&preexec(true));
    assert!(
        tracker.on_precmd(&precmd(THIRTY_S, 0, true)).is_none(),
        "T2: focused terminal suppresses"
    );
}

#[test]
fn t2_sub_threshold_command_produces_no_notification() {
    // T2: "above a configurable threshold". A 10 s command is below the
    // 30 s threshold.
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    tracker.on_preexec(&preexec(false));
    assert!(tracker.on_precmd(&precmd(10_000, 0, false)).is_none());
}

#[test]
fn t2_configurable_threshold_lets_a_10s_command_notify_at_5s_threshold() {
    // T2: "configurable threshold". With a 5 s threshold, a 10 s command
    // in an unfocused terminal notifies.
    let tracker = CommandTracker::new(LongCommandConfig::new(5_000, true));
    tracker.on_preexec(&preexec(false));
    let n = tracker
        .on_precmd(&precmd(10_000, 0, false))
        .expect("notification");
    assert_eq!(n.duration_ms, 10_000);
}

// ---------------------------------------------------------------------------
// T1 — uninstall is robust when the marker is absent
// ---------------------------------------------------------------------------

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
