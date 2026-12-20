//! M190 demo (`docs/milestones/M190.md`): drives the vocabulary-
//! embedding signal end-to-end — two fake repositories with README
//! vocabularies, the opt-in flip, and the weak topical channel lifting a
//! purpose-described conversation onto the right repository while the
//! default-off pass stays with the M69 baseline.
//!
//! ```sh
//! cargo run -p braid-daemon --example match_embedding_demo
//! ```

use braid_daemon::match_embedding::MatchEmbeddingIndex;
use braid_daemon::state::DashboardInputs;
use braid_model::match_v2::MatchDecision;
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::sync::Arc;

/// A minimal repository with a README vocabulary (T1: "README/package/
/// commit vocabulary").
fn fake_repo(root: &std::path::Path, name: &str, readme: &str) -> anyhow::Result<PathBuf> {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("README.md"), readme)?;
    Ok(repo)
}

fn purpose_tab() -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com/c/planning".into(),
        title: "planning discussion".into(),
        context_snippet: "we should extend invoices for payments ledger reconciliation work here"
            .into(),
        status: braid_model::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn inputs(
    root: &std::path::Path,
    repos: Vec<(String, PathBuf)>,
    index: Arc<MatchEmbeddingIndex>,
) -> DashboardInputs {
    let mut config = BraidConfig::default();
    config.repos.root_dir = root.to_string_lossy().into_owned();
    DashboardInputs {
        config,
        repos_root: root.to_path_buf(),
        roots: Vec::new(),
        pinned: Vec::new(),
        tabs: vec![purpose_tab()],
        history: std::collections::HashMap::new(),
        recency: braid_model::RepoRecency::default(),
        editor_favorite: String::new(),
        muted_until_ms: std::collections::HashMap::new(),
        receipts_last_visit: std::collections::HashMap::new(),
        project_directory: braid_model::projects::ProjectDirectory::new(),
        corrections: braid_model::corrections::CorrectionLayer::new(),
        learned_aliases: braid_model::corrections::LearnedAliases::new(),
        match_embeddings: index,
        // M182: the demo keeps the pre-M182 behaviour (no detection input).
        ci_loop: None,
        now_millis: 0,
        platform: FakePlatform::new().handles(),
        discovery: {
            let discovery: braid_daemon::state::RepoDiscovery =
                Arc::new(move |_roots, _pinned, _auto| Ok(repos.clone()));
            discovery
        },
        auto: None,
    }
}

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let invoices = fake_repo(
        dir.path(),
        "invoices",
        "invoice billing ledger payments reconciliation vat tax currency invoicing",
    )?;
    let trailmaps = fake_repo(
        dir.path(),
        "trailmaps",
        "hiking trails gps waypoints elevation offline maps routing",
    )?;
    let repos = vec![
        ("invoices".to_string(), invoices),
        ("trailmaps".to_string(), trailmaps),
    ];

    println!("M190 embedding signal for matching\n");

    // A1: the feature stays disabled by default — the assembly scores
    // exactly like the M69 baseline.
    let disabled = Arc::new(MatchEmbeddingIndex::new());
    let (projects, _) = braid_daemon::state::assemble_dashboard(inputs(
        dir.path(),
        repos.clone(),
        Arc::clone(&disabled),
    ))?;
    let bound_off = projects
        .iter()
        .any(|ws| ws.repo_name == "invoices" && !ws.match_details.is_empty());
    println!(
        "opt-in off  → sub-θ snippet mention only: {}",
        if bound_off {
            "bound (unexpected)"
        } else {
            "unassigned (M69 baseline)"
        }
    );

    // T3: the opt-in flip — the index folds the README vocabulary and the
    // assembly attaches the weak topical channel.
    disabled.set_enabled(true);
    let (projects, _) =
        braid_daemon::state::assemble_dashboard(inputs(dir.path(), repos, disabled))?;
    let workspace = projects
        .iter()
        .find(|ws| ws.repo_name == "invoices")
        .ok_or_else(|| anyhow::anyhow!("the invoices workspace is present"))?;
    match workspace.match_details.first() {
        Some(detail) => {
            println!(
                "opt-in on  → bound {} (confidence {:.2})",
                detail.repo, detail.confidence
            );
            for reason in &detail.reasons {
                println!("             why: {reason}");
            }
        }
        None => println!("opt-in on  → still unassigned (the bump stayed below θ)"),
    }

    // T1: the explanation names the shared vocabulary topic.
    let mut embeddings = braid_model::match_embedding::RepoEmbeddings::new();
    embeddings.insert_repo_text(
        "invoices",
        "invoice billing ledger payments reconciliation vat tax currency invoicing",
    );
    embeddings.finalize();
    if let Some(hit) = embeddings.similarity("invoices", "reconcile customer payments statements") {
        println!(
            "\nsimilarity(invoices, evidence) = {:.2} → \"{}\"",
            hit.score,
            hit.reason()
        );
    }
    let _ = MatchDecision::Unassigned; // the engine's decision shape
    Ok(())
}
