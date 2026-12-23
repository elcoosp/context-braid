//! Per-repository git status snapshot: branch, dirtiness, HEAD commit and the
//! rendered sparkline path.

use crate::engine::repo_fingerprint;
use crate::forge::remote_to_github_url;
use crate::forge_worker::{
    branch_ci_payload, cached_branch_ci, cached_branch_issues, cached_branch_pr,
    cached_branch_pr_events, cached_pr_receipts, pr_event_payloads, pr_payload, receipts_stale,
    refresh_receipts_if_due,
};
use crate::graphics::{ChartRequest, default_service};
use crate::monorepo::{detect_workspaces, sub_project_payloads};
use crate::sparkline::compute_repo_sparkline;
use braid_model::{
    BranchCiPayload, IssueLinkPayload, MergedPr, PrEventPayload, PrPayload, SubProjectPayload,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything the dashboard needs to know about one repository right now.
#[derive(Clone)]
pub struct GitRepoMeta {
    pub branch: String,
    pub dirty: usize,
    pub commit_sha: String,
    pub commit_msg: String,
    pub commit_ts: i64,
    pub sparkline: Vec<u32>,
    pub sparkline_png_path: String,
    /// M104 T2 (`docs/milestones/M104.md`): the dark-appearance variant the
    /// M109 graphics service renders — a distinct content-addressed cache
    /// entry, so dark-mode front-ends consume a real dark chart. Empty when
    /// rendering failed (INV-15: the client falls back to the light path).
    pub sparkline_png_path_dark: String,
    pub repo_url: String,
    pub recent_prs: Vec<MergedPr>,
    pub main_ci_status: String,
    /// M75 T3: the checked-out branch's structured CI (remote head), served
    /// from the forge worker's M75 cache; `None` before the first fetch.
    pub branch_ci: Option<BranchCiPayload>,
    /// M76 T1: the branch's pull request, served from the forge worker's
    /// M76 cache; `None` when the branch carries no PR (INV-15 honest
    /// absence) or before the first fetch.
    pub pull_request: Option<PrPayload>,
    /// M76 T3: the review/merge events the latest refresh derived — the
    /// daemon's notification seam deduplicates per event id (A2, INV-14).
    pub pr_events: Vec<PrEventPayload>,
    /// M77 A2 (`docs/milestones/M77.md`): the receipts are last-good data
    /// served past their refresh TTL — the cockpit shows a stale indicator
    /// instead of guessing freshness.
    pub receipts_stale: bool,
    /// M79 A1 (`docs/milestones/M79.md`): the forge provider's declared
    /// capability vocabulary for the default remote — the payload the UI
    /// degrades on (T3). `None` when the repository carries no forge
    /// remote (honest absence, INV-15).
    pub forge_capabilities: Option<braid_model::ForgeCapabilitiesPayload>,
    /// M87 T2 (`docs/milestones/M87.md`): the direct child repositories
    /// (submodules and nested repos) summarized under this repository —
    /// the parent status carries the child state and the child's own path
    /// is the action root. Empty when the repository has no children.
    pub child_repos: Vec<braid_model::ChildRepoPayload>,
    /// M88 T1 (`docs/milestones/M88.md`): the freshness of every
    /// forge-derived field — live / stale(since) / unavailable(reason)
    /// with the rate-limit reset time (A2). Never guessed (INV-15).
    pub forge_freshness: Vec<braid_model::ForgeFreshnessPayload>,
    /// M80 A1 (`docs/milestones/M80.md`): the issues/tickets the branch,
    /// PR title and HEAD commit reference — served from the forge
    /// worker's M80 cache (empty while the `[issue_links]` gate is off,
    /// M80 A2: connectors off by default).
    pub issue_links: Vec<IssueLinkPayload>,
    /// M86 T2 (`docs/milestones/M86.md`): the sub-projects detected
    /// inside this repository (packages/crates/modules) — empty for
    /// single-package repositories.
    pub sub_projects: Vec<SubProjectPayload>,
}

/// Cache entry: the fingerprint the meta was computed for (M67 T1)
/// plus the meta itself. A matching fingerprint is a cache hit with no
/// status walk (A1); any edit changes the fingerprint (A2).
type GitStatsCacheEntry = (Option<crate::engine::RepoFingerprint>, GitRepoMeta);

fn git_stats_cache() -> &'static Mutex<HashMap<String, GitStatsCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, GitStatsCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns the (4-second TTL cached) git snapshot for `repo_path`.
#[must_use]
pub fn git_repo_stats(repo_path: &Path) -> GitRepoMeta {
    let cache_lookup_key = repo_path.to_string_lossy().into_owned();
    let fingerprint = repo_fingerprint(repo_path);
    if let Some(cached) = git_stats_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(&cache_lookup_key).cloned())
        .filter(|(fp, _)| fp.as_ref() == Some(&fingerprint))
        .map(|(_, cached)| cached)
    {
        // M77 A1: a forge-side merge shows up within two minutes without
        // any local activity — the fingerprint hit re-triggers the
        // receipts refresh when the TTL passed (cheap: one mutex check).
        refresh_receipts_if_due(repo_path);
        return cached;
    }
    let meta = git_meta_inner(repo_path, None);
    if let Ok(mut g) = git_stats_cache().lock() {
        g.insert(cache_lookup_key, (Some(fingerprint), meta.clone()));
    }
    meta
}

