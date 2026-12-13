//! M86 example (`docs/milestones/M86.md`): monorepo awareness. Builds a
//! realistic pnpm-style monorepo in a temp directory, runs the real
//! detection (T1), prints the sub-project entities with their test
//! commands (T2) and shows the bridge into the matcher's package intel
//! (A1: "Matching uses package names; sessions bind to sub-projects with
//! explanations"). Run with
//! `cargo run -p braid-git --example monorepo_demo`.

use braid_git::monorepo::{detect_workspaces, repo_intel, sub_project_payloads};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_v2;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Creates a pnpm-style monorepo: root manifest, three packages (one
/// with a test script), one app.
fn build_monorepo(root: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(root)?;
    fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\n  - apps/*\n",
    )?;
    for (name, test) in [
        ("@shop/cart", "vitest run"),
        ("@shop/ledger", "jest"),
        ("@shop/shared", ""),
    ] {
        let package = root
            .join("packages")
            .join(name.trim_start_matches("@shop/"));
        fs::create_dir_all(&package)?;
        let scripts = if test.is_empty() {
            "{}".to_string()
        } else {
            format!(r#"{{"test":"{test}"}}"#)
        };
        fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"{name}","scripts":{scripts}}}"#),
        )?;
    }
    let web = root.join("apps/web");
    fs::create_dir_all(&web)?;
    fs::write(
        web.join("package.json"),
        r#"{"name":"@shop/web","scripts":{"test":"playwright test"}}"#,
    )?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("== M86 monorepo awareness demo ==");

    let repo_dir = tempfile::tempdir()?;
    build_monorepo(repo_dir.path())?;

    // T1: detection over the real tree.
    let report = detect_workspaces(repo_dir.path());
    println!(
        "root family: {:?}",
        report
            .root_kind
            .map_or("single-package (no monorepo)".to_string(), |kind| kind
                .as_str()
                .to_string())
    );

    // T2: the sub-project entities with their test commands.
    let payloads = sub_project_payloads(&report);
    println!("\ndetected sub-projects ({}):", payloads.len());
    for sub in &payloads {
        println!(
            "  {:<22} path: {:<18} kind: {:<5} test: {}",
            sub.name,
            sub.path,
            sub.kind,
            sub.test_cmd.clone().unwrap_or_else(|| "—".to_string())
        );
    }

    // A1: the intel bridge feeds the matcher — a session whose evidence
    // mentions a sub-project name binds to the monorepo with an
    // explanation.
    let intel = repo_intel("shopmonorepo", &report);
    let repos = vec![("shopmonorepo".to_string(), repo_dir.path().to_path_buf())];
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let recency = braid_model::RepoRecency::default();
    let ctx = braid_model::MatchContext::new(&repos, &inherited)
        .intel(&intel)
        .recency(&recency);
    let tab = TabContextPayload {
        browser: "chrome".into(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com/c/42".into(),
        title: "Fixing the @shop/ledger totals".into(),
        context_snippet: "working in packages/ledger on the ledger math".into(),
        status: AgentStatus::Working,
        is_focused: true,
        window_bounds: None,
        updated_at_ms: 100,
        adapter_health: None,
        task: None,
        tty: None,
        branch: Some("feat/LEDGER-88-totals".into()),
        conversation_id: None,
        remote_host: None,
    };
    let decision = match_tab_v2(&tab, &ctx);
    println!("\nmatch decision for the ledger session:");
    match decision {
        braid_model::MatchDecision::Bind(outcome) => {
            println!(
                "  bound to {} (confidence {:.2})",
                outcome.repo, outcome.confidence
            );
            for reason in &outcome.reasons {
                println!("  why: {reason}");
            }
        }
        braid_model::MatchDecision::Ambiguous(candidates) => {
            println!("  ambiguous: {candidates:?}");
        }
        braid_model::MatchDecision::Unassigned => {
            println!("  unassigned (below θ)");
        }
    }

    // INV-11 sanity: detection is total on garbage.
    let hostile = tempfile::tempdir()?;
    fs::write(hostile.path().join("pnpm-workspace.yaml"), "\t::not-yaml [")?;
    let report = detect_workspaces(hostile.path());
    println!(
        "\nhostile manifest -> {} sub-projects (degraded, never panicked)",
        report.sub_projects.len()
    );
    Ok(())
}
