//! Worktrees as first-class workspaces (M68, `docs/milestones/M68.md`): the
//! list / create / prune / remove / classify service the dashboard and the
//! `worktree.*` protocol v2 methods consume.
//!
//! Plan tasks covered here: **T1** ("List, create, prune and open
//! worktrees, name them predictably (`<repo>-<branch>`), and relate them to
//! sessions and artifacts") and **T4** ("Safety: refuse deleting dirty
//! worktrees; show confirmations"). "Open" reuses the validated `repo.open`
//! path in the daemon (a worktree *is* a repository), so this module owns
//! the git-facing half and the relation metadata.
//!
//! Implementation notes:
//! - Listing and classification read the linked-worktree metadata natively
//!   (`$GIT_COMMON_DIR/worktrees/<id>/…`) — the exact files git itself
//!   maintains — so a read costs no subprocess. The tests cross-check the
//!   reader against `git worktree list --porcelain` so it cannot drift.
//! - Create/remove/prune shell out to `git worktree` under a hard timeout
//!   (the H-031 hard-timeout pattern): checkout semantics,
//!   hooks and filters are git's job, and a hung git never blocks a caller
//!   longer than [`WORKTREE_TIMEOUT`].
//! - Every result list is capped ([`MAX_WORKTREES`], INV-13).

use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Hard cap for a hung `git worktree` subprocess (H-031 pattern).
pub const WORKTREE_TIMEOUT: Duration = Duration::from_secs(30);
/// Per-repository cap on linked worktrees surfaced to the dashboard (INV-13).
pub const MAX_WORKTREES: usize = 64;

/// One worktree of a repository: the main working tree (`is_main`) or a
/// linked worktree with its branch and HEAD.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeInfo {
    /// Directory name of the worktree.
    pub name: String,
    /// Absolute path of the working tree.
    pub path: PathBuf,
    /// Short branch name; empty when [`WorktreeInfo::detached`].
    pub branch: String,
    /// Abbreviated (7-char) HEAD commit.
    pub head_sha: String,
    /// True for the repository's main working tree.
    pub is_main: bool,
    /// True when the working tree vanished while the metadata lingers
    /// (honest state, INV-15; `worktree.prune` cleans these).
    pub prunable: bool,
    /// True when the worktree is on a detached HEAD.
    pub detached: bool,
}

/// The parent relation of a linked worktree (M68 T1: "relate them to
/// sessions and artifacts" — the dashboard grouping and the ASP cwd
/// resolver consume this).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeParent {
    /// The main repository's working-tree path.
    pub repo_path: PathBuf,
    /// The branch checked out in this worktree; empty when detached.
    pub branch: String,
}

/// The outcome of a confirmed removal (M68 T4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedWorktree {
    /// Whether the worktree was actually removed.
    pub removed: bool,
}

