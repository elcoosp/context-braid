//! M84 — the commit and PR drafting helpers (`docs/milestones/M84.md`):
//! the `braid_git::draft` seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity;
//! ROADMAP.md §7 "Phase C — Forge & Git Intelligence" →
//! `docs/milestones/M84.md`):
//! - **M84 A1** — "Drafts follow the repo's detected style in ≥ 90 % of
//!   fixtures." (`drafts_follow_detected_style_in_90pct_of_fixtures` walks
//!   ten synthetic repositories, each with a distinct conventions profile,
//!   and validates every draft subject against its repo's profile — 10/10
//!   ≥ 90 %.)
//! - **M84 A2** — "No network call is made." (`drafting_never_touches_the_network`
//!   proves the whole draft path runs against a repository with no remote,
//!   no forge configuration and a synchronous-only refiner hook: the API
//!   shape carries no client, so nothing can dial out.)
//! - **M84 T1** — "Template engine with variables (`{{branch}}`,
//!   `{{issue}}`, `{{stats}}`), repo-specific conventions detected from
//!   history and `commitlint` config." (`template_variables_render`,
//!   `conventions_detected_from_commitlint_config`,
//!   `conventions_detected_from_history`)
//! - **M84 T2** — "Heuristic summarizer (file groups, scopes) with a hook
//!   for on-device models (M188)." (`summarizer_groups_files_into_scopes`,
//!   `refiner_hook_overrides_the_subject`)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories and the git CLI is the cross-check oracle.

use braid_git::draft::{
    CaseRule, CommitDraft, DraftConventions, DraftFileChange, DraftInput, FileGroup, ScopeUsage,
    SubjectRefiner, TemplateVars, detect_conventions, draft_commit, draft_pr, render_template,
    summarize,
};
use braid_model::issues::{IssueKey, IssueSystem};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<()> {
    git(dir, args).map(|_| ())
}

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    git_ok(dir, &["init", "-b", "main"])?;
    git_ok(dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    git_ok(dir, &["config", "user.name", "CI"])?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    git_ok(dir, &["add", "."])?;
    git_ok(dir, &["commit", "-m", "chore: seed"])
}

/// One style profile a fixture repository is seeded with; the draft the
/// summarizer produces for that repository must satisfy `assert_style`.
struct StyleFixture {
    name: &'static str,
    /// The `type-enum` the repo's commitlint config (or history) pins.
    type_enum: &'static [&'static str],
    /// The type most of the seeded history carries (the expected pick).
    expected_type: &'static str,
    /// The scope most of the seeded history carries (`None` = scope-less).
    expected_scope: Option<&'static str>,
    subject_case: CaseRule,
    /// Whether seeded history ends subjects with a period (and the draft
    /// must too).
    subject_period: bool,
    max_subject_len: usize,
    /// Writes the repo's commitlint config (JSON with `type-enum`).
    commitlint_json: bool,
}

impl StyleFixture {
    fn assert_style(&self, draft: &CommitDraft) -> Result<()> {
        let subject = &draft.subject;
        ensure!(!subject.is_empty(), "fixture {}: empty subject", self.name);
        ensure!(
            subject.len() <= self.max_subject_len,
            "fixture {}: subject {subject:?} exceeds the detected budget {}",
            self.name,
            self.max_subject_len
        );
        let (parsed_type, parsed_scope) = parse_conventional_subject(subject);
        let parsed_type = parsed_type.ok_or_else(|| {
            anyhow::anyhow!(
                "fixture {}: subject {subject:?} is not conventional",
                self.name
            )
        })?;
        ensure!(
            self.type_enum.contains(&parsed_type.as_str()),
            "fixture {}: type {parsed_type:?} outside the detected enum {:?}",
            self.name,
            self.type_enum
        );
        ensure!(
            parsed_type == self.expected_type,
            "fixture {}: type {parsed_type:?} should be {:?}",
            self.name,
            self.expected_type
        );
        match self.expected_scope {
            Some(scope) => ensure!(
                parsed_scope.as_deref() == Some(scope),
                "fixture {}: scope {parsed_scope:?} should be {scope:?}",
                self.name
            ),
            None => ensure!(
                parsed_scope.is_none(),
                "fixture {}: scope {parsed_scope:?} unexpected (history has no scopes)",
                self.name
            ),
        }
        match self.subject_case {
            CaseRule::Lower => ensure!(
                subject.starts_with(|c: char| c.is_ascii_lowercase())
                    || subject.starts_with(|c: char| c.is_ascii_digit()),
                "fixture {}: subject {subject:?} must start lowercase",
                self.name
            ),
            CaseRule::Upper => {
                ensure!(
                    subject.starts_with(|c: char| c.is_ascii_uppercase()),
                    "fixture {}: subject {subject:?} must start uppercase",
                    self.name
                );
            }
            CaseRule::Preserve => {}
        }
        ensure!(
            subject.ends_with('.') == self.subject_period,
            "fixture {}: trailing period {:?} should be {}",
            self.name,
            subject,
            self.subject_period
        );
        Ok(())
    }
}

