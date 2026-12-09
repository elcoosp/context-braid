//! M84 (`docs/milestones/M84.md`): the drafting hot paths (INV-16) —
//! convention detection over a realistic 200-commit history and the
//! summarizer over a large file list (INV-13-capped), plus the template
//! render the CLI pays per invocation. A bench never panics (workspace
//! lints deny `expect`/`panic!`) and skips measurement silently if setup
//! fails.

use braid_git::draft::{
    DraftConventions, DraftFileChange, DraftInput, ScopeUsage, TemplateVars, detect_conventions,
    draft_commit, render_template, summarize,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::Path;
use std::process::Command;

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> bool {
    let run = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .is_ok_and(|out| out.status.success())
    };
    std::fs::create_dir_all(dir).is_ok()
        && run(&["init", "-b", "main"])
        && run(&["config", "user.email", "ci@contextbraid.dev"])
        && run(&["config", "user.name", "CI"])
}

/// Seeds `m84_history` with 200 realistic conventional subjects.
fn seed_history(dir: &Path) -> bool {
    let types = ["feat", "fix", "chore", "docs", "test", "refactor"];
    let scopes = ["engine", "store", "cli", ""];
    for index in 0..200_usize {
        let kind = types[index % types.len()];
        let scope = scopes[index % scopes.len()];
        let subject = if scope.is_empty() {
            format!("{kind}: update module {index} for the scheduled refresh")
        } else {
            format!("{kind}({scope}): update module {index} for the scheduled refresh")
        };
        std::fs::write(
            dir.join(format!("m84_bench_{index}.txt")),
            format!("{index}\n"),
        )
        .ok();
        let added = Command::new("git")
            .args(["add", "."])
            .current_dir(dir)
            .output()
            .is_ok_and(|out| out.status.success());
        let committed = Command::new("git")
            .args(["commit", "-m", &subject])
            .current_dir(dir)
            .output()
            .is_ok_and(|out| out.status.success());
        if !(added && committed) {
            return false;
        }
    }
    true
}

/// The INV-13-capped change set the summarizer benchmarks (500 files).
fn bench_input() -> DraftInput {
    let files: Vec<DraftFileChange> = (0..500_usize)
        .map(|index| {
            let path = if index % 5 == 0 {
                format!("crates/engine/src/mod_{index}.rs")
            } else if index % 5 == 1 {
                format!("crates/store/src/mod_{index}.rs")
            } else if index % 5 == 2 {
                format!("tests/mod_{index}.rs")
            } else if index % 5 == 3 {
                format!("docs/guide_{index}.md")
            } else {
                format!("src/leaf_{index}.rs")
            };
            DraftFileChange {
                path,
                kind: braid_git::diff::FileChangeKind::Modified,
            }
        })
        .collect();
    DraftInput {
        branch: "feat/engine-bench".to_string(),
        issues: Vec::new(),
        files,
        additions: 1_200,
        deletions: 340,
    }
}

fn bench_conventions() -> DraftConventions {
    DraftConventions {
        type_enum: [
            "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "test",
        ]
        .iter()
        .map(|t| (*t).to_string())
        .collect(),
        default_type: "feat".to_string(),
        scope_usage: ScopeUsage::Optional,
        subject_case: braid_git::draft::CaseRule::Lower,
        subject_period: false,
        max_subject_len: 72,
        scope_hints: vec!["engine".to_string(), "store".to_string()],
    }
}

fn bench_draft(c: &mut Criterion) {
    let Ok(tmp) = tempfile::tempdir() else {
        return;
    };
    if !init_repo(&tmp.path().join("m84_history")) {
        return;
    }
    let repo = tmp.path().join("m84_history");
    if !seed_history(&repo) {
        return;
    }
    let input = bench_input();
    let conventions = bench_conventions();
    c.bench_function("m84_summarize_500_files", |b| {
        b.iter(|| {
            let draft = summarize(&input, &conventions);
            !draft.subject.is_empty()
        });
    });
    c.bench_function("m84_detect_conventions_200_commits", |b| {
        b.iter(|| detect_conventions(&repo).is_ok());
    });
    let mut vars = TemplateVars::new();
    vars.insert("branch", "feat/engine-bench");
    vars.insert("issue", "CB-42");
    vars.insert("stats", "+1200/-340 across 500 files");
    vars.insert("type", "feat");
    vars.insert("scope", "engine");
    vars.insert("subject", "update the engine queue");
    c.bench_function("m84_render_template", |b| {
        b.iter(|| {
            let rendered = render_template(
                "{{type}}({{scope}}): {{subject}}\n\nRefs {{issue}} on {{branch}} ({{stats}})",
                &vars,
            );
            !rendered.text.is_empty()
        });
    });
    c.bench_function("m84_draft_commit_500_files", |b| {
        b.iter(|| {
            let draft = draft_commit(&input, &conventions, None);
            !draft.body.is_empty()
        });
    });
}

criterion_group!(benches, bench_draft);
criterion_main!(benches);
