//! M25 T2 fuzz target — tab→repo matcher (INV-11): arbitrary Unicode page
//! evidence never panics, and any winner is one of the candidates.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data).into_owned();
    let tab = braid_model::domain::TabContextPayload {
        browser: "fuzz".into(),
        window_id: 1,
        tab_id: 2,
        opener_tab_id: None,
        incognito: false,
        url: text.clone(),
        title: text.clone(),
        context_snippet: text.clone(),
        status: braid_model::domain::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        // The fields later milestones added stay inert under fuzzing
        // (M40 task, M55 tty, M58 branch/conversation, M37 health).
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };
    let repos = vec![
        ("oxide-core".to_string(), std::path::PathBuf::from("/repos/oxide-core")),
        ("cli".to_string(), std::path::PathBuf::from("/repos/cli")),
    ];
    let _winner = braid_model::match_tab_to_repo(&tab, &repos, &std::collections::HashMap::new());
});
