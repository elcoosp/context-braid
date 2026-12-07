//! M57 demo (`docs/milestones/M57.md`): the registry-driven terminal
//! focus capability — the capability matrix, the per-driver focus plan for
//! a sample session tty and the configured-terminal open plan, executed
//! end-to-end against the deterministic fake platform (no real spawns).
//!
//! Run with `cargo run -p braid-platform --example terminal_focus_demo`.

use braid_platform::fake::FakeAppActivator;
use braid_platform::terminal::{
    FocusNote, TerminalTarget, act_argv, capability_matrix, focus_session, open_flow,
    resolve_terminal,
};

fn main() -> anyhow::Result<()> {
    // T3: the capability matrix is the docs/settings surface.
    println!("== M57 terminal focus capability matrix ==");
    for row in capability_matrix() {
        println!(
            "  {id:<14} {kind:<11} driver={driver:<15} session_targeting={targeting} bundle={bundle:?}",
            id = row.id,
            kind = row.kind,
            driver = row.driver,
            targeting = row.session_targeting,
            bundle = row.bundle_id,
        );
    }

    // T1: the per-driver plan for one session tty (scripted fake — no
    // real process is spawned here).
    println!("\n== focus plan per terminal for tty /dev/ttys007 ==");
    for id in ["terminal-app", "kitty", "wezterm", "tmux", "ghostty"] {
        let entry = resolve_terminal(id).map_err(anyhow::Error::msg)?;
        let flow = braid_platform::terminal::focus_flow(
            entry,
            &TerminalTarget::Tty("/dev/ttys007".into()),
        )
        .map_err(anyhow::Error::msg)?;
        println!(
            "  {} driver={} query={} act={} degraded={}",
            id,
            flow.driver.registry_id(),
            flow.query.as_ref().map_or(0, std::vec::Vec::len),
            act_argv(&flow.act_template, "%17").join(" "),
            flow.degraded,
        );
    }

    // A1/A2 end to end on the fake: kitty resolves the window id through
    // its remote-control query; a query miss degrades to the app (the
    // report carries the honest state).
    let fake = FakeAppActivator::default();
    fake.push_terminal_query_output(Ok(
        r#"{"tabs":[{"id":1,"windows":[{"id":31,"foreground_processes":[{"pid":9,"tty":"/dev/ttys007"}]}]}]}"#.into(),
    ));
    let report = focus_session(&fake, "kitty", &TerminalTarget::Tty("/dev/ttys007".into()))
        .map_err(|reason| anyhow::anyhow!("{reason}"))?;
    println!("\n== scripted kitty focus ==\n  report = {report:?}");
    println!("  raised argv = {:?}", fake.focused_terminal_sessions()[0]);

    let miss = FakeAppActivator::default();
    miss.push_terminal_query_output(Ok("[]".into()));
    let report = focus_session(&miss, "kitty", &TerminalTarget::Tty("/dev/ttys999".into()))
        .map_err(|reason| anyhow::anyhow!("{reason}"))?;
    assert_eq!(report.note, FocusNote::AppFallback);
    println!("  query miss → {report:?}");

    // T4: the configured preferred terminal replaces the hard-coded
    // `open -a Terminal`.
    let entry = resolve_terminal("ghostty").map_err(anyhow::Error::msg)?;
    let open = open_flow(entry, "/repos/demo").map_err(anyhow::Error::msg)?;
    println!(
        "\n== open in the configured terminal ==\n  argv = {:?}",
        open.act_template,
    );
    Ok(())
}
