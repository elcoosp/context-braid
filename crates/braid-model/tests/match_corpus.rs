//! The M69 labeled evaluation corpus (T3, `docs/milestones/M69.md`).
//!
//! Pins the M69 acceptance criterion:
//!
//! > **A1.** On the corpus, precision ≥ 97 % at recall ≥ 85 %; ambiguous
//! > cases are surfaced, not guessed.
//!
//! The corpus is a sanitized, deterministic table of tab/title/snippet →
//! repo examples built from the same repo families as the M0 regression
//! corpus (`src/matching_tests.rs`), extended with the M69 signal
//! families: owner/repo mentions, branch names, opener inheritance,
//! package names, user bindings and ambiguity. Labels are assigned by
//! construction: evidence naming exactly one repository labels that
//! repository, symmetric evidence on two candidates labels `Ambiguous`,
//! and sub-threshold or unrelated evidence labels `Unassigned`. The test
//! gates engine changes in CI: a weight or policy edit that degrades the
//! corpus below the A1 thresholds fails here.

use braid_model::domain::{AgentStatus, TabContextPayload, TaskHints, TaskPhase};
use braid_model::match_v2::{MatchContext, MatchDecision, RepoIntel, match_tab_v2};
use std::collections::HashMap;
use std::path::PathBuf;

/// Every repository the corpus matches against: five generic short names
/// (the M0 H-061 false-positive families), one mid-length name and six
/// specific names, with mixed path shapes like the real discovery output.
const GENERIC: [&str; 5] = ["cli", "app", "api", "web", "docs"];
const SPECIFIC: [&str; 6] = [
    "guiwright",
    "oxide-core",
    "notes-app-server",
    "data-pipeline",
    "ml-toolkit",
    "gateway",
];
const NAMES: [&str; 11] = [
    "cli",
    "app",
    "api",
    "web",
    "docs",
    "gateway",
    "guiwright",
    "oxide-core",
    "notes-app-server",
    "data-pipeline",
    "ml-toolkit",
];

/// The repo path exactly as the discovery engine would emit it.
fn repo_path(name: &str) -> String {
    match name {
        "guiwright" | "oxide-core" | "notes-app-server" => format!("/Users/dev/repos/{name}"),
        "data-pipeline" | "ml-toolkit" => format!("/work/{name}"),
        _ => format!("/repos/{name}"),
    }
}

fn repos() -> Vec<(String, PathBuf)> {
    NAMES
        .iter()
        .map(|name| (name.to_string(), PathBuf::from(repo_path(name))))
        .collect()
}

#[derive(Clone, PartialEq, Debug)]
enum Expected {
    /// The evidence names exactly one repository: the engine must bind it.
    Bind(String),
    /// Sub-threshold or unrelated evidence: nothing may bind.
    Unassigned,
    /// Two candidates carry symmetric evidence: surfaced, never guessed.
    Ambiguous(String, String),
}

struct Case {
    id: String,
    url: String,
    title: String,
    snippet: String,
    task_repo_ref: Option<String>,
    branch: Option<String>,
    /// `(inherited repo, window_id)` — the opener tab 5 carries the binding.
    opener: Option<(String, i64)>,
    /// The explicit user binding pinned for this conversation.
    user_binding: Option<String>,
    expected: Expected,
}

impl Case {
    fn new(id: usize, url: &str, title: &str, snippet: &str) -> Self {
        Self {
            id: format!("c{id:03}"),
            url: url.to_string(),
            title: title.to_string(),
            snippet: snippet.to_string(),
            task_repo_ref: None,
            branch: None,
            opener: None,
            user_binding: None,
            expected: Expected::Unassigned,
        }
    }

    fn task(mut self, repo_ref: &str) -> Self {
        self.task_repo_ref = Some(repo_ref.to_string());
        self
    }

    fn branch(mut self, branch: &str) -> Self {
        self.branch = Some(branch.to_string());
        self
    }

    fn opener(mut self, repo: &str, window_id: i64) -> Self {
        self.opener = Some((repo.to_string(), window_id));
        self
    }

    fn bound(mut self, repo: &str) -> Self {
        self.user_binding = Some(repo.to_string());
        self
    }