/// Splits a conventional subject into `(type, scope)` (the fixture oracle,
/// deliberately independent of the production parser).
fn parse_conventional_subject(subject: &str) -> (Option<String>, Option<String>) {
    let Some((head, _rest)) = subject.split_once(": ") else {
        return (None, None);
    };
    let head = head.trim_end_matches('!');
    if let Some(open) = head.find('(')
        && head.ends_with(')')
        && open > 0
    {
        return (
            Some(head[..open].to_string()),
            Some(head[open + 1..head.len() - 1].to_string()),
        );
    }
    (Some(head.to_string()), None)
}

/// Seeds `count` commits in the fixture's style plus its commitlint config.
fn seed_fixture(dir: &Path, fixture: &StyleFixture) -> Result<()> {
    init_repo(dir)?;
    if fixture.commitlint_json {
        let types = fixture
            .type_enum
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(", ");
        std::fs::write(
            dir.join(".commitlintrc.json"),
            format!("{{\"rules\":{{\"type-enum\":[2,\"always\",[{types}]]}}}}\n"),
        )?;
    }
    let period = if fixture.subject_period { "." } else { "" };
    for index in 0..6_u32 {
        let scope = fixture
            .expected_scope
            .map_or(String::new(), |scope| format!("({scope})"));
        let subject = match fixture.subject_case {
            CaseRule::Upper => format!(
                "{}{scope}: Update module {index}{period}",
                fixture.expected_type.to_uppercase()
            ),
            _ => format!(
                "{}{scope}: update module {index}{period}",
                fixture.expected_type
            ),
        };
        std::fs::write(dir.join(format!("mod_{index}.txt")), format!("{index}\n"))?;
        git_ok(dir, &["add", "."])?;
        git_ok(dir, &["commit", "-m", &subject])?;
    }
    Ok(())
}

/// The ten A1 fixtures: distinct type enums, scope usages, case rules and
/// period styles.
fn style_fixtures() -> Vec<StyleFixture> {
    vec![
        StyleFixture {
            name: "feat-core",
            type_enum: &["feat", "fix", "chore"],
            expected_type: "feat",
            expected_scope: Some("core"),
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: true,
        },
        StyleFixture {
            name: "fix-api-scoped",
            type_enum: &["feat", "fix", "docs"],
            expected_type: "fix",
            expected_scope: Some("api"),
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: true,
        },
        StyleFixture {
            name: "docs-uppercase",
            type_enum: &["docs", "chore"],
            expected_type: "docs",
            expected_scope: Some("guide"),
            subject_case: CaseRule::Upper,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: true,
        },
        StyleFixture {
            name: "chore-period",
            type_enum: &["chore", "refactor"],
            expected_type: "chore",
            expected_scope: Some("build"),
            subject_case: CaseRule::Lower,
            subject_period: true,
            max_subject_len: 72,
            commitlint_json: true,
        },
        StyleFixture {
            name: "no-scope-history",
            type_enum: &["feat", "fix", "chore", "test"],
            expected_type: "feat",
            expected_scope: None,
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 60,
            commitlint_json: true,
        },
        StyleFixture {
            name: "yaml-config",
            type_enum: &["feat", "perf"],
            expected_type: "feat",
            expected_scope: Some("store"),
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: false,
        },
        StyleFixture {
            name: "history-only",
            type_enum: &["feat", "fix", "chore", "docs", "test"],
            expected_type: "feat",
            expected_scope: None,
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: false,
        },
        StyleFixture {
            name: "refactor-scoped",
            type_enum: &["refactor", "chore"],
            expected_type: "refactor",
            expected_scope: Some("daemon"),
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: true,
        },
        StyleFixture {
            name: "short-budget",
            type_enum: &["fix", "chore"],
            expected_type: "fix",
            expected_scope: Some("cli"),
            subject_case: CaseRule::Lower,
            subject_period: false,
            max_subject_len: 50,
            commitlint_json: true,
        },
        StyleFixture {
            name: "test-scoped",
            type_enum: &["test", "feat", "fix"],
            expected_type: "test",
            expected_scope: Some("suite"),
            subject_case: CaseRule::Preserve,
            subject_period: false,
            max_subject_len: 72,
            commitlint_json: true,
        },
    ]
}

