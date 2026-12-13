//! Timing benchmark for the tab-to-repo matching engine (`docs/milestones/M1.md`
//! keeps the workspace honest about pure-Rust hot paths; budget enforcement
//! arrives with M27). Runs with `cargo bench -p braid-model` or
//! `cargo test -p braid-model --benches` (harness-free, prints one line).

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_to_repo;
use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

fn synthetic_tab(idx: usize) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: i64::try_from(idx % 7).unwrap_or(0),
        tab_id: i64::try_from(idx).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/task-{idx}"),
        title: format!("Build repo-{} — implement matching", idx % 50),
        context_snippet: format!("Path: /Users/dev/repos/repo-{} diff applied", idx % 50),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn main() {
    let repos: Vec<(String, std::path::PathBuf)> = (0..50)
        .map(|i| {
            (
                format!("repo-{i}"),
                std::path::PathBuf::from(format!("/repos/repo-{i}")),
            )
        })
        .collect();
    let tabs: Vec<TabContextPayload> = (0..200).map(synthetic_tab).collect();
    let inherited: HashMap<(String, i64, i64), String> = HashMap::new();

    let rounds = 40;
    let started = Instant::now();
    let mut matched = 0usize;
    for _ in 0..rounds {
        for tab in &tabs {
            if black_box(match_tab_to_repo(tab, &repos, &inherited)).is_some() {
                matched += 1;
            }
        }
    }
    let elapsed = started.elapsed();
    let ops = u64::try_from(rounds * tabs.len()).unwrap_or(u64::MAX);
    let per_call_ns = elapsed.as_nanos() / u128::from(ops.max(1));
    println!(
        "match_tab_to_repo: {ops} calls in {elapsed:?} (~{per_call_ns} ns/call, {matched} matched)"
    );
}
