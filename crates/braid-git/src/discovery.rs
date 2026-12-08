//! Repository discovery engine (M66, `docs/milestones/M66.md`): multi-root,
//! depth-bounded, glob-ignoring repository detection validated through
//! `gix::discover`.
//!
//! Replaces the single-root, one-level `scan_repos` pre-filter (M0 H-060)
//! with the plan's T1/T3/T4 semantics: `repos.roots[]` with per-root depth
//! and ignore globs, explicit pinned repos, bare-repo rejection by default
//! and symlink-loop safety, with every invalid input reported as an issue
//! instead of aborting the scan.
//!
//! INV-13: the walk is bounded — [`MAX_SCAN_ENTRIES`] directory entries per
//! [`discover`] call stop the scan and surface an issue, so a hostile tree
//! cannot make discovery unbounded.

use bstr::{BStr, ByteSlice};
use gix::glob::Pattern;
use gix::glob::pattern::Case;
use gix::glob::wildmatch;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Hard cap on directory entries visited per scan (INV-13, bounded
/// resources). Reaching the cap stops the walk and reports an issue.
pub const MAX_SCAN_ENTRIES: usize = 50_000;

/// One discovery root: the walk budget (`depth`, `None` = unbounded below
/// the root) and the `.gitignore`-style ignore globs (M66 T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRoot {
    /// Root directory to walk.
    pub path: PathBuf,
    /// Maximum directory levels *below* the root; `Some(0)` inspects the
    /// root itself only, `None` walks unbounded (still bounded by
    /// [`MAX_SCAN_ENTRIES`]).
    pub depth: Option<u32>,
    /// Ignore glob patterns: a pattern without `/` matches directory names
    /// at any depth, one with `/` matches the root-relative path
    /// (`.gitignore` semantics via `gix::glob`).
    pub ignore: Vec<String>,
}

impl RepoRoot {
    /// A root with unbounded depth and no ignore globs.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            depth: None,
            ignore: Vec::new(),
        }
    }

    /// Builds a root from the config's string forms (M66 T1), expanding a
    /// leading `~/` against the user's home (mirrors
    /// `BraidConfig::resolved_repos_root`). `depth` and `ignore` carry the
    /// per-root options when the config declares them.
    #[must_use]
    pub fn from_parts(path: &str, depth: Option<u32>, ignore: &[String]) -> Self {
        Self {
            path: expand_home(path),
            depth,
            ignore: ignore.to_vec(),
        }
    }
}

/// One discovered repository: display name (the directory's file name),
/// path, whether it was reached through an explicit pin — and, since M87
/// (`docs/milestones/M87.md`), the nesting relation: a submodule or a
/// nested repository discovered inside another repository's tree reports
/// its parent through `child_of` (children are independent workspaces with
/// their own status, T1) and `submodule` marks an initialized git
/// submodule checkout (`.git` file pointing into the superproject's
/// `.git/modules/` tree).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveredRepo {
    pub name: String,
    pub path: PathBuf,
    pub pinned: bool,
    /// The enclosing repository when this entry hangs inside another
    /// repository's tree; `None` for top-level workspaces. Additive
    /// (`serde(default)`): catalogues persisted before M87 rehydrate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_of: Option<PathBuf>,
    /// True for an initialized submodule checkout (M87 T1).
    #[serde(default)]
    pub submodule: bool,
}

/// One skipped or invalid discovery input, reported instead of fatal (M66
/// T3: bare repos and invalid pinned paths never abort the scan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryIssue {
    pub path: PathBuf,
    pub reason: String,
}

/// The outcome of one discovery pass (M66 T1).
#[derive(Debug, Clone, Default)]
pub struct DiscoveryReport {
    /// Repositories, sorted case-insensitively by name, deduplicated by
    /// canonical path (a pinned repo also inside a root appears once).
    pub repos: Vec<DiscoveredRepo>,
    /// Bare repositories detected and ignored (M66 T3).
    pub bare_skipped: usize,
    /// Invalid inputs: unreadable or missing roots, malformed repositories,
    /// missing pinned paths, the entry-budget breach.
    pub issues: Vec<DiscoveryIssue>,
}

impl DiscoveryReport {
    /// The `(name, path)` pairs the dashboard consumes (M66 wire-up: the
    /// production `RepoDiscovery` seam returns these).
    #[must_use]
    pub fn pairs(&self) -> Vec<(String, PathBuf)> {
        self.repos
            .iter()
            .map(|repo| (repo.name.clone(), repo.path.clone()))
            .collect()
    }
}