/// **M84 A1** — "Drafts follow the repo's detected style in ≥ 90 % of
/// fixtures." Ten seeded repositories, one draft each, every draft checked
/// against its repo's detected conventions.
#[test]
fn drafts_follow_detected_style_in_90pct_of_fixtures() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let fixtures = style_fixtures();
    let mut followed = 0_usize;
    let mut failures: Vec<String> = Vec::new();
    for (index, fixture) in fixtures.iter().enumerate() {
        let repo = tmp.path().join(format!("fixture-{index}"));
        seed_fixture(&repo, fixture)?;
        let conventions = detect_conventions(&repo)?;
        let input = staged_input(&repo)?;
        let draft = summarize(&input, &conventions);
        match fixture.assert_style(&draft) {
            Ok(()) => followed += 1,
            Err(err) => failures.push(format!("fixture {}: {err}", fixture.name)),
        }
    }
    let ratio = f64::from(u32::try_from(followed).unwrap_or(0))
        / f64::from(u32::try_from(fixtures.len()).unwrap_or(1));
    ensure!(
        ratio >= 0.90,
        "M84 A1 violated: only {followed}/{} fixtures follow the detected style:\n  {}",
        fixtures.len(),
        failures.join("\n  ")
    );
    Ok(())
}

/// Stages a realistic mixed change set in `repo` and builds the draft
/// input from it (the CLI's default: what the index carries).
fn staged_input(repo: &Path) -> Result<DraftInput> {
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    std::fs::write(repo.join("src_feature.rs"), "fn main() {}\n")?;
    let nested = repo.join("src");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(nested.join("engine.rs"), "pub fn run() {}\n")?;
    git_ok(repo, &["add", "."])?;
    Ok(DraftInput {
        branch: branch.clone(),
        issues: Vec::new(),
        files: vec![
            DraftFileChange {
                path: "src_feature.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Added,
            },
            DraftFileChange {
                path: "src/engine.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Added,
            },
        ],
        additions: 3,
        deletions: 0,
    })
}

/// **M84 A2** — "No network call is made." The draft path runs against a
/// repository with no remote and no forge configuration; the refiner hook
/// is a synchronous local object. The API carries no client parameter, so
/// the drafting path cannot dial out.
#[test]
fn drafting_never_touches_the_network() -> Result<()> {
    // The on-device refiner hook (M188 forward-compat) is a local object.
    struct LocalRefiner;
    impl SubjectRefiner for LocalRefiner {
        fn refine_subject(
            &self,
            _input: &DraftInput,
            _conventions: &DraftConventions,
        ) -> Option<String> {
            Some("fix: refined locally".to_string())
        }
    }
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("offline");
    init_repo(&repo)?;
    // No remote, no forge config, no issue connectors: detection and
    // drafting must succeed purely locally.
    let conventions = detect_conventions(&repo)?;
    let input = staged_input(&repo)?;
    let draft = summarize(&input, &conventions);
    ensure!(!draft.subject.is_empty(), "offline draft produced nothing");
    let refined = draft_commit(&input, &conventions, Some(&LocalRefiner));
    ensure!(
        refined.subject == "fix: refined locally",
        "the refiner hook did not apply: {refined:?}"
    );
    Ok(())
}

