//! M0 WP-1 regression tests — pinned by `docs/milestones/M0.md`:
//! - H-016: "Set `changed = true`; add test that reloads config from disk"
//! - H-059: "Atomic write (tmp+rename), fall back to defaults + backup on
//!   parse error, use `dirs::home_dir()` fallback"
//!
//! (acceptance criterion A1: "All **S1 and S2** findings are fixed and covered
//! by tests").
//!
//! Tests drive the explicit-path APIs (`BraidConfig::load_from`/`save_to` and
//! `DaemonState::with_config_path`) so they never touch the user's real
//! configuration.

use braid_daemon::dispatch_ipc_message;
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};

fn temp_config_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m0-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn state_with_config_path(path: PathBuf) -> Arc<RwLock<braid_daemon::DaemonState>> {
    let (push_tx, _) = broadcast::channel(8);
    Arc::new(RwLock::new(braid_daemon::DaemonState::with_config_path(
        BraidConfig::default(),
        push_tx,
        FakePlatform::new().handles(),
        Some(path),
    )))
}

/// H-016: `notify_when_focused` must be persisted even when no other field
/// changes in the same `update_config` call, and must reload from disk.
#[tokio::test]
async fn notify_when_focused_update_is_persisted_and_reloaded() -> anyhow::Result<()> {
    let dir = temp_config_dir("h016")?;
    let cfg_path = dir.join("config.toml");
    let state = state_with_config_path(cfg_path.clone());

    dispatch_ipc_message(
        braid_proto::IpcMessage::UpdateConfig {
            auto_download_zip: None,
            favorite_editor: None,
            notify_when_focused: Some(true),
        },
        &state,
    )
    .await
    .map_err(|e| anyhow::anyhow!("update_config must succeed: {e:#}"))?;

    let reloaded =
        BraidConfig::load_from(&cfg_path).map_err(|e| anyhow::anyhow!("reload: {e:#}"))?;
    assert!(
        reloaded.notifications.notify_when_focused,
        "H-016: notify_when_focused must be persisted even when no other field changes"
    );

    // The saved file must re-parse as valid TOML: an atomic rename leaves no
    // partial writes behind.
    let raw = fs::read_to_string(&cfg_path)?;
    let parsed: Result<BraidConfig, toml::de::Error> = toml::from_str(&raw);
    assert!(parsed.is_ok(), "saved config must re-parse as TOML");
    drop(state);
    fs::remove_dir_all(&dir).ok();
    Ok(())
}

/// H-059: a corrupted config must not crash the daemon; it falls back to
/// defaults and preserves the unparseable file as `config.toml.bak`.
#[test]
fn malformed_toml_falls_back_to_defaults_with_backup() -> anyhow::Result<()> {
    let dir = temp_config_dir("h059")?;
    let cfg_path = dir.join("config.toml");
    let broken = "[repos\nroot_dir = \"@@broken@@\" ==";
    fs::write(&cfg_path, broken)?;

    let cfg = BraidConfig::load_from(&cfg_path)
        .map_err(|e| anyhow::anyhow!("H-059: malformed TOML must not fail the load: {e:#}"))?;
    assert_eq!(cfg.repos.root_dir, "~/Documents/Repos", "defaults restored");
    let backup = dir.join("config.toml.bak");
    assert!(
        backup.exists(),
        "H-059: the unparseable config must be preserved as a .bak backup"
    );
    assert_eq!(fs::read_to_string(backup)?, broken);
    fs::remove_dir_all(&dir).ok();
    Ok(())
}

/// H-059 second half: `save` is atomic (tmp + rename in the same directory),
/// so a reader never observes a partially written file.
#[test]
fn save_is_atomic_and_roundtrips() -> anyhow::Result<()> {
    let dir = temp_config_dir("atomic")?;
    let cfg_path = dir.join("config.toml");

    let mut cfg = BraidConfig::default();
    cfg.repos.root_dir = "/tmp/atomic-root".into();
    cfg.save_to(&cfg_path)
        .map_err(|e| anyhow::anyhow!("save must succeed: {e:#}"))?;
    assert!(
        cfg_path.exists() && !dir.join("config.toml.tmp").exists(),
        "atomic save leaves only the final file (no tmp residue)"
    );
    let reloaded =
        BraidConfig::load_from(&cfg_path).map_err(|e| anyhow::anyhow!("reload: {e:#}"))?;
    assert_eq!(reloaded.repos.root_dir, "/tmp/atomic-root");
    fs::remove_dir_all(&dir).ok();
    Ok(())
}