fn git_meta_inner(repo_path: &Path, facts: Option<&crate::engine::RepoGitState>) -> GitRepoMeta {
    let Ok(repo) = gix::open(repo_path) else {
        return GitRepoMeta {
            branch: String::new(),
            dirty: 0,
            commit_sha: String::new(),
            commit_msg: String::new(),
            commit_ts: 0,
            sparkline: vec![0; 30],
            sparkline_png_path: String::new(),
            sparkline_png_path_dark: String::new(),
            repo_url: String::new(),
            recent_prs: Vec::new(),
            main_ci_status: String::new(),
            branch_ci: None,
            pull_request: None,
            pr_events: Vec::new(),
            receipts_stale: false,
            forge_capabilities: None,
            child_repos: Vec::new(),
            forge_freshness: Vec::new(),
            issue_links: Vec::new(),
            sub_projects: Vec::new(),
        };
    };

    let branch = facts.map_or_else(
        || {
            repo.head_name().ok().flatten().map_or_else(
                || {
                    repo.head_id()
                        .ok()
                        .map_or_else(String::new, |id| id.to_hex_with_len(7).to_string())
                },
                |n| n.shorten().to_string(),
            )
        },
        |s| s.branch.clone(),
    );

    let mut commit_sha = String::new();
    let mut commit_msg = String::new();
    let mut commit_ts: i64 = 0;
    let mut sparkline = vec![0u32; 30];
    let mut recent_prs = Vec::new();
    let mut main_ci_status = String::new();
    let mut stale_receipts = false;

    if let Ok(head_commit) = repo.head_commit() {
        commit_sha = head_commit.id().to_hex_with_len(7).to_string();
        commit_msg = head_commit
            .message()
            .ok()
            .map_or_else(String::new, |m| m.summary().to_string());
        commit_ts = head_commit.time().map_or(0, |t| t.seconds);

        let sys_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(commit_ts, |d| d.as_secs().cast_signed());
        let now_sec = sys_now.max(commit_ts);
        let cache_key = repo_path.to_string_lossy().into_owned();

        sparkline =
            compute_repo_sparkline(&repo, head_commit.id(), &cache_key, &commit_sha, now_sec);

        // Merged PRs (Merge, Squash, AND Rebase/reapply) via the M73 async
        // client — M77 A1: the trigger is TTL-driven and HEAD-independent,
        // so a forge-side merge is visible within two minutes with no
        // local activity; M77 A2: last-good data is served with a stale
        // indicator while the refresh is due.
        let cache_key_str = cache_key.as_str();
        if let Some((_cached_sha, cached_prs, cached_ci)) = cached_pr_receipts(cache_key_str) {
            recent_prs = cached_prs;
            main_ci_status = cached_ci;
        }
        stale_receipts = receipts_stale(cache_key_str);
        refresh_receipts_if_due(repo_path);
    }

    // M67: with engine facts supplied, the production read skips the full
    // worktree walk entirely (A1: an unchanged repo costs ~0).
    let dirty = facts.map_or_else(
        || {
            repo.status(gix::progress::Discard)
                .ok()
                .and_then(|platform| platform.into_index_worktree_iter(Vec::new()).ok())
                .map_or(0, |iter| iter.filter_map(Result::ok).count())
        },
        |s| {
            let breakdown = &s.dirty;
            usize::try_from(breakdown.staged + breakdown.unstaged + breakdown.untracked)
                .unwrap_or(usize::MAX)
        },
    );

    // M67: the engine's authoritative facts win where supplied.
    if let Some(s) = facts {
        commit_sha.clone_from(&s.head_sha);
        commit_msg.clone_from(&s.head_summary);
    }

    let raw_remote = read_default_remote_url(&repo);
    let repo_url = raw_remote
        .as_deref()
        .map_or_else(String::new, remote_to_github_url);
    // M79 A1: the provider's declared capabilities ride the payload so
    // the front-ends render only the supported actions (T3) — a pure
    // registry lookup, no forge traffic (INV-01).
    let forge_capabilities = raw_remote
        .as_deref()
        .and_then(crate::forge_registry::capabilities_payload_for_remote);

    let repo_label = repo_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo");
    let accent = if dirty > 0 {
        (255, 159, 10)
    } else {
        (10, 132, 255)
    };
    // M109 (`docs/milestones/M109.md`): the chart renders through the
    // graphics service — light @1x is the payload's historical variant;
    // the dark/@2x variants ride the same seam (T1). M104 T2 adds the dark
    // variant to the dashboard meta so dark-mode front-ends consume the
    // real dark chart (distinct content-addressed cache entry, not a
    // recolored light one); a failed dark render degrades to an empty path
    // and the client falls back to the light chart (INV-15).
    let chart_request = ChartRequest::new(
        &repo_path.to_string_lossy(),
        repo_label,
        sparkline.clone(),
        accent,
    );
    let sparkline_png_path = default_service()
        .render_velocity_chart(&chart_request)
        .map_or(String::new(), |render| render.png_path);
    let sparkline_png_path_dark = default_service()
        .render_velocity_chart(&ChartRequest {
            theme: crate::graphics::ChartTheme::Dark,
            ..chart_request
        })
        .map_or(String::new(), |render| render.png_path);
    // M75 T3: the checked-out branch's CI rides the same non-blocking cache
    // read as the receipts (INV-01: the fetch happens on the forge worker).
    let branch_ci = cached_branch_ci(&repo_path.to_string_lossy()).map(|ci| branch_ci_payload(&ci));
    // M76 T1: the branch's PR rides the same non-blocking cache read
    // (INV-01); the events ride the snapshot they were derived against.
    let repo_key = repo_path.to_string_lossy();
    let cached_pr = cached_branch_pr(&repo_key);
    let pull_request = cached_pr.as_ref().map(pr_payload);
    let pr_events = cached_pr.as_ref().map_or_else(Vec::new, |pr| {
        pr_event_payloads(&cached_branch_pr_events(&repo_key), pr)
    });
    // M87 T2: the parent summary carries its direct children (submodules
    // and nested repos) with their own branch/dirty state; a read is a
    // single-level bounded scan (INV-13) riding the fingerprint cache.
    let child_repos = crate::nested::child_repos(repo_path)
        .iter()
        .map(crate::nested::child_payload)
        .collect();
    // M88 T1: the freshness of every forge-derived field rides the same
    // non-blocking tracker read (INV-01: no fetch happens here).
    let forge_freshness = crate::forge_freshness::payloads(&repo_key);
    // M80 A1: the branch's linked issues ride the same non-blocking cache
    // read (INV-01: the fetch happens on the forge worker, gated by the
    // `[issue_links]` section — off by default, M80 A2).
    let issue_links = cached_branch_issues(&repo_key);
    // M86 T2: the sub-projects ride the manifest-detection cache (< 20 ms
    // per repo cached, A2) — local file reads only, no network.
    let sub_projects = sub_project_payloads(&detect_workspaces(repo_path));
    GitRepoMeta {
        branch,
        dirty,
        commit_sha,
        commit_msg,
        commit_ts,
        sparkline,
        sparkline_png_path,
        sparkline_png_path_dark,
        repo_url,
        recent_prs,
        main_ci_status,
        branch_ci,
        pull_request,
        pr_events,
        receipts_stale: stale_receipts,
        forge_capabilities,
        child_repos,
        forge_freshness,
        issue_links,
        sub_projects,
    }
}