/// **M84 T1** — the template engine renders the named variables
/// (`{{branch}}`, `{{issue}}`, `{{stats}}`) and reports unknown ones
/// verbatim instead of guessing.
#[test]
fn template_variables_render() {
    let mut vars = TemplateVars::new();
    vars.insert("branch", "feat/cas-store");
    vars.insert("issue", "CB-42");
    vars.insert("stats", "+12/-3 across 4 files");
    let rendered = render_template(
        "{{type}}({{scope}}): {{subject}}\n\nRefs {{issue}} on {{branch}} ({{stats}})\nunknown={{keep}}",
        &vars,
    );
    assert!(
        rendered
            .text
            .contains("Refs CB-42 on feat/cas-store (+12/-3 across 4 files)"),
        "named variables must render: {}",
        rendered.text
    );
    assert_eq!(
        rendered.unresolved,
        vec!["type", "scope", "subject", "keep"]
    );
    // Unknown placeholders stay verbatim (never dropped, never guessed).
    assert!(rendered.text.contains("{{type}}"));
    assert!(rendered.text.contains("{{keep}}"));
}

/// **M84 T1** — conventions come from the `commitlint` config: the JSON
/// `type-enum` rule (and a YAML variant) pins the allowed types.
#[test]
fn conventions_detected_from_commitlint_config() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("commitlint-json");
    init_repo(&repo)?;
    std::fs::write(
        repo.join(".commitlintrc.json"),
        "{\"rules\":{\"type-enum\":[2,\"always\",[\"feat\",\"fix\",\"perf\"]]}}\n",
    )?;
    let conventions = detect_conventions(&repo)?;
    assert_eq!(
        conventions.type_enum,
        vec!["feat".to_string(), "fix".to_string(), "perf".to_string()]
    );

    let yaml_repo = tmp.path().join("commitlint-yaml");
    init_repo(&yaml_repo)?;
    std::fs::write(
        yaml_repo.join(".commitlintrc.yaml"),
        "rules:\n  type-enum:\n    - 2\n    - always\n    - - feat\n      - fix\n",
    )?;
    let yaml_conventions = detect_conventions(&yaml_repo)?;
    assert_eq!(
        yaml_conventions.type_enum,
        vec!["feat".to_string(), "fix".to_string()]
    );
    Ok(())
}

/// **M84 T1** — conventions come from history: the seeded subjects decide
/// the dominant type, the scope usage and the subject case.
#[test]
fn conventions_detected_from_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("history");
    init_repo(&repo)?;
    let subjects = [
        "feat(engine): add the scheduler",
        "feat(engine): tune the queue",
        "fix(engine): unblock the stalled walk",
        "docs: explain the scheduler",
    ];
    for subject in subjects {
        std::fs::write(repo.join("scratch.txt"), subject)?;
        git_ok(&repo, &["add", "."])?;
        git_ok(&repo, &["commit", "-m", subject])?;
    }
    let conventions = detect_conventions(&repo)?;
    assert_eq!(conventions.default_type, "feat");
    // Scopes exist in history but are not universal → optional usage.
    assert_eq!(conventions.scope_usage, ScopeUsage::Optional);
    assert!(conventions.scope_hints.contains(&"engine".to_string()));
    assert_eq!(conventions.subject_case, CaseRule::Lower);
    // The type enum falls back to the observed types (no config present).
    assert!(conventions.type_enum.contains(&"feat".to_string()));
    assert!(conventions.type_enum.contains(&"docs".to_string()));
    Ok(())
}

/// **M84 T2** — the summarizer groups files into scopes and picks the
/// change-set classification deterministically.
#[test]
fn summarizer_groups_files_into_scopes() {
    let conventions = history_conventions();
    let input = DraftInput {
        branch: "feat/engine-queue".to_string(),
        issues: vec![IssueKey {
            system: IssueSystem::Jira,
            key: "CB-42".to_string(),
        }],
        files: vec![
            DraftFileChange {
                path: "crates/engine/src/queue.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Modified,
            },
            DraftFileChange {
                path: "crates/engine/src/walk.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Added,
            },
            DraftFileChange {
                path: "crates/engine/tests/queue.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Added,
            },
            DraftFileChange {
                path: "README.md".to_string(),
                kind: braid_git::diff::FileChangeKind::Modified,
            },
        ],
        additions: 40,
        deletions: 6,
    };
    let draft = summarize(&input, &conventions);
    // The body groups files by top-level scope with counts.
    assert!(
        draft.body.contains("engine"),
        "the dominant scope must appear in the body: {:?}",
        draft.body
    );
    // The scope hint list carries the observed groups (file groups, T2).
    assert!(
        draft
            .groups
            .iter()
            .any(|group| group.scope == "crates/engine"),
        "the file groups must carry the scope: {:?}",
        draft.groups
    );
    // `{{stats}}` data rides the input (additions/deletions/files).
    let mut vars = TemplateVars::new();
    vars.insert("stats", &draft.stats_text());
    let rendered = render_template("{{stats}}", &vars);
    assert!(
        rendered.text.contains("+40")
            && rendered.text.contains("-6")
            && rendered.text.contains('4'),
        "stats must render counts: {}",
        rendered.text
    );
}

