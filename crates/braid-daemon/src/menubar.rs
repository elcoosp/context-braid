//! Raycast menu-bar refresh: signature-deduplicated background launch of the
//! menu-bar command when the attention/working/completed counts change.

use crate::state::DaemonState;
use braid_model::AgentStatus;

const RAYCAST_MENUBAR_URL: &str =
    "raycast://extensions/elcoosp/context-braid-raycast/menu-bar?launchType=background";

/// Launches the Raycast menu-bar command in the background when the tab-status
/// signature changed since the last call (120 ms debounce, INV-01-safe).
pub fn maybe_refresh_raycast_menubar(st: &mut DaemonState) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PENDING: AtomicBool = AtomicBool::new(false);

    let now = st.platform.clock.now_millis();
    let mut attention = 0usize;
    let mut working = 0usize;
    let mut completed = 0usize;
    for (tab, _) in st.tabs.values() {
        match tab.status {
            AgentStatus::NeedsAttention => attention += 1,
            AgentStatus::Working => working += 1,
            AgentStatus::Completed => completed += 1,
            AgentStatus::Idle => {}
        }
    }
    let mutes = st.muted_until_ms.values().filter(|&&u| u > now).count();
    let sig = (attention, working, completed, mutes);
    if sig == st.last_menubar_sig {
        return;
    }
    st.last_menubar_sig = sig;

    if PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let activator = st.platform.activator.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            PENDING.store(false, Ordering::Release);
            activator.open_url_background(RAYCAST_MENUBAR_URL);
        });
    }
}