/// M68 T1: the predictable worktree directory name, `<repo>-<branch>`, with
/// the branch flattened into a path-safe slug (slashes, spaces and `..`
/// never reach a directory name).
#[must_use]
pub fn worktree_name(repo_name: &str, branch: &str) -> String {
    let mut slug = String::with_capacity(branch.len());
    let mut last_dash = false;
    for ch in branch.chars() {
        let ok = ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-';
        if ok && !(ch == '.' && (slug.is_empty() || slug.ends_with('.'))) {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        return format!("{repo_name}-worktree");
    }
    format!("{repo_name}-{slug}")
}

/// Runs `cmd` to completion under a hard timeout, mirroring the H-031
/// helper: `None` on spawn failure or deadline. M82's safe operations
/// reuse it (T1: "git subprocess with sanitized env and timeouts").
pub(crate) fn run_with_timeout(
    mut cmd: Command,
    timeout: Duration,
) -> Option<std::process::Output> {
    cmd.stdin(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill(); // best-effort teardown; not actionable.
                    let _ = child.wait(); // best-effort teardown; not actionable.
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
    child.wait_with_output().ok()
}

/// Runs one `git` invocation in `dir` and maps failures onto an anyhow
/// error that carries the registry code prefix the M29 mapper parses
/// (`Ennnn: message`).
fn run_git(dir: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let output = run_with_timeout(
        {
            let mut cmd = Command::new("git");
            cmd.args(args).current_dir(dir);
            cmd
        },
        timeout,
    )
    .ok_or_else(|| anyhow!("git {args:?} exceeded the {timeout:?} deadline"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!("git {args:?} failed: {stderr}");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Classifies `path` as a linked worktree and resolves its parent
/// repository (M68 T1). `None` when the path is not a linked worktree (the
/// main repository itself, a plain directory, or an unusable `.git`).
#[must_use]
pub fn classify_worktree(path: &Path) -> Option<WorktreeParent> {
    let dot_git = path.join(".git");
    // A linked worktree carries `.git` as a *file* pointing at the private
    // per-worktree git dir; the main repository carries a directory.
    let content = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir_line = content.lines().find_map(|l| l.strip_prefix("gitdir:"))?;
    let gitdir = resolve_relative(path, gitdir_line.trim());
    // `<common>/worktrees/<id>`: the commondir file names the shared git
    // dir (git writes it worktree-relative, so it is canonicalized before
    // the parent split), whose parent is the main working tree.
    let commondir = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common =
        std::fs::canonicalize(resolve_relative(&gitdir, commondir.lines().next()?.trim())).ok()?;
    let repo_path = common.parent()?.to_path_buf();
    let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let head = head.lines().next()?.trim().to_string();
    let branch = head
        .strip_prefix("ref: refs/heads/")
        .map_or_else(String::new, str::to_string);
    Some(WorktreeParent { repo_path, branch })
}

/// Resolves a metadata target that git may write as an absolute or a
/// worktree-relative path.
fn resolve_relative(base: &Path, target: &str) -> PathBuf {
    let candidate = PathBuf::from(target);
    if candidate.is_absolute() {
        candidate
    } else {
        base.join(candidate)
    }
}

/// Reads one worktree's HEAD into `(branch, sha, detached)` from its
/// private git dir; a branched HEAD resolves its abbreviated sha through
/// the shared repository refs.
fn read_head(repo: &gix::Repository, private_dir: &Path) -> (String, String, bool) {
    let head = std::fs::read_to_string(private_dir.join("HEAD")).unwrap_or_default();
    let first = head.lines().next().unwrap_or_default().trim();
    if let Some(branch) = first.strip_prefix("ref: refs/heads/") {
        let sha = branch_sha(repo, branch);
        (branch.to_string(), sha, false)
    } else {
        let sha = if first.len() >= 7 {
            first[..7].to_string()
        } else {
            first.to_string()
        };
        (String::new(), sha, true)
    }
}

/// The abbreviated sha of a local branch through the shared repository.
fn branch_sha(repo: &gix::Repository, branch: &str) -> String {
    if branch.is_empty() {
        return String::new();
    }
    repo.rev_parse_single(format!("refs/heads/{branch}").as_str())
        .map_or_else(|_| String::new(), |id| id.to_hex_with_len(7).to_string())
}

/// Lists the main working tree plus every linked worktree of `repo_path`
/// (M68 T1). Entries whose working tree vanished are listed with
/// `prunable: true` instead of being hidden (INV-15).
///
/// # Errors
///
/// Returns an error when `repo_path` is not a usable repository.
pub fn list_worktrees(repo_path: &Path) -> Result<Vec<WorktreeInfo>> {
    let repo = gix::discover(repo_path)?;
    let common = repo.common_dir().to_path_buf();
    let main_path = common
        .parent()
        .map_or_else(|| repo_path.to_path_buf(), Path::to_path_buf);
    let (branch, sha, detached) = read_head(&repo, &common);
    let main_path = main_path
        .canonicalize()
        .unwrap_or_else(|_| main_path.clone());
    let mut out = vec![WorktreeInfo {
        name: main_path
            .file_name()
            .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned()),
        path: main_path,
        branch,
        head_sha: sha,
        is_main: true,
        prunable: false,
        detached,
    }];

    let worktrees_dir = common.join("worktrees");
    let Ok(entries) = std::fs::read_dir(&worktrees_dir) else {
        return Ok(out);
    };
    let mut linked: Vec<WorktreeInfo> = Vec::new();
    for entry in entries.flatten() {
        if linked.len() >= MAX_WORKTREES {
            break;
        }
        let private_dir = entry.path();
        if !private_dir.is_dir() {
            continue;
        }
        let Some(gitdir_line) = std::fs::read_to_string(private_dir.join("gitdir"))
            .ok()
            .and_then(|c| c.lines().next().map(str::trim).map(str::to_string))
        else {
            continue;
        };
        // `<worktree>/.git` points back at this private dir; the worktree is
        // its parent directory.
        let wt_git_file = resolve_relative(&private_dir, &gitdir_line);
        let Some(wt_path) = wt_git_file.parent().map(Path::to_path_buf) else {
            continue;
        };
        let wt_path = wt_path.canonicalize().unwrap_or(wt_path);
        let (branch, sha, detached) = read_head(&repo, &private_dir);
        linked.push(WorktreeInfo {
            name: wt_path.file_name().map_or_else(
                || "worktree".to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            prunable: !wt_path.is_dir(),
            path: wt_path,
            branch,
            head_sha: sha,
            is_main: false,
            detached,
        });
    }
    linked.sort_by(|a, b| a.path.cmp(&b.path));
    out.extend(linked);
    Ok(out)
}

/// Creates a worktree on `branch` (M68 T1). The branch is created from HEAD
/// when it does not exist yet; the directory name is the predictable
/// [`worktree_name`] slug placed in `parent_dir` (default: beside the main
/// repository). The branch must not be checked out anywhere else (git's own
/// refusal is surfaced verbatim).
///
/// # Errors
///
/// Returns a coded `E4002` state conflict when the target path exists, and
/// the git failure verbatim when git refuses the checkout.
pub fn create_worktree(
    repo_path: &Path,
    branch: &str,
    parent_dir: Option<&Path>,
) -> Result<WorktreeInfo> {
    let repo = gix::discover(repo_path)?;
    if repo.is_bare() {
        bail!("E3004: bare repositories carry no worktrees");
    }
    let repo_name = repo_path
        .file_name()
        .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned());
    let name = worktree_name(&repo_name, branch);
    let parent = parent_dir.map_or_else(
        || repo_path.parent().map(Path::to_path_buf),
        |p| Some(p.to_path_buf()),
    );
    let Some(parent) = parent else {
        bail!("E3004: the repository has no parent directory to host worktrees");
    };
    let target = parent.join(&name);
    if target.exists() {
        bail!(
            "E4002: worktree path {} already exists; remove it first (the operation conflicts with current state)",
            target.display()
        );
    }
    let branch_exists = repo
        .find_reference(format!("refs/heads/{branch}").as_str())
        .is_ok();
    let args: Vec<String> = if branch_exists {
        vec![
            "worktree".into(),
            "add".into(),
            target.to_string_lossy().into_owned(),
            branch.into(),
        ]
    } else {
        vec![
            "worktree".into(),
            "add".into(),
            "-b".into(),
            branch.into(),
            target.to_string_lossy().into_owned(),
        ]
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(repo_path, &arg_refs, WORKTREE_TIMEOUT)
        .with_context(|| format!("creating worktree {name} on {branch}"))?;
    let wt_branch = match classify_worktree(&target) {
        Some(parent) => parent.branch,
        None => bail!("created worktree did not register its metadata"),
    };
    let sha = branch_sha(&repo, &wt_branch);
    let target = target.canonicalize().unwrap_or(target);
    Ok(WorktreeInfo {
        name,
        path: target,
        branch: wt_branch,
        head_sha: sha,
        is_main: false,
        prunable: false,
        detached: false,
    })
}

/// Removes a linked worktree (M68 T4): a dirty worktree is refused with the
/// coded `E4002` state conflict unless `confirm_dirty` is true ("refuse
/// deleting dirty worktrees; show confirmations"). Clean removals never
/// need the confirmation.
///
/// # Errors
///
/// Returns `E3004` when the path is not a linked worktree of a repository,
/// `E4002` on the dirty refusal, and the git failure verbatim otherwise.
pub fn remove_worktree(
    _repo_path: &Path,
    worktree_path: &Path,
    confirm_dirty: bool,
) -> Result<RemovedWorktree> {
    let canonical =
        std::fs::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
    if classify_worktree(&canonical).is_none() {
        bail!(
            "E3004: {} is not a linked worktree; nothing was removed",
            canonical.display()
        );
    }
    if !confirm_dirty {
        // The M67 engine's breakdown is the dirty oracle (staged/unstaged/
        // untracked/conflicts); a clean worktree never needs the flag.
        if let Ok(state) = crate::engine::compute_git_state(&canonical) {
            let dirty =
                state.dirty.staged + state.dirty.unstaged + state.dirty.untracked + state.conflicts;
            if dirty > 0 {
                bail!(
                    "E4002: worktree {} carries {dirty} uncommitted change(s); pass confirm_dirty to remove it anyway",
                    canonical.display()
                );
            }
        }
    }
    let mut argv = if confirm_dirty {
        vec!["worktree", "remove", "--force"]
    } else {
        vec!["worktree", "remove"]
    };
    let target = canonical.to_string_lossy().into_owned();
    argv.push(&target);
    run_git(worktree_path, &argv, WORKTREE_TIMEOUT)
        .with_context(|| format!("removing worktree {}", canonical.display()))?;
    Ok(RemovedWorktree { removed: true })
}

/// Prunes stale worktree metadata whose working tree vanished (M68 T1/A2)
/// and reports how many entries were stale.
///
/// # Errors
///
/// Returns an error when `repo_path` is not a usable repository.
pub fn prune_stale(repo_path: &Path) -> Result<u32> {
    let stale = list_worktrees(repo_path)?
        .into_iter()
        .filter(|w| w.prunable)
        .count();
    if stale == 0 {
        return Ok(0);
    }
    run_git(repo_path, &["worktree", "prune"], WORKTREE_TIMEOUT)
        .with_context(|| "pruning stale worktree metadata")?;
    Ok(u32::try_from(stale).unwrap_or(u32::MAX))
}
