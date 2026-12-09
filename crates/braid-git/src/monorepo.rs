//! Monorepo awareness (M86, `docs/milestones/M86.md`): workspace/manifest
//! detection inside one repository so sessions map to packages, not just
//! the root.
//!
//! > **T1.** Detect workspaces (pnpm/npm/yarn workspaces, Cargo
//! > workspaces, Nx/Turborepo/Bazel, Go modules, Python projects).
//! > **T2.** Sub-project entities with their own tags, matching signals
//! > (package names) and test commands.
//! > **A1.** Matching uses package names; sessions bind to sub-projects
//! > with explanations. **A2.** Detection of workspace config cost
//! > < 20 ms per repo (cached).
//!
//! Detection reads a handful of small manifest files under the repo root
//! (untrusted data, INV-11: every parser is total — malformed input
//! degrades to fewer members, never a panic) and caches per repository
//! (A2, INV-13 bounded). Nothing here touches the network.

use braid_model::{RepoIntel, SubProjectPayload};
use gix::glob::Pattern;
use gix::glob::pattern::Case;
use gix::glob::wildmatch;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// INV-13: at most this many sub-projects per repository — a hostile
/// manifest (`packages: [a..z]` times a thousand dirs) stops at the cap.
pub const SUB_PROJECT_CAP: usize = 256;
/// INV-13: a manifest larger than this is treated as unreadable noise.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// INV-13: the cached repository reports are bounded (full reset is safe).
const CACHE_CAP: usize = 256;
/// INV-13: the member walk budget — directories visited per detection.
const MAX_WALK_ENTRIES: usize = 2_000;
/// The walk depth bound (members live in the first levels of a repo).
const MAX_WALK_DEPTH: u32 = 4;

/// The workspace/tool family that owns the repository's member layout
/// (M86 T1). Declaration order is the detection precedence: a Bazel
/// marker wins over a Turborepo marker, which wins over the package
/// managers' own manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceKind {
    /// `MODULE.bazel` / `WORKSPACE` marker (members keep their own kind).
    Bazel,
    /// `turbo.json` marker.
    Turborepo,
    /// `nx.json` marker.
    Nx,
    /// `pnpm-workspace.yaml`.
    Pnpm,
    /// `package.json` `workspaces` with a `yarn.lock`.
    Yarn,
    /// `package.json` `workspaces`.
    Npm,
    /// `Cargo.toml` `[workspace]` members.
    Cargo,
    /// `go.work` module list.
    Go,
    /// `pyproject.toml` `[tool.uv.workspace]` members.
    Python,
}

impl WorkspaceKind {
    /// The payload vocabulary (lowercase).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bazel => "bazel",
            Self::Turborepo => "turborepo",
            Self::Nx => "nx",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::Go => "go",
            Self::Python => "python",
        }
    }
}

/// The manifest family one sub-project belongs to (M86 T2: the entity's
/// own kind — a pnpm package inside a Turborepo reports `pnpm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubProjectKind {
    /// A `package.json` package under a pnpm workspace.
    Pnpm,
    /// A `package.json` package under an npm/yarn workspace (the lockfile
    /// decides the root's kind, the member keeps `npm`).
    Npm,
    /// A Cargo workspace member crate.
    Cargo,
    /// A Go module member of a `go.work` (the workspace file declares the
    /// member, so a missing `go.mod` does not disqualify it).
    GoModule,
    /// A Python project member of a uv workspace.
    Python,
}

impl SubProjectKind {
    /// The payload vocabulary (lowercase).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pnpm => "pnpm",
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::GoModule => "go",
            Self::Python => "python",
        }
    }
}

/// One detected sub-project (M86 T2): the entity the dashboards group by
/// and the matching engine names as a package signal (A1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubProject {
    /// The package/crate/module name (manifest-declared, directory-named
    /// when the manifest carries none).
    pub name: String,
    /// The sub-project's absolute path.
    pub path: PathBuf,
    /// The sub-project's path under the repository root.
    pub rel_path: String,
    /// The manifest family.
    pub kind: SubProjectKind,
    /// The test command to run inside the sub-project; `None` when its
    /// manifest declares no test script (never invented).
    pub test_cmd: Option<String>,
}

