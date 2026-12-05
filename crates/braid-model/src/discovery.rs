//! Local repository discovery used to build the workspace list.

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

/// Scans `root` for Git repositories while skipping directory names in `ignore`.
///
/// M0 H-060: a directory is only reported when it actually contains `.git`
/// (a directory, or a file for linked worktrees/submodules); the scan stays
/// one level deep and does not follow symlinks.
///
/// # Errors
///
/// Returns an error if `root` cannot be read.
pub fn scan_repos(root: &Path, ignore: &[String]) -> Result<Vec<(String, PathBuf)>> {
    let mut repos = Vec::new();
    if !root.exists() {
        return Ok(repos);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || ignore.iter().any(|ig| ig == &name) {
            continue;
        }
        // H-060: require a real git repository (`.git` dir, or a `.git` file
        // for worktrees/submodules) before surfacing the directory.
        if !path.join(".git").exists() {
            continue;
        }
        repos.push((name, path));
    }
    repos.sort_by_key(|a| a.0.to_lowercase());
    Ok(repos)
}

/// Resolves the nearest Git repository root containing `start` (M53 T2:
/// "mapping cwd → repo (git root)"). Walks parent directories until one
/// carries `.git` (a directory, or a file for linked worktrees/submodules,
/// matching [`scan_repos`]'s H-060 rule); the *nearest* root wins so nested
/// repos and worktrees resolve to themselves, and `None` means `start` sits
/// outside any repository.
#[must_use]
pub fn git_root_containing(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_repos_ignores_non_git_directories() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir_all(root.join("real-repo/.git"))?;
        fs::create_dir_all(root.join("plain-folder"))?;
        fs::create_dir_all(root.join("skipped-node_modules"))?;
        fs::create_dir_all(root.join(".hidden"))?;
        fs::create_dir_all(root.join("worktree-ish"))?;
        // Linked-worktree style: `.git` as a *file* also counts (H-060).
        fs::write(root.join("worktree-ish/.git"), "gitdir: /elsewhere")?;

        let mut ignore = default_ignore_candidates();
        ignore.push("skipped-node_modules".into());
        let repos = scan_repos(root, &ignore)?;
        let names: Vec<&str> = repos.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["real-repo", "worktree-ish"]);
        Ok(())
    }

    fn default_ignore_candidates() -> Vec<String> {
        vec![".git".into(), "node_modules".into(), "target".into()]
    }
}
