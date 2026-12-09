//! M84 demo (`docs/milestones/M84.md`): a real temporary repository runs
//! the drafting seam end to end — conventions detected from history and a
//! commitlint config, the summarizer's file groups, the template
//! variables, the PR draft and the on-device refiner hook (A2: nothing
//! here touches the network).
//!
//! Run: `cargo run -p braid-git --example commit_draft_demo`

use braid_git::draft::{
    DraftFileChange, DraftInput, SubjectRefiner, TemplateVars, detect_conventions, draft_commit,
    draft_pr, render_template, working_changes,
};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "chore: seed"],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(dir).output()?;
        ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// Commits everything in `dir` (the workspace fixture pattern).
fn commit_all(dir: &Path, message: &str) -> Result<()> {
    let out = Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()?;
    ensure!(
        out.status.success(),
        "git add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new("git")
        .args(["commit", "-m", message])
        .current_dir(dir)
        .output()?;
    ensure!(
        out.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// The purely local refiner the demo wires in (A2: nothing dials out).
struct LocalModel;

impl SubjectRefiner for LocalModel {
    fn refine_subject(
        &self,
        input: &braid_git::draft::DraftInput,
        _conventions: &braid_git::draft::DraftConventions,
    ) -> Option<String> {
        Some(format!(
            "feat(engine): wire the queue for {} staged files",
            input.files.len()
        ))
    }
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    init_repo(&repo)?;

    // The repo's style: conventional commits with one dominant scope.
    std::fs::write(
        repo.join(".commitlintrc.json"),
        "{\"rules\":{\"type-enum\":[2,\"always\",[\"feat\",\"fix\",\"chore\"]]}}\n",
    )?;
    for index in 0..4_u32 {
        std::fs::write(
            repo.join(format!("engine_{index}.rs")),
            format!("{index}\n"),
        )?;
        commit_all(&repo, &format!("feat(engine): extend module {index}"))?;
    }

    // T1: conventions detected from the config and the history.
    let conventions = detect_conventions(&repo)?;
    println!(
        "conventions type-enum={:?} default={} scopes={:?} case={:?}",
        conventions.type_enum,
        conventions.default_type,
        conventions.scope_hints,
        conventions.subject_case
    );

    // T3: the staged/working change set ("what am I about to commit").
    let nested = repo.join("src");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(nested.join("queue.rs"), "pub fn run() {}\n")?;
    std::fs::write(repo.join("engine_new.rs"), "new\n")?;
    let input = working_changes(&repo)?;
    println!(
        "working    branch={} files={}",
        input.branch,
        input.files.len()
    );

    // T2: the heuristic summarizer (subject in the detected style).
    let draft = draft_commit(&input, &conventions, None);
    println!("commit     {}", draft.subject);
    for line in draft.body.lines() {
        println!("  {line}");
    }

    // T2: the on-device refiner hook stays purely local (A2).
    let refined = draft_commit(&input, &conventions, Some(&LocalModel));
    println!("refined    {}", refined.subject);

    // T1: the template engine renders the named variables.
    let mut vars = TemplateVars::new();
    vars.insert("branch", &input.branch);
    vars.insert("issue", "CB-42");
    vars.insert("stats", &draft.stats_text());
    let rendered = render_template(
        "{{type}}: {{subject}}\nRefs {{issue}} on {{branch}} ({{stats}})",
        &vars,
    );
    println!("template   unresolved={:?}", rendered.unresolved);

    // T3: the PR draft carries the parsed branch issue + stats.
    let pr_input = DraftInput {
        branch: "feat/engine-CB-42".to_string(),
        issues: braid_model::issues::parse_issue_keys(
            "feat/engine-CB-42",
            &braid_model::issues::IssueLinkConfig::default(),
        ),
        files: vec![DraftFileChange {
            path: "src/queue.rs".to_string(),
            kind: braid_git::diff::FileChangeKind::Added,
        }],
        additions: 12,
        deletions: 2,
    };
    let pr = draft_pr(&pr_input, &conventions);
    println!("pr         {}", pr.title);
    Ok(())
}
