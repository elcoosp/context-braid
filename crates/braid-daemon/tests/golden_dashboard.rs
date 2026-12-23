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
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// A fixed fixture: three repos (matched tab / editor-window only / no
/// evidence), two browsers, one muted repo. The golden pins the full
/// composition semantics in one place.
fn fixture_inputs(platform: &FakePlatform, repo_root: &std::path::Path) -> DashboardInputs {
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = repo_root.to_string_lossy().into_owned();
    config.repos.ignore = Vec::new();
    let roots = braid_daemon::catalogue::config_roots(&config);
    platform.clock.set_millis(1_700_000_000_000);
    DashboardInputs {
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: std::sync::Arc::new(
            braid_daemon::match_embedding::MatchEmbeddingIndex::new(),
        ),
        // M182: these tests keep the pre-M182 behaviour (no detection input).
        ci_loop: None,
        config,
        repos_root: repo_root.to_path_buf(),
        receipts_last_visit: std::collections::HashMap::new(),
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

        recency: braid_model::RepoRecency::default(),
        editor_favorite: "cursor".to_string(),
        muted_until_ms: [("bravo".to_string(), 1_700_000_060_000_u64)]
            .into_iter()
            .collect(),
        now_millis: 1_700_000_000_000,
        platform: platform.handles(),
        roots,
        pinned: Vec::new(),
        discovery: Arc::new(braid_daemon::catalogue::discover_pairs),
        auto: None,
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
        let repo_dir = root.join(name);
        std::fs::create_dir_all(&repo_dir)?;
        gix::init(&repo_dir)?;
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
    // M66: the fixtures are real git repositories now, so the content-
    // addressed sparkline charts render; the chart path embeds the repo path
    // hash and the per-user cache prefix, so the golden pins only its
    // presence (INV-02 content addressing is pinned by the chart_png tests).
    let normalized = serde_json::json!({
        "projects": projects,
        "learned_matches": learned,
    })
    .to_string()
    .replace(&root_text, "<temp-repo-root>");
    let mut golden: serde_json::Value = serde_json::from_str(&normalized)?;
    if let Some(projects) = golden
        .get_mut("projects")
        .and_then(serde_json::Value::as_array_mut)
    {
        for project in projects {
            // M104 T2: the dark variant normalizes exactly like the light
            // one — the golden pins the presence of the appearance-aware
            // charts, not the per-user cache paths.
            for field in ["sparkline_png_path", "sparkline_png_path_dark"] {
                let rendered = project
                    .get(field)
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|p| !p.is_empty());
                if let Some(slot) = project.get_mut(field) {
                    *slot = serde_json::Value::from(if rendered { "<chart>" } else { "" });
                }
            }
        }
    }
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
