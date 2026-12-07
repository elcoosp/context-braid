//! M64 demo (`docs/milestones/M64.md`): terminal-based editors detection —
//! a synthetic process sweep with Neovim hosted by each registry terminal
//! (iTerm2, Terminal.app, kitty, Ghostty), detected through the registry
//! `exe_names` with the hosting terminal resolved by the ppid walk and the
//! dashboard tab carrying the M57 focus address.
//!
//! Run with `cargo run -p braid-daemon --example terminal_editors_demo`.

use braid_daemon::terminal_editors::{detect_terminal_editors, editor_tab};
use braid_platform::ProcessSample;
use std::path::PathBuf;

fn sample(
    proc_id: u32,
    parent_id: u32,
    exe: &str,
    tty: Option<&str>,
    cwd: Option<&str>,
) -> ProcessSample {
    ProcessSample {
        pid: proc_id,
        ppid: parent_id,
        uid: 501,
        exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
        args: Vec::new(),
        cwd: cwd.map(std::path::PathBuf::from),
        tty: tty.map(std::string::ToString::to_string),
    }
}

fn main() {
    // The sweep: four hosts, each running Neovim in a repo (M64 A1).
    let mut samples = Vec::new();
    for (host_pid, host_exe, tty) in [
        (90u32, "iTerm2", "/dev/ttys900"),
        (91, "Terminal", "/dev/ttys910"),
        (92, "kitty", "/dev/ttys920"),
        (93, "ghostty", "/dev/ttys930"),
    ] {
        samples.push(sample(host_pid, 1, host_exe, Some(tty), None));
        samples.push(sample(
            host_pid + 100,
            host_pid,
            "nvim",
            Some("/dev/ttys901"),
            Some("/repos/demo"),
        ));
    }
    let hits = detect_terminal_editors(&samples, 501, &|cwd| {
        if cwd.starts_with("/repos/demo") {
            Some(PathBuf::from("/repos/demo"))
        } else {
            None
        }
    });

    println!("== M64 terminal editors in the sweep ==");
    for hit in &hits {
        println!(
            "  pid={pid:<4} editor={editor:<8} host={host:<14} tty={tty:<14} repo={repo:?}",
            pid = hit.pid,
            editor = hit.editor_id,
            host = hit.host_terminal_id.unwrap_or("?"),
            tty = hit.tty.as_deref().unwrap_or("?"),
            repo = hit.repo,
        );
    }
    println!("\n== synthesized dashboard tabs (M57 focus address attached) ==");
    for hit in &hits {
        let tab = editor_tab(hit, 1);
        println!(
            "  browser={:<8} tab_id={:<12} title=\"{}\" tty={:?}",
            tab.browser,
            tab.tab_id,
            tab.title,
            tab.tty.as_deref(),
        );
    }
}
