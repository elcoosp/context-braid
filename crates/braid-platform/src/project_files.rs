//! Registry-configured open-project discovery (M63,
//! `docs/milestones/M63.md`): platform-independent parsers for the project
//! state files of the editors beyond the VS Code family, plus the
//! repo-local project-marker scan. Everything here is fixture-testable on
//! every OS; the macOS AX half of the milestone rides the existing bounded
//! AX strategy in [`crate::window_discovery`] unchanged.
//!
//! Formats (the real on-disk shapes, pinned by `tests/project_files.rs`):
//! - `JetBrains` IDEs persist the `RecentProjectsManager` component to
//!   `options/recentProjects.xml` under a per-product directory
//!   (`IntelliJIdea2024.2`, `IdeaIC2024.1`, … — see
//!   `RecentProjectsManagerBase.kt`): an `additionalInfo` map keyed by the
//!   project path with a `RecentProjectMetaInfo` carrying the `opened`
//!   flag, plus the legacy `recentPaths` list. Paths are stored
//!   system-independent and `$USER_HOME$`-collapsed.
//! - Sublime Text keeps its session JSON under
//!   `Local/Session.sublime_session` in the data directory; the session
//!   schema varies across builds, so the parser collects every string value
//!   naming a Sublime project/workspace file.
//! - Nova projects are folders containing a `.nova` directory
//!   (`help.nova.app`); Xcode projects are `*.xcodeproj` / `*.xcworkspace`
//!   bundles.
//!
//! All file content is untrusted data, never instructions (INV-11): every
//! parser is total (malformed input yields an empty answer, never a panic)
//! and the only outputs are filesystem paths for the strategy to filter.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One `JetBrains` project parsed from `recentProjects.xml`. `opened` mirrors
/// the IDE's own `RecentProjectMetaInfo` flag — the authoritative "is open"
/// signal; legacy `recentPaths` entries are recents without that flag and
/// never claim openness (INV-15: recents are not live state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JetbrainsProject {
    /// The absolute project directory (`$USER_HOME$` already expanded).
    pub path: PathBuf,
    /// The IDE declares the project currently open.
    pub opened: bool,
}

/// Expands a `JetBrains` state path: `$USER_HOME$` resolves against `home`,
/// separators normalize to the platform form, and trailing slashes go. Only
/// absolute paths survive — a state file references absolute or
/// `$USER_HOME$`-collapsed locations, and a relative remainder (`../../etc`)
/// is malformed input the parser drops rather than resolves (INV-11:
/// defense in depth; the strategy still filters by the repos root).
fn expand_jetbrains_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let expanded = raw.strip_prefix("$USER_HOME$").map_or_else(
        || raw.to_string(),
        |rest| {
            let mut joined = home.to_string_lossy().into_owned();
            if !rest.is_empty() {
                joined.push_str(rest);
            }
            joined
        },
    );
    // Paths are stored system-independent (forward slashes); a trailing
    // separator would break the equality filters downstream.
    let normalized = expanded.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    path.is_absolute().then_some(path)
}

