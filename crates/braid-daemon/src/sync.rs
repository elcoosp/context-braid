//! Tab synchronization: working-window confirmation, alert deduplication and
//! notification suppression policy.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-3/WP-6): the alert decision is a
//! pure function over the session snapshot (H-071), alerts are keyed per
//! `(tab, turn, kind)` so a title change never re-notifies inside one turn
//! (H-047, INV-14), and the per-tab maps stay bounded (H-021).

use crate::drop_inbox;
use crate::state::DaemonState;
use braid_model::{AgentStatus, TabContextPayload, match_tab_to_repo};
use braid_platform::NotificationPayload;

/// Outcome of the pure alert decision for one synced tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertDecision {
    /// Stable alert id components: `(tab key, turn epoch, kind)` (H-047).
    pub turn_epoch: u64,
    pub kind: u8,
    pub alert: braid_platform::AlertKind,
    /// Whether the working window has just been confirmed and the tab left
    /// `Working` (drives the Drop Inbox pass).
    pub turn_completed: bool,
}

/// Pure per-tab alert policy (H-071): given the session bookkeeping, decides
/// whether this sync raises an alert and which stable id it carries. No I/O,
/// no clock, no platform calls. Exactly-once delivery (INV-14) is enforced by
/// the caller inserting the returned `(tab, turn_epoch, kind)` id before
/// notifying.
///
/// * `confirmed` — the tab was previously confirmed as working ≥
///   `min_working_ms`.
/// * `turn_epoch` — number of confirmed turns already completed for the tab.
#[must_use]
pub fn decide_alerts(
    status: AgentStatus,
    confirmed: bool,
    turn_epoch: u64,
) -> Option<AlertDecision> {
    let turn_completed = status != AgentStatus::Working && confirmed;
    let kind = match (status, confirmed) {
        (AgentStatus::NeedsAttention, _) => Some((1u8, braid_platform::AlertKind::NeedsAttention)),
        (AgentStatus::Completed, true) => Some((2u8, braid_platform::AlertKind::ZipReady)),
        (AgentStatus::Idle, true) => Some((3u8, braid_platform::AlertKind::TurnComplete)),
        _ => None,
    };
    let (kind, alert) = kind?;
    // ZipReady (2) and TurnComplete (3) collapse onto kind 2 — one "turn
    // finished" alert per turn (INV-14).
    let dedup_kind = if kind == 3 { 2 } else { kind };
    let epoch = if turn_completed {
        turn_epoch + 1
    } else {
        turn_epoch
    };
    Some(AlertDecision {
        turn_epoch: epoch,
        kind: dedup_kind,
        alert,
        turn_completed,
    })
}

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
        let current_epoch = st.turn_epoch.get(&key).copied().unwrap_or(0);
        let decision = decide_alerts(t.status, was_confirmed_working, current_epoch);
        if let Some(decision) = &decision {
            if decision.turn_completed {
                st.confirmed_working.remove(&key);
                st.turn_epoch.insert(key.clone(), decision.turn_epoch);
                drop_inbox::spawn_sync_drop_inbox(st.platform.notifier.clone());
            }
            // Exactly-once (INV-14): the stable (tab, turn, kind) id is
            // inserted before notifying, so a title change inside the same
            // turn cannot re-notify (H-047/H-071).
            if st
                .notified_alerts
                .insert((key.clone(), decision.turn_epoch, decision.kind), now)
                .is_none()
                && !is_first_seen
            {
                let repos = cached_repos.get_or_insert_with(|| {
                    let root = st.config.resolved_repos_root();
                    (st.scanner)(&root, &st.config.repos.ignore).unwrap_or_default()
                });
                let repo_label = match_tab_to_repo(&t, repos, &st.tab_repo_history)
                    .or_else(|| {
                        st.tab_repo_history
                            .get(&(t.browser.clone(), t.window_id, t.tab_id))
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
                        kind: decision.alert,
                        raw_title: t.title.clone(),
                    });
                }
            }
        }
        st.tabs.insert(key, (t, now));
    }
    st.prune_stale();
    // M8: the tab snapshot is the dashboard's primary input; wake subscribers
    // once per sync burst (they coalesce on the watch channel).
    st.mark_dashboard_changed();
}

