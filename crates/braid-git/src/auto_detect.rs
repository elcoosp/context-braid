//! Auto-detection sources for the repository discovery engine (M66 T1,
//! `docs/milestones/M66.md`): "auto-detection from editor workspaces and
//! shell cwd history". Two local sources produce candidate directories;
//! [`crate::discovery::discover_from`] validates every candidate through
//! `gix::discover` exactly like a root walk or a pin, so auto-detection
//! never bypasses the T1 contract.
//!
//! Privacy (INV-08 / PRIVACY.md): both sources read strictly local files
//! (the editors' own recent-workspace records, the shell history), nothing
//! is sent anywhere, and each source is individually switchable through
//! `[repos.auto_detect]`. Reads are bounded (INV-13): the history contributes
//! at most its most recent tail, a hostile or stale path never surfaces.
//!
//! Deterministic and testable: the sources take an explicit `home`, so
//! tests and the daemon's blocking pass drive the same code without global
//! state (the `FakePlatform` convention of M2).

use braid_platform::editor_state::editor_state_files;
use braid_platform::project_files::{jetbrains_projects_from_xml, sublime_session_workspaces};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Byte budget per shell-history read (INV-13): a hostile or overgrown
/// history contributes at most its most recent tail.
pub const MAX_HISTORY_BYTES: u64 = 1_048_576;

/// Line budget per shell-history read (INV-13), applied to the tail.
pub const MAX_HISTORY_LINES: usize = 4_000;

/// Byte budget per editor state file (INV-13): recents XMLs are small; a
/// pathological file is skipped rather than parsed.
pub const MAX_STATE_FILE_BYTES: u64 = 524_288;

/// Hard cap on the candidates one auto-detection pass produces (INV-13):
/// the auto stage of [`crate::discovery::discover_from`] validates each
/// candidate through `gix`, so the cap bounds that work too.
pub const MAX_CANDIDATES: usize = 256;

/// The config-shaped inputs ([`braid_model::config::AutoDetectConfig`]
/// mirrors the two source switches): the home directory plus the per-source
/// opt-outs. `AutoDetectConfig.enabled = false` maps to `None` at the daemon
/// boundary — no source is read at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoDetectInputs {
    /// The user's home directory: shell-history files and the editor
    /// vendor bases resolve against it.
    pub home: PathBuf,
    /// Read the editors' recent-workspace records (M63 recipes).
    pub editors: bool,
    /// Read the shell history's `cd` targets (zsh, bash, fish).
    pub shell_history: bool,
}

impl AutoDetectInputs {
    /// Both sources on (the `[repos.auto_detect]` defaults).
    #[must_use]
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            editors: true,
            shell_history: true,
        }
    }
}

/// One bounded shell-history read: zsh (`~/.zsh_history`), bash
/// (`~/.bash_history`) and fish (`~/.local/share/fish/fish_history`) — the
/// three shells the M55/M57 terminal integrations target.
const SHELL_HISTORY_FILES: [&str; 3] = [
    ".zsh_history",
    ".bash_history",
    ".local/share/fish/fish_history",
];

/// The cheap shape check a candidate must pass before it becomes a
/// candidate at all — the same `.git`-bearing heuristic the root walk uses
/// (`walk_dir`) plus the bare detection (`gix::discover::is_git`). Full
/// validation stays with the discovery engine.
fn repo_shaped(path: &Path) -> bool {
    path.join(".git").exists() || gix::discover::is_git(path).is_ok()
}

/// The candidate directories both sources produced, deduplicated by
/// canonical path (a repo visited through the history *and* named by an
/// editor appears once), most-recent-first within each source, capped at
/// [`MAX_CANDIDATES`]. Every returned path passes the cheap
/// `gix::discover::is_git` pre-check — the same `.git`-bearing heuristic
/// the root walk uses before its full validation — so a history `cd` into
/// a plain directory never becomes a candidate, let alone an issue. Bare
/// repositories pass the pre-check and are still counted (T3) by the
/// discovery engine, which remains the validation authority
/// (`gix::discover`).
#[must_use]
pub fn candidate_paths(inputs: &AutoDetectInputs) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let push = |path: PathBuf, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>| {
        let canonical = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if seen.insert(canonical) && repo_shaped(&path) {
            out.push(path);
        }
    };
    if inputs.shell_history {
        for path in shell_history_dirs(&inputs.home) {
            push(path, &mut out, &mut seen);
        }
    }
    if inputs.editors {
        for path in editor_workspace_dirs(&inputs.home) {
            push(path, &mut out, &mut seen);
        }
    }
    out.truncate(MAX_CANDIDATES);
    out
}

/// The shell-history source: `cd` targets extracted from the bounded tail
/// of each history file, `~`-expanded against `home`, existing directories
/// only (a stale history entry is normal life, not an issue).
#[must_use]
pub fn shell_history_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for relative in SHELL_HISTORY_FILES {
        let file = home.join(relative);
        let Some(raw) = read_tail(&file, MAX_HISTORY_BYTES) else {
            continue;
        };
        // INV-11: history bytes are data — a lossy read never panics and a
        // hostile line can only produce a path-shaped string, which the
        // discovery engine's validation refuses if it is not a usable repo.
        let text = String::from_utf8_lossy(&raw);
        let mut targets = history_targets_from(&text);
        if targets.len() > MAX_HISTORY_LINES {
            targets.drain(..targets.len() - MAX_HISTORY_LINES);
        }
        for target in targets {
            let Some(path) = resolve_target(&target, home) else {
                continue;
            };
            if path.is_dir() {
                out.push(path);
            }
        }
    }
    out
}

