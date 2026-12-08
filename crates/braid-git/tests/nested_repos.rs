//! M87 (`docs/milestones/M87.md`) acceptance tests for submodules and
//! nested repositories.
//!
//! The first two tests pin the plan's acceptance criteria verbatim:
//! > **A1.** Fixture with 3 levels of nesting is rendered correctly.
//! > **A2.** No repo appears twice.
//!
//! Fixtures shell out to the `git` CLI (the `repo_discovery.rs`
//! convention); local-path submodules ride `protocol.file.allow=always`
//! so the suite stays offline (INV-08).

use anyhow::{Context, Result, ensure};
use braid_git::discovery::{DiscoveredRepo, RepoRoot, discover};
use braid_git::nested::{ChildKind, child_repos};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .with_context(|| format!("running git {args:?} in {}", dir.display()))?;
    ensure!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Creates a non-bare git repository with one commit at `repo_dir`.
fn init_repo(repo_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(repo_dir)?;
    run_git(repo_dir, &["init", "-b", "main"])?;
    run_git(repo_dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(repo_dir, &["config", "user.name", "CI"])?;
    std::fs::write(repo_dir.join("README.md"), "# nested fixture\n")?;
    run_git(repo_dir, &["add", "."])?;
    run_git(repo_dir, &["commit", "-m", "feat: seed"])?;
    Ok(())
}

/// Adds `source` as an initialized local-path submodule at `subdir` of
/// `parent` and commits the gitlink (T1's registered-submodule fixture).
fn add_submodule(parent: &Path, source: &Path, subdir: &str) -> Result<()> {
    let rel = source.strip_prefix(parent).map_or_else(
        |_err| source.to_string_lossy().into_owned(),
        |p| p.to_string_lossy().into_owned(),
    );
    run_git(
        parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &rel,
            subdir,
        ],
    )?;
    run_git(parent, &["commit", "-m", "chore: add submodule"])?;
    Ok(())
}

/// Indexes the report's entries by name; lookup failures are errors, never
/// panics (the workspace lints deny `panic`/`expect` in test targets too).
fn by_name(repos: &[DiscoveredRepo]) -> HashMap<&str, &DiscoveredRepo> {
    repos
        .iter()
        .map(|repo| (repo.name.as_str(), repo))
        .collect()
}

/// M87 A1 (pinned verbatim in the module docs): a parent repo containing a
/// nested repo which itself contains a nested repo — three levels — is
/// discovered as a correct parent→child chain, every level with its own
/// independent entry.
#[test]
fn a1_three_levels_of_nesting_render_correctly() -> Result<()> {
    let root = TempDir::new()?;
    let app = root.path().join("app");
    let mid = app.join("services/mid");
    let leaf = mid.join("modules/leaf");
    init_repo(&app)?;
    init_repo(&mid)?;
    init_repo(&leaf)?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    let names: Vec<String> = report.repos.iter().map(|r| r.name.clone()).collect();
    ensure!(
        names == ["app", "leaf", "mid"],
        "all three levels must be discovered, sorted by name: {names:?}"
    );
    let index = by_name(&report.repos);
    let mid_entry = index
        .get("mid")
        .ok_or_else(|| anyhow::anyhow!("mid missing: {names:?}"))?;
    let leaf_entry = index
        .get("leaf")
        .ok_or_else(|| anyhow::anyhow!("leaf missing: {names:?}"))?;
    let app_entry = index
        .get("app")
        .ok_or_else(|| anyhow::anyhow!("app missing: {names:?}"))?;
    // The child relation chains the levels: app is a root workspace,
    // mid hangs under app, leaf hangs under mid.
    ensure!(
        app_entry.child_of.is_none(),
        "the top-level repo is nobody's child"
    );
    ensure!(
        mid_entry.child_of.as_deref() == Some(app.as_path()),
        "mid's parent must be app, got {:?}",
        mid_entry.child_of
    );
    ensure!(
        leaf_entry.child_of.as_deref() == Some(mid.as_path()),
        "leaf's parent must be mid, got {:?}",
        leaf_entry.child_of
    );
    // The parent summaries mirror the chain (T2: parent status shows the
    // summarized child state). `app` summarizes everything nested in its
    // tree (mid and, through mid, leaf); `mid` summarizes leaf.
    let app_children = child_repos(&app);
    let app_names: Vec<&str> = app_children.iter().map(|c| c.name.as_str()).collect();
    ensure!(
        app_names == ["leaf", "mid"],
        "app must summarize both nested levels, sorted: {app_names:?}"
    );
    let mid_children = child_repos(&mid);
    ensure!(
        mid_children.len() == 1 && mid_children[0].name == "leaf",
        "mid must summarize leaf: {:?}",
        mid_children
    );
    ensure!(
        child_repos(&leaf).is_empty(),
        "the leaf repo has no children"
    );
    Ok(())
}

