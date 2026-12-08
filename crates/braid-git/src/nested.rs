//! Submodules and nested repositories (M87, `docs/milestones/M87.md`):
//! the parent-side summary the dashboard renders under a repository's
//! status (T2: "Parent status shows summarized child state; actions
//! operate on the correct root" — the child's own path is the action root).
//!
//! Discovery ([`crate::discovery`]) descends into repositories and lists
//! nested repos / submodules as independent children (T1); this module
//! classifies them for the parent payload:
//! - **Submodule** — registered in the parent's `.gitmodules`, or detected
//!   by the git-native layout (the child's `.git` file points into the
//!   superproject's `.git/modules/` tree).
//! - **Nested** — a plain repository inside the parent's tree, registered
//!   nowhere.
//!
//! INV-13: the summary scans direct children only, capped at
//! [`MAX_CHILD_REPOS`]; untrusted `.gitmodules` content (INV-11) is parsed
//! by a total line scanner that never panics and caps what it reads.

use std::path::{Path, PathBuf};

/// Hard cap on child repositories summarized per parent (INV-13).
pub const MAX_CHILD_REPOS: usize = 64;

/// The `.gitmodules` byte cap (INV-13: untrusted input is bounded before
/// it is parsed).
const GITMODULES_CAP: u64 = 64 * 1024;

/// The `.git` file byte cap (a `.git` file is a single `gitdir:` line).
const GIT_FILE_CAP: u64 = 4 * 1024;

/// Why a child repository hangs under its parent (M87 T1/T2 vocabulary).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildKind {
    /// Registered in the parent's `.gitmodules` (or carries the
    /// `.git/modules/` checkout layout).
    Submodule,
    /// A plain repository inside the parent's tree, registered nowhere.
    Nested,
}

impl ChildKind {
    /// The payload vocabulary (`braid_model::ChildRepoPayload.kind`,
    /// matching the stringly M75 `BranchCiPayload.state` convention).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submodule => "submodule",
            Self::Nested => "nested",
        }
    }
}

/// One direct child repository of a parent workspace (M87 T2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChildRepoSummary {
    /// The directory's file name.
    pub name: String,
    /// Absolute path of the child checkout — the root its actions target.
    pub path: PathBuf,
    /// [`ChildKind::Submodule`] or [`ChildKind::Nested`].
    pub kind: ChildKind,
    /// The child's checked-out branch; empty on a detached HEAD.
    pub branch: String,
    /// The child's dirty file count (its own worktree, not the parent's).
    pub dirty: usize,
}

/// True when `path` is an initialized git submodule checkout: its `.git`
/// is a file whose `gitdir:` points into a superproject's `.git/modules/`
/// tree (the layout `git submodule add` + `absorbgitdirs` produce). Total
/// on untrusted content (INV-11): read errors and malformed files answer
/// `false`, never panic.
#[must_use]
pub fn is_submodule_checkout(path: &Path) -> bool {
    let dot_git = path.join(".git");
    let Ok(metadata) = std::fs::metadata(&dot_git) else {
        return false;
    };
    if metadata.is_dir() {
        return false; // a plain repository, not a submodule checkout
    }
    let Ok(raw) = std::fs::read(&dot_git) else {
        return false;
    };
    let raw = &raw[..raw
        .len()
        .min(usize::try_from(GIT_FILE_CAP).unwrap_or(raw.len()))];
    let text = String::from_utf8_lossy(raw);
    text.split_whitespace().skip(1).any(|token| {
        // The gitdir token (relative or absolute) carries the modules
        // tree marker: `<...>/.git/modules/<name>`.
        token.contains(".git/modules/")
    })
}

/// The submodule paths registered in the parent's `.gitmodules` (M87 T1).
/// A total line scanner: `[submodule "…"]` sections are irrelevant to the
/// outcome, every well-formed `path = <value>` line contributes, malformed
/// content contributes nothing (INV-11: untrusted file, never fatal).
#[must_use]
pub fn registered_submodule_paths(parent: &Path) -> Vec<PathBuf> {
    let dot_modules = parent.join(".gitmodules");
    let Ok(metadata) = std::fs::metadata(&dot_modules) else {
        return Vec::new();
    };
    if metadata.len() > GITMODULES_CAP {
        return Vec::new(); // bound the untrusted read (INV-13)
    }
    let Ok(raw) = std::fs::read(&dot_modules) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&raw);
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("path"))
        .filter_map(|(_, value)| {
            let trimmed = value.trim().trim_matches('"');
            (!trimmed.is_empty()).then(|| parent.join(trimmed))
        })
        .collect()
}