/// Discovers repositories under `roots` plus the explicitly `pinned` paths
/// (M66 T1). A directory counts as a repository when it carries a `.git`
/// entry (directory or linked-worktree file) that `gix::discover` accepts;
/// bare repositories are counted and skipped by default (T3). Symlinked
/// directories are never descended into (T4 loop safety; `DirEntry::metadata`
/// is `lstat`-based, so a symlink is never mistaken for a directory).
///
/// M87 (`docs/milestones/M87.md`) T1: discovery *does* descend into
/// non-bare repositories now — submodules and nested repos surface as
/// children with `child_of` set to the enclosing repository, deduplicated
/// by canonical path so no repository is ever listed twice (A2).
#[must_use]
pub fn discover(roots: &[RepoRoot], pinned: &[PathBuf]) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    // Repositories already queued for an interior walk: the same physical
    // repo (pinned *and* inside a root) is descended into once.
    let mut descended: HashSet<PathBuf> = HashSet::new();
    let mut budget = 0usize;

    // Pinned repos first: the pin wins when a path is also inside a root.
    for path in pinned {
        if pin_one(path, &mut seen, &mut report) {
            // M87: the user pinned the parent, so its nested children are
            // discovered too — unbounded depth (the pin is explicit), no
            // ignore globs, shared entry budget (INV-13).
            let mut walker = Walker {
                ctx: WalkCtx {
                    patterns: &[],
                    root_path: path,
                    max_depth: None,
                },
                descended: &mut descended,
                seen: &mut seen,
                budget: &mut budget,
                report: &mut report,
            };
            walker.walk_dir(path, 0, Some(path));
        }
    }
    for root in roots {
        if budget >= MAX_SCAN_ENTRIES {
            break;
        }
        let patterns = compile_ignores(&root.ignore, &root.path, &mut report);
        let mut walker = Walker {
            ctx: WalkCtx {
                patterns: &patterns,
                root_path: &root.path,
                max_depth: root.depth,
            },
            descended: &mut descended,
            seen: &mut seen,
            budget: &mut budget,
            report: &mut report,
        };
        walker.walk_dir(&root.path, 0, None);
    }
    report.repos.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    report
}

/// The production `(name, path)` view for the dashboard scanner seam.
#[must_use]
pub fn repo_pairs(roots: &[RepoRoot], pinned: &[PathBuf]) -> Vec<(String, PathBuf)> {
    discover(roots, pinned).pairs()
}

/// Validates one pinned path (missing, bare or malformed inputs become
/// issues; a valid repo is listed with `pinned: true`). Returns whether the
/// repo was emitted — M87 walks its interior for nested children only then.
fn pin_one(path: &Path, seen: &mut HashSet<PathBuf>, report: &mut DiscoveryReport) -> bool {
    if !path.exists() {
        report.issues.push(DiscoveryIssue {
            path: path.to_path_buf(),
            reason: "pinned repository path does not exist".to_string(),
        });
        return false;
    }
    if let Ok(kind) = gix::discover::is_git(path)
        && kind.is_bare()
    {
        report.issues.push(DiscoveryIssue {
            path: path.to_path_buf(),
            reason: "pinned repository is bare and bare repos are ignored by default".to_string(),
        });
        return false;
    }
    match classify_repo(path) {
        RepoKind::Bare => {
            report.issues.push(DiscoveryIssue {
                path: path.to_path_buf(),
                reason: "pinned repository is bare and bare repos are ignored by default"
                    .to_string(),
            });
            false
        }
        RepoKind::Worktree { name, canonical } => {
            let emitted = seen.insert(canonical);
            if emitted {
                report.repos.push(DiscoveredRepo {
                    name,
                    path: path.to_path_buf(),
                    pinned: true,
                    child_of: None,
                    submodule: crate::nested::is_submodule_checkout(path),
                });
            }
            emitted
        }
        RepoKind::Invalid(reason) => {
            report.issues.push(DiscoveryIssue {
                path: path.to_path_buf(),
                reason,
            });
            false
        }
    }
}

/// The per-walk context: compiled ignore globs, the path issue reports and
/// root-relative globs resolve against, and the depth budget.
struct WalkCtx<'a> {
    patterns: &'a [Pattern],
    root_path: &'a Path,
    max_depth: Option<u32>,
}

/// The breadth-first walker: the per-walk context plus the shared dedup
/// sets, entry budget and report the whole scan mutates.
struct Walker<'a> {
    ctx: WalkCtx<'a>,
    descended: &'a mut HashSet<PathBuf>,
    seen: &'a mut HashSet<PathBuf>,
    budget: &'a mut usize,
    report: &'a mut DiscoveryReport,
}

