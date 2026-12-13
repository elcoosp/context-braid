//! The `matching.rs` unit tests (M1 A3 budget split; loaded via
//! `#[path]` so the corpus and the engine stay in one module tree).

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
    // 19-24: symmetric evidence between two candidates is surfaced, not
    // guessed (M69 A1 supersedes the legacy length tie-break).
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
    // M69 A1 (`docs/milestones/M69.md`): "ambiguous cases are surfaced,
    // not guessed" — `guiwright` and `oxide-core` both carry a title hit
    // within the ambiguity epsilon, so the legacy length tie-break's
    // `oxide-core` bind became an explicit ambiguous surface (None here;
    // the v2 engine reports `Ambiguous`).
    (
        "c21",
        "https://x.ai/c/21",
        "oxide-core (guiwright port)",
        "",
        "",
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
        conversation_id: None,
        remote_host: None,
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