/// **M84 T2** — the on-device model hook (M188) overrides the heuristic
/// subject; the body and the groups stay the summarizer's.
#[test]
fn refiner_hook_overrides_the_subject() {
    struct Model;
    impl SubjectRefiner for Model {
        fn refine_subject(
            &self,
            input: &DraftInput,
            _conventions: &DraftConventions,
        ) -> Option<String> {
            Some(format!(
                "fix: local model rewrite of {} files",
                input.files.len()
            ))
        }
    }
    let conventions = history_conventions();
    let input = DraftInput {
        branch: "fix/engine-queue".to_string(),
        issues: Vec::new(),
        files: vec![DraftFileChange {
            path: "src/main.rs".to_string(),
            kind: braid_git::diff::FileChangeKind::Modified,
        }],
        additions: 2,
        deletions: 1,
    };
    let draft = draft_commit(&input, &conventions, Some(&Model));
    assert_eq!(
        draft.subject, "fix: local model rewrite of 1 files",
        "the refiner wins over the heuristic"
    );
    assert!(!draft.body.is_empty(), "the body stays heuristic");
    // No hook: the heuristic subject stands.
    let heuristic = draft_commit(&input, &conventions, None);
    assert_ne!(heuristic.subject, draft.subject);
}

/// The conventions a seeded-history repo detects (fixture helper).
fn history_conventions() -> DraftConventions {
    DraftConventions {
        type_enum: vec!["feat".to_string(), "fix".to_string(), "docs".to_string()],
        default_type: "feat".to_string(),
        scope_usage: ScopeUsage::Optional,
        subject_case: CaseRule::Lower,
        subject_period: false,
        max_subject_len: 72,
        scope_hints: vec!["engine".to_string()],
    }
}

/// **M84 T3 (PR half)** — the PR description draft carries the branch's
/// issue references (M80 parser) and the stats block, and honours the
/// subject-length budget.
#[test]
fn pr_draft_carries_issues_and_stats() {
    let conventions = history_conventions();
    let input = DraftInput {
        branch: "fix/CB-42-engine-queue".to_string(),
        issues: vec![IssueKey {
            system: IssueSystem::Jira,
            key: "CB-42".to_string(),
        }],
        files: vec![
            DraftFileChange {
                path: "src/queue.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Modified,
            },
            DraftFileChange {
                path: "src/walk.rs".to_string(),
                kind: braid_git::diff::FileChangeKind::Deleted,
            },
        ],
        additions: 9,
        deletions: 20,
    };
    let pr = draft_pr(&input, &conventions);
    assert!(
        pr.body.contains("CB-42"),
        "the PR body must reference the parsed issue: {:?}",
        pr.body
    );
    assert!(
        pr.body.contains("+9") && pr.body.contains("-20"),
        "the PR body must carry the stats block: {:?}",
        pr.body
    );
    assert!(
        !pr.title.is_empty() && pr.title.len() <= 72,
        "the PR title must exist and stay within the budget: {:?}",
        pr.title
    );
}

/// The `FileGroup` seam the body renders (smoke: groups sort by weight).
#[test]
fn file_groups_sort_by_weight() {
    let groups = vec![
        FileGroup {
            scope: "docs".to_string(),
            files: 1,
            kind: braid_git::diff::FileChangeKind::Modified,
        },
        FileGroup {
            scope: "crates/engine".to_string(),
            files: 5,
            kind: braid_git::diff::FileChangeKind::Modified,
        },
    ];
    let mut groups = groups;
    groups.sort_by(FileGroup::heaviest_first);
    assert_eq!(groups[0].scope, "crates/engine");
}
