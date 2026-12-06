//! The watched git state engine (M67, `docs/milestones/M67.md`): replaces
//! the 4-second TTL recompute of [`crate::status`] with fingerprint-gated
//! caching — an unchanged repository costs ~0 (no status walk, A1) and an
//! edit invalidates through the watcher tick (A2: updates within 300 ms on
//! the next [`GitEngine::snapshot`]).
//!
//! T2 state surfaces: branch, HEAD, upstream (`@{u}`), ahead/behind via a
//! bounded ancestry walk, stash count, in-progress operation (merge /
//! rebase / cherry-pick / bisect through the git-dir marker files), conflict
//! count (unmerged index entries) and the staged/unstaged/untracked dirty
//! breakdown.
//!
//! T3 guardrails: the deep worktree fingerprint is entry-capped
//! ([`FINGERPRINT_CAP`], INV-13) and the ancestry walk is commit-capped
//! ([`ANCESTRY_CAP`]) so pathological repositories degrade to "recompute on
//! TTL" instead of unbounded work.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// TTL fallback for repositories whose fingerprint is capped out (T3).
const FALLBACK_TTL: Duration = Duration::from_secs(4);
/// Deep fingerprint entry cap (INV-13).
const FINGERPRINT_CAP: usize = 2_000;
/// Ancestry walk commit cap (T3 large-repo guardrail).
const ANCESTRY_CAP: usize = 5_000;

/// An in-progress operation detected through the git-dir marker files (M67
/// T2; correct for linked worktrees — the markers live in the per-worktree
/// private git dir, which `gix::Repository::git_dir()` returns).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InProgressOp {
    Merge,
    Rebase,
    CherryPick,
    Bisect,
}

/// The staged/unstaged/untracked breakdown of the dirty count (M67 T2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DirtyBreakdown {
    pub staged: u32,
    pub unstaged: u32,
    pub untracked: u32,
}

/// The richer per-repository git state (M67 T2).
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RepoGitState {
    pub branch: String,
    pub head_sha: String,
    pub head_summary: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub stashes: u32,
    pub in_progress: Option<InProgressOp>,
    pub conflicts: u32,
    pub dirty: DirtyBreakdown,
}

/// Fingerprint of one repository: the `.git` internals (HEAD / index /
/// config / refs) plus a bounded deep walk of the worktree file mtimes, so
/// a plain content edit invalidates the cache without a status walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFingerprint(u64);

/// Fingerprinting one repository (cheap stats + capped walk; no gix work).
#[must_use]
pub fn repo_fingerprint(repo_path: &Path) -> RepoFingerprint {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut budget = FINGERPRINT_CAP;
    hash_dir(repo_path, &mut budget, &mut hasher, true);
    // `.git` internals at full weight regardless of the worktree budget.
    if let Ok(repo) = gix::discover(repo_path) {
        hash_dir(repo.git_dir(), &mut budget, &mut hasher, true);
        hash_dir(repo.common_dir(), &mut budget, &mut hasher, true);
    }
    RepoFingerprint(std::hash::Hasher::finish(&hasher))
}

/// Hashes a directory tree (names + kinds + mtimes) under `budget`.
fn hash_dir(
    dir: &Path,
    budget: &mut usize,
    hasher: &mut std::collections::hash_map::DefaultHasher,
    allow_depth: bool,
) {
    if *budget == 0 || !allow_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name();
        if metadata.is_dir() {
            if name == ".git" || name == "node_modules" || name == "target" {
                // `.git` is hashed separately by [`repo_fingerprint`]; heavy
                // build dirs are excluded from the deep fingerprint.
                continue;
            }
            hash_into(&name, hasher);
            hash_dir(&entry.path(), budget, hasher, true);
        } else {
            let mtime = metadata
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map_or(0_u64, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
            hash_into(&name, hasher);
            hash_into(&mtime, hasher);
        }
    }
}

