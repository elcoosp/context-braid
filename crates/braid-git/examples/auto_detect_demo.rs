//! The M66 T1 auto-detection demo (`docs/milestones/M66.md`): builds a
//! throwaway `$HOME` with a shell history and a `JetBrains` recents file,
//! runs the candidate sources and the discovery engine's auto stage, and
//! prints the report — the same path the daemon's blocking pass and the
//! watcher loop drive in production.
//!
//! Run: `cargo run -p braid-git --example auto_detect_demo`.

use braid_git::auto_detect::{AutoDetectInputs, candidate_paths};
use braid_git::discovery::{RepoRoot, discover_from};
use std::fs;
use tempfile::TempDir;

fn main() -> anyhow::Result<()> {
    let home = TempDir::new()?;
    let home_path = home.path();

    // Source 1 — the shell history names one repository...
    let alpha = home_path.join("w").join("alpha");
    fs::create_dir_all(&alpha)?;
    let out = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&alpha)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::write(
        home_path.join(".zsh_history"),
        ": 1700000000:0;cd ~/w/alpha\ncd ~/w/notes\n",
    )?;
    fs::create_dir_all(home_path.join("w").join("notes"))?;

    // Source 2 — the editor recents name another.
    let beta = home_path.join("w").join("beta");
    fs::create_dir_all(&beta)?;
    let out = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&beta)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let recents = home_path
        .join(".config")
        .join("JetBrains")
        .join("IntelliJIdea2024.2")
        .join("options");
    fs::create_dir_all(&recents)?;
    fs::write(
        recents.join("recentProjects.xml"),
        "<application><component name=\"RecentProjectsManager\">\
             <option name=\"additionalInfo\"><map>\
             <entry key=\"$USER_HOME$/w/beta\"><value>\
             <RecentProjectMetaInfo opened=\"true\" />\
             </value></entry></map></option></component></application>",
    )?;

    let inputs = AutoDetectInputs::new(home_path);
    let candidates = candidate_paths(&inputs);
    println!("candidates ({}):", candidates.len());
    for candidate in &candidates {
        println!("  - {}", candidate.display());
    }

    let report = discover_from(&[], &[], &candidates);
    println!("\nauto-detected repositories ({}):", report.repos.len());
    for repo in &report.repos {
        println!(
            "  - {} {} (auto_detected={})",
            repo.name,
            repo.path.display(),
            repo.auto_detected
        );
    }
    println!("bare skipped: {}", report.bare_skipped);
    println!("issues: {}", report.issues.len());

    // The plain path is unchanged: no candidates, no repos.
    let plain = discover_from(&[RepoRoot::new(home_path.join("w/notes"))], &[], &[]);
    println!(
        "\nplain discover over an unrelated root: {} repos",
        plain.repos.len()
    );
    Ok(())
}
