//! Mechanical M1 A3 split from `health.rs` (the source-file budget, `docs/milestones/M1.md` A3); public paths are unchanged — `health.rs` re-exports these items.

use std::path::Path;

use gix::odb::HeaderExt as _;

use crate::health::HealthReport;
use crate::health_secrets::ScanOptions;

/// The untracked-file size a badge warns about (T2: "untracked large
/// files").
pub const UNTRACKED_LARGE_BYTES: u64 = 10 * 1024 * 1024;

/// The branch-walk cap (T2, INV-13).
const MAX_BRANCH_CHECKS: usize = 64;

/// The HEAD-tree walk cap of the LFS check (T2, INV-13).
const MAX_LFS_TREE_ENTRIES: usize = 512;

/// The tracked-blob size the LFS check flags (T2).
const LFS_LARGE_BYTES: u64 = 5 * 1024 * 1024;

/// The staleness threshold in days (T2: "stale branches").
const STALE_BRANCH_DAYS: i64 = 90;

/// The git-lfs pointer header (T2 detection, mirrors [`crate::diff`]).
const LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";

/// One health-check signal (T2). The kinds map one-to-one onto the plan's
/// check list; the badge layer renders them without further logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthSignalKind {
    /// An untracked file over [`UNTRACKED_LARGE_BYTES`].
    UntrackedLargeFile { path: String, size: u64 },
    /// A large untracked file no `.gitignore` line matches (T2: "missing
    /// `.gitignore` entries").
    MissingIgnore { path: String },
    /// A local branch whose last commit is older than
    /// [`STALE_BRANCH_DAYS`] days.
    StaleBranch { name: String, days: i64 },
    /// LFS pointers without a `filter=lfs` mapping, or large tracked blobs
    /// while LFS is configured (T2: "LFS misconfiguration").
    LfsMisconfigured { detail: String },
    /// Merge-conflict markers in changed content (T2).
    ConflictMarkers { path: String, line: u32 },
}

/// One signal wrapper (the badge layer consumes the list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSignal {
    pub kind: HealthSignalKind,
}

/// T2 (the five checks) over one repository's working tree and HEAD.
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable non-bare repository.
pub fn repo_health(repo_path: &Path, options: &ScanOptions) -> anyhow::Result<HealthReport> {
    let repo = gix::discover(repo_path)?;
    if repo.is_bare() {
        anyhow::bail!("bare repositories carry no worktree health state");
    }
    let mut report = HealthReport::default();
    check_untracked_large(repo.workdir().unwrap_or(repo_path), options, &mut report);
    check_stale_branches(&repo, &mut report);
    check_lfs(&repo, &mut report);
    Ok(report)
}

/// T2: untracked files over [`UNTRACKED_LARGE_BYTES`], and the missing
/// `.gitignore` badge when nothing matches them.
fn check_untracked_large(worktree: &Path, _options: &ScanOptions, report: &mut HealthReport) {
    let Some(entries) = untracked_files(worktree) else {
        return;
    };
    let ignores = read_ignore_lines(worktree);
    for path in entries {
        let full = worktree.join(&path);
        let Ok(metadata) = std::fs::metadata(&full) else {
            continue;
        };
        let size = metadata.len();
        if size < UNTRACKED_LARGE_BYTES {
            continue;
        }
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::UntrackedLargeFile {
                path: path.clone(),
                size,
            },
        });
        if !ignores.iter().any(|line| ignore_matches(line, &path)) {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::MissingIgnore { path },
            });
        }
    }
}

/// The untracked paths of one worktree (bounded, INV-13).
fn untracked_files(worktree: &Path) -> Option<Vec<String>> {
    let repo = gix::discover(worktree).ok()?;
    let platform = repo.status(gix::progress::Discard).ok()?;
    let iter = platform.into_index_worktree_iter(Vec::new()).ok()?;
    let mut paths = Vec::new();
    for item in iter.flatten() {
        if let gix::status::index_worktree::Item::DirectoryContents { entry, .. } = item
            && entry.status == gix::dir::entry::Status::Untracked
            && entry.rela_path.len() < 4_096
        {
            paths.push(String::from_utf8_lossy(&entry.rela_path).into_owned());
        }
        if paths.len() >= 64 {
            break;
        }
    }
    Some(paths)
}