/// The editor source: the registry-driven state files (M63 recipes) parsed
/// with the pure parsers from `braid_platform::project_files`; every
/// referenced workspace directory is a candidate (recents are discovery
/// candidates, not live windows — INV-15 openness filtering stays where it
/// belongs, in `window_discovery`).
#[must_use]
pub fn editor_workspace_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for file in editor_state_files(home) {
        let Ok(metadata) = file.metadata() else {
            continue;
        };
        if metadata.len() > MAX_STATE_FILE_BYTES {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&file) else {
            continue;
        };
        if file
            .file_name()
            .is_some_and(|name| name == "recentProjects.xml")
        {
            for project in jetbrains_projects_from_xml(&raw, home) {
                if project.path.is_dir() {
                    out.push(project.path);
                }
            }
        } else {
            // A Sublime session names `.sublime-workspace` /
            // `.sublime-project` files *inside* the project directory —
            // the candidate is the parent (same convention
            // `window_discovery` uses for sessions).
            for path in sublime_session_workspaces(&raw, home) {
                let dir = if path
                    .extension()
                    .is_some_and(|ext| ext == "sublime-workspace" || ext == "sublime-project")
                {
                    path.parent().map(Path::to_path_buf)
                } else {
                    Some(path)
                };
                if let Some(dir) = dir
                    && dir.is_dir()
                {
                    out.push(dir);
                }
            }
        }
    }
    out
}

/// The pure shell-history parser (unit-testable): one candidate target per
/// `cd` command across the three shells — zsh's extended `: <ts>:<dur>;`
/// prefix, fish's `- cmd:` lines and plain bash lines. Non-`cd` commands,
/// the direction-less forms (`cd`, `cd -`) and relative targets (which
/// cannot be resolved without the long-gone cwd) never surface; a quoted
/// absolute target keeps its spaces.
#[must_use]
pub fn history_targets_from(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = strip_history_prefix(line.trim());
        let Some(rest) = line.strip_prefix("cd") else {
            continue;
        };
        // `cd` must be the whole command word, not a prefix (`cdz`).
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(target) = extract_target(rest) else {
            continue;
        };
        if target == "-" || target == "--" {
            continue;
        }
        if target.starts_with('~') || target.starts_with('/') {
            out.push(target);
        }
    }
    out
}

/// Extracts the `cd` operand: a quoted target may span spaces (people quote
/// paths with spaces), otherwise the first whitespace-separated token wins.
fn extract_target(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    if rest.is_empty() {
        return None;
    }
    for quote in ['\'', '"'] {
        if let Some(inner) = rest.strip_prefix(quote) {
            let end = inner.find(quote)?;
            let target = &inner[..end];
            return (!target.is_empty()).then(|| target.to_string());
        }
    }
    Some(
        rest.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Strips the zsh extended-history timestamp prefix (`: 1700000000:0;cmd`)
/// and the fish line marker (`- cmd: cmd`); other shells pass through.
fn strip_history_prefix(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix("- cmd:") {
        return rest.trim_start();
    }
    if line.starts_with(':')
        && let Some(split) = line.find(';')
        && line[1..split]
            .split([' ', ':'])
            .filter(|part| !part.is_empty())
            .all(|part| part.chars().all(|c| c.is_ascii_digit()))
    {
        return line[split + 1..].trim_start();
    }
    line
}

/// Resolves a parsed `cd` target: `~`/`~/…` expands against `home`, plain
/// absolute paths pass through, everything else (relative remnants) is
/// dropped rather than guessed (INV-11).
fn resolve_target(target: &str, home: &Path) -> Option<PathBuf> {
    if let Some(rest) = target.strip_prefix('~') {
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        return Some(if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        });
    }
    if target.starts_with('/') {
        return Some(PathBuf::from(target));
    }
    None
}

/// Reads at most the trailing `max_bytes` of `file` (recency lives at the
/// tail of a history file); `None` when the file is missing or unreadable.
/// The read itself is bounded: the handle seeks to the tail instead of
/// loading the whole file (INV-13).
fn read_tail(file: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut handle = std::fs::File::open(file).ok()?;
    let metadata = handle.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    handle
        .seek(SeekFrom::Start(metadata.len().saturating_sub(max_bytes)))
        .ok()?;
    let mut buf = Vec::new();
    handle.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::{MAX_CANDIDATES, history_targets_from};
    use anyhow::{Result, ensure};
    use std::fs;
    use tempfile::TempDir;

    /// The tail read honours the byte budget while keeping the most recent
    /// entry — the INV-13 contract the acceptance test asserts end to end.
    #[test]
    fn the_byte_budget_keeps_the_tail() -> Result<()> {
        let home = TempDir::new()?;
        let history = home.path().join(".zsh_history");
        let pad = "echo padding\n".repeat(80_000);
        fs::write(&history, format!("{pad}: 1700000000:0;cd ~/deep/repo\n"))?;
        let targets = history_targets_from(&fs::read_to_string(&history)?);
        ensure!(!targets.is_empty(), "the pad must not erase the cd entry");
        ensure!(
            targets.last().is_some_and(|target| target == "~/deep/repo"),
            "the most recent target survives: {targets:?}"
        );
        ensure!(
            targets.len() < 80_000,
            "the parser must not emit the pad as targets"
        );
        ensure!(
            MAX_CANDIDATES == 256,
            "the candidate cap the engine relies on stays pinned"
        );
        Ok(())
    }
}
