//! Editor state-file enumeration (M66 T1, `docs/milestones/M66.md`): the
//! registry-driven recipes (`registry/editors.yaml` `projectDiscovery`)
//! resolve to the concrete state files whose contents name recently opened
//! workspaces. `window_discovery` consumes the same recipes for live window
//! matching; the repository auto-detection source (`braid-git`'s
//! `auto_detect`) consumes the file list to read workspace candidates.
//!
//! Pure enumeration: the returned paths are the *files*, never their
//! contents — parsing stays in `project_files.rs`, reads stay bounded at the
//! call site. Missing vendor directories yield an empty answer (INV-11:
//! total on every input).

use crate::platform_registry::{EDITORS, ProjectDiscoveryEntry};
use std::path::{Path, PathBuf};

/// Hard cap on the state files returned per call (INV-13: a home with
/// hundreds of `JetBrains` product directories cannot make enumeration
/// unbounded).
pub const MAX_EDITOR_STATE_FILES: usize = 64;

/// Every editor state file whose recipe reads absolute workspace paths
/// (M66 T1: the auto-detection source needs *where* the editor worked, not
/// whether a window is open). The `project-markers` kind scans a repos root
/// instead — root-based discovery covers it, so it contributes no files.
#[must_use]
pub fn editor_state_files(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for editor in EDITORS {
        let Some(ref plan) = editor.project_discovery else {
            continue;
        };
        match plan.kind {
            "jetbrains-xml" => out.extend(jetbrains_state_files(home, plan)),
            "sublime-session" => out.extend(sublime_state_files(home, plan)),
            // `project-markers` enumerates repos under a configured root —
            // the root walk already covers those editors.
            _ => {}
        }
        if out.len() >= MAX_EDITOR_STATE_FILES {
            out.truncate(MAX_EDITOR_STATE_FILES);
            return out;
        }
    }
    out
}

/// The `JetBrains` recipe: `options/recentProjects.xml` under every product
/// directory of the vendor roots (products match by directory-name prefix,
/// e.g. `IntelliJIdea2024.2` starts with `IntelliJIdea`).
#[must_use]
pub fn jetbrains_state_files(home: &Path, plan: &ProjectDiscoveryEntry) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in vendor_bases(home) {
        for root in plan.roots {
            let vendor = base.join(root);
            let Ok(products) = std::fs::read_dir(&vendor) else {
                continue;
            };
            let mut dirs: Vec<PathBuf> = products
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .filter(|path| {
                    path.file_name().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        plan.products.iter().any(|prefix| name.starts_with(prefix))
                    })
                })
                .collect();
            dirs.sort();
            for dir in dirs {
                out.push(dir.join("options").join("recentProjects.xml"));
                if out.len() >= MAX_EDITOR_STATE_FILES {
                    out.truncate(MAX_EDITOR_STATE_FILES);
                    return out;
                }
            }
        }
    }
    out
}

/// The `Sublime` recipe: the session documents under `<root>/Local/` name the
/// open project/workspace files.
#[must_use]
pub fn sublime_state_files(home: &Path, plan: &ProjectDiscoveryEntry) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in vendor_bases(home) {
        for root in plan.roots {
            for session in [
                "Session.sublime_session",
                "Auto Save Session.sublime_session",
            ] {
                let file = base.join(root).join("Local").join(session);
                if file.is_file() {
                    out.push(file);
                    if out.len() >= MAX_EDITOR_STATE_FILES {
                        out.truncate(MAX_EDITOR_STATE_FILES);
                        return out;
                    }
                }
            }
        }
    }
    out
}

/// The two vendor bases the recipes declare (the macOS layout and the XDG
/// layout — the same pair `window_discovery` walks).
fn vendor_bases(home: &Path) -> [PathBuf; 2] {
    [
        home.join("Library/Application Support"),
        home.join(".config"),
    ]
}

#[cfg(test)]
mod tests {
    use super::{editor_state_files, jetbrains_state_files};
    use crate::platform_registry::{EDITORS, editor_project_discovery};
    use anyhow::{Result, ensure};
    use std::fs;
    use tempfile::TempDir;

    /// The `JetBrains` recipe enumerates `options/recentProjects.xml` under
    /// every matching product directory, in both vendor layouts.
    #[test]
    fn jetbrains_state_files_follow_the_registry_recipe() -> Result<()> {
        let home = TempDir::new()?;
        let plan = editor_project_discovery("intellij-idea")
            .expect("the registry declares the IntelliJ recipe");
        let xdg = home
            .path()
            .join(".config")
            .join("JetBrains")
            .join("IntelliJIdea2024.2")
            .join("options");
        fs::create_dir_all(&xdg)?;
        fs::write(
            xdg.join("recentProjects.xml"),
            "<application></application>",
        )?;
        // A product directory that must NOT match (prefix mismatch).
        let other = home
            .path()
            .join("Library/Application Support")
            .join("JetBrains")
            .join("WebStorm2024.1")
            .join("options");
        fs::create_dir_all(&other)?;
        fs::write(
            other.join("recentProjects.xml"),
            "<application></application>",
        )?;

        let files = jetbrains_state_files(home.path(), plan);
        ensure!(
            files.len() == 1,
            "only the IntelliJIdea product matches: {files:?}"
        );
        ensure!(
            files[0].ends_with("options/recentProjects.xml"),
            "the state file is the recents XML: {files:?}"
        );
        Ok(())
    }

    /// The aggregate enumerator walks every editor with a path-bearing
    /// recipe and never exceeds the budget — a home without editor state
    /// yields an empty answer (total on every input).
    #[test]
    fn editor_state_files_are_total_and_bounded() -> Result<()> {
        let home = TempDir::new()?;
        ensure!(
            editor_state_files(home.path()).is_empty(),
            "a home without editor state yields no files"
        );

        let sublime = home
            .path()
            .join(".config")
            .join("sublime-text")
            .join("Local");
        fs::create_dir_all(&sublime)?;
        fs::write(sublime.join("Session.sublime_session"), "{}")?;
        let files = editor_state_files(home.path());
        ensure!(
            files.len() == 1,
            "the Sublime session file is enumerated: {files:?}"
        );
        ensure!(
            EDITORS.iter().any(|editor| editor.id == "sublime-text"),
            "the registry drives the enumeration"
        );
        Ok(())
    }
}
