//! M115 (`docs/milestones/M115.md`): the notification lifecycle — the
//! daemon-side ledger of live banners plus the withdrawal triggers the
//! plan names. Every delivered payload carries the daemon-stamped
//! `(session, turn, kind)` identifier (T1: "Stable identifiers per
//! `(session, turn, kind)`; update-in-place") — the same value the
//! transports use as the notification-center id, so a re-notify under one
//! identifier replaces the banner (A2) instead of stacking. The ledger
//! tracks which identifiers are live for which session/repo/tab, and the
//! four triggers (focus, resume, mute, session end — T1) plus the
//! transient expiry (T2) emit [`NotificationWithdrawal`]s through the
//! production notifier: the app channel publishes `notify.withdraw`, the
//! app calls `removeDeliveredNotifications` (A1), and the fake transport
//! records the sequence (T3).
//!
//! The ledger is an INV-13-bounded map pruned on the sync burst's
//! maintenance pass (no new timers, INV-01); withdrawal reasons are the
//! stable [`WithdrawalReason`] tokens and are counted in the
//! `notify.withdrawals` metric (the M17 catalogue convention).

use crate::state::DaemonState;
use braid_model::notify_policy::NotificationKind;
use braid_platform::{NotificationPayload, NotificationWithdrawal, WithdrawalReason};
use std::collections::BTreeMap;

/// The ledger cap (INV-13: bounded): the newest 256 live banners — far
/// past any honest Notification Center stack, and evictions prefer the
/// oldest minted entries.
const LEDGER_CAP: usize = 256;

/// One live notification the ledger tracks: the identity the transports
/// rendered (the stamped identifier), who it belongs to, and when it was
/// delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveNotification {
    /// The stable `(session, turn, kind)` identifier (the payload's).
    pub identifier: String,
    /// The M72 session id, when the reporter published one.
    pub session_id: Option<String>,
    /// The resolved repo label.
    pub repo: String,
    /// The reporting browser id.
    pub browser: String,
    /// The reported window id.
    pub window_id: i64,
    /// The reported tab id.
    pub tab_id: i64,
    /// The delivery kind (transient expiry keys on criticality).
    pub kind: NotificationKind,
    /// The delivery time (the eviction + expiry clock).
    pub minted_ms: u64,
}

/// The bounded ledger of live notifications, keyed by the stable
/// identifier.
#[derive(Default)]
pub struct NotificationLedger {
    entries: BTreeMap<String, LiveNotification>,
}

impl NotificationLedger {
    /// Records one delivered banner (bounded: the oldest entry evicts past
    /// [`LEDGER_CAP`]).
    pub fn record(&mut self, notification: LiveNotification) {
        if self.entries.len() >= LEDGER_CAP && !self.entries.contains_key(&notification.identifier)
        {
            let victim = self
                .entries
                .values()
                .min_by_key(|entry| entry.minted_ms)
                .map(|entry| entry.identifier.clone());
            if let Some(victim) = victim {
                self.entries.remove(&victim);
            }
        }
        self.entries
            .insert(notification.identifier.clone(), notification);
    }

    /// The live identifiers matching one reported tab (the A1 focus
    /// trigger's matcher).
    #[must_use]
    pub fn identifiers_for_tab(&self, browser: &str, window_id: i64, tab_id: i64) -> Vec<String> {
        self.entries
            .values()
            .filter(|entry| {
                entry.browser == browser && entry.window_id == window_id && entry.tab_id == tab_id
            })
            .map(|entry| entry.identifier.clone())
            .collect()
    }

    /// The live identifiers matching one repo label (the mute trigger's
    /// matcher).
    #[must_use]
    pub fn identifiers_for_repo(&self, repo: &str) -> Vec<String> {
        self.entries
            .values()
            .filter(|entry| entry.repo == repo)
            .map(|entry| entry.identifier.clone())
            .collect()
    }

    /// The live identifiers matching one M72 session id (the session-end
    /// trigger's matcher).
    #[must_use]
    pub fn identifiers_for_session(&self, session_id: &str) -> Vec<String> {
        self.entries
            .values()
            .filter(|entry| entry.session_id.as_deref() == Some(session_id))
            .map(|entry| entry.identifier.clone())
            .collect()
    }

    /// Removes the given identifiers (the withdrawal bookkeeping) and
    /// returns how many were live.
    pub fn remove(&mut self, identifiers: &[String]) -> usize {
        identifiers
            .iter()
            .filter_map(|id| self.entries.remove(id))
            .count()
    }

