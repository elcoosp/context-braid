//! The glob-semantic tests of the discovery engine, moved out of
//! `discovery.rs` by the M1 A3 source-file budget when the M66 T1
//! auto-detection stage landed. Same fixtures and assertions as before the
//! move (the engine's T1 glob contract is unchanged).

use anyhow::{Result, ensure};
use braid_git::discovery::{RepoRoot, discover};
use std::fs;
use std::path::Path;
use std::process::Command;

fn init_repo(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// A glob without `/` matches directory names at any depth (gitignore
/// basename semantics via `gix::glob`).
#[test]
fn name_glob_skips_whole_subtrees() -> Result<()> {
    let root = tempfile::tempdir()?;
    init_repo(&root.path().join("node_modules/ignored"))?;
    init_repo(&root.path().join("kept"))?;
    let report = discover(
        &[RepoRoot {
            path: root.path().to_path_buf(),
            depth: None,
            ignore: vec!["node_modules".to_string()],
        }],
        &[],
    );
    let names: Vec<_> = report.repos.iter().map(|repo| repo.name.as_str()).collect();
    ensure!(
        names == ["kept"],
        "ignored subtree must not contribute repos: {names:?}"
    );
    Ok(())
}

/// A pattern with `/` matches the root-relative path.
#[test]
fn relative_glob_matches_paths() -> Result<()> {
    let root = tempfile::tempdir()?;
    init_repo(&root.path().join("a/hidden"))?;
    init_repo(&root.path().join("a/visible"))?;
    let report = discover(
        &[RepoRoot {
            path: root.path().to_path_buf(),
            depth: None,
            ignore: vec!["a/hidden".to_string()],
        }],
        &[],
    );
    let names: Vec<_> = report.repos.iter().map(|repo| repo.name.as_str()).collect();
    ensure!(
        names == ["visible"],
        "relative glob must skip a/hidden: {names:?}"
    );
    Ok(())
}

/// An unparsable ignore glob is reported, never fatal.
#[test]
fn unparsable_glob_becomes_an_issue() -> Result<()> {
    let root = tempfile::tempdir()?;
    let report = discover(
        &[RepoRoot {
            path: root.path().to_path_buf(),
            depth: Some(0),
            ignore: vec![String::new()],
        }],
        &[],
    );
    ensure!(
        report
            .issues
            .iter()
            .any(|issue| issue.reason.contains("unparsable ignore glob")),
        "the unparsable glob must be reported: {:?}",
        report.issues
    );
    Ok(())
}