/// M87 A2 (pinned verbatim in the module docs): a registered submodule,
/// the same repository also pinned explicitly, and a symlink pointing at a
/// discovered repo — the catalogue never lists the same repository twice.
#[test]
fn a2_no_repo_appears_twice() -> Result<()> {
    let root = TempDir::new()?;
    let parent = root.path().join("mono");
    let lib_src = root.path().join("lib-src");
    init_repo(&parent)?;
    init_repo(&lib_src)?;
    add_submodule(&parent, &lib_src, "vendor/lib")?;

    // A symlink to the pinned source repo, parked inside the root: the
    // target is already discovered directly, the symlink must not clone it.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&lib_src, root.path().join("lib-link"))?;

    let report = discover(
        &[RepoRoot::new(root.path())],
        std::slice::from_ref(&lib_src),
    );
    let canonical: Vec<String> = report
        .repos
        .iter()
        .map(|r| {
            std::fs::canonicalize(&r.path).map_or_else(
                |_| r.path.to_string_lossy().into_owned(),
                |c| c.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let mut sorted: Vec<String> = canonical.clone();
    sorted.sort();
    sorted.dedup();
    ensure!(
        sorted.len() == canonical.len(),
        "A2 violated — a repository appears twice: {canonical:?}"
    );
    ensure!(
        canonical.len() == 3,
        "expected mono, lib-src (pinned) and vendor/lib exactly: {canonical:?}"
    );
    let index = by_name(&report.repos);
    let pinned = index
        .get("lib-src")
        .ok_or_else(|| anyhow::anyhow!("lib-src missing: {canonical:?}"))?;
    ensure!(
        pinned.pinned,
        "the explicit pin wins over the in-root discovery"
    );
    Ok(())
}

/// T1: an initialized submodule is discovered as an independent child and
/// marked `submodule: true` (its git dir lives in the superproject's
/// `.git/modules/` — the git-native layout, no guessing).
#[test]
fn initialized_submodules_are_children_marked_as_submodules() -> Result<()> {
    let root = TempDir::new()?;
    let parent = root.path().join("mono");
    let lib_src = root.path().join("lib-src");
    init_repo(&parent)?;
    init_repo(&lib_src)?;
    add_submodule(&parent, &lib_src, "vendor/lib")?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    let index = by_name(&report.repos);
    let submodule = index
        .get("lib")
        .ok_or_else(|| anyhow::anyhow!("submodule entry missing: {:?}", report.repos))?;
    ensure!(
        submodule.submodule,
        "the initialized submodule must be marked: {submodule:?}"
    );
    ensure!(
        submodule.child_of.as_deref() == Some(parent.as_path()),
        "the submodule's parent is the superproject: {:?}",
        submodule.child_of
    );
    let mono = index
        .get("mono")
        .ok_or_else(|| anyhow::anyhow!("superproject entry missing: {:?}", report.repos))?;
    ensure!(
        !mono.submodule,
        "the superproject itself is not a submodule"
    );
    Ok(())
}

/// T2: the parent summary classifies registered submodules (`.gitmodules`)
/// distinctly from plain nested repos and reports branch + dirtiness.
#[test]
fn parent_summary_classifies_submodules_and_nested_repos() -> Result<()> {
    let root = TempDir::new()?;
    let parent = root.path().join("mono");
    let lib_src = root.path().join("lib-src");
    init_repo(&parent)?;
    init_repo(&lib_src)?;
    add_submodule(&parent, &lib_src, "vendor/lib")?;
    // A plain nested repo (not registered anywhere).
    init_repo(&parent.join("tools/nested"))?;
    // An edit in the nested repo: the parent summary must see it (T2).
    std::fs::write(parent.join("tools/nested/wip.txt"), "dirty\n")?;

    let children = child_repos(&parent);
    ensure!(
        children.len() == 2,
        "the submodule and the nested repo are the two direct children: {children:?}"
    );
    let submodule = children
        .iter()
        .find(|c| c.name == "lib")
        .ok_or_else(|| anyhow::anyhow!("submodule missing from summary: {children:?}"))?;
    ensure!(
        submodule.kind == ChildKind::Submodule,
        "registered submodule classified via .gitmodules: {:?}",
        submodule.kind
    );
    let nested = children
        .iter()
        .find(|c| c.name == "nested")
        .ok_or_else(|| anyhow::anyhow!("nested repo missing from summary: {children:?}"))?;
    ensure!(
        nested.kind == ChildKind::Nested,
        "an unregistered nested repo is kind Nested: {:?}",
        nested.kind
    );
    ensure!(
        nested.dirty == 1,
        "the uncommitted file makes the child dirty (T2): {:?}",
        nested
    );
    ensure!(
        nested.branch == "main" && submodule.branch == "main",
        "children report their own branches: nested={} submodule={}",
        nested.branch,
        submodule.branch
    );
    Ok(())
}

/// T3 (symlinks): a symlink loop inside a discovered repo neither hangs
/// the walk nor fabricates entries, and a symlink pointing at the walking
/// parent's own subtree never duplicates a repo (M66 T4 loop safety stays).
#[test]
fn symlinks_inside_repos_never_duplicate_or_hang() -> Result<()> {
    let root = TempDir::new()?;
    let parent = root.path().join("mono");
    init_repo(&parent)?;
    // A symlink loop inside the repo...
    #[cfg(unix)]
    std::os::unix::fs::symlink(parent.join("loop"), parent.join("loop"))?;
    // ...and a symlink to the repo itself, from a subdirectory.
    std::fs::create_dir_all(parent.join("docs"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&parent, parent.join("docs/self-link"))?;

    let report = discover(&[RepoRoot::new(root.path())], &[]);
    let paths: Vec<String> = report
        .repos
        .iter()
        .map(|r| r.path.to_string_lossy().into_owned())
        .collect();
    ensure!(
        paths.len() == 1,
        "exactly the parent repo is discovered, symlinks add nothing: {paths:?}"
    );
    ensure!(
        report.repos[0].name == "mono",
        "the single entry is the parent repo: {:?}",
        report.repos
    );
    Ok(())
}

/// T1: the children of an explicitly pinned repository are discovered too —
/// the user pinned the parent, so its nested repos surface as children.
#[test]
fn pinned_repos_have_their_children_discovered() -> Result<()> {
    let root = TempDir::new()?;
    let pinned_parent = root.path().join("pinned");
    init_repo(&pinned_parent)?;
    init_repo(&pinned_parent.join("crates/inner"))?;

    let report = discover(&[], &[pinned_parent.clone()]);
    let names: Vec<String> = report.repos.iter().map(|r| r.name.clone()).collect();
    ensure!(
        names == ["inner", "pinned"],
        "the pinned parent and its nested child both appear: {names:?}"
    );
    let index = by_name(&report.repos);
    let inner = index
        .get("inner")
        .ok_or_else(|| anyhow::anyhow!("inner missing: {names:?}"))?;
    ensure!(
        inner.child_of.as_deref() == Some(pinned_parent.as_path()),
        "the nested child's parent is the pinned repo: {:?}",
        inner.child_of
    );
    Ok(())
}