/// Parses the `RecentProjectsManager` component of a `JetBrains`
/// `options/recentProjects.xml` document. Total on every input: malformed
/// XML, missing components and hostile attribute values yield an empty or
/// sanitized answer instead of a panic (INV-11). `additionalInfo` keys carry
/// their `RecentProjectMetaInfo.opened` flag; the legacy `recentPaths` list
/// is parsed with `opened: false`.
#[must_use]
pub fn jetbrains_projects_from_xml(raw: &str, home: &Path) -> Vec<JetbrainsProject> {
    let Ok(doc) = roxmltree::Document::parse(raw) else {
        return Vec::new();
    };
    let mut out: Vec<JetbrainsProject> = Vec::new();
    let mut seen: HashMap<PathBuf, usize> = HashMap::new();
    // The document nests one `component` per manager; take every
    // `RecentProjectsManager` and walk its option subtree.
    for node in doc.descendants() {
        if !node.has_tag_name("component")
            || node.attribute("name") != Some("RecentProjectsManager")
        {
            continue;
        }
        for option in node.children().filter(|child| child.has_tag_name("option")) {
            match option.attribute("name") {
                // Authoritative: keyed by project path, meta carries `opened`.
                Some("additionalInfo") => {
                    for entry in option
                        .descendants()
                        .filter(|child| child.has_tag_name("entry"))
                    {
                        let Some(key) = entry.attribute("key") else {
                            continue;
                        };
                        let Some(path) = expand_jetbrains_path(key, home) else {
                            continue;
                        };
                        let opened = entry
                            .descendants()
                            .find(|meta| meta.has_tag_name("RecentProjectMetaInfo"))
                            .and_then(|meta| meta.attribute("opened"))
                            .is_some_and(|flag| flag == "true");
                        push_project(&mut out, &mut seen, JetbrainsProject { path, opened });
                    }
                }
                // Legacy list: recents without any openness signal.
                Some("recentPaths") => {
                    for value in option
                        .descendants()
                        .filter(|child| child.has_tag_name("option"))
                        .filter_map(|child| child.attribute("value"))
                    {
                        let Some(path) = expand_jetbrains_path(value, home) else {
                            continue;
                        };
                        push_project(
                            &mut out,
                            &mut seen,
                            JetbrainsProject {
                                path,
                                opened: false,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Deduplicates by path; an already-known path never loses its first
/// (usually authoritative) record.
fn push_project(
    out: &mut Vec<JetbrainsProject>,
    seen: &mut HashMap<PathBuf, usize>,
    project: JetbrainsProject,
) {
    if let Some(&index) = seen.get(&project.path) {
        if project.opened && !out[index].opened {
            out[index].opened = true;
        }
    } else {
        seen.insert(project.path.clone(), out.len());
        out.push(project);
    }
}

/// Collects every string value in `value` (recursively) satisfying
/// `accept` — the tolerant Sublime session scan.
fn collect_string_values(value: &Value, accept: &dyn Fn(&str) -> bool, out: &mut Vec<String>) {
    match value {
        Value::String(raw) => {
            if accept(raw) && !out.contains(raw) {
                out.push(raw.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_string_values(item, accept, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_string_values(item, accept, out);
            }
        }
        _ => {}
    }
}

/// Whether `raw` names a Sublime project or workspace file (any session
/// schema version — the scan is shape-agnostic by design).
fn is_sublime_project_reference(raw: &str) -> bool {
    raw.ends_with(".sublime-workspace") || raw.ends_with(".sublime-project")
}

/// Resolves a session-referenced path: a leading `~` expands against
/// `home`, separators normalize, everything else passes through absolute.
fn expand_session_path(raw: &str, home: &Path) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let expanded = raw.strip_prefix('~').map_or_else(
        || raw.to_string(),
        |rest| format!("{}{}", home.to_string_lossy(), rest),
    );
    let trimmed = expanded.replace('\\', "/");
    let trimmed = trimmed.trim_end_matches('/');
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

/// Extracts every Sublime project/workspace reference from a
/// `Session.sublime_session` (or auto-save variant) document. Total on every
/// input (INV-11): malformed JSON yields an empty answer. The order follows
/// the document; duplicates collapse.
#[must_use]
pub fn sublime_session_workspaces(raw: &str, home: &Path) -> Vec<PathBuf> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut references = Vec::new();
    collect_string_values(&value, &is_sublime_project_reference, &mut references);
    references
        .iter()
        .filter_map(|raw| expand_session_path(raw, home))
        .collect()
}

/// Scans one level under `repos_root` for the registry's project markers
/// (M63 T1: "Sublime/Nova: project files"; Xcode's `*.xcodeproj` /
/// `*.xcworkspace` bundles). A marker with a leading `*.` matches any child
/// entry by suffix (`*.xcodeproj`); anything else matches a child directory
/// by exact name (`.nova`). A repo counts when any marker hits directly
/// inside it — the scan never walks into the repos themselves (INV-13
/// bounded). The result is sorted for deterministic discovery reports.
#[must_use]
pub fn scan_project_markers(repos_root: &Path, markers: &[&str]) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(repos_root) else {
        return Vec::new();
    };
    let mut repos: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    repos.sort();
    let mut out = Vec::new();
    for repo in repos {
        let Ok(children) = std::fs::read_dir(&repo) else {
            continue;
        };
        let names: Vec<(String, bool)> = children
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let is_dir = path.is_dir();
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((name, is_dir))
            })
            .collect();
        let hit = markers.iter().any(|marker| {
            if let Some(suffix) = marker.strip_prefix("*.") {
                names
                    .iter()
                    .any(|(name, _)| name.to_lowercase().ends_with(&suffix.to_lowercase()))
            } else {
                names.iter().any(|(name, is_dir)| *is_dir && name == marker)
            }
        });
        if hit {
            out.push(repo);
        }
    }
    out
}

/// A cached parse of one project state file, keyed by path with the mtime
/// bookkeeping of the M62 cache convention (unchanged files re-parse never,
/// unreadable-but-cached files keep their last-good answer).
#[derive(Debug, Default)]
pub struct ProjectFilesCache {
    recent: HashMap<PathBuf, CachedProjects>,
    sessions: HashMap<PathBuf, CachedWorkspaces>,
}

#[derive(Debug, Clone)]
struct CachedProjects {
    mtime: Option<SystemTime>,
    projects: Vec<JetbrainsProject>,
}

#[derive(Debug, Clone)]
struct CachedWorkspaces {
    mtime: Option<SystemTime>,
    workspaces: Vec<PathBuf>,
}

const CACHE_CAP: usize = 64;

impl ProjectFilesCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn mtime_of(file: &Path) -> Option<SystemTime> {
        std::fs::metadata(file)
            .ok()
            .and_then(|meta| meta.modified().ok())
    }

    /// The parsed `JetBrains` projects for `file`, mtime-cached. Unchanged
    /// files cost a stat; a vanished-but-cached file keeps serving its
    /// last-good parse.
    #[must_use]
    pub fn recent_projects_for(&mut self, file: &Path, home: &Path) -> Vec<JetbrainsProject> {
        if self.recent.len() > CACHE_CAP {
            self.recent.clear(); // INV-13: bounded cache, full reset is safe
        }
        let mtime = Self::mtime_of(file);
        if let Some(entry) = self.recent.get(file) {
            match (mtime, &entry.mtime) {
                (None, _) => return entry.projects.clone(),
                (Some(now), Some(cached)) if now == *cached => return entry.projects.clone(),
                _ => {}
            }
        }
        let projects = std::fs::read_to_string(file).map_or_else(
            |_err| Vec::new(),
            |raw| jetbrains_projects_from_xml(&raw, home),
        );
        self.recent.insert(
            file.to_path_buf(),
            CachedProjects {
                mtime,
                projects: projects.clone(),
            },
        );
        projects
    }

    /// The parsed Sublime session workspaces for `file`, mtime-cached with
    /// the same last-good convention.
    #[must_use]
    pub fn session_workspaces_for(&mut self, file: &Path, home: &Path) -> Vec<PathBuf> {
        if self.sessions.len() > CACHE_CAP {
            self.sessions.clear(); // INV-13: bounded cache, full reset is safe
        }
        let mtime = Self::mtime_of(file);
        if let Some(entry) = self.sessions.get(file) {
            match (mtime, &entry.mtime) {
                (None, _) => return entry.workspaces.clone(),
                (Some(now), Some(cached)) if now == *cached => return entry.workspaces.clone(),
                _ => {}
            }
        }
        let workspaces = std::fs::read_to_string(file).map_or_else(
            |_err| Vec::new(),
            |raw| sublime_session_workspaces(&raw, home),
        );
        self.sessions.insert(
            file.to_path_buf(),
            CachedWorkspaces {
                mtime,
                workspaces: workspaces.clone(),
            },
        );
        workspaces
    }
}
