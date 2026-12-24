//! The attention model (M116 T1, `docs/milestones/M116.md`): things needing
//! the user as an explicit queue with acknowledge/snooze semantics —
//! `AttentionItem{session, reason, since, state(new|seen|snoozed|resolved)}`.
//!
//! One type, one wire shape, no mirror types: the daemon ledger, the store
//! rows, the `inbox.*` protocol payloads and the clients all speak this
//! struct (the `SnoozePreset` precedent). The `reason` reuses the M110
//! [`NotificationKind`] vocabulary — an attention item is raised by a
//! delivered alert, so its reason is the alert's kind.

use crate::notify_policy::NotificationKind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The attention state machine (T1): `new` (raised, not yet presented),
/// `seen` (presented to the user — a jump landed on it), `snoozed` (parked
/// until `snooze_until_ms`), `resolved` (handled — by the user's ack, by a
/// focus of the session, or by completion). Resolved is terminal: a
/// re-delivery under the same identity never resurrects a handled item
/// (INV-14: exactly-once user-visible attention).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttentionState {
    /// Raised by a delivered alert; the user has not seen it yet.
    New,
    /// Presented to the user (a jump landed on it); still needs handling.
    Seen,
    /// Parked by the user until `snooze_until_ms`; returns to `new` on time.
    Snoozed,
    /// Handled (ack / focus / completion); leaves the queue for good (A1).
    Resolved,
}

impl AttentionState {
    /// The stable `snake_case` wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Seen => "seen",
            Self::Snoozed => "snoozed",
            Self::Resolved => "resolved",
        }
    }

    /// Parses the stable wire token (the store row reader).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "new" => Some(Self::New),
            "seen" => Some(Self::Seen),
            "snoozed" => Some(Self::Snoozed),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }

    /// Whether the state still occupies the queue (resolved is terminal).
    #[must_use]
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Resolved)
    }
}

/// One thing needing the user (T1). The identity is the delivered alert's
/// stable dedup id — the same `(session, turn, kind)` value the banner and
/// the lifecycle ledger carry — so a re-notification of the same turn
/// updates the item in place instead of stacking a duplicate. The tab
/// identity rides alongside the session so the jump can route the item to
/// its window without a registry lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AttentionItem {
    /// The stable identity: the delivered alert's dedup id (the primary
    /// key everywhere — ledger, store, wire).
    pub id: String,
    /// The M72 session id, when the reporter published one (T1's
    /// `session`; `None` for the legacy tab-keyed alerts).
    pub session: Option<String>,
    /// The alert kind that raised the item (T1's `reason`).
    pub reason: NotificationKind,
    /// The resolved repo label (display + mute matching).
    pub repo: String,
    /// The reporting browser id (the jump's tab matcher).
    pub browser: String,
    /// The reported window id (the jump's tab matcher).
    pub window_id: i64,
    /// The reported tab id (the jump's tab matcher).
    pub tab_id: i64,
    /// The delivered banner's title (the row's display text; the reporter
    /// caps the page-derived text, and the delivery tail truncates again).
    pub title: String,
    /// When the attention was raised (epoch ms — T1's `since`, the ordering
    /// clock inside a state).
    pub since_ms: u64,
    /// The state (T1: `new|seen|snoozed|resolved`).
    pub state: AttentionState,
    /// `Snoozed` only: when the item returns to `new` (epoch ms); `0`
    /// otherwise.
    pub snooze_until_ms: u64,
    /// When the row last changed (epoch ms — the persistence stamp).
    pub updated_ms: u64,
}

impl AttentionItem {
    /// The total inbox ordering key (A2: "Jump-to-next-alert follows the
    /// same order the inbox displays" — one ordering function decides both):
    /// unresolved attention first (`new` before `seen` before `snoozed`),
    /// oldest raise first inside a state, then the identity for a total,
    /// deterministic order.
    #[must_use]
    pub fn ordering_key(&self) -> (u8, u64, String) {
        let rank = match self.state {
            AttentionState::New => 0,
            AttentionState::Seen => 1,
            AttentionState::Snoozed => 2,
            AttentionState::Resolved => 3,
        };
        (rank, self.since_ms, self.id.clone())
    }

    /// Whether the item may be jump-targeted now: active, not parked, and
    /// carrying a real tab (digest-style repo summaries never carry one —
    /// they have no window to bring forward).
    #[must_use]
    pub fn is_jumpable(&self) -> bool {
        matches!(self.state, AttentionState::New | AttentionState::Seen) && self.window_id != 0
    }
}

#[cfg(test)]
mod tests {
    use super::{AttentionItem, AttentionState};
    use crate::notify_policy::NotificationKind;

    fn item(id: &str, since_ms: u64, state: AttentionState) -> AttentionItem {
        AttentionItem {
            id: id.to_string(),
            session: Some("web:chrome|default|conv-1".to_string()),
            reason: NotificationKind::NeedsAttention,
            repo: "demo".to_string(),
            browser: "chrome".to_string(),
            window_id: 301,
            tab_id: 402,
            title: "agent".to_string(),
            since_ms,
            state,
            snooze_until_ms: 0,
            updated_ms: since_ms,
        }
    }

    /// M116 T1: the state vocabulary round-trips its wire tokens and
    /// `resolved` is the only terminal state.
    #[test]
    fn state_round_trips_and_resolved_is_terminal() {
        for (state, token) in [
            (AttentionState::New, "new"),
            (AttentionState::Seen, "seen"),
            (AttentionState::Snoozed, "snoozed"),
            (AttentionState::Resolved, "resolved"),
        ] {
            assert_eq!(state.as_str(), token);
            assert_eq!(AttentionState::parse(token), Some(state));
            assert_eq!(state.is_active(), state != AttentionState::Resolved);
        }
        assert_eq!(AttentionState::parse("pending"), None);
    }

    /// M116 A2: the ordering key pins the inbox order — unresolved states
    /// rank `new` < `seen` < `snoozed`, oldest first inside a state.
    #[test]
    fn ordering_key_ranks_states_then_age() {
        let new_old = item("a", 1_000, AttentionState::New);
        let new_young = item("b", 2_000, AttentionState::New);
        let seen = item("c", 500, AttentionState::Seen);
        let snoozed = item("d", 100, AttentionState::Snoozed);
        let mut queue = vec![snoozed, seen, new_young.clone(), new_old.clone()];
        queue.sort_by_key(AttentionItem::ordering_key);
        assert_eq!(
            queue
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c", "d"],
            "new(oldest) < new < seen < snoozed"
        );
    }

    /// Only unresolved, unparked items with a real tab are jumpable — the
    /// digest-style repo summaries (window 0) never route a focus.
    #[test]
    fn jumpable_requires_active_state_and_a_tab() {
        assert!(item("a", 1, AttentionState::New).is_jumpable());
        assert!(item("b", 1, AttentionState::Seen).is_jumpable());
        assert!(!item("c", 1, AttentionState::Snoozed).is_jumpable());
        assert!(!item("d", 1, AttentionState::Resolved).is_jumpable());
        let mut headless = item("e", 1, AttentionState::New);
        headless.window_id = 0;
        assert!(!headless.is_jumpable(), "no tab, no jump");
    }
}
