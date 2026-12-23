//! M14 A2 integration test (`docs/milestones/M14.md`):
//! > **A2.** Changing a setting from CLI, Raycast or app is reflected
//! > everywhere within 200 ms.
//!
//! The test mimics the CLI write path (`set_value_preserving` +
//! `write_atomic`, the exact functions `braid config set` uses) and asserts
//! the watcher applies the change through the registry and broadcasts
//! `config.changed` within the budget.

use braid_daemon::{Daemon, config_watch};
use braid_model::config_v2::{ConfigV2, set_value_preserving, write_atomic};
use braid_model::{BraidConfig, default_run_dir};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

fn temp_config(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m14-hot-{}-{}", tag, std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("config.toml"))
}

#[tokio::test]
async fn file_change_is_reflected_within_200ms() -> anyhow::Result<()> {
    let path = temp_config("a2")?;
    let _ = std::fs::remove_file(&path);
    // Start from the effective defaults, stamped as v2 (what `braid config
    // set` materializes on first write).
    let defaults_v2 = ConfigV2::from_v1(&BraidConfig::default()).to_toml()?;
    write_atomic(&path, &defaults_v2)?;

    let (push_tx, mut push_rx) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::start(BraidConfig::default(), push_tx, fake.handles()).await?;

    // Watcher at a fast poll (test-scale), same loop as production.
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(config_watch::config_watch_loop(
        path.clone(),
        daemon.registry.clone(),
        Duration::from_millis(20),
        shutdown_rx,
    ));
    // Let the watcher take its baseline before the user edits (in
    // production the daemon is up long before any change).
    tokio::time::sleep(Duration::from_millis(30)).await;

    // CLI-equivalent write: comment-preserving dotted edit + atomic rename.
    let raw = std::fs::read_to_string(&path)?;
    let edited = set_value_preserving(&raw, "editors.favorite", "\"cursor\"")?;
    write_atomic(&path, &edited)?;

    // Within the A2 budget the daemon must serve the new value and push the
    // config.changed event.
    let deadline = Instant::now() + Duration::from_millis(200);
    let mut reflected = false;
    let mut event_seen = false;
    while Instant::now() < deadline && !(reflected && event_seen) {
        let view = daemon.registry.config_view().await?;
        if view.favorite_editor == "cursor" {
            reflected = true;
        }
        if let Ok(event) = push_rx.try_recv()
            && event.contains("config.changed")
        {
            event_seen = true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        reflected,
        "A2: the new editor reached the daemon within 200 ms"
    );
    assert!(event_seen, "A2: config.changed was broadcast within 200 ms");

    shutdown_tx.send_replace(true);
    daemon.shutdown().await?;
    let _ = default_run_dir();
    Ok(())
}

/// Self-write detection: an IPC `update_config` (Raycast/app path) persists
/// through the executor as a v2 document and must not fight the watcher.
#[tokio::test]
async fn ipc_update_persists_v2_and_stays_consistent() -> anyhow::Result<()> {
    let path = temp_config("self-write")?;
    let _ = std::fs::remove_file(&path);
    let defaults_v2 = ConfigV2::from_v1(&BraidConfig::default()).to_toml()?;
    write_atomic(&path, &defaults_v2)?;

    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let daemon = Daemon::with_config_path(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Some(path.clone()),
    )
    .await?;

    braid_daemon::dispatch_ipc_message(
        braid_proto::IpcMessage::UpdateConfig {
            auto_download_zip: None,
            favorite_editor: Some("cursor".into()),
            notify_when_focused: None,
            paused: None,
            spotlight_indexing: None,
        },
        &daemon.registry,
    )
    .await?;

    let body = std::fs::read_to_string(&path)?;
    assert!(
        body.contains("schema_version = 2"),
        "the daemon persists the v2 format"
    );
    assert!(
        body.contains("favorite = \"cursor\""),
        "the changed key landed: {body}"
    );
    // The v1 loader stays v2-aware (M0 H-016 regression path).
    let reloaded = BraidConfig::load_from(&path)?;
    assert_eq!(reloaded.editor.favorite, "cursor");
    daemon.shutdown().await?;
    Ok(())
}