    /// Expires the transient kinds past `expiry_ms` (T2: "Expiry for
    /// transient kinds"): non-critical kinds whose banner aged out are
    /// removed and their identifiers returned for the withdrawal.
    /// Critical kinds (needs-attention, CI) never expire here — they wait
    /// for a real trigger.
    pub fn expire_transient(&mut self, now_ms: u64, expiry_ms: u64) -> Vec<String> {
        if expiry_ms == 0 {
            return Vec::new();
        }
        let expired: Vec<String> = self
            .entries
            .values()
            .filter(|entry| {
                !entry.kind.is_critical() && now_ms.saturating_sub(entry.minted_ms) > expiry_ms
            })
            .map(|entry| entry.identifier.clone())
            .collect();
        self.remove(&expired);
        expired
    }

    /// The live count (the INV-13 soak/bench seam).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ledger is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Records one delivered payload (the banner choke points call this right
/// after `notifier.notify`): only payloads carrying the stamped
/// identifier enter the ledger — previews and legacy payloads are not
/// lifecycle-managed (honest: nothing to withdraw).
pub fn record_delivery(st: &mut DaemonState, payload: &NotificationPayload, now_ms: u64) {
    if payload.identifier.trim().is_empty() {
        return;
    }
    st.notification_ledger.record(LiveNotification {
        identifier: payload.identifier.clone(),
        session_id: payload.session_id.clone().filter(|id| !id.is_empty()),
        repo: payload.repo_name.clone(),
        browser: payload.browser.clone(),
        window_id: payload.window_id,
        tab_id: payload.tab_id,
        kind: NotificationKind::parse(kind_wire_name(payload.kind))
            .unwrap_or(NotificationKind::Digest),
        minted_ms: now_ms,
    });
}

/// The `NotificationKind` wire name for a payload's alert kind (the
/// config-key vocabulary the ledger's criticality check keys on; also the
/// M116 attention item's `reason` token).
pub(crate) fn kind_wire_name(kind: braid_platform::AlertKind) -> &'static str {
    use braid_platform::AlertKind;
    match kind {
        AlertKind::NeedsAttention => "needs_attention",
        AlertKind::TurnComplete => "turn_complete",
        AlertKind::ZipReady => "zip_ready",
        AlertKind::DropInboxZip => "artifact",
        AlertKind::CiFailed | AlertKind::CiSucceeded => "ci",
        AlertKind::TaskReview | AlertKind::TaskFailed | AlertKind::PrUpdate => "pr",
    }
}

/// Emits one withdrawal through the production notifier and the
/// `notify.withdrawals` metric; the ledger drops the identifiers first so
/// a trigger racing the burst never double-withdraws. Empty identifier
/// lists are a no-op (no event, no metric).
pub fn withdraw(st: &mut DaemonState, identifiers: Vec<String>, reason: WithdrawalReason) {
    if identifiers.is_empty() {
        return;
    }
    st.notification_ledger.remove(&identifiers);
    let withdrawn = u64::try_from(identifiers.len()).unwrap_or(u64::MAX);
    crate::metrics::increment(
        crate::metrics::NOTIFY_WITHDRAWALS,
        &[("reason", reason.as_str())],
        withdrawn,
    );
    st.platform.notifier.withdraw(&NotificationWithdrawal {
        identifiers,
        reason,
    });
}

/// T1/A1: the focus trigger — the delivered banners of the focused tab go.
pub fn withdraw_for_tab(st: &mut DaemonState, browser: &str, window_id: i64, tab_id: i64) {
    let identifiers = st
        .notification_ledger
        .identifiers_for_tab(browser, window_id, tab_id);
    withdraw(st, identifiers, WithdrawalReason::Focus);
}

/// T1: the resume trigger — the agent started a new turn, the previous
/// turn's banners for the tab are stale.
pub fn withdraw_resumed_turn(st: &mut DaemonState, browser: &str, window_id: i64, tab_id: i64) {
    let identifiers = st
        .notification_ledger
        .identifiers_for_tab(browser, window_id, tab_id);
    withdraw(st, identifiers, WithdrawalReason::Resume);
}

/// T1: the mute trigger — every live banner for the repo goes.
pub fn withdraw_for_repo(st: &mut DaemonState, repo: &str) {
    let identifiers = st.notification_ledger.identifiers_for_repo(repo);
    withdraw(st, identifiers, WithdrawalReason::Mute);
}

/// T1: the session-end trigger — the archived (or swept) session's
/// banners go.
pub fn withdraw_for_session(st: &mut DaemonState, session_id: &str) {
    let identifiers = st.notification_ledger.identifiers_for_session(session_id);
    withdraw(st, identifiers, WithdrawalReason::SessionEnd);
}

/// T2: the expiry pass (the burst's maintenance pass, no new timers) —
/// transient banners past `[notifications.lifecycle] expire_transient_ms`
/// withdraw with the `expired` reason.
pub fn expire_stale(st: &mut DaemonState, now_ms: u64) {
    let expiry_ms = st.config.notifications.lifecycle.expire_transient_ms;
    let identifiers = st.notification_ledger.expire_transient(now_ms, expiry_ms);
    withdraw(st, identifiers, WithdrawalReason::Expired);
}

