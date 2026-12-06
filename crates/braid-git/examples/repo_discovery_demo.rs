//! M66 demo (`docs/milestones/M66.md`): build a sandbox tree with two
//! repositories, a bare repo, a non-repo folder and a pinned repo, then run
//! one discovery pass and print the report.
//!
//! Run: `cargo run -p braid-git --example repo_discovery_demo`

use braid_git::discovery::{RepoRoot, discover};
use std::process::Command;
use tempfile::TempDir;

fn init_repo(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("README.md"), "# demo\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let root = TempDir::new()?;
    let sandbox = root.path().join("sandbox");
    init_repo(&sandbox.join("alpha"))?;
    init_repo(&sandbox.join("vendor-cache/beta"))?;
    let bare_out = Command::new("git")
        .args(["init", "--bare", "-q", "objects.git"])
        .current_dir(&sandbox)
        .output()?;
    anyhow::ensure!(bare_out.status.success(), "git init --bare failed");
    std::fs::create_dir_all(sandbox.join("not-a-repo/scratch"))?;

    let pinned = root.path().join("pinned-outside");
    init_repo(&pinned)?;

    let roots = vec![RepoRoot {
        path: sandbox.clone(),
        depth: None,
        // M66 T1: `.gitignore`-style ignore globs per root.
        ignore: vec!["not-a-repo".to_string()],
    }];
    let report = discover(&roots, &[pinned]);

    println!("discovered {} repositories:", report.repos.len());
    for repo in &report.repos {
        println!(
            "  - {:<14} {}{}",
            repo.name,
            repo.path.display(),
            if repo.pinned { "  (pinned)" } else { "" }
        );
    }
    println!("bare repositories skipped: {}", report.bare_skipped);
    println!("issues: {}", report.issues.len());
    for issue in &report.issues {
        println!("  ! {}: {}", issue.path.display(), issue.reason);
    }
    Ok(())
}
