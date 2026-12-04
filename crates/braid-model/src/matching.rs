//! Heuristic matching of a browser tab to a local repository.

use crate::domain::TabContextPayload;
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
    inherited: &HashMap<(String, i64), String, S>,
) -> Option<String> {
    let hay = TabHaystack::from_tab(tab);
    let mut best_repo: Option<(String, usize)> = None;
    for (name, _) in repos {
        let s = score_repo_candidate(&hay, name);
        if s > 0 {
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
    }

    if let Some((repo, _)) = best_repo {
        return Some(repo);
    }

    if let Some(op) = tab.opener_tab_id
        && let Some(parent) = inherited.get(&(tab.browser.clone(), op))
    {
        return Some(parent.clone());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::AgentStatus;

    #[test]
    fn test_repo_leaf_priority_and_whole_word_matching() {
        let repos = vec![
            ("cli".into(), PathBuf::from("/repos/cli")),
            ("guiwright".into(), PathBuf::from("/repos/guiwright")),
        ];
        let tab = TabContextPayload {
            browser: "chrome".into(),
            window_id: 1,
            tab_id: 2,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.z.ai/c/task-123".into(),
            title: "Build guiwright CLI".into(),
            context_snippet: "Path: /Users/dev/repos/guiwright".into(),
            status: AgentStatus::Completed,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 100,
        };
        assert_eq!(
            match_tab_to_repo(&tab, &repos, &HashMap::new()),
            Some("guiwright".into())
        );
    }
}
