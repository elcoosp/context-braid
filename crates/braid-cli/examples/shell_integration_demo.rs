//! M184 demo (`docs/milestones/M184.md`): the shell-integration loop —
//! install the zsh hook block into a temp rc, show the hook scripts the
//! prompts run, fold a 30 s unfocused command through the daemon's
//! command tracker (A2: one notification with the exit status), then
//! uninstall byte-exact (A1). No daemon, no shell execution (INV-11).
//!
//! ```sh
//! cargo run -p braid-cli --example shell_integration_demo
//! ```

use braid_cli::cli_args::{IntegrateAction, ShellKindArg};
use braid_cli::cli_shell::parse_report_params;
use braid_daemon::shell::{CommandTracker, LongCommandConfig, ShellIntegrator};
use braid_model::shell::PromptReport;
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("braid-m184-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let rc = dir.join(".zshrc");
    std::fs::write(&rc, "alias g=git\n")?;

    println!("M184 shell integration demo\n");

    // 1. Install into a temp rc (the real arm, `--rc` override).
    braid_cli::cli_shell::run_shell_integrate(
        IntegrateAction::Install,
        ShellKindArg::Zsh,
        Some(&rc),
    )?;

    // 2. The hook block the prompts now run (cwd/duration/exit/focused
    //    only — never the command arguments, INV-08).
    let integrator = ShellIntegrator::new();
    let block = integrator.hook_script(braid_model::shell::ShellKind::Zsh);
    println!("2. the installed hook block:");
    for line in block.lines().skip(1).take(4) {
        println!("   {line}");
    }

    // 3. A 30 s command in an unfocused terminal folds through the
    //    daemon's tracker → one notification with the exit status (A2).
    let tracker = CommandTracker::new(LongCommandConfig::new(30_000, true));
    let preexec = parse_report_params(
        "preexec",
        Some("/repo"),
        Some("feat/x"),
        None,
        None,
        Some(""),
    );
    tracker.on_preexec(&PromptReport {
        cwd: preexec.cwd,
        branch: preexec.branch,
        command_duration_ms: 0,
        exit_status: None,
        terminal_focused: preexec.terminal_focused,
    });
    let precmd = parse_report_params(
        "precmd",
        Some("/repo"),
        Some("feat/x"),
        Some("30000"),
        Some("1"),
        Some(""),
    );
    let notification = tracker.on_precmd(&PromptReport {
        cwd: precmd.cwd.clone(),
        branch: precmd.branch.clone(),
        command_duration_ms: precmd.duration_ms,
        exit_status: Some(precmd.exit_status),
        terminal_focused: precmd.terminal_focused,
    });
    match notification {
        Some(n) => println!(
            "3. A2: one notification → cwd={}, branch={}, {} ms, exit {}",
            n.cwd, n.branch, n.duration_ms, n.exit_status
        ),
        None => println!("3. no notification (suppressed or below threshold)"),
    }

    // 4. Uninstall → byte-exact restore (A1).
    braid_cli::cli_shell::run_shell_integrate(
        IntegrateAction::Uninstall,
        ShellKindArg::Zsh,
        Some(&rc),
    )?;
    println!(
        "4. A1: rc restored byte-for-byte: {:?}",
        std::fs::read_to_string(&rc)?
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
