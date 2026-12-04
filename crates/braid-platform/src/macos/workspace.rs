//! Editor and browser workspace discovery on macOS: storage.json scans for the
//! VS Code family, CoreGraphics/AX title matching for other editors, and the
//! activation/open helpers.

use anyhow::Result;
use percent_encoding::percent_decode_str;
use std::path::{Path, PathBuf};

/// M0 H-041: full percent-decoding for `file://` URIs (the old code only
/// replaced `%20`, so unicode, `#`, parentheses and `+` all broke).
fn decode_file_uri_path(raw: &str) -> String {
    // `+` is a literal plus in file URIs; only `%XX` escapes are decoded.
    percent_decode_str(raw).decode_utf8_lossy().into_owned()
}

fn list_vscode_family_windows(repos_root: &Path, app_folder: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(home) = dirs::home_dir() else {
        return out;
    };
    let storage_path = home
        .join("Library/Application Support")
        .join(app_folder)
        .join("User/globalStorage/storage.json");
    let Ok(raw) = std::fs::read_to_string(&storage_path) else {
        return out;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return out;
    };
    let Some(opened) = val
        .pointer("/windowsState/openedWindows")
        .and_then(|v| v.as_array())
    else {
        return out;
    };
    for win in opened {
        let Some(folder_uri) = win.get("folder").and_then(|v| v.as_str()) else {
            continue;
        };
        if let Some(raw_path) = folder_uri.strip_prefix("file://") {
            // VS Code appends the scheme authority variant `vscode-remote` for
            // remote workspaces; skip anything that is not a plain file path.
            if raw_path.starts_with("vscode") || !raw_path.starts_with('/') {
                continue;
            }
            let decoded = decode_file_uri_path(raw_path);
            let p = Path::new(&decoded);
            if p.starts_with(repos_root) && p != repos_root {
                let pb = p.to_path_buf();
                if !out.contains(&pb) {
                    out.push(pb);
                }
            }
        }
    }
    out
}

/// Lists local repository paths currently open in the favorite editor.
#[must_use]
pub fn list_editor_windows(repos_root: &Path, favorite: &str) -> Vec<PathBuf> {
    let spec = crate::editor::resolve_editor_spec(favorite);
    let pids = super::appkit::running_pids_for_bundle(spec.bundle_id);
    if pids.is_empty() {
        return Vec::new();
    }

    match spec.id {
        "cursor" => return list_vscode_family_windows(repos_root, "Cursor"),
        "vscode" => return list_vscode_family_windows(repos_root, "Code"),
        "windsurf" => return list_vscode_family_windows(repos_root, "Windsurf"),
        _ => {}
    }

    // Fallback via CoreGraphics window titles for other editors
    let mut win_titles = super::cg::list_window_titles_for_pids(&pids);
    for &pid in &pids {
        for t in super::ax::ax_all_window_titles(pid) {
            if !win_titles.contains(&t) {
                win_titles.push(t);
            }
        }
    }
    let mut open_paths = Vec::new();
    let Ok(entries) = std::fs::read_dir(repos_root) else {
        return open_paths;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let matched = win_titles.iter().any(|t| {
            let tl = t.to_lowercase();
            tl == name
                || tl.starts_with(&format!("{name} "))
                || tl.starts_with(&format!("{name} —"))
                || tl.starts_with(&format!("{name} -"))
                || tl.ends_with(&format!(" — {name}"))
                || tl.ends_with(&format!(" - {name}"))
        });
        if matched {
            open_paths.push(path);
        }
    }
    open_paths
}

/// Activates the favorite editor application (no specific window).
pub fn focus_editor_app(favorite: &str) {
    super::ax::focus_editor_app(favorite);
}

/// Activates the editor and raises the window showing `repo_name`.
pub fn focus_specific_editor_window(favorite: &str, repo_name: &str) {
    super::ax::focus_specific_editor_window(favorite, repo_name);
}

/// Opens `repo_path` in the favorite editor (CLI binary first, `open` second).
///
/// # Errors
///
/// Returns an error when neither the CLI binary nor `open` succeeds.
pub fn open_in_favorite_editor(favorite: &str, repo_path: impl AsRef<Path>) -> Result<()> {
    super::appkit::open_in_favorite_editor(favorite, repo_path)
}

/// Opens `repo_path` in Terminal.app (detached, never reaped on the caller).
pub fn open_in_terminal(repo_path: &str) {
    let mut cmd = std::process::Command::new("open");
    cmd.args(["-a", "Terminal", repo_path]);
    super::spawn_and_reap(cmd);
}

/// Activates the browser application by its well-known bundle id.
pub fn activate_browser_app(browser: &str) {
    let bundle = match browser {
        "brave" => "com.brave.Browser",
        "chrome" => "com.google.Chrome",
        "edge" => "com.microsoft.edgemac",
        "firefox" => "org.mozilla.firefox",
        _ => return,
    };
    super::appkit::activate_bundle_id(bundle);
}