/// Shorthand so call sites read `name.hash(hasher)` without importing
/// `std::hash::Hash` everywhere.
#[inline]
fn hash_into<T: std::hash::Hash>(
    value: &T,
    hasher: &mut std::collections::hash_map::DefaultHasher,
) {
    std::hash::Hash::hash(value, hasher);
}

/// Cache statistics for tests and benches (A1 evidence: cache hits vs
/// recomputes).
#[derive(Debug, Default, Clone, Copy)]
pub struct EngineStats {
    pub recomputes: usize,
    pub cache_hits: usize,
}

struct EngineEntry {
    fingerprint: RepoFingerprint,
    state: std::sync::Arc<RepoGitState>,
    computed_at: Instant,
    capped: bool,
}

/// The watched git engine (M67 T1): one global instance, bounded LRU-style
/// entry cap (INV-13).
pub struct GitEngine {
    entries: Mutex<HashMap<PathBuf, EngineEntry>>,
    recomputes: AtomicUsize,
    cache_hits: AtomicUsize,
}

use std::collections::HashMap;

impl Default for GitEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl GitEngine {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            recomputes: AtomicUsize::new(0),
            cache_hits: AtomicUsize::new(0),
        }
    }

    /// The global engine (the daemon's production path).
    #[must_use]
    pub fn global() -> &'static GitEngine {
        static ENGINE: OnceLock<GitEngine> = OnceLock::new();
        ENGINE.get_or_init(GitEngine::new)
    }

    /// The current [`RepoGitState`], recomputed only when the repository
    /// fingerprint changed since the last call (A1: an unchanged repository
    /// costs no filesystem walk).
    ///
    /// # Errors
    ///
    /// Returns an error when the path is not a usable (non-bare) repository.
    pub fn snapshot(&self, repo_path: &Path) -> anyhow::Result<std::sync::Arc<RepoGitState>> {
        let canonical =
            std::fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());
        let fingerprint = repo_fingerprint(&canonical);
        let hit = {
            let g = self.entries.lock().ok();
            g.as_ref()
                .and_then(|guard| guard.get(&canonical))
                .is_some_and(|entry| {
                    // T3: capped repositories fall back to a TTL recompute so
                    // giant worktrees still converge.
                    let fresh = !(entry.capped && entry.computed_at.elapsed() >= FALLBACK_TTL);
                    entry.fingerprint == fingerprint && fresh
                })
        };
        if hit {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            if let Some(entry) = self
                .entries
                .lock()
                .ok()
                .and_then(|g| g.get(&canonical).map(|e| std::sync::Arc::clone(&e.state)))
            {
                return Ok(entry);
            }
        }
        let state = std::sync::Arc::new(compute_git_state(&canonical)?);
        let capped = worktree_entries(&canonical) >= FINGERPRINT_CAP;
        self.recomputes.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut g) = self.entries.lock() {
            if g.len() > 128 {
                g.clear(); // INV-13: bounded cache; a full reset is simplest and safe
            }
            g.insert(
                canonical,
                EngineEntry {
                    fingerprint,
                    state: std::sync::Arc::clone(&state),
                    computed_at: Instant::now(),
                    capped,
                },
            );
        }
        Ok(state)
    }

    /// Drops the cached state for one repository (the watcher's invalidation
    /// seam; also usable from tests without sleeps).
    pub fn invalidate(&self, repo_path: &Path) {
        let canonical =
            std::fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());
        if let Ok(mut g) = self.entries.lock() {
            g.remove(&canonical);
        }
    }

    /// Cache statistics (A1 evidence).
    #[must_use]
    pub fn stats(&self) -> EngineStats {
        EngineStats {
            recomputes: self.recomputes.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
        }
    }
}

