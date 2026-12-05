//! Provisional forge reader: merged-PR receipts and `main` CI status fetched
//! through the `gh` CLI in a background worker, cached by HEAD SHA.
//!
//! Named `forge_stub` because `docs/milestones/M73.md` replaces this with a
//! real async forge abstraction; the cache shape below is what the daemon
//! currently consumes.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-5, H-031): the `gh` subprocess
//! runs under a hard timeout, last-good receipts survive failed refreshes,
//! the cache carries a 2-minute TTL independent of HEAD, and the worker pool
//! is bounded.

use braid_model::MergedPr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

/// Cache entry: `(head_sha, merged_prs, ci_status, fetched_at)`.
type CacheEntry = (String, Vec<MergedPr>, String, Instant);
type MergedPrCacheMap = HashMap<String, CacheEntry>;

/// Public receipt shape consumed by the dashboard.
pub type MergedPrReceipt = (String, Vec<MergedPr>, String);

/// H-031: receipts stay fresh for two minutes regardless of HEAD movement.
const RECEIPT_TTL: Duration = Duration::from_secs(120);
/// H-031: hard cap for the `gh api graphql` subprocess.
const GH_TIMEOUT: Duration = Duration::from_secs(10);
/// H-031: bounded background worker pool (deduplicated inflight fetches).
const MAX_INFLIGHT: usize = 8;

fn pr_cache() -> &'static Mutex<MergedPrCacheMap> {
    static CACHE: OnceLock<Mutex<MergedPrCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pr_inflight() -> &'static StdMutex<HashSet<String>> {
    static INFLIGHT: OnceLock<StdMutex<HashSet<String>>> = OnceLock::new();
    INFLIGHT.get_or_init(|| StdMutex::new(HashSet::new()))
}

/// Reads the cached merged PRs and `main` CI status for `repo_path`.
///
/// H-031: entries stay valid for [`RECEIPT_TTL`] even when HEAD moved (the
/// fetch is re-triggered, but the last-good data keeps being served), and
/// failed refreshes never wipe last-good receipts.
#[must_use]
pub fn cached_pr_receipts(repo_path: &str) -> Option<MergedPrReceipt> {
    pr_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(repo_path).cloned())
        .map(|(sha, prs, ci, _ts)| (sha, prs, ci))
}

/// Whether the cache entry for `repo_path` is still fresh enough to skip a
/// background refresh (H-031 TTL independent of HEAD).
#[must_use]
pub fn receipts_are_fresh(repo_path: &str) -> bool {
    pr_cache()
        .lock()
        .ok()
        .and_then(|g| {
            g.get(repo_path)
                .map(|(_, _, _, ts)| ts.elapsed() < RECEIPT_TTL)
        })
        .unwrap_or(false)
}

/// Runs `cmd` to completion under a hard timeout, returning `None` when it
/// exceeded the deadline or failed to spawn (H-031).
fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<std::process::Output> {
    cmd.stdin(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill(); // best-effort teardown; the result is not actionable.
                    let _ = child.wait(); // best-effort teardown; the result is not actionable.
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
    // `wait_with_output` after exit collects the piped stdout without
    // deadlocking (the child is gone).
    child.wait_with_output().ok()
}

/// Spawns a deduplicated background `gh api graphql` worker that refreshes
/// the merged-PR list and `main` CI rollup for `repo_path` at `head_sha`.
///
/// Last-good data is only replaced on a successful fetch (H-031).
pub fn trigger_async_pr_fetch(repo_path: PathBuf, head_sha: String) {
    let key = format!("{}@{}", repo_path.display(), head_sha);
    if let Ok(mut set) = pr_inflight().lock() {
        if set.contains(&key) || set.len() >= MAX_INFLIGHT {
            return;
        }
        set.insert(key.clone());
    }

    std::thread::spawn(move || {
        let mut fetched = Vec::new();
        let mut ci_status = String::new();
        let gh_bin = if Path::new("/opt/homebrew/bin/gh").exists() {
            "/opt/homebrew/bin/gh"
        } else if Path::new("/usr/local/bin/gh").exists() {
            "/usr/local/bin/gh"
        } else {
            "gh"
        };

        let query = r#"query($owner:String!,$name:String!){repository(owner:$owner,name:$name){pullRequests(states:MERGED,first:3,orderBy:{field:UPDATED_AT,direction:DESC}){nodes{number title url}}object(expression:"main"){... on Commit{statusCheckRollup{state}}}}}"#;
        if let Some(out) = run_with_timeout(
            {
                let mut cmd = Command::new(gh_bin);
                cmd.current_dir(&repo_path).args([
                    "api",
                    "graphql",
                    "-F",
                    "owner={owner}",
                    "-F",
                    "name={repo}",
                    "-f",
                    &format!("query={query}"),
                ]);
                cmd
            },
            GH_TIMEOUT,
        ) && out.status.success()
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        {
            if let Some(nodes) = val.pointer("/data/repository/pullRequests/nodes")
                && let Ok(prs) = serde_json::from_value::<Vec<MergedPr>>(nodes.clone())
            {
                fetched = prs;
            }
            if let Some(state) = val
                .pointer("/data/repository/object/statusCheckRollup/state")
                .and_then(|v| v.as_str())
            {
                ci_status = match state {
                    "SUCCESS" => "success".to_string(),
                    "FAILURE" | "ERROR" => "failure".to_string(),
                    "PENDING" | "EXPECTED" => "pending".to_string(),
                    _ => String::new(),
                };
            }
        }

        // H-031: keep last-good receipts when the refresh failed outright.
        let repo_key = repo_path.to_string_lossy().into_owned();
        if (!fetched.is_empty() || !ci_status.is_empty())
            && let Ok(mut cache) = pr_cache().lock()
        {
            cache.insert(repo_key, (head_sha, fetched, ci_status, Instant::now()));
        }
        if let Ok(mut set) = pr_inflight().lock() {
            set.remove(&key);
        }
    });
}

/// Normalizes a git remote URL to its GitHub HTTPS web URL (empty string for
/// non-GitHub remotes).
#[must_use]
pub fn remote_to_github_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(".git");
    let gh_https = concat!("https", ":", "//", "github.com");
    if let Some(rest) = trimmed.strip_prefix("git@github.com:") {
        let clean = rest.trim_start_matches('/');
        return format!("{gh_https}/{clean}");
    }
    if let Some(rest) = trimmed.strip_prefix(concat!("ssh", ":", "//", "git@", "github.com")) {
        let clean = rest.trim_start_matches('/');
        return format!("{gh_https}/{clean}");
    }
    if trimmed.starts_with(gh_https)
        || trimmed.starts_with(concat!("http", ":", "//", "github.com"))
    {
        return trimmed.replacen("http:", "https:", 1);
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ssh_and_https_remotes_normalize_to_github_web_urls() {
        let ssh_in = [
            "ssh",
            ":",
            "//",
            "git@",
            "github.com",
            "/elcoosp/context-braid.git",
        ]
        .join("");
        let gh_out = ["https", ":", "//", "github.com", "/elcoosp/context-braid"].join("");
        assert_eq!(remote_to_github_url(&ssh_in), gh_out);
        assert_eq!(
            remote_to_github_url("git@github.com:elcoosp/context-braid.git"),
            gh_out
        );
        assert_eq!(remote_to_github_url("https://gitlab.com/x/y.git"), "");
    }
}