impl Walker<'_> {
    /// Walks one directory breadth-first under its depth budget,
    /// respecting the ignore globs and the shared entry budget. M87 T1: a
    /// discovered non-bare repository is emitted as its own workspace
    /// (with `child_of` set to the enclosing repository) *and* descended
    /// into, so nested repos and submodules at any depth surface as
    /// children (A1); the `descended` set keeps the walk of one physical
    /// repository unique (A2, INV-13).
    fn walk_dir(&mut self, dir: &Path, level: u32, enclosing: Option<&Path>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) => {
                self.report.issues.push(DiscoveryIssue {
                    path: dir.to_path_buf(),
                    reason: format!("unreadable directory: {err}"),
                });
                return;
            }
        };
        let mut queue: Vec<(PathBuf, u32, Option<PathBuf>)> = Vec::new();
        for entry in entries {
            *self.budget += 1;
            if *self.budget > MAX_SCAN_ENTRIES {
                self.report.issues.push(DiscoveryIssue {
                    path: self.ctx.root_path.to_path_buf(),
                    reason: format!(
                        "scan stopped after {MAX_SCAN_ENTRIES} entries (INV-13 budget)"
                    ),
                });
                return;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    self.report.issues.push(DiscoveryIssue {
                        path: dir.to_path_buf(),
                        reason: format!("unreadable directory entry: {err}"),
                    });
                    continue;
                }
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = path
                .strip_prefix(self.ctx.root_path)
                .map_or_else(|_| name.clone(), |p| p.to_string_lossy().into_owned());
            if is_ignored(self.ctx.patterns, &rel) {
                continue;
            }
            // `DirEntry::metadata` is `lstat`-based: a symlinked directory
            // reports `is_dir() == false`, so it is never descended into.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            if path.join(".git").exists() {
                match classify_repo(&path) {
                    RepoKind::Bare => self.report.bare_skipped += 1,
                    RepoKind::Worktree {
                        name: repo_name,
                        canonical,
                    } => {
                        if self.seen.insert(canonical) {
                            self.report.repos.push(DiscoveredRepo {
                                name: repo_name,
                                path: path.clone(),
                                pinned: false,
                                child_of: enclosing.map(Path::to_path_buf),
                                submodule: crate::nested::is_submodule_checkout(&path),
                            });
                        }
                        // M87 T1: descend into the repository — its tree may
                        // carry nested repos and submodules that surface as
                        // children (once per physical repo, A2).
                        if self.descended.insert(path.clone()) {
                            queue.push((path.clone(), level + 1, Some(path)));
                        }
                    }
                    RepoKind::Invalid(reason) => {
                        self.report.issues.push(DiscoveryIssue { path, reason });
                    }
                }
                continue;
            }
            // A bare repository *is* the git dir (no `.git` child): git's own
            // layout heuristic (`gix::discover::is_git`) detects it (T3).
            if let Ok(kind) = gix::discover::is_git(&path)
                && kind.is_bare()
            {
                self.report.bare_skipped += 1;
                continue;
            }
            if let Some(max) = self.ctx.max_depth
                && level >= max
            {
                continue;
            }
            queue.push((path, level + 1, enclosing.map(Path::to_path_buf)));
        }
        for (next_dir, next_level, next_enclosing) in queue {
            self.walk_dir(&next_dir, next_level, next_enclosing.as_deref());
        }
    }
}

/// The classification outcome for one `.git`-bearing candidate.
enum RepoKind {
    /// `gix::discover` accepted a non-bare repository.
    Worktree { name: String, canonical: PathBuf },
    /// `gix::discover` accepted a bare repository (ignored by default, T3).
    Bare,
    /// The candidate is not a usable repository.
    Invalid(String),
}

/// Validates one candidate through `gix::discover` (M66 T1: "validate
/// `.git` dir/file via `gix::discover`") and classifies it.
fn classify_repo(path: &Path) -> RepoKind {
    match gix::discover(path) {
        Ok(repo) if repo.is_bare() => RepoKind::Bare,
        Ok(_) => {
            let name = path
                .file_name()
                .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned());
            // Canonical identity for dedup (falls back to the given path
            // when the filesystem refuses to canonicalize).
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            RepoKind::Worktree { name, canonical }
        }
        Err(err) => RepoKind::Invalid(format!("not a valid repository: {err}")),
    }
}

/// Compiles the ignore globs once per root; an unparsable pattern becomes an
/// issue instead of silently matching everything.
fn compile_ignores(ignore: &[String], root: &Path, report: &mut DiscoveryReport) -> Vec<Pattern> {
    ignore
        .iter()
        .filter_map(|raw| {
            Pattern::from_bytes_without_negation(raw.as_bytes()).or_else(|| {
                report.issues.push(DiscoveryIssue {
                    path: root.to_path_buf(),
                    reason: format!("unparsable ignore glob: {raw}"),
                });
                None
            })
        })
        .collect()
}

/// `.gitignore`-style match: a pattern without `/` matches the directory
/// name, one with `/` the root-relative path (`gix::glob` semantics).
fn is_ignored(patterns: &[Pattern], rel: &str) -> bool {
    let rel = BStr::new(rel.as_bytes());
    let basename_pos = rel.rfind_byte(b'/').map(|pos| pos + 1);
    patterns.iter().any(|pattern| {
        pattern.matches_repo_relative_path(
            rel,
            basename_pos,
            Some(true),
            Case::Sensitive,
            wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
        )
    })
}

/// Expands a leading `~/` against the user's home (config string forms keep
/// the tilde portable).
fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::{RepoRoot, discover};
    use anyhow::{Result, ensure};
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
        let names: Vec<_> = report.repos.iter().map(|r| r.name.as_str()).collect();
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
        let names: Vec<_> = report.repos.iter().map(|r| r.name.as_str()).collect();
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
}