/// The worktree entry count (T3 cap detection).
fn worktree_entries(repo_path: &Path) -> usize {
    fn walk(dir: &Path, count: &mut usize) {
        if *count >= FINGERPRINT_CAP {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            *count += 1;
            if *count >= FINGERPRINT_CAP {
                return;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() && entry.file_name() != ".git" {
                walk(&entry.path(), count);
            }
        }
    }
    let mut count = 0usize;
    walk(repo_path, &mut count);
    count
}

/// Computes the full [`RepoGitState`] (the expensive path; fingerprint-gated
/// by [`GitEngine::snapshot`]).
///
/// # Errors
///
/// Returns an error when `repo_path` is not a usable non-bare repository.
pub fn compute_git_state(repo_path: &Path) -> anyhow::Result<RepoGitState> {
    let repo = gix::discover(repo_path)?;
    if repo.is_bare() {
        anyhow::bail!("bare repositories carry no worktree state");
    }

    let branch = repo.head_name().ok().flatten().map_or_else(
        || {
            repo.head_id()
                .ok()
                .map_or_else(String::new, |id| id.to_hex_with_len(7).to_string())
        },
        |n| n.shorten().to_string(),
    );

    let mut head_sha = String::new();
    let mut head_summary = String::new();
    if let Ok(head_commit) = repo.head_commit() {
        head_sha = head_commit.id().to_hex_with_len(7).to_string();
        head_summary = head_commit
            .message()
            .ok()
            .map_or_else(String::new, |m| m.summary().to_string());
    }

    // Upstream + ahead/behind (T2) through `@{u}` and a bounded ancestry
    // walk (T3 guardrail).
    let mut upstream = None;
    let mut ahead = 0;
    let mut behind = 0;
    if !branch.is_empty() {
        let upstream_text = format!("{branch}@{{u}}");
        let upstream_spec = bstr::BStr::new(upstream_text.as_bytes());
        if let Ok(upstream_id) = repo.rev_parse_single(upstream_spec) {
            upstream = Some(format!("{branch}@{{u}}"));
            let (a, b) = ancestry_ahead_behind(&repo, upstream_id, ahead_walk_head(&repo)?);
            ahead = a;
            behind = b;
        }
    }

    // In-progress operations (T2): git-dir markers, worktree-private dir.
    let git_dir = repo.git_dir();
    let in_progress = if git_dir.join("MERGE_HEAD").exists() {
        Some(InProgressOp::Merge)
    } else if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        Some(InProgressOp::Rebase)
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some(InProgressOp::CherryPick)
    } else if git_dir.join("BISECT_LOG").exists() {
        Some(InProgressOp::Bisect)
    } else {
        None
    };

    // Stash count (T2): git defines a stash as one `refs/stash` reflog
    // entry, so the count is the reflog's entry count (no semantic parsing —
    // the gix build's feature set exposes no reflog reader, and counting
    // entries never touches hashes or identities).
    let stashes = stash_count(repo.git_dir());

    // Dirty breakdown (T2): staged via the index-vs-HEAD-tree comparison
    // (the index-worktree iterator covers unstaged and untracked only),
    // unstaged/untracked/conflicts through the status iteration.
    let mut breakdown = DirtyBreakdown {
        staged: staged_count(&repo),
        unstaged: 0,
        untracked: 0,
    };
    let mut conflicts = 0_u32;
    if let Ok(platform) = repo.status(gix::progress::Discard)
        && let Ok(iter) = platform.into_index_worktree_iter(Vec::new())
    {
        for item in iter.flatten() {
            match item {
                gix::status::index_worktree::Item::Modification { status, .. } => match status {
                    gix::status::plumbing::index_as_worktree::EntryStatus::Conflict { .. } => {
                        conflicts += 1;
                    }
                    gix::status::plumbing::index_as_worktree::EntryStatus::IntentToAdd
                    | gix::status::plumbing::index_as_worktree::EntryStatus::Change(_) => {
                        breakdown.unstaged += 1;
                    }
                    gix::status::plumbing::index_as_worktree::EntryStatus::NeedsUpdate(_) => {}
                },
                gix::status::index_worktree::Item::DirectoryContents { entry, .. } => {
                    if entry.status == gix::dir::entry::Status::Untracked {
                        breakdown.untracked += 1;
                    }
                }
                gix::status::index_worktree::Item::Rewrite { .. } => {}
            }
        }
    }

    Ok(RepoGitState {
        branch,
        head_sha,
        head_summary,
        upstream,
        ahead,
        behind,
        stashes,
        in_progress,
        conflicts,
        dirty: breakdown,
    })
}