#[cfg(test)]
mod tests {
    use super::{
        LEDGER_CAP, LiveNotification, NotificationLedger, record_delivery, withdraw_for_tab,
    };
    use crate::state::DaemonState;
    use braid_model::notify_policy::NotificationKind;
    use braid_platform::AlertKind;
    use braid_platform::FakePlatform;
    use braid_platform::NotificationPayload;
    use tokio::sync::broadcast;

    fn notification(id: &str, kind: NotificationKind) -> LiveNotification {
        LiveNotification {
            identifier: id.to_string(),
            session_id: Some("web:chrome|default|conv-1".to_string()),
            repo: "demo".to_string(),
            browser: "chrome".to_string(),
            window_id: 301,
            tab_id: 402,
            kind,
            minted_ms: 1_000,
        }
    }

    /// The bounded ledger records, matches by tab/repo/session and evicts
    /// the oldest entry past the cap (INV-13).
    #[test]
    fn ledger_records_matches_and_stays_bounded() {
        let mut ledger = NotificationLedger::default();
        ledger.record(notification(
            "session|s|1|needs_attention",
            NotificationKind::NeedsAttention,
        ));
        ledger.record(notification(
            "session|s|1|zip_ready",
            NotificationKind::ZipReady,
        ));
        assert_eq!(ledger.len(), 2);
        assert_eq!(
            ledger.identifiers_for_tab("chrome", 301, 402).len(),
            2,
            "both live banners match the tab"
        );
        assert!(ledger.identifiers_for_tab("safari", 301, 402).is_empty());
        assert_eq!(ledger.identifiers_for_repo("demo").len(), 2);
        assert!(ledger.identifiers_for_repo("other").is_empty());
        assert_eq!(
            ledger
                .identifiers_for_session("web:chrome|default|conv-1")
                .len(),
            2,
            "the session id matches verbatim (pipes inside)"
        );

        let mut flood = NotificationLedger::default();
        for epoch in 0..LEDGER_CAP + 10 {
            flood.record(notification(
                &format!("session|s|{epoch}|zip_ready"),
                NotificationKind::ZipReady,
            ));
        }
        assert!(
            flood.len() <= LEDGER_CAP,
            "the ledger stays bounded (INV-13): {}",
            flood.len()
        );
    }

    /// T2: only non-critical kinds age past the expiry window; `0`
    /// disables the pass entirely.
    #[test]
    fn transient_expiry_ages_non_critical_kinds_only() {
        let mut ledger = NotificationLedger::default();
        ledger.record(notification(
            "session|s|1|needs_attention",
            NotificationKind::NeedsAttention,
        ));
        ledger.record(notification(
            "session|s|1|zip_ready",
            NotificationKind::ZipReady,
        ));
        let expired = ledger.expire_transient(1_000 + 600_001, 600_000);
        assert_eq!(
            expired,
            vec!["session|s|1|zip_ready".to_string()],
            "only the transient kind expires (T2)"
        );
        assert_eq!(ledger.identifiers_for_repo("demo").len(), 1);
        assert!(ledger.expire_transient(1_000, 0).is_empty(), "0 disables");
    }

    /// The daemon-level withdrawal emits the push-shaped withdrawal through
    /// the production notifier and drops the ledger entries — the fake
    /// records the sequence (T3), and a second withdrawal of the same ids
    /// is a no-op (the ledger dropped them).
    #[test]
    fn daemon_withdrawal_drives_the_notifier_and_the_ledger() {
        let fake = std::sync::Arc::new(FakePlatform::new());
        let (tx, _) = broadcast::channel(8);
        let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());
        let payload = braid_platform::NotificationPayload {
            repo_name: "demo".to_string(),
            browser: "chrome".to_string(),
            window_id: 301,
            tab_id: 402,
            url: "https://chat.example/c/1".to_string(),
            kind: AlertKind::NeedsAttention,
            raw_title: "agent".to_string(),
            identifier: "session|web:chrome|default|conv-1|2|needs_attention".to_string(),
            ..NotificationPayload::default()
        };
        record_delivery(&mut st, &payload, 1_000);
        assert_eq!(st.notification_ledger.len(), 1, "the delivery is tracked");

        withdraw_for_tab(&mut st, "chrome", 301, 402);
        let ops = fake.notifier.lifecycle_ops();
        assert_eq!(
            ops.len(),
            1,
            "the withdrawal rode the notifier (T3): {ops:?}"
        );
        assert!(
            st.notification_ledger.is_empty(),
            "the ledger dropped the id"
        );
        // A second trigger finds nothing — no event, no metric.
        withdraw_for_tab(&mut st, "chrome", 301, 402);
        assert_eq!(
            fake.notifier.lifecycle_ops().len(),
            1,
            "the empty withdrawal is a no-op"
        );
    }
}