/// The `.gitignore` lines of the worktree root (bounded read).
fn read_ignore_lines(worktree: &Path) -> Vec<String> {
    match std::fs::read_to_string(worktree.join(".gitignore")) {
        Ok(content) if content.len() <= 64 * 1024 => content.lines().map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// The simple ignore match the badge uses: exact name, basename tail or
/// `*.ext` extension form (the full glob machinery stays in git's hands).
fn ignore_matches(line: &str, path: &str) -> bool {
    let pattern = line.trim();
    if pattern.is_empty() || pattern.starts_with('#') {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if let Some(extension) = pattern.strip_prefix("*.") {
        return name
            .rsplit('.')
            .next()
            .is_some_and(|tail| tail == extension);
    }
    let tail = pattern.trim_end_matches('/');
    name == tail || path.ends_with(&format!("/{tail}"))
}

/// T2: local branches whose last commit (committer time) is older than
/// [`STALE_BRANCH_DAYS`] days.
fn check_stale_branches(repo: &gix::Repository, report: &mut HealthReport) {
    let Ok(platform) = repo.references() else {
        return;
    };
    let Ok(iter) = platform.local_branches() else {
        return;
    };
    let now = crate::engine::now_secs();
    for reference in iter.flatten().take(MAX_BRANCH_CHECKS) {
        let name = String::from_utf8_lossy(reference.name().shorten()).into_owned();
        let mut reference = reference;
        let Ok(commit_id) = reference.peel_to_id() else {
            continue;
        };
        let Ok(commit) = repo
            .find_object(commit_id)
            .and_then(gix::Object::try_into_commit)
        else {
            continue;
        };
        let Ok(time) = commit.time() else {
            continue;
        };
        let age_days = (now - time.seconds) / 86_400;
        if age_days > STALE_BRANCH_DAYS {
            report.signals.push(HealthSignal {
                kind: HealthSignalKind::StaleBranch {
                    name,
                    days: age_days,
                },
            });
        }
    }
}

/// T2: LFS pointers without a `filter=lfs` mapping, and large tracked
/// blobs while LFS is configured — both bounded to [`MAX_LFS_TREE_ENTRIES`].
fn check_lfs(repo: &gix::Repository, report: &mut HealthReport) {
    let Ok(head) = repo.head_commit() else {
        return;
    };
    let Ok(tree_id) = head.tree_id() else {
        return;
    };
    let attributes = std::fs::read_to_string(
        repo.workdir()
            .unwrap_or(Path::new("."))
            .join(".gitattributes"),
    )
    .unwrap_or_default();
    let lfs_configured = attributes.contains("filter=lfs");
    let mut pointers = 0_usize;
    let mut large = 0_usize;
    walk_tree_bounded(repo, tree_id.detach(), &mut |size, is_pointer| {
        if is_pointer {
            pointers += 1;
        }
        if size >= LFS_LARGE_BYTES {
            large += 1;
        }
    });
    if pointers > 0 && !lfs_configured {
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::LfsMisconfigured {
                detail: format!(
                    "{pointers} LFS pointer blob(s) but no `filter=lfs` mapping in .gitattributes"
                ),
            },
        });
    }
    if lfs_configured && large > 0 {
        report.signals.push(HealthSignal {
            kind: HealthSignalKind::LfsMisconfigured {
                detail: format!("{large} tracked blob(s) over 5 MiB while LFS is configured"),
            },
        });
    }
}

/// The bounded HEAD-tree walk of the LFS check (INV-13).
fn walk_tree_bounded(
    repo: &gix::Repository,
    tree_id: gix::hash::ObjectId,
    visit: &mut dyn FnMut(u64, bool),
) {
    let mut budget = MAX_LFS_TREE_ENTRIES;
    let mut queue = vec![tree_id];
    while let Some(id) = queue.pop() {
        if budget == 0 {
            return;
        }
        budget -= 1;
        let Ok(tree) = repo.find_object(id).and_then(gix::Object::try_into_tree) else {
            continue;
        };
        for entry in tree.iter().flatten() {
            if entry.mode().is_tree() {
                queue.push(entry.id().detach());
                continue;
            }
            let size = repo
                .objects
                .header(entry.id())
                .map_or(0, |header| header.size());
            let is_pointer = repo
                .find_object(entry.id())
                .ok()
                .and_then(|object| object.try_into_blob().ok())
                .is_some_and(|blob| blob.data.starts_with(LFS_POINTER_PREFIX.as_bytes()));
            visit(size, is_pointer);
        }
    }
}
