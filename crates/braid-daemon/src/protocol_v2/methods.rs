//! Typed handlers for the v2 method catalogue entries that need results the
//! legacy dispatch does not produce (`docs/protocol/v2.md` §5, M7 T1).

use crate::protocol_v2::V2Error;
use crate::state::DaemonState;
use braid_proto::v2::{
    ConfigSetParams, RepoMuteParams, RepoMuteResult, TabSyncParams, TabSyncResult,
};
use std::sync::Arc;
use tokio::sync::RwLock;

/// `tab.sync` (REQ-023 idempotent snapshot upload): accepts the snapshot into
/// the session state and reports the H-062 idempotency split.
pub(crate) async fn handle_tab_sync(
    state: &Arc<RwLock<DaemonState>>,
    p: &TabSyncParams,
) -> Result<TabSyncResult, V2Error> {
    // Count payloads that are already stored verbatim (H-062 idempotent
    // upload): they are accepted but deduplicated. Payload equality goes
    // through the wire representation (the domain type carries no PartialEq).
    let deduplicated = {
        let st = state.read().await;
        p.tabs
            .iter()
            .filter(|t| {
                st.tabs
                    .get(&(t.browser.clone(), t.window_id, t.tab_id))
                    .is_some_and(|(stored, _)| {
                        match (serde_json::to_string(stored), serde_json::to_string(*t)) {
                            (Ok(a), Ok(b)) => a == b,
                            _ => false,
                        }
                    })
            })
            .count()
    };
    {
        let mut st = state.write().await;
        crate::sync::process_sync_tabs(&mut st, p.tabs.clone());
        crate::menubar::maybe_refresh_raycast_menubar(&mut st);
    }
    Ok(TabSyncResult {
        accepted: u32::try_from(p.tabs.len()).unwrap_or(u32::MAX),
        deduplicated: u32::try_from(deduplicated).unwrap_or(u32::MAX),
    })
}

/// `repo.mute` re-arms (or toggles off, M0 behavior) the mute window and
/// reports the effective `muted_until_ms` (§5).
pub(crate) async fn handle_repo_mute(
    state: &Arc<RwLock<DaemonState>>,
    p: &RepoMuteParams,
) -> Result<RepoMuteResult, V2Error> {
    let mut st = state.write().await;
    crate::commands::handle_toggle_repo_mute(&mut st, &p.repo_name, p.duration_ms);
    let now = st.platform.clock.now_millis();
    let muted_until_ms = st
        .muted_until_ms
        .get(&p.repo_name)
        .copied()
        .filter(|&until| until > now)
        .unwrap_or(0);
    Ok(RepoMuteResult { muted_until_ms })
}

/// `config.set` validates through the M0 handler (H-025 `E3003`) and reports
/// the keys that actually changed (§5).
pub(crate) async fn handle_config_set(
    state: &Arc<RwLock<DaemonState>>,
    p: &ConfigSetParams,
) -> Result<braid_proto::v2::ConfigSetResult, V2Error> {
    let mut st = state.write().await;
    let before = (
        st.config.auto_download_zip,
        st.config.editor.favorite.clone(),
        st.config.notifications.notify_when_focused,
    );
    crate::commands::handle_update_config(
        &mut st,
        p.auto_download_zip,
        p.favorite_editor.clone(),
        p.notify_when_focused,
    )
    .map_err(V2Error::from)?;
    let mut changed = Vec::new();
    if st.config.auto_download_zip != before.0 {
        changed.push("auto_download_zip".to_string());
    }
    if st.config.editor.favorite != before.1 {
        changed.push("favorite_editor".to_string());
    }
    if st.config.notifications.notify_when_focused != before.2 {
        changed.push("notify_when_focused".to_string());
    }
    Ok(braid_proto::v2::ConfigSetResult { changed })
}
