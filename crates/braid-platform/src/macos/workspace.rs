//! Editor and browser workspace discovery on macOS: storage.json scans for the
//! VS Code family, CoreGraphics/AX title matching for other editors, and the
//! activation/open helpers.

use crate::traits::EditorWindowDetails;
use crate::workspace_parse::opened_windows_from_value;
use anyhow::Result;
use std::path::{Path, PathBuf};

fn list_vscode_family_windows(repos_root: &Path, app_folder: &str) -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let storage_path = home
        .join("Library/Application Support")
        .join(app_folder)
        .join("User/globalStorage/storage.json");
    let Ok(raw) = std::fs::read_to_string(&storage_path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    // M25 (`docs/milestones/M25.md` T1): the parsing rules live in the
    // platform-independent `workspace_parse` seam so they can be property-
    // tested and fuzzed on every OS; this macOS scanner only reads the file.
    opened_windows_from_value(&val, repos_root)
}

/// Lists the favorite editor's open windows with their titles (M58 T3,
/// `docs/milestones/M58.md`): the CG/AX fallback path pairs each matched
/// repository with the window title that matched it; the VS Code-family
/// path answers titles-empty (its storage.json source carries no live
/// window title — the heuristics honestly stay idle for it).
#[must_use]
pub fn list_editor_window_details(repos_root: &Path, favorite: &str) -> Vec<EditorWindowDetails> {
    let spec = crate::editor::resolve_editor_spec(favorite);
    let pids = super::appkit::running_pids_for_bundle(spec.bundle_id);
    if pids.is_empty() {
        return Vec::new();
    }

    match spec.id {
        "cursor" => {
            return list_vscode_family_windows(repos_root, "Cursor")
                .into_iter()
                .map(|repo_path| EditorWindowDetails {
                    repo_path,
                    title: String::new(),
                })
                .collect();
        }
        "vscode" => {
            return list_vscode_family_windows(repos_root, "Code")
                .into_iter()
                .map(|repo_path| EditorWindowDetails {
                    repo_path,
                    title: String::new(),
                })
                .collect();
        }
        "windsurf" => {
            return list_vscode_family_windows(repos_root, "Windsurf")
                .into_iter()
                .map(|repo_path| EditorWindowDetails {
                    repo_path,
                    title: String::new(),
                })
                .collect();
        }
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
    let mut details = Vec::new();
    let Ok(entries) = std::fs::read_dir(repos_root) else {
        return details;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let matched = win_titles.iter().find(|t| {
            let tl = t.to_lowercase();
            tl == name
                || tl.starts_with(&format!("{name} "))
                || tl.starts_with(&format!("{name} —"))
                || tl.starts_with(&format!("{name} -"))
                || tl.ends_with(&format!(" — {name}"))
                || tl.ends_with(&format!(" - {name}"))
        });
        if let Some(title) = matched {
            details.push(EditorWindowDetails {
                repo_path: path,
                title: (*title).clone(),
            });
        }
    }
    details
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

/// Captures the stdout of one terminal-tool query (M57 T1/T2,
/// `docs/milestones/M57.md`: `kitty @ ls`, `wezterm cli list`, `tmux
/// list-panes`). The argv is the plan builders' — spawned directly, never
/// through a shell. The bounded spawn runs on the effects executor's
/// schedule (INV-01: never on the actor loop).
///
/// # Errors
///
/// Returns an error when the program cannot be spawned or exits non-zero.
pub fn capture_terminal_query(argv: &[String]) -> Result<String> {
    let Some(program) = argv.first() else {
        anyhow::bail!("terminal query argv is empty");
    };
    let output = std::process::Command::new(program)
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        anyhow::bail!("terminal query {:?} exited with {}", argv, output.status);
    }
}

/// Spawns one terminal focus/open argv and waits for the tool to exit
/// (M57 T1: the osascript / kitty / wezterm / tmux / zellij raises are
/// fast CLI calls; direct spawn, never a shell).
///
/// # Errors
///
/// Returns an error when the program cannot be spawned or exits non-zero.
pub fn focus_terminal_session(argv: &[String]) -> Result<()> {
    let Some(program) = argv.first() else {
        anyhow::bail!("terminal focus argv is empty");
    };
    let mut cmd = std::process::Command::new(program);
    cmd.args(&argv[1..]);
    if cmd.status().is_ok_and(|st| st.success()) {
        return Ok(());
    }
    anyhow::bail!("terminal focus {argv:?} failed");
}

/// Activates the browser application by its registry bundle id (M46 T3,
/// `docs/milestones/M46.md`): the hard-coded four-arm match is gone — every
/// registry entry with a bundle id (Arc, Vivaldi, Opera, the Chrome/Brave/
/// Edge channels, ...) is a first-class activation target; identities
/// without a verified bundle id are a no-op exactly like unknown ids.
pub fn activate_browser_app(browser: &str) {
    let Some(bundle) = crate::platform_registry::browser_bundle_id(browser) else {
        return;
    };
    // Best-effort focus: the caller has no recovery action if activation fails.
    let _ = super::appkit::activate_bundle_id(bundle);
}

/// The subset of `bundle_ids` resolving to an installed application
/// (`LaunchServices`, M47 T1 `docs/milestones/M47.md`), in candidate order.
#[must_use]
pub fn installed_apps(bundle_ids: &[&str]) -> Vec<String> {
    bundle_ids
        .iter()
        .filter(|id| super::appkit::app_installed(id))
        .map(|id| (*id).to_string())
        .collect()
}

/// The subset of `names` found as executables on the CLI search path
/// (M59 T1 `docs/milestones/M59.md`: `PATH` plus the fixed macOS bins —
/// Homebrew, `/usr/local/bin` and the user's `~/.cargo/bin`). In candidate
/// order; duplicates never repeat.
#[must_use]
pub fn executables_on_path(names: &[&str]) -> Vec<String> {
    let mut dirs: Vec<PathBuf> = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .collect();
    // M59 T1: CLI discovery covers more than `PATH` — the Homebrew prefix,
    // the legacy `/usr/local/bin` and the Rust toolchain bin are the roots
    // editor CLIs actually land in on macOS.
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".cargo/bin"));
    }
    let executable_at = |name: &str| {
        dirs.iter().any(|dir| {
            let candidate = dir.join(name);
            candidate.is_file()
                && std::fs::metadata(&candidate).is_ok_and(|meta| {
                    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
                })
        })
    };
    names
        .iter()
        .filter(|name| executable_at(name))
        .map(|name| (*name).to_string())
        .collect()
}
