//! Typed handlers for the v2 method catalogue entries that need results the
//! legacy dispatch does not produce (`docs/protocol/v2.md` §5, M7 T1).
//!
//! M10: handlers drive the registry actor instead of locking `DaemonState`.

use crate::actors::daemon::RegistryHandle;
use crate::protocol_v2::V2Error;
use braid_proto::v2::{
    ConfigSetParams, RepoMuteParams, RepoMuteResult, TabSyncParams, TabSyncResult,
};

/// `tab.sync` (REQ-023 idempotent snapshot upload): accepts the snapshot into
/// the session state and reports the H-062 idempotency split.
pub(crate) async fn handle_tab_sync(
    registry: &RegistryHandle,
    p: &TabSyncParams,
) -> Result<TabSyncResult, V2Error> {
    let outcome = registry
        .sync_tabs(p.tabs.clone())
        .await
        .map_err(V2Error::from)?;
    Ok(TabSyncResult {
        accepted: outcome.accepted,
        deduplicated: outcome.deduplicated,
    })
}

/// `repo.mute` re-arms (or toggles off, M0 behavior) the mute window and
/// reports the effective `muted_until_ms` (§5).
pub(crate) async fn handle_repo_mute(
    registry: &RegistryHandle,
    p: &RepoMuteParams,
) -> Result<RepoMuteResult, V2Error> {
    let muted_until_ms = registry
        .toggle_mute(p.repo_name.clone(), p.duration_ms)
        .await
        .map_err(V2Error::from)?;
    Ok(RepoMuteResult { muted_until_ms })
}

/// `config.set` validates through the M0 handler (H-025 `E3003`) and reports
/// the keys that actually changed (§5).
pub(crate) async fn handle_config_set(
    registry: &RegistryHandle,
    p: &ConfigSetParams,
) -> Result<braid_proto::v2::ConfigSetResult, V2Error> {
    let changed = registry
        .update_config(
            p.auto_download_zip,
            p.favorite_editor.clone(),
            p.notify_when_focused,
        )
        .await
        .map_err(V2Error::from)?;
    Ok(braid_proto::v2::ConfigSetResult { changed })
}