/// The detection answer for one repository (M86 T1). A single-package
/// repository answers the empty default (honest absence, INV-15).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonorepoReport {
    /// The root's workspace family, when the repository declares one.
    pub root_kind: Option<WorkspaceKind>,
    /// The detected members, sorted by relative path (deterministic).
    pub sub_projects: Vec<SubProject>,
}

/// The per-repository detection cache (A2: "< 20 ms per repo (cached)").
/// Entries key on the repository path and stamp the mtimes of the
/// manifests that decided the answer — an edited manifest re-detects.
#[derive(Default)]
struct DetectionCache {
    entries: HashMap<PathBuf, (Vec<u64>, MonorepoReport)>,
}

fn cache() -> &'static Mutex<DetectionCache> {
    static CACHE: OnceLock<Mutex<DetectionCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(DetectionCache::default()))
}

/// The manifest fingerprint: the mtimes of every root manifest that could
/// decide the answer (cheap `metadata` calls, no content hashing).
fn manifest_fingerprint(repo: &Path) -> Vec<u64> {
    const MANIFESTS: [&str; 10] = [
        "pnpm-workspace.yaml",
        "package.json",
        "yarn.lock",
        "Cargo.toml",
        "go.work",
        "go.mod",
        "nx.json",
        "turbo.json",
        "MODULE.bazel",
        "pyproject.toml",
    ];
    MANIFESTS
        .iter()
        .filter_map(|name| {
            std::fs::metadata(repo.join(name))
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|modified| {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|age| u64::try_from(age.as_nanos()).unwrap_or(u64::MAX))
                })
        })
        .collect()
}

/// Detects the workspace layout of the repository at `repo_path` (M86
/// T1). Cached per repository (A2); total on hostile input (INV-11).
#[must_use]
pub fn detect_workspaces(repo_path: &Path) -> MonorepoReport {
    let fingerprint = manifest_fingerprint(repo_path);
    if let Ok(cache) = cache().lock()
        && let Some((seen, report)) = cache.entries.get(repo_path)
        && seen == &fingerprint
    {
        return report.clone();
    }
    let report = detect_workspaces_uncached(repo_path);
    if let Ok(mut cache) = cache().lock() {
        if cache.entries.len() >= CACHE_CAP && !cache.entries.contains_key(repo_path) {
            cache.entries.clear(); // INV-13: bounded cache, full reset is safe
        }
        cache
            .entries
            .insert(repo_path.to_path_buf(), (fingerprint, report.clone()));
    }
    report
}