/// The M67 production conversion (`docs/milestones/M67.md`): the watched
/// engine's [`RepoGitState`] supplies the git facts (A1: fingerprint-gated,
/// no worktree walk on an unchanged repository); the enrichment pipeline
/// (commit-velocity sparkline, default-remote URL, receipts/CI caches,
/// chart, nested children, freshness) is unchanged.
///
/// # Errors
///
/// None are returned: an unusable path yields the same empty `GitRepoMeta`
/// the legacy path produced (INV-11 total).
#[must_use]
pub fn engine_git_meta(repo_path: &Path, state: &crate::engine::RepoGitState) -> GitRepoMeta {
    git_meta_inner(repo_path, Some(state))
}

/// Reads the remote URL of the default remote — `origin` first, otherwise the
/// first configured remote — via `gix` (M0 H-030). The old hand-rolled
/// `.git/config` parser took the *first* `url =` line of any remote, which
/// broke on worktrees, multiple remotes and includeIf files.
pub(crate) fn read_default_remote_url(repo: &gix::Repository) -> Option<String> {
    let remote = repo.find_remote("origin").ok().or_else(|| {
        repo.remote_names().into_iter().find_map(|name| {
            let name = String::from_utf8_lossy(name.as_ref()).into_owned();
            if name.is_empty() {
                None
            } else {
                repo.find_remote(&name).ok()
            }
        })
    })?;
    let url = remote.url(gix::remote::Direction::Fetch)?;
    Some(url.to_bstring().to_string())
}
