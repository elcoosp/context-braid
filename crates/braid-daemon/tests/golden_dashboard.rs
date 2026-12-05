//! M24 T1/A1 — golden (insta snapshot) tests for the dashboard composition
//! (`docs/milestones/M24.md`): the composed `assemble_dashboard` output for
//! a fixed fixture is pinned byte-for-byte, so composition regressions are
//! caught without hand-maintained assertions.
//!
//! Plan acceptance criterion context (M24 T1): "golden/snapshot testing
//! (`insta`) for dashboards and notifications".

use braid_daemon::state::{DashboardInputs, assemble_dashboard};
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_platform::FakePlatform;
use std::sync::Arc;

fn tab(url: &str, title: &str, at_ms: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "chromium".to_string(),
        window_id: 1,
        tab_id: i64::try_from(title.len()).unwrap_or(1),
        opener_tab_id: None,
        incognito: false,
        url: url.to_string(),
        title: title.to_string(),
        context_snippet: String::new(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: at_ms,
        adapter_health: None,
    }
}

/// A fixed fixture: three repos (matched tab / editor-window only / no
/// evidence), two browsers, one muted repo. The golden pins the full
/// composition semantics in one place.
fn fixture_inputs(platform: &FakePlatform, repo_root: &std::path::Path) -> DashboardInputs {
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = repo_root.to_string_lossy().into_owned();
    config.repos.ignore = Vec::new();
    platform.clock.set_millis(1_700_000_000_000);
    DashboardInputs {
        config,
        repos_root: repo_root.to_path_buf(),
        tabs: vec![
            tab(
                "https://chat.example.com/c/alpha-session?q=1",
                "alpha session chat",
                1_000,
            ),
            tab(
                "https://chat.example.com/c/alpha-session?q=2",
                "alpha second turn",
                2_000,
            ),
            tab(
                "https://gemini.example.com/c/bravo",
                "bravo on gemini",
                3_000,
            ),
        ],
        history: std::collections::HashMap::new(),
        editor_favorite: "cursor".to_string(),
        muted_until_ms: [("bravo".to_string(), 1_700_000_060_000_u64)]
            .into_iter()
            .collect(),
        now_millis: 1_700_000_000_000,
        platform: platform.handles(),
        scanner: Arc::new(braid_model::scan_repos),
    }
}

/// The dashboard composition golden (M24 T1): sorted repos, tab grouping by
/// match, muted windows, and repos without evidence filtered out — all
/// pinned by the snapshot.
#[test]
fn dashboard_composition_matches_the_golden() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "braid-m24-golden-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    for name in ["alpha-session", "bravo", "unreferenced"] {
        std::fs::create_dir_all(root.join(name).join(".git"))?;
    }
    let platform = FakePlatform::new();
    let inputs = fixture_inputs(&platform, &root);
    let (projects, learned) = assemble_dashboard(inputs)?;

    // The snapshot content: the JSON projection of the composed dashboard
    // plus the learned tab→repo matches.
    // The snapshot must be machine-independent: the composition under test
    // is structure, not the throwaway temp path, so the per-run root is
    // normalized to a fixed placeholder before serialization.
    let root_text = root.to_string_lossy().to_string();
    let normalized = serde_json::json!({
        "projects": projects,
        "learned_matches": learned,
    })
    .to_string()
    .replace(&root_text, "<temp-repo-root>");
    let golden: serde_json::Value = serde_json::from_str(&normalized)?;
    insta::assert_json_snapshot!("dashboard-composition", golden);

    // Composition invariants the golden pins implicitly, stated explicitly
    // for reviewers:
    let names: Vec<&str> = projects.iter().map(|p| p.repo_name.as_str()).collect();
    assert!(
        !names.contains(&"unreferenced"),
        "no evidence → filtered out"
    );
    assert!(
        names.contains(&"alpha-session"),
        "matched tabs surface the repo"
    );
    let bravo = projects
        .iter()
        .find(|p| p.repo_name == "bravo")
        .ok_or_else(|| anyhow::anyhow!("a matched tab surfaces the repo even when muted"))?;
    assert_eq!(
        bravo.muted_until_ms, 1_700_000_060_000_u64,
        "the mute window travels with the project"
    );
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