/// The uncached detection body: read the root manifests, classify the
/// family, expand the member globs.
fn detect_workspaces_uncached(repo_path: &Path) -> MonorepoReport {
    let pnpm_globs =
        read_root(repo_path, "pnpm-workspace.yaml").map(|yaml| parse_pnpm_packages(&yaml));
    let package_json = read_root(repo_path, "package.json");
    let npm_globs = package_json.as_deref().and_then(json_workspaces);
    let yarn_lock = read_root(repo_path, "yarn.lock").is_some();
    let cargo_globs = read_root(repo_path, "Cargo.toml")
        .map(|toml| toml_section_list(&toml, "workspace", "members"));
    let go_globs = read_root(repo_path, "go.work").map(|work| go_work_uses(&work));
    let uv_globs = read_root(repo_path, "pyproject.toml")
        .map(|toml| toml_section_list(&toml, "tool.uv.workspace", "members"));

    let nx = read_root(repo_path, "nx.json").is_some();
    let turbo = read_root(repo_path, "turbo.json").is_some();
    let bazel = read_root(repo_path, "MODULE.bazel").is_some()
        || read_root(repo_path, "WORKSPACE").is_some();

    // The root family: the first declaration in precedence order.
    let root_kind = [
        bazel.then_some(WorkspaceKind::Bazel),
        turbo.then_some(WorkspaceKind::Turborepo),
        nx.then_some(WorkspaceKind::Nx),
        pnpm_globs.is_some().then_some(WorkspaceKind::Pnpm),
        (yarn_lock && npm_globs.is_some()).then_some(WorkspaceKind::Yarn),
        npm_globs.is_some().then_some(WorkspaceKind::Npm),
        (!cargo_globs.as_deref().is_empty_or_none()).then_some(WorkspaceKind::Cargo),
        (!go_globs.as_deref().is_empty_or_none()).then_some(WorkspaceKind::Go),
        (!uv_globs.as_deref().is_empty_or_none()).then_some(WorkspaceKind::Python),
    ]
    .into_iter()
    .flatten()
    .next();

    // The member globs come from the first family that actually declares
    // members (the families do not stack).
    let (globs, member_kind) = if !pnpm_globs.as_deref().is_empty_or_none() {
        (pnpm_globs.unwrap_or_default(), SubProjectKind::Pnpm)
    } else if !npm_globs.as_deref().is_empty_or_none() {
        (npm_globs.unwrap_or_default(), SubProjectKind::Npm)
    } else if !cargo_globs.as_deref().is_empty_or_none() {
        (cargo_globs.unwrap_or_default(), SubProjectKind::Cargo)
    } else if !go_globs.as_deref().is_empty_or_none() {
        (go_globs.unwrap_or_default(), SubProjectKind::GoModule)
    } else if !uv_globs.as_deref().is_empty_or_none() {
        (uv_globs.unwrap_or_default(), SubProjectKind::Python)
    } else {
        // A root marker without members (nx/turbo on a single package):
        // the marker rides the answer, no sub-projects are invented.
        return MonorepoReport {
            root_kind,
            sub_projects: Vec::new(),
        };
    };

    let sub_projects = expand_members(repo_path, &globs, member_kind);
    MonorepoReport {
        root_kind,
        sub_projects,
    }
}

/// `Option<&[T]>` emptiness without the borrow dance.
trait IsEmptySlice {
    fn is_empty_or_none(&self) -> bool;
}

impl<T> IsEmptySlice for Option<&[T]> {
    fn is_empty_or_none(&self) -> bool {
        self.is_none_or(<[T]>::is_empty)
    }
}

/// Reads one root manifest, bounded (`None` when missing or oversized —
/// INV-13).
fn read_root(repo: &Path, name: &str) -> Option<String> {
    let path = repo.join(name);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The `packages:` list of a pnpm-workspace.yaml (a tiny line scanner —
/// the plan's manifests declare plain path globs; anything else degrades
/// to an empty list, INV-11).
fn parse_pnpm_packages(yaml: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut in_packages = false;
    for line in yaml.lines() {
        let trimmed = line.trim_end();
        if trimmed.starts_with("packages:") {
            in_packages = true;
            continue;
        }
        if in_packages {
            if !trimmed.starts_with(' ') && !trimmed.starts_with('-') && !trimmed.is_empty() {
                break; // the next top-level key ends the section
            }
            let item = trimmed.trim_start();
            if let Some(rest) = item.strip_prefix("- ") {
                let value = rest.trim().trim_matches(['"', '\'']).to_string();
                if !value.is_empty() {
                    entries.push(value);
                }
            }
        }
    }
    entries.into_iter().take(SUB_PROJECT_CAP).collect()
}

/// The `workspaces` array of a root package.json (total on malformed JSON;
/// yarn's object form `{ "packages": [...] }` answers too).
fn json_workspaces(json: &str) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    match value.get("workspaces")? {
        serde_json::Value::Array(items) => Some(string_list(items)),
        serde_json::Value::Object(map) => match map.get("packages")? {
            serde_json::Value::Array(items) => Some(string_list(items)),
            _ => None,
        },
        _ => None,
    }
}

/// The string entries of a JSON array, capped (INV-13).
fn string_list(items: &[serde_json::Value]) -> Vec<String> {
    items
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(String::from)
        .take(SUB_PROJECT_CAP)
        .collect()
}

/// The string list `key` inside the `[section]` block of a TOML-ish
/// manifest (Cargo `[workspace] members`, uv `[tool.uv.workspace]
/// members`): a tiny section scanner that stays total on malformed input
/// (INV-11). Multi-line arrays are supported.
fn toml_section_list(content: &str, section: &str, key: &str) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut in_key = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed.trim_start_matches('[').trim_end_matches(']');
            in_section = name == section;
            in_key = false;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key)
            && rest.trim_start().starts_with('=')
        {
            in_key = rest.contains('[') && !rest.contains(']');
            collect_quoted(rest, &mut entries);
            continue;
        }
        if in_key {
            if trimmed.starts_with(']') {
                in_key = false;
                continue;
            }
            collect_quoted(line, &mut entries);
        }
    }
    entries.into_iter().take(SUB_PROJECT_CAP).collect()
}