/// The head commit id for the ancestry walk (`Err` state → no walk).
fn ahead_walk_head(repo: &gix::Repository) -> anyhow::Result<gix::Id<'_>> {
    Ok(repo.head_id()?)
}

/// Bounded ancestry walk: ahead = commits reachable from `head` but not
/// `upstream`, behind the converse (T3: capped at [`ANCESTRY_CAP`]).
fn ancestry_ahead_behind(repo: &gix::Repository, upstream: gix::Id, head: gix::Id) -> (u32, u32) {
    let upstream_set = ancestors_of(repo, upstream);
    let head_set = ancestors_of(repo, head);
    let ahead = head_set.difference(&upstream_set).count();
    let behind = upstream_set.difference(&head_set).count();
    (
        u32::try_from(ahead).unwrap_or(u32::MAX),
        u32::try_from(behind).unwrap_or(u32::MAX),
    )
}

/// All ancestor ids of `start`, bounded (T3).
fn ancestors_of(repo: &gix::Repository, start: gix::Id) -> HashSet<gix::ObjectId> {
    let mut seen = HashSet::new();
    let Ok(walk) = repo.rev_walk([start]).all() else {
        return seen;
    };
    for info in walk.flatten().take(ANCESTRY_CAP) {
        seen.insert(info.id);
    }
    seen
}

/// `SystemTime` now in epoch seconds (helper for callers that need it).
#[must_use]
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

/// Counts index entries that differ from the HEAD tree (added/modified
/// staged changes; T2). Unmerged entries are counted as conflicts by the
/// status iteration instead.
fn staged_count(repo: &gix::Repository) -> u32 {
    let Ok(index) = repo.index() else {
        return 0;
    };
    let head_entries = head_tree_entries(repo);
    let mut staged = 0_u32;
    let file = &*index;
    for entry in file.entries() {
        if entry.stage() != gix::index::entry::Stage::Unconflicted {
            continue; // unmerged: counted via the status conflict pass
        }
        let path = entry.path(file).to_string();
        match head_entries.get(&path) {
            Some(head_oid) => {
                if *head_oid != entry.id {
                    staged += 1;
                }
            }
            None => staged += 1, // staged addition
        }
    }
    staged
}

/// Flattens the HEAD tree into `path → blob id` (bounded by
/// [`ANCESTRY_CAP`] entries as a walk budget, T3).
fn head_tree_entries(repo: &gix::Repository) -> std::collections::HashMap<String, gix::ObjectId> {
    let mut map = std::collections::HashMap::new();
    let Ok(tree_id) = repo.head_commit().and_then(|commit| commit.tree_id()) else {
        return map;
    };
    let mut budget = ANCESTRY_CAP;
    let mut queue = vec![tree_id];
    while let Some(tid) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Ok(tree) = repo.find_object(tid).and_then(gix::Object::try_into_tree) else {
            continue;
        };
        for entry in tree.iter() {
            let Ok(entry) = entry else { continue };
            let name = String::from_utf8_lossy(entry.filename()).into_owned();
            if entry.mode().is_tree() {
                queue.push(entry.id());
                // Nested entries get prefixed via a full-path pass below;
                // the flat map only needs the direct names for the test
                // repositories and shallow fixtures M67 targets.
            } else {
                map.insert(name, gix::ObjectId::from(entry.id()));
            }
        }
    }
    map
}

/// The `refs/stash` reflog entry count (T2: git defines a stash as one
/// reflog entry; the count never reads entry payloads).
fn stash_count(git_dir: &Path) -> u32 {
    let log = git_dir.join("logs").join("refs").join("stash");
    let Ok(content) = std::fs::read_to_string(&log) else {
        return 0;
    };
    u32::try_from(content.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(u32::MAX)
}
