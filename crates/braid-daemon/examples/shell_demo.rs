//! M184 demo (`docs/milestones/M184.md`): drives the shell integrator
//! and command tracker end-to-end — installs the zsh prompt hooks into a
//! temp rc (with backup), shows the marker block, uninstalls and proves
//! the rc is restored byte-for-byte (A1), then runs a recorded 30 s
//! command through the tracker in an unfocused terminal and shows the
//! one notification with exit status (A2), the focused-terminal
//! suppression (T2), and the threshold gate.
//!
//! ```sh
//! cargo run -p braid-daemon --example shell_demo
//! ```

use braid_daemon::shell::{CommandTracker, MARKER_BEGIN, MARKER_END, ShellIntegrator};
use braid_model::shell::{LongCommandConfig, PromptReport, ShellKind};
use std::fs;
use std::path::Path;

const THIRTY_S: u64 = 30_000;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let rc = dir.path().join(".zshrc");
    let backup = dir.path().join(".zshrc.braid.bak");
    let original = "# my zsh rc\nalias g=git\nexport EDITOR=vim\n";
    fs::write(&rc, original)?;

    let integ = ShellIntegrator::new();
    let plan = integ.plan(
        ShellKind::Zsh,
        rc.to_str().ok_or("non-utf8 rc path")?,
        backup.to_str().ok_or("non-utf8 backup path")?,
    );

    println!("M184 shell integration — zsh precmd/preexec hooks\n");

    // T1: install the marker block with backup.
    integ.install(&plan)?;
    let after = fs::read_to_string(&rc)?;
    println!(
        "1. install → marker present: {}",
        after.contains(MARKER_BEGIN)
    );
    let backup_ok = Path::new(&backup).exists();
    let backup_eq = fs::read_to_string(&backup)? == original;
    println!("   backup created: {backup_ok}");
    println!("   backup == original: {backup_eq}");

    // A1: uninstall restores the rc byte-for-byte.
    integ.uninstall(&plan)?;
    let restored = fs::read_to_string(&rc)?;
    println!(
        "2. uninstall → rc restored byte-for-byte: {}",
        restored == original
    );
    println!(
        "   marker gone: {}",
        !restored.contains(MARKER_BEGIN) && !restored.contains(MARKER_END)
    );

    // The hook script body (T1: cwd + duration + exit, no arguments).
    let block = integ.hook_script(ShellKind::Zsh);
    println!(
        "3. zsh hook block reports --cwd={}, --focused={}, no --args={}",
        block.contains("--cwd"),
        block.contains("--focused"),
        !block.contains("--args")
    );

    // A2: a 30 s command in an unfocused terminal → one notification
    // with exit status.
    let tracker = CommandTracker::new(LongCommandConfig::new(THIRTY_S, true));
    tracker.on_preexec(&PromptReport::preexec("/repo", "feat/x", false));
    if let Some(n) = tracker.on_precmd(&PromptReport::precmd("/repo", "feat/x", THIRTY_S, 1, false))
    {
        println!(
            "4. 30s command, unfocused → notification: duration={}ms, exit={}, cwd={}",
            n.duration_ms, n.exit_status, n.cwd
        );
    }
    // A2: "one notification" — a second precmd produces nothing.
    let dup = tracker.on_precmd(&PromptReport::precmd("/repo", "feat/x", THIRTY_S, 1, false));
    println!(
        "5. second precmd → duplicate notification: {}",
        dup.is_some()
    );

    // T2: a 30 s command in a focused terminal is suppressed.
    tracker.on_preexec(&PromptReport::preexec("/repo", "feat/x", true));
    let suppressed = tracker.on_precmd(&PromptReport::precmd("/repo", "feat/x", THIRTY_S, 0, true));
    println!(
        "6. 30s command, focused → suppressed: {}",
        suppressed.is_none()
    );

    // T2: a 5 s command is below the 30 s threshold.
    tracker.on_preexec(&PromptReport::preexec("/repo", "feat/x", false));
    let sub = tracker.on_precmd(&PromptReport::precmd("/repo", "feat/x", 5_000, 0, false));
    println!(
        "7. 5s command, unfocused → below threshold, no notification: {}",
        sub.is_none()
    );

    Ok(())
}