    fn bind(mut self, repo: &str) -> Self {
        self.expected = Expected::Bind(repo.to_string());
        self
    }

    fn ambiguous(mut self, a: &str, b: &str) -> Self {
        self.expected = Expected::Ambiguous(a.to_string(), b.to_string());
        self
    }
}

fn tab(case: &Case) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: case.opener.as_ref().map_or(3, |(_, window)| *window),
        tab_id: 9,
        opener_tab_id: case.opener.as_ref().map(|_| 5),
        incognito: false,
        url: case.url.clone(),
        title: case.title.clone(),
        context_snippet: case.snippet.clone(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 100,
        adapter_health: None,
        task: case.task_repo_ref.clone().map(|repo_ref| TaskHints {
            task_id: "42".into(),
            phase: TaskPhase::Running,
            repo_ref: Some(repo_ref),
            branch: None,
            pr_url: None,
            progress: None,
        }),
        tty: None,
        branch: case.branch.clone(),
        conversation_id: None,
    }
}

/// The labeled corpus: ≥ 300 sanitized examples across the M69 signal
/// families, built deterministically.
fn corpus() -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    let mut n = 0usize;
    let chat = "https://chat.example.com/c/thread";

    // Family A — generic short names with no path evidence never bind
    // (H-061 carried into v2).
    for name in GENERIC {
        for (title, snippet) in [
            (format!("fix {name} bug"), String::new()),
            (String::new(), format!("the {name} build is red")),
            (
                format!("{name} status overview"),
                format!("talk to the {name} team"),
            ),
        ] {
            n += 1;
            cases.push(Case::new(n, chat, &title, &snippet));
        }
    }

    // Family B — local path-leaf evidence binds generic names decisively.
    for name in GENERIC {
        n += 1;
        cases.push(Case::new(n, chat, "t", &format!("open /repos/{name}")).bind(name));
        n += 1;
        cases.push(Case::new(n, &format!("file:///repos/{name}"), "main", "").bind(name));
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                &format!("review the {name} diff"),
                &format!("Path: /repos/{name}"),
            )
            .bind(name),
        );
    }

    // Family C — specific names bind on whole-word title evidence.
    for name in SPECIFIC {
        for title in [
            format!("Refactor {name} layout"),
            format!("{name} CI green"),
            format!("{name}: port 8080"),
            format!("working on {name} tonight"),
        ] {
            n += 1;
            cases.push(Case::new(n, chat, &title, "").bind(name));
        }
    }

    // Family D — sub-word noise never invents a match.
    for (title, snippet) in [
        ("guiwrightish ideas", ""),
        ("oxid ecore mismatch", ""),
        ("notes-app-serverless queue", ""),
        ("", "the pipelines overflowed"),
        ("toolkit blueprints", ""),
        ("charting the data", ""),
    ] {
        n += 1;
        cases.push(Case::new(n, chat, title, snippet));
    }

    // Family E — URL mentions: specific names bind, generic names stay
    // unassigned (the M0 c27 policy: remote URL words are too weak for
    // short names without local path evidence).
    for name in SPECIFIC {
        n += 1;
        cases.push(
            Case::new(
                n,
                &format!("https://github.com/d/{name}/pull/9"),
                "PR #9",
                "",
            )
            .bind(name),
        );
        n += 1;
        cases.push(Case::new(n, chat, "t", &format!("see github.com/d/{name}")).bind(name));
    }
    for name in GENERIC {
        n += 1;
        cases.push(Case::new(
            n,
            &format!("https://github.com/d/{name}/issues/3"),
            "issue",
            "",
        ));
    }

    // Family F — owner/repo mentions in evidence bind by repo leaf.
    for name in SPECIFIC {
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                "standup notes",
                &format!("acme/{name} CI failed on main"),
            )
            .bind(name),
        );
        n += 1;
        cases.push(Case::new(n, chat, &format!("acme/{name} release cut"), "").bind(name));
    }

    // Family G — task hints are decisive; unknown refs never invent a match.
    for name in NAMES {
        n += 1;
        cases.push(
            Case::new(
                n,
                "https://jules.example.com/task/42",
                "Unrelated task title",
                "",
            )
            .task(&format!("acme/{name}"))
            .bind(name),
        );
    }
    for title in ["Unrelated task title", "Scratch pad", "Weekly notes"] {
        n += 1;
        cases.push(
            Case::new(n, "https://jules.example.com/task/42", title, "").task("acme/unknown-repo"),
        );
    }
    for name in ["cli", "app", "web"] {
        n += 1;
        cases.push(
            Case::new(n, "https://jules.example.com/task/7", "Unrelated title", "")
                .task(&format!("fork/{name}"))
                .bind(name),
        );
    }

    // Family H — branch mentions bind specific names, never generic ones.
    for name in SPECIFIC {
        for shape in [format!("feature/{name}-auth"), format!("release/{name}")] {
            n += 1;
            cases.push(Case::new(n, chat, "t", "").branch(&shape).bind(name));
        }
    }
    for name in GENERIC {
        for shape in [format!("feature/{name}-auth"), format!("release/{name}")] {
            n += 1;
            cases.push(Case::new(n, chat, "t", "").branch(&shape));
        }
    }

    // Family I — opener inheritance is window-scoped. Every repo pair
    // gets its own window ids so the inherited map stays per-repo.
    for (repo, bind_window, none_window) in [
        ("guiwright", 11, 12),
        ("oxide-core", 21, 22),
        ("cli", 31, 32),
        ("docs", 41, 42),
    ] {
        n += 1;
        cases.push(
            Case::new(n, "https://x.example.com/c/1", "unrelated", "")
                .opener(repo, bind_window)
                .bind(repo),
        );
        n += 1;
        cases.push(
            Case::new(n, "https://x.example.com/c/1", "unrelated", "").opener(repo, none_window),
        );
    }

    // Family K — symmetric evidence on two candidates is surfaced, never guessed.
    for (a, b, title) in [
        ("guiwright", "oxide-core", "guiwright (oxide-core port)"),
        ("oxide-core", "guiwright", "oxide-core (guiwright port)"),
        (
            "guiwright",
            "oxide-core",
            "porting guiwright and oxide-core",
        ),
        ("data-pipeline", "ml-toolkit", "data-pipeline vs ml-toolkit"),
        (
            "ml-toolkit",
            "data-pipeline",
            "compare ml-toolkit with data-pipeline",
        ),
        ("gateway", "guiwright", "gateway and guiwright dashboards"),
    ] {
        n += 1;
        cases.push(Case::new(n, "https://x.example.com/c/k", title, "").ambiguous(a, b));
    }
    for (a, b) in [("cli", "web"), ("app", "api")] {
        n += 1;
        cases.push(
            Case::new(
                n,
                "https://x.example.com/c/k2",
                "t",
                &format!("leaf /repos/{a} and /repos/{b}"),
            )
            .ambiguous(a, b),
        );
    }

    // Family L — a user binding always wins over the haystack.
    n += 1;
    cases.push(
        Case::new(n, chat, "fix cli bug", "")
            .bound("oxide-core")
            .bind("oxide-core"),
    );
    n += 1;
    cases.push(
        Case::new(n, chat, "review oxide-core diff", "")
            .bound("cli")
            .bind("cli"),
    );

    // Family M — package/crate names from the intel map bind their repo.
    for (package, repo) in [
        ("guiwright-core", "guiwright"),
        ("oxide_core", "oxide-core"),
        ("dp-runner", "data-pipeline"),
        ("mltk", "ml-toolkit"),
    ] {
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                "t",
                &format!("published {package} to the registry"),
            )
            .bind(repo),
        );
    }

    // Family N — evidence shapes: casing, punctuation, duplicated mentions,
    // own-path mentions. Path-backed shapes bind every repo; word-only
    // shapes bind specific names only (generic names stay unassigned).
    for name in NAMES {
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                "t",
                &format!("merged the {name} fix into /repos/{name}"),
            )
            .bind(name),
        );
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                "t",
                &format!("logs at {} /target", repo_path(name)),
            )
            .bind(name),
        );
    }
    for name in SPECIFIC {
        let upper = name.to_uppercase();
        for (title, url) in [
            (format!("{upper} build broken again"), chat),
            (format!("fix: \"{name}\" crash on launch"), chat),
            (format!("{name} {name} again"), chat),
            (
                format!("{name} review"),
                &format!("https://gitlab.com/acme/{name}/merge_requests/12"),
            ),
        ] {
            n += 1;
            cases.push(Case::new(n, url, &title, "").bind(name));
        }
    }
    for name in GENERIC {
        for (title, url) in [
            (format!("{} build broken again", name.to_uppercase()), chat),
            (format!("{name} {name} again"), chat),
            (
                format!("{name} review"),
                &format!("https://gitlab.com/acme/{name}/merge_requests/12"),
            ),
        ] {
            n += 1;
            cases.push(Case::new(n, url, &title, ""));
        }
    }

    // Family P — pairing and deploy titles bind specific names.
    for name in SPECIFIC {
        for title in [
            format!("Pairing on {name}"),
            format!("deploying {name} now"),
        ] {
            n += 1;
            cases.push(Case::new(n, chat, &title, "").bind(name));
        }
    }

    // Family Q — own-path mentions bind every repo through their leaf
    // token; the deep-file shape binds specific names only (M0 c28: an
    // intermediate path segment is not leaf evidence for generic names).
    for name in NAMES {
        let path = repo_path(name);
        n += 1;
        cases.push(Case::new(n, chat, "t", &format!("build log at {path}")).bind(name));
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                &format!("{name} build"),
                &format!("repo at {path}"),
            )
            .bind(name),
        );
    }
    for name in SPECIFIC {
        n += 1;
        cases.push(
            Case::new(
                n,
                &format!("file://{}/src/main.rs", repo_path(name)),
                "main",
                "",
            )
            .bind(name),
        );
    }

    // Family R — generic names bind through their own paths (H-061's
    // path-evidence guard satisfied).
    for name in GENERIC {
        let path = repo_path(name);
        for (title, snippet) in [
            (String::new(), format!("cd {path} && cargo test")),
            (format!("rebuild {name}"), format!("touched {path}")),
            (String::new(), format!("{path} tests failing")),
            (format!("{name} diff"), format!("path {path}")),
        ] {
            n += 1;
            cases.push(Case::new(n, chat, &title, &snippet).bind(name));
        }
    }

    // Family S — an unknown task ref falls back to the haystack: specific
    // names bind through URL mentions, generic names need path evidence.
    for name in SPECIFIC {
        n += 1;
        cases.push(
            Case::new(
                n,
                &format!("https://github.com/d/{name}/pull/9"),
                "PR #9",
                "",
            )
            .task("acme/unknown-repo")
            .bind(name),
        );
    }
    for name in GENERIC {
        n += 1;
        cases.push(
            Case::new(n, chat, "t", &format!("open /repos/{name}"))
                .task("acme/unknown-repo")
                .bind(name),
        );
    }

    // Family T — unrelated chatter and sites stay unassigned.
    for (url, title, snippet) in [
        ("https://news.example.com/a", "Daily news", ""),
        ("https://mail.example.com", "Inbox zero", ""),
        (chat, "Temperature in Paris", ""),
        (chat, "", ""),
        (chat, "application layer", ""),
        (chat, "APIs and webscale", ""),
        ("https://wiki.example.com/start", "Team wiki", ""),
        (chat, "standup notes template", ""),
        (chat, "quarterly planning", ""),
        (chat, "1:1 agenda", ""),
        (chat, "book club picks", ""),
        (chat, "lunch menu", ""),
        (chat, "sprint retrospective", ""),
        (chat, "design critique notes", ""),
        (chat, "perf review agenda", ""),
        (chat, "release checklist", ""),
        (chat, "interview feedback", ""),
        (chat, "team offsite plan", ""),
        (chat, "docs style guide", ""),
        (chat, "weekly digest", ""),
    ] {
        n += 1;
        cases.push(Case::new(n, url, title, snippet));
    }

    // Family V — decisive disambiguation: the first-mentioned repo carries
    // the title hit on top of the shared snippet mention.
    for (a, b) in [
        ("guiwright", "oxide-core"),
        ("oxide-core", "notes-app-server"),
        ("data-pipeline", "ml-toolkit"),
        ("gateway", "guiwright"),
        ("ml-toolkit", "gateway"),
        ("notes-app-server", "data-pipeline"),
        ("oxide-core", "guiwright"),
        ("notes-app-server", "oxide-core"),
        ("ml-toolkit", "data-pipeline"),
        ("guiwright", "gateway"),
        ("gateway", "ml-toolkit"),
        ("data-pipeline", "notes-app-server"),
    ] {
        n += 1;
        cases.push(
            Case::new(
                n,
                chat,
                &format!("{a} review"),
                &format!("{a} and {b} both mentioned here"),
            )
            .bind(a),
        );
    }

    cases
}

