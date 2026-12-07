//! Example: match browser tabs to local repositories with `braid-model`.
//!
//! Run with `cargo run -p braid-model --example match_demo`.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_model::match_tab_to_repo;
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
    };
    let matched = match_tab_to_repo(&tab, &repos, &HashMap::new());
    println!(
        "tab 42 matched to: {:?}",
        matched.unwrap_or_else(|| "(none)".into())
    );
}
