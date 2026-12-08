//! Heuristic matching of a browser tab to a local repository.
//!
//! The M68 path-signal matcher is re-exported from [`crate::match_signals`].

use crate::domain::TabContextPayload;

pub use crate::match_signals::match_tab_by_path;
use std::collections::HashMap;
use std::path::PathBuf;

fn count_whole_word_matches(text: &str, needle: &str) -> usize {
    let bytes = text.as_bytes();
    let n_len = needle.len();
    if n_len == 0 || bytes.len() < n_len {
        return 0;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut count = 0;
    let mut pos = 0;
    while let Some(found) = text[pos..].find(needle) {
        let start = pos + found;
        let end = start + n_len;
        let left_ok = start == 0 || !is_word(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_word(bytes[end]);
        if left_ok && right_ok {
            count += 1;
        }
        pos = start + n_len;
    }
    count
}

fn count_leaf_path_hits(text: &str, repo_lower: &str) -> usize {
    text.split_whitespace()
        .filter(|tok| {
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '/' && c != '-' && c != '_');
            clean
                .rsplit_once('/')
                .is_some_and(|(_, leaf)| leaf.trim_matches('.') == repo_lower)
        })
        .count()
}

struct TabHaystack {
    title_lower: String,
    full_lower: String,
}

impl TabHaystack {
    fn from_tab(tab: &TabContextPayload) -> Self {
        let title_lower = tab.title.to_lowercase();
        let snippet_lower = tab.context_snippet.to_lowercase();
        let url_lower = tab.url.to_lowercase();
        let mut full_lower =
            String::with_capacity(title_lower.len() + snippet_lower.len() + url_lower.len() + 2);
        full_lower.push_str(&title_lower);
        full_lower.push(' ');
        full_lower.push_str(&snippet_lower);
        full_lower.push(' ');
        full_lower.push_str(&url_lower);
        Self {
            title_lower,
            full_lower,
        }
    }
}

/// Minimum score for a candidate to win (H-061): generic single-word matches
/// in a long haystack must not decide the repo.
const MIN_SCORE: usize = 15;
/// Repo names shorter than this are "generic" (`cli`, `app`, `api`, `web`,
/// `docs`, …) and only match on direct path-leaf evidence (H-061: substring
/// hits for those names caused false positives).
const GENERIC_NAME_LEN: usize = 5;

/// M43 T1/A2 (`docs/milestones/M43.md`): the leaf repo name of an extracted
/// `owner/repo` reference — the last `/` segment, or the whole string when
/// the hint carries no owner part.
fn task_repo_leaf(repo_ref: &str) -> &str {
    let trimmed = repo_ref.trim();
    match trimmed.rsplit_once('/') {
        Some((_, leaf)) if !leaf.is_empty() => leaf,
        _ => trimmed,
    }
}

/// M43 T1: decisive first-pass matching on the task hints. A coding-agent
/// page declares the repository it works on; when the extracted `owner/repo`
/// leaf matches a local repo name exactly (case-insensitive), that repo wins
/// outright — the page's own claim is far stronger evidence than any
/// haystack heuristic (A2: ≥ 95 % accuracy on fixtures). A hint that matches
/// nothing local keeps the heuristic path (the ref may be a fork).
fn match_task_repo_ref<S: std::hash::BuildHasher>(
    repo_ref: &str,
    repos: &[(String, PathBuf)],
    inherited: &HashMap<(String, i64, i64), String, S>,
    tab: &TabContextPayload,
) -> Option<String> {
    let leaf = task_repo_leaf(repo_ref);
    if leaf.is_empty() {
        return None;
    }
    let leaf_lower = leaf.to_lowercase();
    let mut best: Option<&str> = None;
    for (name, _) in repos {
        if name.to_lowercase() == leaf_lower {
            let is_better = match best {
                None => true,
                Some(current) => name.len() > current.len(),
            };
            if is_better {
                best = Some(name);
            }
        }
    }
    if best.is_some() {
        return best.map(str::to_string);
    }
    // No local repo carries that name: fall back to the opener binding, the
    // same weak-evidence tail the heuristic path uses.
    if let Some(op) = tab.opener_tab_id
        && let Some(parent) = inherited.get(&(tab.browser.clone(), tab.window_id, op))
    {
        return Some(parent.clone());
    }
    None
}

fn score_repo_candidate(hay: &TabHaystack, repo_name: &str) -> usize {
    let n = repo_name.to_lowercase();
    if n.is_empty() {
        return 0;
    }

    let total_hits = count_whole_word_matches(&hay.full_lower, &n);
    if total_hits == 0 {
        return 0;
    }

    let mut score = 0;
    let leaf_hits = count_leaf_path_hits(&hay.full_lower, &n);
    if leaf_hits > 0 {
        score += 120 * leaf_hits;
    }
    let title_hits = count_whole_word_matches(&hay.title_lower, &n);
    if title_hits > 0 {
        score += 90 * title_hits;
    }
    let specificity_weight = if n.contains('-') || n.contains('_') {
        35
    } else if n.len() >= 7 {
        20
    } else {
        6
    };

    score += total_hits * specificity_weight;
    score
}

#[must_use]
pub fn match_tab_to_repo<S: std::hash::BuildHasher>(
    tab: &TabContextPayload,
    repos: &[(String, PathBuf)],
    inherited: &HashMap<(String, i64, i64), String, S>,
) -> Option<String> {
    // M43 T1: the task hints are decisive when they name a local repo — the
    // page itself declares what it works on (A2). The heuristic haystack
    // scoring only runs when no task hint decides.
    if let Some(task) = &tab.task
        && let Some(repo_ref) = &task.repo_ref
        && let Some(decided) = match_task_repo_ref(repo_ref, repos, inherited, tab)
    {
        return Some(decided);
    }
    let hay = TabHaystack::from_tab(tab);
    let mut best_repo: Option<(String, usize)> = None;
    for (name, _) in repos {
        let n = name.to_lowercase();
        // H-061: generic short names need direct path-leaf evidence; title or
        // URL word-substrings alone are far too weak for them.
        let leaf_hits = count_leaf_path_hits(&hay.full_lower, &n);
        if n.len() < GENERIC_NAME_LEN && leaf_hits == 0 {
            continue;
        }
        let s = score_repo_candidate(&hay, name);
        // H-061: drop weak generic matches below the confidence threshold.
        if s < MIN_SCORE {
            continue;
        }
        let is_better = match &best_repo {
            None => true,
            Some((best_name, best_score)) => {
                s > *best_score || (s == *best_score && name.len() > best_name.len())
            }
        };
        if is_better {
            best_repo = Some((name.clone(), s));
        }
    }

    if let Some((repo, _)) = best_repo {
        return Some(repo);
    }

    // The opener link is scoped to the exact browser window (H-061): the same
    // tab id in a different window must not inherit another window's repo.
    if let Some(op) = tab.opener_tab_id
        && let Some(parent) = inherited.get(&(tab.browser.clone(), tab.window_id, op))
    {
        return Some(parent.clone());
    }

    None
}

/// H-061 regression corpus: `(id, url, title, snippet, expected repo or
/// empty string for no match)` — pinned by the M0 test "matcher
/// regression corpus (>= 40 cases) for short repo names and path-leaf
/// matches (H-061)".
#[cfg(test)]
#[path = "matching_tests.rs"]
mod tests;
