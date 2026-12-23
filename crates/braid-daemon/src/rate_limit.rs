//! The M193 usage-limit and rate-limit awareness daemon seam
//! (`docs/milestones/M193.md` T1/T2/T3): the daemon-side twin of
//! [`braid_model::rate_limit`]. It scans the adapter-visible text the
//! sync path already receives (T1: "Adapter signals for limit banners"),
//! folds parsed notices into the per-platform reset schedule, delivers
//! the once-per-reset notification through the platform notifier (T2/
//! A2, INV-14) and persists the schedule locally through the settings
//! seam (T3).
//!
//! A `tracing::debug!` line records every observation and every fired
//! reset at the observability seam (the M15/M17 convention). The guard
//! never reads a wall clock — `now_ms` and the UTC offset ride the call
//! (the deterministic-clock convention), so the A2 once-at-the-right-time
//! contract is testable on recorded traces.

use braid_model::rate_limit::{RateLimitNotice, RateLimitSchedule, ResetDue};
use braid_platform::NotificationPayload;
use std::sync::Mutex;

/// The T3 settings key the schedule persists under (one JSON document,
/// the browser-epochs convention).
pub const RATE_LIMIT_SETTINGS_KEY: &str = "rate_limit.schedule";

/// The M193 rate-limit guard (T1/T2/T3). The daemon constructs one per
/// state; the sync path calls [`Self::observe_text`] per synced tab and
/// [`Self::due_resets`] once per burst.
pub struct RateLimitGuard {
    schedule: Mutex<RateLimitSchedule>,
}

impl Default for RateLimitGuard {
    /// An empty schedule (no platform is limited).
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimitGuard {
    /// A guard with an empty schedule.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schedule: Mutex::new(RateLimitSchedule::default()),
        }
    }

    /// Parses `text` for a limit banner on `platform` and folds the
    /// notice into the schedule (T1). Returns the notice when the text
    /// carried one (the caller logs at the observability seam).
    pub fn observe_text(
        &self,
        platform: &str,
        text: &str,
        now_ms: u64,
        utc_offset_seconds: i64,
    ) -> Option<RateLimitNotice> {
        let notice = braid_model::rate_limit::parse_limit_banner(
            platform,
            text,
            now_ms,
            utc_offset_seconds,
        )?;
        if let Ok(mut schedule) = self.schedule.lock() {
            schedule.observe(&notice, now_ms);
        }
        tracing::debug!(
            target: "braid::rate_limit",
            platform,
            reset_at_ms = notice.reset_at_ms,
            locale = %notice.locale,
            "limit banner observed"
        );
        Some(notice)
    }

    /// The resets that came due at `now_ms`, each marked fired exactly
    /// once (T2/A2, INV-14).
    #[must_use]
    pub fn due_resets(&self, now_ms: u64) -> Vec<ResetDue> {
        match self.schedule.lock() {
            Ok(mut schedule) => schedule.due(now_ms),
            Err(_) => Vec::new(),
        }
    }

    /// The count of currently limited platforms (T2 cockpit badge).
    #[must_use]
    pub fn limited_count(&self) -> usize {
        self.schedule
            .lock()
            .map_or(0, |schedule| schedule.limited_count())
    }

    /// The T3 persistence document (one JSON settings value).
    #[must_use]
    pub fn persist_doc(&self) -> String {
        match self.schedule.lock() {
            Ok(schedule) => schedule.persist_doc(),
            Err(_) => "{}".to_string(),
        }
    }

    /// Restores the T3 persistence document (the fired marks survive a
    /// daemon restart, INV-14).
    pub fn restore(&self, doc: &str) {
        if let Ok(mut schedule) = self.schedule.lock() {
            schedule.restore(doc);
        }
    }
}

/// The T3 persistence op for the current schedule document.
#[must_use]
pub fn persist_op(schedule_doc: &str) -> braid_store::WriteOp {
    braid_store::WriteOp::SetSetting {
        key: RATE_LIMIT_SETTINGS_KEY.to_string(),
        value: schedule_doc.to_string(),
    }
}

