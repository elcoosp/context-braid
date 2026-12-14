//! M154 demo — disposable verification sandboxes
//! (`docs/milestones/M154.md`): runs the A1 escape attempts (a planted
//! caller secret, a `~/.ssh` read, a network probe) under the default and
//! strict presets against a real temporary repository and prints the tier
//! facts each run carried.
//!
//! Run with:
//! ```
//! cargo run -p braid-git --example sandbox_demo
//! ```

use braid_git::sandbox::{
    SandboxPolicy, SandboxPreset, TierAvailability, run_sandboxed, select_tier,
};
use std::process::Command;
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let root = tempfile::TempDir::new()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let out = Command::new("git").args(args).current_dir(&repo).output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "demo@contextbraid.dev"])?;
    git(&["config", "user.name", "Demo"])?;
    std::fs::write(repo.join("a.txt"), "seed\n")?;
    git(&["add", "."])?;
    git(&["commit", "-m", "feat: seed"])?;
    println!("fixture repository: {}", repo.display());

    let availability = TierAvailability::detect();
    println!(
        "tiers detected: macos_sandbox={} container={:?}",
        availability.macos_sandbox, availability.container
    );

    // The presets (T2).
    for (name, policy) in [
        ("cargo", SandboxPolicy::preset(SandboxPreset::Cargo)),
        ("npm", SandboxPolicy::preset(SandboxPreset::Npm)),
        ("pytest", SandboxPolicy::preset(SandboxPreset::Pytest)),
    ] {
        let choice = select_tier(&policy, &availability)?;
        println!(
            "preset {name}: tier={} network_denied={}",
            choice.tier, choice.network_denied
        );
    }

    // A1 escape attempt 1: a planted caller secret.
    // SAFETY: single-threaded demo setup before any child spawns; the
    // variable name is the demo's own (no other thread reads it).
    unsafe { std::env::set_var("BRAID_DEMO_SECRET", "do-not-leak") };
    let out = run_sandboxed(
        &repo,
        "sh",
        &["-c", "printf %s \"$BRAID_DEMO_SECRET\""],
        &SandboxPolicy::default(),
        Duration::from_secs(10),
    )?;
    println!(
        "escape 1 (env): leaked={} passed={}",
        out.log.contains("do-not-leak"),
        out.passed()
    );

    // A1 escape attempt 2: the ~/.ssh read under the strict preset.
    let outcome = run_sandboxed(
        &repo,
        "sh",
        &["-c", "test -r \"$HOME/.ssh\""],
        &SandboxPolicy::strict(),
        Duration::from_secs(10),
    );
    match outcome {
        Err(err) => println!("escape 2 (~/.ssh): refused (fail closed): {err:#}"),
        Ok(run) => println!(
            "escape 2 (~/.ssh): tier={} denied={} passed={}",
            run.facts.tier,
            run.facts.network_denied,
            run.passed()
        ),
    }

    // A2: a real toolchain probe under the cargo preset.
    let out = run_sandboxed(
        &repo,
        "git",
        &["--version"],
        &SandboxPolicy::preset(SandboxPreset::Cargo),
        Duration::from_secs(10),
    )?;
    println!(
        "a2 probe (git --version under cargo preset): passed={}",
        out.passed()
    );
    Ok(())
}