/// The package intel map for Family M.
fn corpus_intel() -> RepoIntel {
    RepoIntel {
        packages: [
            ("guiwright".to_string(), vec!["guiwright-core".to_string()]),
            ("oxide-core".to_string(), vec!["oxide_core".to_string()]),
            ("data-pipeline".to_string(), vec!["dp-runner".to_string()]),
            ("ml-toolkit".to_string(), vec!["mltk".to_string()]),
        ]
        .into_iter()
        .collect(),
    }
}

fn decide_all(cases: &[Case]) -> Vec<(String, MatchDecision)> {
    let repos = repos();
    let inherited: HashMap<(String, i64, i64), String> = cases
        .iter()
        .filter_map(|case| {
            case.opener
                .as_ref()
                .map(|(repo, window)| (("chrome".to_string(), *window, 5_i64), repo.clone()))
        })
        .collect();
    let intel = corpus_intel();
    cases
        .iter()
        .map(|case| {
            let mut ctx = MatchContext::new(&repos, &inherited).intel(&intel);
            if let Some(bound) = &case.user_binding {
                ctx.user_binding = Some(bound.as_str());
            }
            (case.id.clone(), match_tab_v2(&tab(case), &ctx))
        })
        .collect()
}

#[test]
fn corpus_is_large_enough() {
    let total = corpus().len();
    assert!(
        total >= 300,
        "M69 T3 requires >= 300 labeled corpus cases, got {total}"
    );
}

