//! The M70 corrections + local-learning walkthrough (`docs/milestones/M70.md`):
//! the user corrects a match ("Pin this conversation to repo X"), the
//! correction survives a daemon restart (A1), the live title feeds the
//! product-name alias (T2) and the whole learning state round-trips
//! through the local export document (T3/A3 — nothing leaves the device).
//! Run with: `cargo run -p braid-daemon --example learning_demo`.

use braid_daemon::Daemon;
use braid_model::corrections::CorrectionAction;
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;
use tokio::sync::broadcast;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(64);

    // --- Daemon generation 1: sync a live conversation, then correct it ---
    let fake1 = FakePlatform::new();
    fake1.clock.set_millis(1_000_000);
    let daemon1 = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx.clone(),
        fake1.handles(),
        Arc::clone(&store),
    )
    .await?;
    daemon1
        .registry
        .sync_tabs(
            vec![TabContextPayload {
                browser: "brave".into(),
                window_id: 1,
                tab_id: 7,
                opener_tab_id: None,
                incognito: false,
                url: "https://chat.example.com/c/77".into(),
                title: "Billflow monthly export failed".into(),
                context_snippet: String::new(),
                status: braid_model::AgentStatus::Working,
                is_focused: false,
                window_bounds: None,
                updated_at_ms: 1_000_000,
                adapter_health: None,
                task: None,
                tty: None,
                branch: None,
                conversation_id: None,
                remote_host: None,
            }],
            "default".into(),
        )
        .await?;

    let applied = daemon1
        .registry
        .correction_set(
            "brave",
            "https://chat.example.com/c/77",
            CorrectionAction::Pin {
                repo: "billflow-api".into(),
            },
        )
        .await?;
    println!(
        "pin applied; the live title fed {0} product alias(es) (T2)",
        applied.learned_aliases
    );
    let list = daemon1.registry.learning_list().await?;
    println!(
        "settings: {} correction(s), {} learned alias/aliases",
        list.corrections.len(),
        list.aliases.len()
    );
    for alias in &list.aliases {
        println!(
            "  alias '{alias}' -> {} (weight {weight:.2})",
            alias.repo,
            alias = alias.alias,
            weight = alias.weight
        );
    }
    daemon1.shutdown().await?;

    // --- Daemon generation 2: the correction survives the restart (A1) ---
    let fake2 = FakePlatform::new();
    fake2.clock.set_millis(1_100_000);
    let daemon2 = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake2.handles(),
        Arc::clone(&store),
    )
    .await?;
    let list = daemon2.registry.learning_list().await?;
    println!(
        "after restart: {} correction(s), {} alias/aliases (A1)",
        list.corrections.len(),
        list.aliases.len()
    );
    for correction in &list.corrections {
        println!(
            "  {} corrected: {:?} at ms {}",
            correction.key.conversation_id, correction.action, correction.updated_ms
        );
    }

    // T3/A3: the local export document — corrections + aliases + project
    // groups in one JSON file. Nothing here touches the network (INV-08).
    let document = daemon2.registry.learning_export().await?;
    println!("export document (local JSON, {} bytes):", document.len());
    println!("{document}");
    let imported = daemon2.registry.learning_import(&document).await?;
    println!(
        "re-import: {} correction(s), {} alias/aliases, {} project group(s)",
        imported.corrections, imported.aliases, imported.projects
    );
    daemon2.shutdown().await?;
    Ok(())
}