#[cfg(test)]
mod tests {
    use super::decide_alerts;
    use braid_model::AgentStatus;
    use braid_platform::AlertKind;

    /// H-071/H-047 (INV-14): the alert id is scoped to `(tab, turn, kind)` —
    /// the caller suppresses repeats of the same id, so a title change inside
    /// one turn can never re-notify. The policy must hand out the *same* id
    /// for repeats of the same turn.
    #[test]
    fn turn_scoped_ids_never_renotify_on_title_change() {
        // First confirmed turn: Idle fires TurnComplete (kind 3 → dedup 2).
        let first = decide_alerts(AgentStatus::Idle, true, 0);
        assert!(first.is_some(), "first confirmed turn must yield an alert");
        assert_eq!(first.map(|d| d.kind), Some(2));
        assert_eq!(first.map(|d| d.turn_epoch), Some(1));
        // Same turn, different title: the caller sees the same id again and
        // suppresses; simulate that by asserting id equality on a repeat call
        // with the post-bump epoch and no fresh confirmation.
        let repeat = decide_alerts(AgentStatus::Idle, false, 1);
        assert!(
            repeat.is_none(),
            "an unconfirmed repeat of the same turn must not yield a new alert id"
        );
        // Next confirmed turn re-arms the alert with a fresh epoch.
        let next = decide_alerts(AgentStatus::Idle, true, 1);
        assert!(next.is_some(), "next confirmed turn must yield an alert");
        assert_eq!(next.map(|d| d.turn_epoch), Some(2));
        assert_eq!(next.map(|d| d.kind), Some(2));
    }

    /// `ZipReady` and `TurnComplete` collapse onto one alert id per turn (INV-14).
    #[test]
    fn completed_then_idle_alerts_once_per_turn() {
        let zip = decide_alerts(AgentStatus::Completed, true, 0);
        assert!(zip.is_some(), "zip alert must be produced");
        assert_eq!(zip.map(|d| d.kind), Some(2));
        assert_eq!(zip.map(|d| d.turn_epoch), Some(1));
        // The confirmed flag is cleared once the turn completes, so a
        // follow-up Idle in the same turn yields no second id.
        assert!(decide_alerts(AgentStatus::Idle, false, 1).is_none());
    }

    /// `NeedsAttention` carries a stable per-turn id without confirmation.
    #[test]
    fn needs_attention_is_stable_per_turn() {
        let first = decide_alerts(AgentStatus::NeedsAttention, false, 4);
        assert!(first.is_some(), "attention alert must be produced");
        assert_eq!(first.map(|d| d.kind), Some(1));
        assert_eq!(first.map(|d| d.turn_epoch), Some(4));
        let repeat = decide_alerts(AgentStatus::NeedsAttention, false, 4);
        assert_eq!(
            repeat.map(|d| d.turn_epoch),
            Some(4),
            "same turn ⇒ same id ⇒ caller suppresses"
        );
        assert_eq!(repeat.map(|d| d.kind), Some(1));
    }

    /// Unconfirmed Idle/Completed turns never alert.
    #[test]
    fn unconfirmed_transitions_stay_quiet() {
        assert!(decide_alerts(AgentStatus::Idle, false, 0).is_none());
        assert!(decide_alerts(AgentStatus::Completed, false, 0).is_none());
        assert!(decide_alerts(AgentStatus::Working, true, 0).is_none());
        assert!(decide_alerts(AgentStatus::Working, false, 0).is_none());
    }

    /// Kind payload sanity for the notification copy path.
    #[test]
    fn alert_kinds_map_to_platform_alerts() {
        let attention = decide_alerts(AgentStatus::NeedsAttention, false, 0).map(|d| d.alert);
        assert_eq!(attention, Some(AlertKind::NeedsAttention));
        let zip = decide_alerts(AgentStatus::Completed, true, 0).map(|d| d.alert);
        assert_eq!(zip, Some(AlertKind::ZipReady));
        let done = decide_alerts(AgentStatus::Idle, true, 0).map(|d| d.alert);
        assert_eq!(done, Some(AlertKind::TurnComplete));
    }
}
