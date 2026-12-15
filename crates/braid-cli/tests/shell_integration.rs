//! M184 (`docs/milestones/M184.md`) — the CLI wire-up: the
//! `braid integrate shell` arm (T1: "installed via `braid integrate
//! shell` with backup/uninstall") and the prompt-hook report entry whose
//! failures never block a prompt (T3: "robust when the daemon is down").
//!
//! The plan-pinning acceptance criterion (quoted where the test pins it):
//!
//! > **A1.** Prompt overhead measured < 5 ms p95; uninstall restores rc
//! > files exactly.
//!
//! The byte-exact restore is asserted at the CLI level (the daemon core
//! pins the same property in `crates/braid-daemon/src/shell.rs`); the
//! hook-argv parse pins the T1 vocabulary (cwd/branch + duration + exit +
//! focused — never the command arguments, INV-08).

use braid_cli::cli_args::{IntegrateAction, ShellKindArg};
use braid_cli::cli_shell::{parse_focused, parse_report_params, run_shell_integrate};

fn temp_rc(tag: &str) -> anyhow::Result<(std::path::PathBuf, std::path::PathBuf)> {
    let dir = std::env::temp_dir().join(format!("braid-m184-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let rc = dir.join(".zshrc");
    let backup = dir.join(".zshrc.braid.bak");
    Ok((rc, backup))
}

/// **A1** (the plan-pinning test): "uninstall restores rc files exactly."
/// The CLI arm installs the marker block into a temp rc (with backup),
/// then uninstalls and asserts the byte-for-byte restore; the second
/// install is idempotent-refused (T1).
#[test]
fn a1_integrate_shell_uninstall_restores_rc_files_exactly() -> anyhow::Result<()> {
    let (rc, backup) = temp_rc("a1")?;
    let original = "alias g=git\nexport EDITOR=vim\n";
    std::fs::write(&rc, original)?;

    run_shell_integrate(IntegrateAction::Install, ShellKindArg::Zsh, Some(&rc))?;
    let after_install = std::fs::read_to_string(&rc)?;
    assert!(
        after_install.contains("context-braid shell integration"),
        "the marker block landed in the rc"
    );
    assert!(
        after_install.starts_with(original),
        "user content preserved"
    );
    assert_eq!(
        std::fs::read_to_string(&backup)?,
        original,
        "backup == original"
    );

    // T1: idempotent install is refused with the localized message.
    let second = run_shell_integrate(IntegrateAction::Install, ShellKindArg::Zsh, Some(&rc));
    assert!(
        second.is_err(),
        "the second install is refused (AlreadyInstalled)"
    );

    run_shell_integrate(IntegrateAction::Uninstall, ShellKindArg::Zsh, Some(&rc))?;
    let restored = std::fs::read_to_string(&rc)?;
    assert_eq!(
        restored, original,
        "A1: uninstall restores rc files exactly"
    );
    Ok(())
}

/// T1: the preview arm prints the hook block without touching the rc.
#[test]
fn t1_preview_prints_the_hook_block_without_writing() -> anyhow::Result<()> {
    let (rc, _backup) = temp_rc("preview")?;
    std::fs::write(&rc, "alias x=y\n")?;
    run_shell_integrate(IntegrateAction::Preview, ShellKindArg::Zsh, Some(&rc))?;
    let untouched = std::fs::read_to_string(&rc)?;
    assert_eq!(untouched, "alias x=y\n", "the preview never writes the rc");
    Ok(())
}

/// T1: "Prompt hooks (precmd/preexec) ... report cwd/repo and command
/// duration (not arguments by default)" — the hook script's argv maps to
/// the `shell.report` params; the focused flag parses leniently (the
/// hook passes an unset env var as the empty string).
#[test]
fn t1_hook_argv_maps_to_report_params_without_arguments() {
    // The zsh precmd line the hook script emits.
    let params = parse_report_params(
        "precmd",
        Some("/repo"),
        Some("feat/x"),
        Some("1760000000000"),
        Some("1"),
        Some(""),
    );
    assert_eq!(params.phase, "precmd");
    assert_eq!(params.cwd, "/repo");
    assert_eq!(params.branch, "feat/x");
    assert_eq!(params.duration_ms, 1_760_000_000_000);
    assert_eq!(params.exit_status, 1);
    assert!(
        !params.terminal_focused,
        "the empty focused flag is unfocused"
    );

    // The preexec line: no duration/exit vocabulary at all.
    let pre = parse_report_params(
        "preexec",
        Some("/repo"),
        Some("feat/x"),
        None,
        None,
        Some("1"),
    );
    assert_eq!(pre.phase, "preexec");
    assert_eq!(pre.duration_ms, 0);
    assert!(pre.terminal_focused, "focused=1 parses true");

    // The focused flag vocabulary.
    assert!(parse_focused("true"));
    assert!(parse_focused("YES"));
    assert!(!parse_focused("0"));
    assert!(!parse_focused("anything-else"));

    // T1/INV-08: the params never carry command arguments — the wire
    // vocabulary has no args field at all.
    let _ = serde_json::to_string(&params).expect("serializable");
}

/// T3: "robust when the daemon is down" — the report entry against a
/// socket that does not exist succeeds silently (the hook never blocks a
/// prompt; M55 T4 hook discipline mirrored here).
#[test]
fn t3_report_arm_is_silent_when_the_daemon_is_down() {
    let missing = std::env::temp_dir().join(format!("braid-m184-no-socket-{}", std::process::id()));
    let result = braid_cli::cli_shell::run_shell_report(
        Some(&missing),
        parse_report_params(
            "precmd",
            Some("/repo"),
            None,
            Some("31000"),
            Some("0"),
            Some("0"),
        ),
    );
    assert!(result.is_ok(), "T3: the report arm never fails the prompt");
}