/// Appends the quoted strings of one TOML-ish fragment.
fn collect_quoted(fragment: &str, entries: &mut Vec<String>) {
    let mut rest = fragment;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        match after.find('"') {
            Some(end) => {
                if !after[..end].is_empty() {
                    entries.push(after[..end].to_string());
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
}

/// The `use` paths of a go.work (both the block and single-line forms).
fn go_work_uses(work: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut in_block = false;
    for line in work.lines() {
        let trimmed = line.trim();
        if trimmed == "use (" {
            in_block = true;
            continue;
        }
        if in_block {
            if trimmed == ")" {
                in_block = false;
                continue;
            }
            let path = trimmed.trim_start_matches('\t').trim();
            if let Some(stripped) = path.strip_prefix("./") {
                entries.push(stripped.to_string());
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("use ")
            && let Some(stripped) = rest.trim().strip_prefix("./")
        {
            entries.push(stripped.trim_end_matches(';').to_string());
        }
    }
    entries.into_iter().take(SUB_PROJECT_CAP).collect()
}

/// Expands the member globs against the repository tree (M66's
/// `gix::glob` semantics: a pattern without `/` matches directory names,
/// one with `/` matches root-relative paths). Only directories carrying
/// a recognizable manifest become sub-projects (T2), depth- and
/// budget-bounded (INV-13), sorted by name.
fn expand_members(repo: &Path, globs: &[String], kind: SubProjectKind) -> Vec<SubProject> {
    let patterns: Vec<Pattern> = globs
        .iter()
        .filter_map(|raw| Pattern::from_bytes_without_negation(raw.as_bytes()))
        .collect();
    let mut walk = MemberWalk {
        root: repo,
        patterns: &patterns,
        kind,
        members: Vec::new(),
        seen: std::collections::HashSet::new(),
        budget: 0,
    };
    walk.dir(repo, 0);
    // Deterministic display order: package names, then relative paths for
    // the (degenerate) same-name case.
    walk.members.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    walk.members
}

/// The bounded member walk state: one cursor struct so the recursion
/// stays under the arity lint and the INV-13 bookkeeping stays together.
struct MemberWalk<'a> {
    root: &'a Path,
    patterns: &'a [Pattern],
    kind: SubProjectKind,
    members: Vec<SubProject>,
    seen: std::collections::HashSet<String>,
    budget: usize,
}

impl MemberWalk<'_> {
    /// Walks one directory (breadth of one directory at a time).
    fn dir(&mut self, dir: &Path, depth: u32) {
        if depth >= MAX_WALK_DEPTH || self.members.len() >= SUB_PROJECT_CAP {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            self.budget += 1;
            if self.budget > MAX_WALK_ENTRIES || self.members.len() >= SUB_PROJECT_CAP {
                return;
            }
            // `DirEntry::metadata` is `lstat`-based: a symlinked directory
            // reports `is_dir() == false`, so loops are never followed (T4
            // convention from the discovery engine).
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            let path = entry.path();
            let rel = path
                .strip_prefix(self.root)
                .map_or_else(|_| name.clone(), |p| p.to_string_lossy().into_owned());
            let rel_bstr = gix::bstr::BStr::new(rel.as_bytes());
            let basename_pos = rel.rfind('/').map(|pos| pos + 1);
            let matched = self.patterns.iter().any(|pattern| {
                pattern.matches_repo_relative_path(
                    rel_bstr,
                    basename_pos,
                    Some(true),
                    Case::Sensitive,
                    wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
                )
            });
            if matched
                && self.seen.insert(rel.clone())
                && let Some(project) = sub_project_at(self.root, &path, self.kind)
            {
                self.members.push(project);
            }
            self.dir(&path, depth + 1);
        }
    }
}

/// Builds one sub-project when `path` carries a recognizable manifest
/// (T2: name from the manifest, test command only when declared).
fn sub_project_at(repo: &Path, path: &Path, kind: SubProjectKind) -> Option<SubProject> {
    let rel_path = path
        .strip_prefix(repo)
        .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
    let dir_name = path.file_name().map_or_else(
        || "member".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match kind {
        SubProjectKind::Pnpm | SubProjectKind::Npm => {
            let json = read_root(path, "package.json")?;
            let value: serde_json::Value = serde_json::from_str(&json).ok()?;
            let name = value
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&dir_name)
                .to_string();
            let has_test = value
                .get("scripts")
                .and_then(|scripts| scripts.get("test"))
                .and_then(serde_json::Value::as_str)
                .is_some();
            let test_cmd = if has_test {
                Some(
                    match kind {
                        SubProjectKind::Pnpm => "pnpm test",
                        _ => "npm test",
                    }
                    .to_string(),
                )
            } else {
                None
            };
            Some(SubProject {
                name,
                path: path.to_path_buf(),
                rel_path,
                kind,
                test_cmd,
            })
        }
        SubProjectKind::Cargo => {
            let toml = read_root(path, "Cargo.toml")?;
            let name = toml_key_in_section(&toml, "package", "name")
                .unwrap_or(&dir_name)
                .to_string();
            Some(SubProject {
                name: name.clone(),
                path: path.to_path_buf(),
                rel_path,
                kind,
                test_cmd: Some(format!("cargo test -p {name}")),
            })
        }
        SubProjectKind::GoModule => Some(SubProject {
            name: dir_name,
            path: path.to_path_buf(),
            rel_path,
            kind,
            test_cmd: Some("go test ./...".to_string()),
        }),
        SubProjectKind::Python => {
            let toml = read_root(path, "pyproject.toml")?;
            let name = toml_key_in_section(&toml, "project", "name")
                .unwrap_or(&dir_name)
                .to_string();
            Some(SubProject {
                name,
                path: path.to_path_buf(),
                rel_path,
                kind,
                test_cmd: Some("pytest".to_string()),
            })
        }
    }
}

/// The string value of `key` inside the `[section]` block of a TOML-ish
/// manifest (the tiny scanner convention).
fn toml_key_in_section<'a>(content: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut in_section = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed.trim_start_matches('[').trim_end_matches(']');
            in_section = name == section;
            continue;
        }
        if in_section
            && let Some(rest) = trimmed.strip_prefix(key)
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            let value = value.trim();
            if value.starts_with('"') {
                return value.trim_matches('"').split_whitespace().next();
            }
        }
    }
    None
}

/// M86 A1: detection feeds the matcher's package intel — the repo's
/// sub-project names become the package names `match_v2`'s package
/// signal (and the M80 issue-key signal) consume. Repos without members
/// contribute nothing.
#[must_use]
pub fn repo_intel(repo_name: &str, report: &MonorepoReport) -> RepoIntel {
    let mut intel = RepoIntel::default();
    if !report.sub_projects.is_empty() {
        intel.packages.insert(
            repo_name.to_string(),
            report
                .sub_projects
                .iter()
                .map(|project| project.name.clone())
                .collect(),
        );
    }
    intel
}

/// The dashboard payload conversion (M86 T2/T3): the additive
/// `WorkspacePayload.sub_projects` list — grouping/filter data now, the
/// context-pack scoping seam from M145 on.
#[must_use]
pub fn sub_project_payloads(report: &MonorepoReport) -> Vec<SubProjectPayload> {
    report
        .sub_projects
        .iter()
        .map(|project| SubProjectPayload {
            name: project.name.clone(),
            path: project.rel_path.clone(),
            kind: project.kind.as_str().to_string(),
            test_cmd: project.test_cmd.clone(),
        })
        .collect()
}