/// Summarizes the child repositories nested inside `parent` (M87 T2): every
/// submodule or nested repo in the parent's tree at any depth, one summary
/// per child with its own branch and dirty count. The scan reuses the
/// tested discovery engine (`crate::discovery`) — canonical-path dedup, the
/// shared entry budget and the M66 symlink loop safety — so a parent never
/// summarizes the same child twice and a hostile tree cannot make the scan
/// unbounded (INV-13). The result is sorted case-insensitively by name and
/// capped at [`MAX_CHILD_REPOS`].
#[must_use]
pub fn child_repos(parent: &Path) -> Vec<ChildRepoSummary> {
    let registered = registered_submodule_paths(parent);
    let report = crate::discovery::discover(&[crate::discovery::RepoRoot::new(parent)], &[]);
    report
        .repos
        .iter()
        .take(MAX_CHILD_REPOS)
        .map(|repo| {
            let kind = if registered.iter().any(|registered| registered == &repo.path)
                || repo.submodule
                || is_submodule_checkout(&repo.path)
            {
                ChildKind::Submodule
            } else {
                ChildKind::Nested
            };
            // The summary adds the live state the discovery report does not
            // carry: the child's branch and its own dirty count.
            let (branch, dirty) = gix::discover(&repo.path).map_or_else(
                |_| (String::new(), 0),
                |child| {
                    let branch = child
                        .head_name()
                        .ok()
                        .flatten()
                        .map_or_else(String::new, |reference| reference.shorten().to_string());
                    let dirty = child
                        .status(gix::progress::Discard)
                        .ok()
                        .and_then(|platform| platform.into_index_worktree_iter(Vec::new()).ok())
                        .map_or(0, |iter| iter.filter_map(Result::ok).count());
                    (branch, dirty)
                },
            );
            ChildRepoSummary {
                name: repo.name.clone(),
                path: repo.path.clone(),
                kind,
                branch,
                dirty,
            }
        })
        .collect()
}

/// Converts one summary onto the dashboard payload (M87 T2 wire-up; the
/// daemon consumes `braid_model` types only).
#[must_use]
pub fn child_payload(summary: &ChildRepoSummary) -> braid_model::ChildRepoPayload {
    braid_model::ChildRepoPayload {
        name: summary.name.clone(),
        path: summary.path.to_string_lossy().into_owned(),
        kind: summary.kind.as_str().to_string(),
        branch: summary.branch.clone(),
        dirty: summary.dirty,
    }
}

#[cfg(test)]
mod tests {
    use super::{ChildKind, child_repos, is_submodule_checkout, registered_submodule_paths};
    use anyhow::{Result, ensure};
    use std::path::Path;
    use std::process::Command;

    fn init_repo(dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "ci@contextbraid.dev"],
            &["config", "user.name", "CI"],
        ] {
            let out = Command::new("git").args(args).current_dir(dir).output()?;
            ensure!(out.status.success(), "git {args:?} failed");
        }
        std::fs::write(dir.join("seed.txt"), "seed\n")?;
        let out = Command::new("git")
            .args(["add", "."])
            .current_dir(dir)
            .output()?;
        ensure!(out.status.success(), "git add failed");
        let out = Command::new("git")
            .args(["commit", "-m", "feat: seed"])
            .current_dir(dir)
            .output()?;
        ensure!(out.status.success(), "git commit failed");
        Ok(())
    }

    #[test]
    fn git_file_layouts_are_classified() -> Result<()> {
        let root = tempfile::tempdir()?;
        let repo = root.path().join("repo");
        init_repo(&repo)?;
        ensure!(
            !is_submodule_checkout(&repo),
            "a plain repository (`.git` dir) is not a submodule"
        );
        // A `.git` file pointing at a plain worktree git dir (M68 layout).
        let worktree_like = root.path().join("wt");
        std::fs::create_dir_all(&worktree_like)?;
        std::fs::write(
            worktree_like.join(".git"),
            "gitdir: /somewhere/parent/.git/worktrees/wt\n",
        )?;
        ensure!(
            !is_submodule_checkout(&worktree_like),
            "a linked-worktree `.git` file is not a submodule"
        );
        // The submodule layout: gitdir inside `.git/modules/`.
        let submodule_like = root.path().join("sm");
        std::fs::create_dir_all(&submodule_like)?;
        std::fs::write(
            submodule_like.join(".git"),
            "gitdir: ../.git/modules/vendor/lib\n",
        )?;
        ensure!(
            is_submodule_checkout(&submodule_like),
            "the `.git/modules/` gitdir marks a submodule checkout"
        );
        Ok(())
    }

    #[test]
    fn gitmodules_parser_is_total_on_untrusted_content() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join(".gitmodules"),
            "[submodule \"a\"]\n\tpath = libs/a\n\turl = ../a\n\nbroken line without equals\n[submodule \"b\"]\npath = \"libs/b\"\nPATH = libs/c\n",
        )?;
        let registered = registered_submodule_paths(root.path());
        ensure!(
            registered.len() == 3,
            "the three `path` entries parse case-insensitively: {registered:?}"
        );
        ensure!(
            registered[0].ends_with("libs/a") && registered[1].ends_with("libs/b"),
            "values are joined against the parent: {registered:?}"
        );
        // Missing file, oversized file: empty, never fatal (INV-11/13).
        ensure!(registered_submodule_paths(root.path().join("nope").as_path()).is_empty());
        let big = "path = x\n".repeat(8_000);
        std::fs::write(root.path().join("big"), big)?;
        let _unused = std::fs::rename(root.path().join("big"), root.path().join(".gitmodules"));
        ensure!(
            registered_submodule_paths(root.path()).is_empty(),
            "an oversized `.gitmodules` is refused (INV-13)"
        );
        Ok(())
    }

    #[test]
    fn child_summary_reports_branch_and_dirty() -> Result<()> {
        let root = tempfile::tempdir()?;
        let parent = root.path().join("parent");
        init_repo(&parent)?;
        init_repo(&parent.join("tools/inner"))?;
        std::fs::write(parent.join("tools/inner/wip.txt"), "wip\n")?;
        let children = child_repos(&parent);
        ensure!(children.len() == 1, "one nested child: {children:?}");
        let child = &children[0];
        ensure!(child.kind == ChildKind::Nested && child.dirty == 1);
        ensure!(
            child.branch == "main",
            "the child's branch: {}",
            child.branch
        );
        Ok(())
    }
}