/// The M193 sync-path hook (T1/T2): scans every synced tab's
/// adapter-visible text for limit banners (the platform label comes from
/// the M35 registry seam), then delivers one notification per due reset
/// and returns the T3 persistence ops. The caller reads the clock once
/// per burst and passes `now_ms`; the UTC offset comes from the platform
/// clock seam (the deterministic value in tests).
pub fn observe_and_notify(
    st: &mut crate::state::DaemonState,
    tabs: &[braid_model::TabContextPayload],
    now_ms: u64,
) -> Vec<braid_store::WriteOp> {
    let mut ops = Vec::new();
    let offset = st.platform.clock.utc_offset_seconds();
    for tab in tabs {
        let Some(platform) = braid_platform::notify::detect_platform_label(&tab.url) else {
            continue;
        };
        let text = format!("{} {}", tab.title, tab.context_snippet);
        st.rate_limit.observe_text(platform, &text, now_ms, offset);
    }
    let due = st.rate_limit.due_resets(now_ms);
    if due.is_empty() {
        return ops;
    }
    let notifier = st.platform.notifier.clone();
    let doc = st.rate_limit.persist_doc();
    ops.push(persist_op(&doc));
    for reset in due {
        tracing::debug!(
            target: "braid::rate_limit",
            platform = %reset.platform,
            reset_at_ms = reset.reset_at_ms,
            "rate-limit reset notification fired"
        );
        // T2: one notification per reset ("A reset notification fires
        // once at the right time") — the payload names the platform;
        // the deep-link fields stay empty (there is no tab to open).
        // M110: the reset rides the policy gate (critical kind — the
        // escalation tracker feeds from the sync path).
        let out = crate::notify_policy::decide(
            st,
            crate::notify_policy::NotifyRequest {
                kind: braid_model::notify_policy::NotificationKind::NeedsAttention,
                repo: &reset.platform,
                platform_id: &reset.platform,
                session_id: "",
                focused_visible: false,
                occluded: false,
                active: None,
            },
            now_ms,
        );
        let banner_allowed = matches!(
            &out,
            braid_model::notify_policy::Decision::Notify { actions, .. }
                if actions.contains(&braid_model::notify_policy::PolicyAction::Banner)
        );
        if !banner_allowed {
            tracing::debug!(
                target: "braid::rate_limit",
                reason = %crate::notify_policy::reason_of(&out),
                "rate-limit reset held by the notification policy"
            );
            continue;
        }
        st.notify_recent.record(
            &reset.platform,
            braid_model::notify_policy::NotificationKind::NeedsAttention,
            now_ms,
        );
        notifier.notify(&NotificationPayload {
            repo_name: reset.platform.clone(),
            browser: String::new(),
            window_id: 0,
            tab_id: 0,
            url: String::new(),
            kind: braid_platform::AlertKind::NeedsAttention,
            raw_title: crate::localized_text("notify.rate_limit.reset"),
            ..NotificationPayload::default()
        });
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_797_157_800_000;

    #[test]
    fn a2_the_guard_fires_each_reset_exactly_once() {
        // A2: "A reset notification fires once at the right time" — the
        // guard's due list marks once (INV-14).
        let guard = RateLimitGuard::new();
        let notice = guard.observe_text(
            "claude",
            "You've hit your usage limit. Try again at 11:31 AM.",
            T0,
            0,
        );
        let notice = notice.expect("parsable banner");
        assert_eq!(
            notice.reset_at_ms,
            T0 + 3_660_000,
            "11:31 UTC is 61 minutes after the 10:30 observation"
        );
        assert!(guard.due_resets(T0 + 3_659_000).is_empty(), "not yet due");
        assert_eq!(
            guard.due_resets(T0 + 3_660_000).len(),
            1,
            "due at the reset"
        );
        assert!(guard.due_resets(T0 + 3_661_000).is_empty(), "exactly once");
    }

    #[test]
    fn t3_restore_keeps_the_fired_marks() {
        // T3: the persistence round trip preserves the once-semantics
        // across a restart.
        let guard = RateLimitGuard::new();
        // fixture warm-up: the observe result is not the assertion target (M29 rationale)
        let _ = guard.observe_text(
            "chatgpt",
            "You've hit your usage limit. Try again at 3:00 PM.",
            T0,
            0,
        );
        // fixture warm-up: the reset schedule is not the assertion target (M29 rationale)
        let _ = guard.due_resets(T0 + 4 * 3_600_000 + 1_800_000);
        let doc = guard.persist_doc();
        let restarted = RateLimitGuard::new();
        restarted.restore(&doc);
        assert!(
            restarted.due_resets(T0 + 8 * 3_600_000).is_empty(),
            "the fired mark survives the restore"
        );
    }

    #[test]
    fn t2_the_badge_counts_limited_platforms() {
        // T2: the cockpit badge counts.
        let guard = RateLimitGuard::new();
        // fixture warm-up: the observe result is not the assertion target (M29 rationale)
        let _ = guard.observe_text("claude", "usage limit hit, try again at 11:31 AM", T0, 0);
        // fixture warm-up: the observe result is not the assertion target (M29 rationale)
        let _ = guard.observe_text(
            "gemini",
            "Limit erreicht, versuche es erneut um 09:15 Uhr",
            T0,
            0,
        );
        assert_eq!(guard.limited_count(), 2);
    }
}
