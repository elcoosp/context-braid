//! Local repository discovery used to build the workspace list.

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

/// Scans `root` for Git repositories while skipping directory names in `ignore`.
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
        repos.push((name, path));
    }
    repos.sort_by_key(|a| a.0.to_lowercase());
    Ok(repos)
}
