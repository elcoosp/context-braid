//! M70 (`docs/milestones/M70.md`) — the corrections + local-learning daemon
//! seam: the durable restart persistence (A1), the alias feed from live
//! evidence (T2) and the settings export/import/reset (T3).
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M70.md`:
//! > **A1.** A corrected binding persists across browser/daemon restarts
//! > and applies to the same conversation URL.
//! > **A2.** After 5 corrections, replaying the labeled corpus shows
//! > improved precision for that user simulation.
//! > **A3.** No learned data leaves the device.
//!
//! A2's corpus replay lives in `braid-model/tests/learning_precision.rs`;
//! A3 is structural (the export is a local JSON document, INV-08) and is
//! pinned here by asserting the export round trips through the local file
//! format without any network type.

use braid_daemon::Daemon;
use braid_daemon::state::{DaemonState, DashboardInputs, RepoDiscovery};
use braid_model::corrections::{ConversationKey, CorrectionAction};
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

fn fake_discovery(repos: &[&str]) -> RepoDiscovery {
    let pairs: Vec<(String, PathBuf)> = repos
        .iter()
        .map(|name| ((*name).to_string(), PathBuf::from(format!("/code/{name}"))))
        .collect();
    Arc::new(move |_roots, _pinned, _auto| Ok(pairs.clone()))
}

fn conversation_tab(url: &str, title: &str, conversation_id: Option<&str>) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: url.into(),
        title: title.into(),
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: conversation_id.map(str::to_string),
        remote_host: None,
    }
}

fn state_with_store(push_tx: broadcast::Sender<String>) -> (DaemonState, Arc<InMemoryStore>) {
    let fake = FakePlatform::new();
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    let store: Arc<InMemoryStore> = Arc::new(InMemoryStore::new());
    st.store = Some(store.clone());
    (st, store)
}

/// M70 A1 — the full restart loop: correct a conversation in daemon
/// generation 1, flush the durable mirror, rehydrate generation 2 from the
/// same store, and the SAME conversation URL binds the pinned repo.
#[test]
fn a_correction_persists_across_a_restart_and_applies_to_the_same_url() {
    let (push_tx, _) = broadcast::channel(8);
    let (mut st, store) = state_with_store(push_tx);

    // The live tab the user corrects: evidence names nothing (untitled).
    let url = "https://chat.example.com/c/77";
    st.tabs.insert(
        braid_daemon::session::TabKey {
            browser: "brave".into(),
            profile: "default".into(),
            window_id: 1,
            tab_id: 7,
            session_epoch: 0,
        },
        (conversation_tab(url, "untitled thread", None), 1_000),
    );

    // T1: the user pins the conversation to invoice-api.
    let (correction, ops) = braid_daemon::commands::apply_correction(
        &mut st,
        "brave",
        url,
        CorrectionAction::Pin {
            repo: "invoice-api".into(),
        },
    )
    .expect("the pin applies");
    assert_eq!(
        correction.key,
        ConversationKey {
            platform: "brave".into(),
            conversation_id: url.into(),
        },
        "the correction keys on (platform, conversation_id), not the tab id"
    );
    assert!(
        ops.iter()
            .any(|op| matches!(op, braid_store::WriteOp::RememberCorrection { .. })),
        "the pin mirrors durably: {ops:?}"
    );
    assert_eq!(
        st.corrections.binding_for(&correction.key),
        Some("invoice-api"),
        "the live layer carries the pin immediately"
    );

    // Flush through the real store path (the effects executor's shape).
    st.store
        .as_ref()
        .expect("store")
        .write_batch(&ops)
        .expect("the mirror persists");

    // Generation 2: a fresh daemon state rehydrates from the same store.
    let fake = FakePlatform::new();
    let (push_tx2, _) = broadcast::channel(8);
    let mut st2 = DaemonState::new(BraidConfig::default(), push_tx2, fake.handles());
    st2.rehydrate_from_store(store.as_ref())
        .expect("rehydration succeeds");
    st2.store = Some(store);

    let key = ConversationKey::for_tab("brave", None, url);
    assert_eq!(
        st2.corrections.binding_for(&key),
        Some("invoice-api"),
        "A1: the corrected binding survives the restart"
    );

    // And it applies: the same conversation URL now binds invoice-api in
    // the assembled dashboard (no other evidence names anything).
    let mut inputs: DashboardInputs = st2.dashboard_inputs();
    inputs.discovery = fake_discovery(&["invoice-api", "notes-app-server"]);
    inputs.tabs = vec![conversation_tab(url, "untitled thread", None)];
    let (_, learned) = braid_daemon::state::assemble_dashboard(inputs).expect("assembly");
    assert!(
        learned.iter().any(|(_, _, _, repo)| repo == "invoice-api"),
        "the pinned conversation binds its repo after the restart: {learned:?}"
    );
}

/// M70 T2 — correcting from a live conversation feeds the product-name
/// alias (title token ↔ repo leaf prefix): the logistic update lands in
/// the live table and mirrors durably for the settings list.
#[test]
fn correcting_a_live_conversation_learns_the_product_alias() {
    let (push_tx, _) = broadcast::channel(8);
    let (mut st, store) = state_with_store(push_tx);
    let url = "https://chat.example.com/c/9";
    st.tabs.insert(
        braid_daemon::session::TabKey {
            browser: "brave".into(),
            profile: "default".into(),
            window_id: 1,
            tab_id: 9,
            session_epoch: 0,
        },
        (
            conversation_tab(url, "Billflow monthly export failed", None),
            1_000,
        ),
    );

    let (_correction, ops) = braid_daemon::commands::apply_correction(
        &mut st,
        "brave",
        url,
        CorrectionAction::Pin {
            repo: "billflow-api".into(),
        },
    )
    .expect("the pin applies");
    let entry = st
        .learned_aliases
        .lookup("billflow")
        .expect("the product token is learned from the live title");
    assert_eq!(entry.repo, "billflow-api");
    assert!(
        (entry.weight - 0.75).abs() < 1e-9,
        "one positive update moves 0.5 → 0.75, got {}",
        entry.weight
    );
    assert!(
        ops.iter()
            .any(|op| matches!(op, braid_store::WriteOp::RememberAlias { .. })),
        "the alias mirrors durably for the settings list: {ops:?}"
    );
    store.write_batch(&ops).expect("mirror persists");
}

/// M70 T3 — the settings surface: export/import round trip through the
/// local JSON document (A3: no network type anywhere) and the
/// reset-learning clear of both families.
#[test]
fn export_import_and_reset_round_trip_the_learning_state() {
    let (push_tx, _) = broadcast::channel(8);
    let (mut st, _store) = state_with_store(push_tx);
    let url = "https://chat.example.com/c/9";
    st.tabs.insert(
        braid_daemon::session::TabKey {
            browser: "brave".into(),
            profile: "default".into(),
            window_id: 1,
            tab_id: 9,
            session_epoch: 0,
        },
        (
            conversation_tab(url, "Billflow monthly export failed", None),
            1_000,
        ),
    );
    let (_correction, ops) = braid_daemon::commands::apply_correction(
        &mut st,
        "brave",
        url,
        CorrectionAction::Pin {
            repo: "billflow-api".into(),
        },
    )
    .expect("the pin applies");
    st.store
        .as_ref()
        .expect("store")
        .write_batch(&ops)
        .expect("mirror persists");

    let document = braid_daemon::commands::learning_export(&st);
    assert!(
        document.contains("\"corrections\""),
        "A3: local JSON export"
    );
    assert!(document.contains("\"aliases\""));

    // Import into a fresh daemon state (the migrate-to-a-new-machine case).
    let fake = FakePlatform::new();
    let (push_tx2, _) = broadcast::channel(8);
    let mut st2 = DaemonState::new(BraidConfig::default(), push_tx2, fake.handles());
    let (corrections, aliases, projects) =
        braid_daemon::commands::apply_learning_import(&mut st2, &document)
            .expect("the import applies");
    assert_eq!(corrections, 1, "the correction imports");
    assert_eq!(aliases, 1, "the alias imports");
    assert_eq!(projects, 0, "no project groups in this export");

    let key = ConversationKey::for_tab("brave", None, url);
    assert_eq!(
        st2.corrections.binding_for(&key),
        Some("billflow-api"),
        "the imported correction applies"
    );

    // T3: reset-learning clears both families and mirrors the clear.
    let (cleared_corrections, cleared_aliases, ops) =
        braid_daemon::commands::apply_learning_reset(&mut st2);
    assert_eq!((cleared_corrections, cleared_aliases), (1, 1));
    assert!(
        ops.iter()
            .any(|op| matches!(op, braid_store::WriteOp::ClearCorrections))
            && ops
                .iter()
                .any(|op| matches!(op, braid_store::WriteOp::ClearAliases)),
        "the reset mirrors durably: {ops:?}"
    );
    assert!(
        st2.corrections.is_empty() && st2.learned_aliases.is_empty(),
        "the live tables are empty after the reset"
    );
}

/// M70 T1/T2/T3 — the v2 protocol surface (`learning.*`): a raycast client
/// pins a conversation, lists the settings data, removes an alias, resets
/// and round-trips the export; everything mirrors through the store.
#[tokio::test]
async fn the_learning_protocol_surface_persists_through_the_daemon() -> anyhow::Result<()> {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let dir = std::env::temp_dir().join(format!("braid-m70-proto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let store: Arc<dyn BraidStore> = Arc::new(
        braid_store::SqliteStore::open(&dir.join("state.db"))
            .expect("sqlite opens")
            .0,
    );
    let daemon = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;
    let registry = daemon.registry.clone();

    let applied = registry
        .correction_set(
            "brave",
            "https://chat.example.com/c/77",
            CorrectionAction::Pin {
                repo: "invoice-api".into(),
            },
        )
        .await?;
    assert!(applied.applied, "the pin is accepted");
    assert_eq!(
        applied.learned_aliases, 0,
        "no live evidence, no alias feed"
    );

    let list = registry.learning_list().await?;
    assert_eq!(list.corrections.len(), 1, "the settings list shows the pin");
    assert_eq!(list.aliases.len(), 0);

    let unpin = registry
        .correction_remove("brave", "https://chat.example.com/c/77")
        .await?;
    assert!(unpin.removed, "the unpin reports the change");
    let empty = registry.learning_list().await?;
    assert!(
        empty.corrections.is_empty(),
        "the list is honest after unpin"
    );

    // Seed through the protocol again, then reset both families at once.
    registry
        .correction_set(
            "brave",
            "https://chat.example.com/c/77",
            CorrectionAction::Ignore,
        )
        .await?;
    let reset = registry.learning_reset().await?;
    assert_eq!((reset.corrections_cleared, reset.aliases_cleared), (1, 0));

    // Seed through the protocol again, then export → import round trip.
    registry
        .correction_set(
            "brave",
            "https://chat.example.com/c/77",
            CorrectionAction::Ignore,
        )
        .await?;
    let document = registry.learning_export().await?;
    let imported = registry.learning_import(&document).await?;
    assert_eq!(imported.corrections, 1, "the export re-imports cleanly");

    registry.flush_store().await?;
    daemon.shutdown().await?;
    Ok(())
}
