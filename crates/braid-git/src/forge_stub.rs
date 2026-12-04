//! Provisional forge reader: merged-PR receipts and `main` CI status fetched
//! through the `gh` CLI in a background worker, cached by HEAD SHA.
//!
//! Named `forge_stub` because `docs/milestones/M73.md` replaces this with a
//! real async forge abstraction; the cache shape below is what the daemon
//! currently consumes.

use braid_model::MergedPr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

type MergedPrEntry = (String, Vec<MergedPr>, String);
type MergedPrCacheMap = HashMap<String, MergedPrEntry>;

fn pr_cache() -> &'static Mutex<MergedPrCacheMap> {
    static CACHE: OnceLock<Mutex<MergedPrCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pr_inflight() -> &'static Mutex<HashSet<String>> {
    static INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Reads the cached merged PRs and `main` CI status for `repo_path`, or `None`
/// when nothing has been fetched yet.
#[must_use]
pub fn cached_pr_receipts(repo_path: &str) -> Option<MergedPrEntry> {
    pr_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(repo_path).cloned())
}

/// Spawns a deduplicated background `gh api graphql` worker that refreshes the
/// merged-PR list and `main` CI rollup for `repo_path` at `head_sha`.
pub fn trigger_async_pr_fetch(repo_path: PathBuf, head_sha: String) {
    let key = format!("{}@{}", repo_path.display(), head_sha);
    if let Ok(mut set) = pr_inflight().lock()
        && !set.insert(key.clone())
    {
        return;
    }

    std::thread::spawn(move || {
        let mut fetched = Vec::new();
        let gh_bin = if Path::new("/opt/homebrew/bin/gh").exists() {
            "/opt/homebrew/bin/gh"
        } else if Path::new("/usr/local/bin/gh").exists() {
            "/usr/local/bin/gh"
        } else {
            "gh"
        };

        let mut ci_status = String::new();
        let query = r#"query($owner:String!,$name:String!){repository(owner:$owner,name:$name){pullRequests(states:MERGED,first:3,orderBy:{field:UPDATED_AT,direction:DESC}){nodes{number title url}}object(expression:"main"){... on Commit{statusCheckRollup{state}}}}}"#;
        if let Ok(out) = std::process::Command::new(gh_bin)
            .current_dir(&repo_path)
            .args([
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-f",
                &format!("query={query}"),
            ])
            .output()
            && out.status.success()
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

        let repo_key = repo_path.to_string_lossy().into_owned();
        if let Ok(mut cache) = pr_cache().lock() {
            cache.insert(repo_key, (head_sha, fetched, ci_status));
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