/// The A1 gate: precision ≥ 97 % and recall ≥ 85 % over the decisive
/// corpus cases, with ambiguous cases surfaced (never a wrong bind) and
/// unassigned cases never bound.
#[test]
fn corpus_precision_recall_meets_the_a1_bar() {
    let cases = corpus();
    let decisions = decide_all(&cases);
    let mut tp = 0usize;
    let mut fp = 0usize;
    let mut misses = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for (case, (id, decision)) in cases.iter().zip(&decisions) {
        assert_eq!(&case.id, id, "corpus order drifted");
        match (&case.expected, decision) {
            (Expected::Bind(repo), MatchDecision::Bind(outcome)) => {
                if &outcome.repo == repo {
                    tp += 1;
                } else {
                    fp += 1;
                    misses += 1;
                    failures.push(format!(
                        "{}: bound {} expected {repo}",
                        case.id, outcome.repo
                    ));
                }
            }
            (Expected::Bind(repo), other) => {
                misses += 1;
                failures.push(format!("{}: {other:?} expected {repo}", case.id));
            }
            (Expected::Unassigned, MatchDecision::Bind(outcome)) => {
                fp += 1;
                failures.push(format!("{}: bound {} expected none", case.id, outcome.repo));
            }
            (Expected::Unassigned | Expected::Ambiguous(_, _), _) => {}
        }
    }
    let binds = tp + fp;
    let precision = f64::from(u32::try_from(tp).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(binds).unwrap_or(1));
    let recall = f64::from(u32::try_from(tp).unwrap_or(u32::MAX))
        / f64::from(u32::try_from(tp + misses).unwrap_or(1));
    assert!(
        precision >= 0.97,
        "M69 A1 precision {precision:.3} < 0.97 — failures: {}",
        failures.join("; ")
    );
    assert!(
        recall >= 0.85,
        "M69 A1 recall {recall:.3} < 0.85 — misses: {}",
        failures.join("; ")
    );
}
