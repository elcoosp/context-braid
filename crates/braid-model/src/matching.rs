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
const CORPUS: &[(&str, &str, &str, &str, &str)] = &[
    // 1-6: short generic names without path evidence never win.
    ("c01", "https://x.ai/c/1", "Fix cli bug", "", ""),
    ("c02", "https://x.ai/c/2", "app builds", "", ""),
    ("c03", "https://x.ai/c/3", "api endpoints", "", ""),
    ("c04", "https://x.ai/c/4", "web design review", "", ""),
    ("c05", "https://x.ai/c/5", "docs pass", "", ""),
    ("c06", "https://x.ai/c/6", "my cli app api", "", ""),
    // 7-12: path-leaf evidence decides even for generic names.
    ("c07", "https://x.ai/c/7", "t", "open /repos/cli", "cli"),
    ("c08", "https://x.ai/c/8", "t", "open /repos/app", "app"),
    ("c09", "https://x.ai/c/9", "t", "open /repos/api", "api"),
    ("c10", "https://x.ai/c/10", "t", "open /repos/web", "web"),
    ("c11", "https://x.ai/c/11", "t", "open /repos/docs", "docs"),
    (
        "c12",
        "https://x.ai/c/12",
        "t",
        "/Users/d/repos/oxide-core",
        "oxide-core",
    ),
    // 13-18: hyphenated specific names win on whole-word hits.
    (
        "c13",
        "https://x.ai/c/13",
        "Refactor oxide-core layout",
        "",
        "oxide-core",
    ),
    (
        "c14",
        "https://x.ai/c/14",
        "notes-app-server: port 8080",
        "",
        "notes-app-server",
    ),
    (
        "c15",
        "https://x.ai/c/15",
        "guiwright wait spinner",
        "",
        "guiwright",
    ),
    (
        "c16",
        "https://x.ai/c/16",
        "oxide-core CI green",
        "",
        "oxide-core",
    ),
    (
        "c17",
        "https://x.ai/c/17",
        "t",
        "repo notes-app-server",
        "notes-app-server",
    ),
    ("c18", "https://x.ai/c/18", "oxid ecore mismatch", "", ""),
    // 19-24: the longest specific name wins ties by specificity.
    (
        "c19",
        "https://x.ai/c/19",
        "app vs app-server title",
        "",
        "",
    ),
    (
        "c20",
        "https://x.ai/c/20",
        "guiwright CLI and cli",
        "",
        "guiwright",
    ),
    (
        "c21",
        "https://x.ai/c/21",
        "oxide-core (guiwright port)",
        "",
        "oxide-core",
    ),
    (
        "c22",
        "https://x.ai/c/22",
        "t",
        "path /repos/guiwright extra cli",
        "guiwright",
    ),
    (
        "c23",
        "https://x.ai/c/23",
        "cli",
        "leaf /repos/cli and /repos/web",
        "cli",
    ),
    (
        "c24",
        "https://x.ai/c/24",
        "notes-app-server notes",
        "",
        "notes-app-server",
    ),
    // 25-30: URLs in the haystack.
    (
        "c25",
        "https://github.com/d/guiwright/pull/9",
        "PR #9",
        "",
        "guiwright",
    ),
    (
        "c26",
        "https://github.com/d/oxide-core/compare/x",
        "cmp",
        "",
        "oxide-core",
    ),
    ("c27", "https://github.com/d/cli/issues/3", "issue", "", ""),
    ("c28", "file:///repos/api/src/main.rs", "api main", "", ""),
    (
        "c29",
        "file:///repos/notes-app-server/README.md",
        "readme",
        "",
        "notes-app-server",
    ),
    (
        "c30",
        "https://x.ai/c/30",
        "t",
        "see github.com/d/web",
        "web",
    ),
    // 31-36: unrelated content stays unmapped.
    ("c31", "https://news.example.com/a", "Daily news", "", ""),
    ("c32", "https://mail.example.com", "Inbox zero", "", ""),
    ("c33", "https://x.ai/c/33", "Temperature in Paris", "", ""),
    ("c34", "https://x.ai/c/34", "", "", ""),
    ("c35", "https://x.ai/c/35", "application layer", "", ""),
    ("c36", "https://x.ai/c/36", "APIs and webscale", "", ""),
    // 37-44: snippet/title combined evidence and near-miss names.
    (
        "c37",
        "https://x.ai/c/37",
        "guiwright",
        "Path: /Users/dev/repos/guiwright",
        "guiwright",
    ),
    (
        "c38",
        "https://x.ai/c/38",
        "oxide-core",
        "Path: /Users/dev/repos/oxide-core",
        "oxide-core",
    ),
    (
        "c39",
        "https://x.ai/c/39",
        "oxide",
        "Path: /Users/dev/repos/oxide-core",
        "oxide-core",
    ),
    ("c40", "https://x.ai/c/40", "guiwrightish ideas", "", ""),
    ("c41", "https://x.ai/c/41", "CLI", "leaf /repos/cli", "cli"),
    ("c42", "https://x.ai/c/42", "APP", "leaf /repos/app", "app"),
    (
        "c43",
        "https://x.ai/c/43",
        "api gateway",
        "leaf /repos/api gateway",
        "api",
    ),
    (
        "c44",
        "https://x.ai/c/44",
        "docs site",
        "leaf /repos/docs site",
        "docs",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::AgentStatus;

    fn tab(
        browser: &str,
        window_id: i64,
        tab_id: i64,
        url: &str,
        title: &str,
        snippet: &str,
    ) -> TabContextPayload {
        TabContextPayload {
            browser: browser.into(),
            window_id,
            tab_id,
            opener_tab_id: None,
            incognito: false,
            url: url.into(),
            title: title.into(),
            context_snippet: snippet.into(),
            status: AgentStatus::Working,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 100,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
        }
    }

    #[test]
    fn test_repo_leaf_priority_and_whole_word_matching() {
        let repos = vec![
            ("cli".into(), PathBuf::from("/repos/cli")),
            ("guiwright".into(), PathBuf::from("/repos/guiwright")),
        ];
        let t = tab(
            "chrome",
            1,
            2,
            "https://chat.z.ai/c/task-123",
            "Build guiwright CLI",
            "Path: /Users/dev/repos/guiwright",
        );
        assert_eq!(
            match_tab_to_repo(&t, &repos, &HashMap::new()),
            Some("guiwright".into())
        );
    }

    /// H-061: `match_tab_to_repo` must not produce false positives for short
    /// common repo names and must prefer path-leaf evidence. Pinned by the
    /// M0 test "matcher regression corpus (≥ 40 cases) for short repo names
    /// and path-leaf matches (H-061)".
    #[test]
    fn regression_corpus_short_names_and_path_leaves() {
        let repos = vec![
            ("cli".into(), PathBuf::from("/repos/cli")),
            ("app".into(), PathBuf::from("/repos/app")),
            ("api".into(), PathBuf::from("/repos/api")),
            ("guiwright".into(), PathBuf::from("/repos/guiwright")),
            ("oxide-core".into(), PathBuf::from("/repos/oxide-core")),
            (
                "notes-app-server".into(),
                PathBuf::from("/repos/notes-app-server"),
            ),
            ("docs".into(), PathBuf::from("/repos/docs")),
            ("web".into(), PathBuf::from("/repos/web")),
        ];
        let none: HashMap<(String, i64, i64), String> = HashMap::new();

        // (id, url, title, snippet, expected repo or "" for None)
        let cases = CORPUS;

        assert!(
            CORPUS.len() >= 40,
            "M0 requires a >= 40 case regression corpus"
        );
        for (id, url, title, snippet, expected) in cases {
            let t = tab("chrome", 3, 9, url, title, snippet);
            let got = match_tab_to_repo(&t, &repos, &none);
            if expected.is_empty() {
                assert_eq!(got, None, "case {id}: expected no match");
            } else {
                assert_eq!(
                    got.as_deref(),
                    Some(*expected),
                    "case {id} ({title} | {snippet})"
                );
            }
        }
    }

    /// M43 T1/A2 (`docs/milestones/M43.md`): the extracted `owner/repo` hint
    /// decides the match when it names a local repo — the page itself
    /// declares what it works on, stronger than any haystack heuristic.
    /// A hint that names nothing local keeps the heuristic path.
    #[test]
    fn task_repo_ref_decides_the_match() {
        let repos = vec![
            ("cli".into(), PathBuf::from("/repos/cli")),
            ("guiwright".into(), PathBuf::from("/repos/guiwright")),
        ];
        let mut tab = tab(
            "chrome",
            3,
            9,
            "https://jules.google.com/task/42",
            "Unrelated task title",
            "",
        );
        tab.task = Some(crate::domain::TaskHints {
            task_id: "42".into(),
            phase: crate::domain::TaskPhase::Running,
            repo_ref: Some("acme/guiwright".into()),
            branch: None,
            pr_url: None,
            progress: None,
        });
        assert_eq!(
            match_tab_to_repo(&tab, &repos, &HashMap::new()),
            Some("guiwright".into()),
            "the owner/repo leaf names a local repo: it wins outright"
        );

        // A fork ref that matches no local repo stays unmapped (no
        // heuristic rescue from an unrelated title word).
        tab.task = Some(crate::domain::TaskHints {
            task_id: "42".into(),
            phase: crate::domain::TaskPhase::Running,
            repo_ref: Some("fork/cli".into()),
            branch: None,
            pr_url: None,
            progress: None,
        });
        assert_eq!(
            match_tab_to_repo(&tab, &repos, &HashMap::new()),
            Some("cli".into()),
            "the hint's leaf `cli` still matches the local repo by name"
        );
        tab.task = Some(crate::domain::TaskHints {
            task_id: "42".into(),
            phase: crate::domain::TaskPhase::Running,
            repo_ref: Some("acme/unknown-repo".into()),
            branch: None,
            pr_url: None,
            progress: None,
        });
        assert_eq!(
            match_tab_to_repo(&tab, &repos, &HashMap::new()),
            None,
            "an unknown owner/repo never invents a match"
        );

        // The tie-break prefers the longest matching repo name, like the
        // heuristic path.
        let repos_long = vec![
            ("app".into(), PathBuf::from("/repos/app")),
            ("app-server".into(), PathBuf::from("/repos/app-server")),
        ];
        tab.task = Some(crate::domain::TaskHints {
            task_id: "42".into(),
            phase: crate::domain::TaskPhase::Running,
            repo_ref: Some("acme/app-server".into()),
            branch: None,
            pr_url: None,
            progress: None,
        });
        assert_eq!(
            match_tab_to_repo(&tab, &repos_long, &HashMap::new()),
            Some("app-server".into())
        );
    }

    /// H-061: opener inheritance is scoped per browser window — the same tab
    /// id opened from two different windows must not cross-inherit.
    #[test]
    fn opener_inheritance_is_window_scoped() {
        let repos = vec![("guiwright".into(), PathBuf::from("/repos/guiwright"))];
        let mut inherited: HashMap<(String, i64, i64), String> = HashMap::new();
        inherited.insert(("chrome".into(), 11, 5), "guiwright".into());

        let same_window = tab("chrome", 11, 6, "https://x.ai/c/1", "unrelated", "");
        let other_window = tab("chrome", 12, 6, "https://x.ai/c/1", "unrelated", "");
        let mut child = same_window;
        child.opener_tab_id = Some(5);
        assert_eq!(
            match_tab_to_repo(&child, &repos, &inherited),
            Some("guiwright".into())
        );
        let mut child_other = other_window;
        child_other.opener_tab_id = Some(5);
        assert_eq!(match_tab_to_repo(&child_other, &repos, &inherited), None);
    }
}
