//! M56 example (`docs/milestones/M56.md`): the CLI-agent integration
//! surfaces without a daemon. It previews every `braid integrate <agent>`
//! (Codex CLI config merge, opencode plugin, the `braid run` guidance for
//! the agents without a documented hook), maps the recorded payload
//! fixtures onto ASP reports and shows the `braid run` identity
//! resolution through the signature database.
//!
//! Run with `cargo run -p braid-cli --example agent_integrations_demo`.

use anyhow::Context as _;
use braid_cli::cli_agents::{
    agent_id_for_command, map_codex_notify, map_opencode_event, preview_codex_config,
};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixtures = manifest.join("tests/fixtures/cli-agents");
    let braid_bin = Path::new("/usr/local/bin/braid");

    println!("== braid integrate codex-cli (preview) ==");
    let scratch = tempfile::tempdir()?;
    let config = scratch.path().join("config.toml");
    std::fs::write(&config, "model = \"gpt-5.1\"\n")?;
    println!("{}", preview_codex_config(&config, braid_bin)?);

    println!("\n== recorded Codex notify payload → asp.report ==");
    let payload = std::fs::read_to_string(fixtures.join("codex-turn-complete.json"))?;
    let report = map_codex_notify(&payload)?
        .context("recorded Codex notify payload maps to an ASP report")?;
    println!(
        "state={:?} agent={} session={} cwd={:?} title={:?}",
        report.state, report.agent, report.session_id, report.cwd, report.title
    );

    println!("\n== recorded opencode event → asp.report ==");
    for name in [
        "opencode-session-created.json",
        "opencode-session-idle.json",
    ] {
        let payload = std::fs::read_to_string(fixtures.join(name))?;
        let report = map_opencode_event(&payload)?
            .with_context(|| format!("{name} maps to an ASP report"))?;
        println!(
            "{name}: state={:?} session={}",
            report.state, report.session_id
        );
    }

    println!("\n== `braid run` identity resolution (signature DB) ==");
    for command in [
        "codex",
        "/usr/local/bin/gemini",
        "aider",
        "goose",
        "opencode",
        "my-long-task",
    ] {
        println!("{command:<24} → {}", agent_id_for_command(command));
    }

    println!("\n== agents without a documented hook (M56 T1 fallback) ==");
    for agent in ["gemini-cli", "aider", "goose"] {
        println!("{agent}: braid run -- {agent} ...");
    }
    Ok(())
}
