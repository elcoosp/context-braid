//! M66 T1 (`docs/milestones/M66.md`) — the daemon wire-up of the
//! auto-detection sources: the registry's discovery inputs carry the
//! config-shaped auto inputs, and the dashboard assembly merges
//! auto-detected candidates into one discovery pass.
//!
//! Pins the plan's acceptance criterion:
//! > **A1.** A new user can add a root from the UI/CLI and see repos
//! > immediately; non-repo folders are never listed.
//!
//! — with no root configured, the shell-history and editor sources make the
//! cockpit show the repositories immediately.

use braid_daemon::catalogue::{config_roots, discovery_inputs_from};
use braid_daemon::state::{DashboardInputs, assemble_dashboard};
use braid_git::auto_detect::AutoDetectInputs;
use braid_git::discovery::RepoRoot;
use braid_model::AgentStatus;
use braid_model::BraidConfig;
use braid_model::domain::TabContextPayload;
use braid_platform::FakePlatform;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tempfile::TempDir;

/// Creates a non-bare git repository with one commit at `repo_dir`.
fn init_temp_git_repo(repo_dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(repo_dir)?;
    let out = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(repo_dir)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// The registry-facing mapping: an enabled section yields `Some(inputs)`
/// carrying the per-source flags and the daemon's home; a disabled section
/// yields `None` so no source is ever read.
#[test]
fn discovery_inputs_from_maps_the_config_section() -> anyhow::Result<()> {
    let home = TempDir::new()?;
    let mut config = BraidConfig::default();
    config.repos.roots = vec!["~/Documents/Repos".to_string()];

    let inputs = discovery_inputs_from(&config, home.path());
    let auto = inputs
        .auto
        .as_ref()
        .expect("the default config enables auto-detection");
    assert!(
        auto.editors && auto.shell_history,
        "both sources default on"
    );
    assert_eq!(
        roots_of(&inputs),
        config_roots(&config),
        "the roots ride unchanged"
    );

    config.repos.auto_detect.enabled = false;
    let inputs = discovery_inputs_from(&config, home.path());
    assert!(
        inputs.auto.is_none(),
        "a disabled section must carry no auto inputs at all"
    );
    Ok(())
}

fn roots_of(inputs: &braid_daemon::catalogue::DiscoveryInputs) -> &[RepoRoot] {
    &inputs.roots
}

/// The dashboard assembly runs the auto sources inside its blocking pass:
/// with **no configured roots**, a repository named only by the shell
/// history still appears in the cockpit projects (A1 immediacy), and a
/// plain directory never does.
#[test]
fn the_dashboard_assembly_includes_auto_detected_repos() -> anyhow::Result<()> {
    let home = TempDir::new()?;
    let auto_repo = home.path().join("w").join("history-only");
    init_temp_git_repo(&auto_repo)?;
    let plain = home.path().join("w").join("notes");
    fs::create_dir_all(&plain)?;
    fs::write(
        home.path().join(".zsh_history"),
        ": 1700000000:0;cd ~/w/history-only\ncd ~/w/notes\n",
    )?;

    let platform = FakePlatform::new();
    let mut config = BraidConfig::default();
    // The cockpit is a brand-new install: no roots, no pins.
    config.repos.root_dir = home
        .path()
        .join("empty-root")
        .to_string_lossy()
        .into_owned();
    config.repos.ignore = Vec::new();

    let inputs = DashboardInputs {
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: Arc::new(braid_daemon::match_embedding::MatchEmbeddingIndex::new()),
        ci_loop: None,
        config,
        repos_root: home.path().join("empty-root"),
        receipts_last_visit: HashMap::new(),
        tabs: vec![TabContextPayload {
            browser: "chromium".to_string(),
            window_id: 1,
            tab_id: 1,
            opener_tab_id: None,
            incognito: false,
            url: "https://chat.example.com/c/history-only?q=1".to_string(),
            title: "history-only session chat".to_string(),
            context_snippet: String::new(),
            status: AgentStatus::Working,
            is_focused: false,
            window_bounds: None,
            updated_at_ms: 1_700_000_000_000,
            adapter_health: None,
            task: None,
            tty: None,
            branch: None,
            conversation_id: None,
            remote_host: None,
        }],
        history: HashMap::new(),
        recency: braid_model::RepoRecency::default(),
        editor_favorite: "cursor".to_string(),
        muted_until_ms: HashMap::new(),
        now_millis: 1_700_000_000_000,
        platform: platform.handles(),
        roots: Vec::new(),
        pinned: Vec::new(),
        discovery: Arc::new(braid_daemon::catalogue::discover_pairs),
        auto: Some(AutoDetectInputs::new(home.path())),
    };

    let (projects, _learned) = assemble_dashboard(inputs)?;
    assert!(
        projects
            .iter()
            .any(|project| project.repo_name == "history-only"),
        "the shell-history repo must surface in the cockpit: {:?}",
        projects
            .iter()
            .map(|project| &project.repo_name)
            .collect::<Vec<_>>()
    );
    assert!(
        !projects.iter().any(|project| project.repo_name == "notes"),
        "a plain directory must never surface: {:?}",
        projects
            .iter()
            .map(|project| &project.repo_name)
            .collect::<Vec<_>>()
    );
    Ok(())
}

/// The production seam keeps its shape: `discover_pairs` stays the
/// `RepoDiscovery` impl the dashboard consumes, now taking the auto
/// candidates as a third input (empty candidates = the old behaviour).
#[test]
fn the_production_seam_merges_auto_candidates() -> anyhow::Result<()> {
    let home = TempDir::new()?;
    let repo = home.path().join("w").join("from-history");
    init_temp_git_repo(&repo)?;
    fs::write(
        home.path().join(".zsh_history"),
        ": 1700000000:0;cd ~/w/from-history\n",
    )?;

    let empty: [RepoRoot; 0] = [];
    let plain = braid_daemon::catalogue::discover_pairs(&empty, &[], &[])
        .expect("plain discovery succeeds");
    assert!(plain.is_empty(), "no candidates means no repos: {plain:?}");

    let merged = braid_daemon::catalogue::discover_pairs(
        &empty,
        &[],
        &braid_git::auto_detect::candidate_paths(&AutoDetectInputs::new(home.path())),
    )
    .expect("merged discovery succeeds");
    assert!(
        merged.iter().any(|(name, _)| name == "from-history"),
        "the auto candidate must surface through the production seam: {merged:?}"
    );
    Ok(())
}
