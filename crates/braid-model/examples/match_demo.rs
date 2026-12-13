//! Example: match browser tabs to local repositories with `braid-model`.
//!
//! Run with `cargo run -p braid-model --example match_demo`.
//!
//! The M69 engine (`docs/milestones/M69.md` T2) reports the decision
//! shape — repo, confidence, reasons and alternatives — so this demo
//! prints both the legacy one-line answer and the explanation the
//! dashboard rides.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_to_repo;
use braid_model::match_v2::{MatchContext, RepoRecency, match_tab_v2};
use std::collections::HashMap;

fn main() {
    let repos = vec![
        (
            "guiwright".to_string(),
            std::path::PathBuf::from("/repos/guiwright"),
        ),
        ("cli".to_string(), std::path::PathBuf::from("/repos/cli")),
    ];
    let tab = TabContextPayload {
        browser: "brave".into(),
        window_id: 3,
        tab_id: 42,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai/c/task-123".into(),
        title: "Build guiwright CLI".into(),
        context_snippet: "Path: /Users/dev/repos/guiwright".into(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };
    // Recency: guiwright was active an hour ago (the decay bump, T1).
    let now = 1_760_000_000_000_u64;
    let recency = RepoRecency {
        now_ms: now,
        last_activity_ms: [("guiwright".to_string(), now - 3_600_000)]
            .into_iter()
            .collect(),
    };
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();
    let ctx = MatchContext::new(&repos, &inherited).recency(&recency);

    let matched = match_tab_to_repo(&tab, &repos, &inherited);
    println!(
        "tab 42 matched to: {:?}",
        matched.unwrap_or_else(|| "(none)".into())
    );

    // The M69 decision: confidence, reasons and the runner-up alternatives
    // (A2: the dashboard "Why is this here?" data).
    match match_tab_v2(&tab, &ctx) {
        braid_model::MatchDecision::Bind(outcome) => {
            println!(
                "bound {} at confidence {:.2}",
                outcome.repo, outcome.confidence
            );
            for reason in &outcome.reasons {
                println!("  because: {reason}");
            }
            for alternative in &outcome.alternatives {
                println!(
                    "  alternative {} at {:.2}",
                    alternative.repo, alternative.confidence
                );
            }
        }
        braid_model::MatchDecision::Ambiguous(candidates) => {
            println!("ambiguous — pick a repo:");
            for candidate in &candidates {
                println!("  {} at {:.2}", candidate.repo, candidate.confidence);
            }
        }
        braid_model::MatchDecision::Unassigned => {
            println!("unassigned — pick a repo");
        }
    }
}
