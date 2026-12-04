//! Tab synchronization: working-window confirmation, alert deduplication and
//! notification suppression policy.

use crate::drop_inbox;
use crate::state::DaemonState;
use braid_model::{AgentStatus, TabContextPayload, match_tab_to_repo, scan_repos};
use braid_platform::NotificationPayload;

pub fn process_sync_tabs(st: &mut DaemonState, tabs: Vec<TabContextPayload>) {
    let now = st.platform.clock.now_millis();
    let mut cached_repos: Option<Vec<(String, std::path::PathBuf)>> = None;
    for t in tabs {
        let key = (t.browser.clone(), t.window_id, t.tab_id);
        let is_first_seen = st.seen_tabs.insert(key.clone());
        if t.status == AgentStatus::Working {
            let started_at = *st.working_since.entry(key.clone()).or_insert(now);
            if !is_first_seen
                && now.saturating_sub(started_at) >= st.config.notifications.min_working_ms
            {
                st.confirmed_working.insert(key.clone());
            }
        } else {
            st.working_since.remove(&key);
        }
        let was_confirmed_working = st.confirmed_working.contains(&key);
        let alert_kind = match t.status {
            AgentStatus::NeedsAttention => Some((1u8, braid_platform::AlertKind::NeedsAttention)),
            AgentStatus::Completed if was_confirmed_working => {
                Some((2u8, braid_platform::AlertKind::ZipReady))
            }
            AgentStatus::Idle if was_confirmed_working => {
                Some((3u8, braid_platform::AlertKind::TurnComplete))
            }
            _ => None,
        };
        if t.status != AgentStatus::Working
            && st.confirmed_working.remove(&key)
            && matches!(t.status, AgentStatus::Completed | AgentStatus::Idle)
        {
            drop_inbox::spawn_sync_drop_inbox(st.platform.notifier.clone());
        }
        if let Some((kind, alert_enum)) = alert_kind {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            t.title.hash(&mut hasher);
            let sig = hasher.finish();
            let dedup_kind = if kind == 3 { 2 } else { kind };
            let alert_key = (t.browser.clone(), t.window_id, t.tab_id, dedup_kind, sig);
            if st.notified_alerts.insert(alert_key) && !is_first_seen {
                let repos = cached_repos.get_or_insert_with(|| {
                    let root = st.config.resolved_repos_root();
                    scan_repos(&root, &st.config.repos.ignore).unwrap_or_default()
                });
                let repo_label = match_tab_to_repo(&t, repos, &st.tab_repo_history)
                    .or_else(|| {
                        st.tab_repo_history
                            .get(&(t.browser.clone(), t.tab_id))
                            .cloned()
                    })
                    .unwrap_or_else(|| "Workspace".into());
                let is_muted = st
                    .muted_until_ms
                    .get(&repo_label)
                    .copied()
                    .is_some_and(|u| u > now);
                // The user is already looking at the tab: suppress the alert
                // unless they opted into focused-tab notifications. The check
                // is O(window stack) and never blocks.
                let suppress = !st.config.notifications.notify_when_focused
                    && t.is_focused
                    && st
                        .platform
                        .windows
                        .is_window_unobstructed_on_screen(&t.browser, t.window_bounds);
                if !is_muted && !suppress {
                    st.platform.notifier.notify(&NotificationPayload {
                        repo_name: repo_label,
                        browser: t.browser.clone(),
                        window_id: t.window_id,
                        tab_id: t.tab_id,
                        url: t.url.clone(),
                        kind: alert_enum,
                        raw_title: t.title.clone(),
                    });
                }
            }
        } else if t.status == AgentStatus::Working && was_confirmed_working {
            st.notified_alerts.retain(|(b, w, tid, k, _)| {
                !(b == &t.browser && *w == t.window_id && *tid == t.tab_id && (*k == 1 || *k == 2))
            });
        }
        st.tabs.insert(key, (t, now));
    }
}
