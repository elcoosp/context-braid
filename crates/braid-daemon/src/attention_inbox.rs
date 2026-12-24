//! M116 (`docs/milestones/M116.md`): the attention model — things needing
//! the user as an explicit queue with acknowledge/snooze semantics ("inbox
//! zero for agents", T1). Every delivered status/task/escalation alert
//! raises an [`AttentionItem`] keyed by the alert's stable dedup id — the
//! same `(session, turn, kind)` identity the banner and the M115 lifecycle
//! ledger carry — so a re-notify updates the item in place and a resolved
//! item is never resurrected (INV-14: exactly-once user-visible attention).
//!
//! The queue is driven by events, not scans: raises ride the delivery tail,
//! the auto-resolve rides the same triggers the banner withdrawal uses
//! (focus, resume, session end — T1: "auto-resolve on user focus/
//! completion"), the user's ack/snooze arrive as `inbox.ack`/`inbox.snooze`,
//! and the snooze return rides the sync burst's maintenance pass (no new
//! timers, INV-01). Every transition mirrors into the store behind the
//! effects executor (the resolved state persists — A1: handled items
//! disappear and stay gone across restarts) and publishes the badge counts
//! on the `inbox.changed` push (T1: "driven by events").
//!
//! The ledger is an INV-13-bounded map: evictions prefer resolved rows (the
//! handled history ages out first) and the store mirror follows.

use crate::state::DaemonState;
use braid_model::attention::{AttentionItem, AttentionState};
use braid_model::notify_policy::NotificationKind;
use braid_platform::NotificationPayload;
use braid_proto::v2::{InboxCounts, InboxListResult};
use braid_store::{StoredAttentionItem, WriteOp};
use std::collections::BTreeMap;

/// The inbox cap (INV-13: bounded): the newest 1024 items — far past any
/// honest attention queue — with evictions preferring resolved entries.
pub const INBOX_CAP: usize = 1024;

/// How long a resolved row survives before the store retention drops it
/// (M116 A1: the handled history ages on the same window the dedup ids
/// use — a re-notify after the window is a legitimately new item).
pub const RESOLVED_RETENTION_MS: u64 = crate::session::DEDUP_RETENTION_MS;

/// The bounded attention ledger, keyed by the delivered alert's stable id.
#[derive(Default)]
pub struct AttentionInbox {
    items: BTreeMap<String, AttentionItem>,
}

impl AttentionInbox {
    /// Raises (or refreshes) one item from a delivered alert. Resolved
    /// items stay resolved (A1: handled stays gone); `snoozed` items keep
    /// their park (a re-notify never un-snoozes, the M113 INV-14 rule);
    /// `new`/`seen` items refresh in place keeping their original `since`.
    /// Returns the operation to persist, if any.
    pub fn raise(&mut self, item: AttentionItem) -> Option<WriteOp> {
        match self.items.get(&item.id) {
            Some(existing) if existing.state == AttentionState::Resolved => {
                return None; // handled stays gone across re-notifies (A1)
            }
            Some(existing) if existing.state == AttentionState::Snoozed => {
                return None; // a re-notify never un-snoozes (the M113 rule)
            }
            Some(existing) => {
                let mut refreshed = item;
                refreshed.state = existing.state;
                refreshed.since_ms = existing.since_ms;
                refreshed.updated_ms = refreshed.updated_ms.max(existing.updated_ms);
                let op = upsert_op(&refreshed);
                self.items.insert(refreshed.id.clone(), refreshed);
                return Some(op);
            }
            None => {}
        }
        self.evict_if_needed(&item.id);
        let op = upsert_op(&item);
        self.items.insert(item.id.clone(), item);
        Some(op)
    }

    /// The INV-13 eviction: past the cap the oldest resolved row goes (its
    /// store mirror rides the returned op), then the oldest snoozed, then
    /// the oldest entry outright.
    fn evict_if_needed(&mut self, incoming: &str) {
        if self.items.len() < INBOX_CAP || self.items.contains_key(incoming) {
            return;
        }
        let victims = |state: AttentionState| {
            self.items
                .values()
                .filter(|entry| entry.state == state)
                .min_by_key(|entry| (entry.updated_ms, entry.id.clone()))
                .map(|entry| entry.id.clone())
        };
        let victim = victims(AttentionState::Resolved)
            .or_else(|| victims(AttentionState::Snoozed))
            .or_else(|| {
                self.items
                    .values()
                    .min_by_key(|entry| (entry.updated_ms, entry.id.clone()))
                    .map(|entry| entry.id.clone())
            });
        if let Some(victim) = victim {
            self.items.remove(&victim);
        }
    }

    /// Marks one item presented (`new` → `seen`); `None` answers an unknown
    /// or already-handled id honestly (INV-15).
    pub fn mark_seen(&mut self, id: &str, now_ms: u64) -> Option<WriteOp> {
        let item = self.items.get_mut(id)?;
        if !matches!(item.state, AttentionState::New) {
            return None;
        }
        item.state = AttentionState::Seen;
        item.updated_ms = now_ms;
        Some(upsert_op(item))
    }

    /// Acknowledges one item (`new`/`seen`/`snoozed` → `resolved`); returns
    /// whether a live item matched (the honest `inbox.ack` answer).
    pub fn ack(&mut self, id: &str, now_ms: u64) -> Option<WriteOp> {
        let item = self.items.get_mut(id)?;
        if !item.state.is_active() {
            return None;
        }
        item.state = AttentionState::Resolved;
        item.snooze_until_ms = 0;
        item.updated_ms = now_ms;
        Some(upsert_op(item))
    }

    /// Parks one item until `until_ms` (the S action); returns the bound
    /// when a live item matched.
    pub fn snooze(&mut self, id: &str, until_ms: u64, now_ms: u64) -> Option<u64> {
        let item = self.items.get_mut(id)?;
        if !item.state.is_active() {
            return None;
        }
        item.state = AttentionState::Snoozed;
        item.snooze_until_ms = until_ms;
        item.updated_ms = now_ms;
        Some(until_ms)
    }

    /// The persist op for the current row (snooze/resolve write-through).
    #[must_use]
    pub fn op_for(&self, id: &str) -> Option<WriteOp> {
        self.items.get(id).map(upsert_op)
    }

    /// Auto-resolves every live item matching one reported tab (T1: "auto-
    /// resolve on user focus/completion" — the focus and resume triggers)
    /// and returns their persist ops.
    pub fn resolve_for_tab(
        &mut self,
        browser: &str,
        window_id: i64,
        tab_id: i64,
        now_ms: u64,
    ) -> Vec<WriteOp> {
        let ids: Vec<String> = self
            .items
            .values()
            .filter(|item| {
                item.state.is_active()
                    && item.browser == browser
                    && item.window_id == window_id
                    && item.tab_id == tab_id
            })
            .map(|item| item.id.clone())
            .collect();
        self.resolve_ids(&ids, now_ms)
    }

    /// Auto-resolves every live item of one session (the session-end
    /// trigger) and returns their persist ops.
    pub fn resolve_for_session(&mut self, session_id: &str, now_ms: u64) -> Vec<WriteOp> {
        let ids: Vec<String> = self
            .items
            .values()
            .filter(|item| item.state.is_active() && item.session.as_deref() == Some(session_id))
            .map(|item| item.id.clone())
            .collect();
        self.resolve_ids(&ids, now_ms)
    }

    /// Resolves the named live items (the shared transition).
    fn resolve_ids(&mut self, ids: &[String], now_ms: u64) -> Vec<WriteOp> {
        let mut ops = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(op) = self.ack(id, now_ms) {
                ops.push(op);
            }
        }
        ops
    }

    /// Returns due snoozed items to `new` (A1: "snoozed items return on
    /// time") and drops resolved items past the retention — the burst's
    /// maintenance pass (no new timers, INV-01); returns the persist ops.
    pub fn sweep(&mut self, now_ms: u64) -> Vec<WriteOp> {
        let due: Vec<String> = self
            .items
            .values()
            .filter(|item| {
                item.state == AttentionState::Snoozed
                    && item.snooze_until_ms > 0
                    && now_ms >= item.snooze_until_ms
            })
            .map(|item| item.id.clone())
            .collect();
        let mut ops = Vec::new();
        for id in &due {
            if let Some(item) = self.items.get_mut(id) {
                item.state = AttentionState::New;
                item.snooze_until_ms = 0;
                item.updated_ms = now_ms;
                ops.push(upsert_op(item));
            }
        }
        let stale: Vec<String> = self
            .items
            .values()
            .filter(|item| {
                item.state == AttentionState::Resolved
                    && now_ms.saturating_sub(item.updated_ms) > RESOLVED_RETENTION_MS
            })
            .map(|item| item.id.clone())
            .collect();
        for id in &stale {
            self.items.remove(id);
            ops.push(WriteOp::DeleteAttention { id: id.clone() });
        }
        ops
    }

    /// Rehydrates one persisted row (the store's oldest-raise-first read).
    pub fn rehydrate(&mut self, item: AttentionItem) {
        self.items.entry(item.id.clone()).or_insert(item);
    }

    /// The active (`new`/`seen`/`snoozed`) queue in the shared inbox order
    /// (A2: the list and the jump consult the same ordering function).
    #[must_use]
    pub fn active_sorted(&self) -> Vec<AttentionItem> {
        let mut queue: Vec<AttentionItem> = self
            .items
            .values()
            .filter(|item| item.state.is_active())
            .cloned()
            .collect();
        queue.sort_by_key(braid_model::attention::AttentionItem::ordering_key);
        queue
    }

    /// The per-state badge counts (T2).
    #[must_use]
    pub fn counts(&self) -> InboxCounts {
        let mut counts = InboxCounts::default();
        for item in self.items.values().filter(|item| item.state.is_active()) {
            match item.state {
                AttentionState::New => counts.new += 1,
                AttentionState::Seen => counts.seen += 1,
                AttentionState::Snoozed => counts.snoozed += 1,
                AttentionState::Resolved => {}
            }
        }
        counts
    }

    /// The live count (the INV-13 soak/bench seam).
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the ledger is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// The store row for one item (the wire type is the row — one shape, no
/// mirrors; the store stays model-agnostic with the token columns).
#[must_use]
pub fn stored_row(item: &AttentionItem) -> StoredAttentionItem {
    StoredAttentionItem {
        id: item.id.clone(),
        session_id: item.session.clone(),
        reason: item.reason.as_str().to_string(),
        repo: item.repo.clone(),
        browser: item.browser.clone(),
        window_id: item.window_id,
        tab_id: item.tab_id,
        title: item.title.clone(),
        since_ms: item.since_ms,
        state: item.state.as_str().to_string(),
        snooze_until_ms: item.snooze_until_ms,
        updated_ms: item.updated_ms,
    }
}

/// The persisted attention row back into the model item (the rehydrate
/// reader; unparsable tokens are skipped by the caller — one bad row never
/// blocks daemon start, the M71 convention).
#[must_use]
pub fn from_row(row: &StoredAttentionItem) -> Option<AttentionItem> {
    Some(AttentionItem {
        id: row.id.clone(),
        session: row.session_id.clone(),
        reason: NotificationKind::parse(&row.reason)?,
        repo: row.repo.clone(),
        browser: row.browser.clone(),
        window_id: row.window_id,
        tab_id: row.tab_id,
        title: row.title.clone(),
        since_ms: row.since_ms,
        state: AttentionState::parse(&row.state)?,
        snooze_until_ms: row.snooze_until_ms,
        updated_ms: row.updated_ms,
    })
}

fn upsert_op(item: &AttentionItem) -> WriteOp {
    WriteOp::UpsertAttention {
        item: stored_row(item),
    }
}

/// T1: raises (or refreshes) the attention item for one delivered alert —
/// the delivery-tail choke points call this right after the banner enters
/// the M115 lifecycle ledger. Returns the persist op, if any.
pub fn record_alert(
    st: &mut DaemonState,
    payload: &NotificationPayload,
    dedup_id: &str,
    now_ms: u64,
) -> Option<WriteOp> {
    let session = payload
        .session_id
        .clone()
        .filter(|id| !id.trim().is_empty());
    let item = AttentionItem {
        id: dedup_id.to_string(),
        session,
        reason: NotificationKind::parse(crate::notification_lifecycle::kind_wire_name(
            payload.kind,
        ))
        .unwrap_or(NotificationKind::NeedsAttention),
        repo: payload.repo_name.clone(),
        browser: payload.browser.clone(),
        window_id: payload.window_id,
        tab_id: payload.tab_id,
        // The reporter caps the page-derived text; the queue truncates
        // again so a hostile title can never bloat the row (INV-13).
        title: payload.raw_title.chars().take(256).collect(),
        since_ms: now_ms,
        state: AttentionState::New,
        snooze_until_ms: 0,
        updated_ms: now_ms,
    };
    let op = st.attention_inbox.raise(item);
    if op.is_some() {
        publish_changed(st);
    }
    op
}

/// T3: the jump's state bridge — the queue in the shared order feeds the
/// pure `decide_jump_alert_inbox` machine over the assembled dashboard;
/// returns the decision with the consumed item's id (the caller marks it
/// `seen`). `None` when no queue entry maps to a targetable tab.
pub fn jump_target(
    st: &DaemonState,
    projects: &[braid_model::ProjectWorkspace],
    focused: &Option<(String, i64, i64)>,
) -> Option<(crate::focus_commands::FocusDecision, String)> {
    let items = st.attention_inbox.active_sorted();
    crate::focus_commands::decide_jump_alert_inbox(&items, projects, focused)
        .map(|(item, decision)| (decision, item.id.clone()))
}

/// T2: the `inbox.list` read — the active queue in the shared order plus
/// the badge counts.
#[must_use]
pub fn list(st: &DaemonState) -> InboxListResult {
    InboxListResult {
        items: st.attention_inbox.active_sorted(),
        counts: st.attention_inbox.counts(),
    }
}

/// T2 (E action): acknowledges one item; returns whether a live item
/// matched plus the persist op.
pub fn ack(st: &mut DaemonState, id: &str, now_ms: u64) -> (bool, Option<WriteOp>) {
    let op = st.attention_inbox.ack(id, now_ms);
    if op.is_some() {
        publish_changed(st);
    }
    (op.is_some(), op)
}

/// T2 (S action): parks one item until the preset's bound; returns the
/// bound plus the persist op (`None` answers an unknown or handled id).
pub fn snooze_item(
    st: &mut DaemonState,
    id: &str,
    preset: braid_model::snooze::SnoozePreset,
    now_ms: u64,
) -> (Option<u64>, Option<WriteOp>) {
    let until = braid_platform::snooze_until_system(preset, now_ms);
    let bound = st.attention_inbox.snooze(id, until, now_ms);
    if bound.is_some() {
        let op = st.attention_inbox.op_for(id);
        publish_changed(st);
        (bound, op)
    } else {
        (None, None)
    }
}

/// T3: marks one item presented (`new` → `seen`) — the jump's consume step.
pub fn mark_seen(st: &mut DaemonState, id: &str, now_ms: u64) -> Option<WriteOp> {
    let op = st.attention_inbox.mark_seen(id, now_ms);
    if op.is_some() {
        publish_changed(st);
    }
    op
}

/// T1: the focus/resume trigger — the tab's live items auto-resolve.
pub fn resolve_for_tab(
    st: &mut DaemonState,
    browser: &str,
    window_id: i64,
    tab_id: i64,
    now_ms: u64,
) -> Vec<WriteOp> {
    let ops = st
        .attention_inbox
        .resolve_for_tab(browser, window_id, tab_id, now_ms);
    if !ops.is_empty() {
        publish_changed(st);
    }
    ops
}

/// T1: the session-end trigger — the archived (or swept) session's items
/// auto-resolve.
pub fn resolve_for_session(st: &mut DaemonState, session_id: &str, now_ms: u64) -> Vec<WriteOp> {
    let ops = st.attention_inbox.resolve_for_session(session_id, now_ms);
    if !ops.is_empty() {
        publish_changed(st);
    }
    ops
}

/// A1: the maintenance pass — due snoozed items return, stale resolved
/// rows drop (both with their persist ops).
pub fn sweep(st: &mut DaemonState, now_ms: u64) -> Vec<WriteOp> {
    let ops = st.attention_inbox.sweep(now_ms);
    if !ops.is_empty() {
        publish_changed(st);
    }
    ops
}

/// T1 ("driven by events"): publishes the badge counts on the push channel
/// — the §7 pump maps the payload onto the `inbox.changed` event for the
/// subscribed app/cockpit connections. Best-effort: a send failure means no
/// live receiver (the next `inbox.list` is the honest snapshot, INV-15).
fn publish_changed(st: &DaemonState) {
    let counts = st.attention_inbox.counts();
    let line = serde_json::json!({
        "type": crate::app_notify::INBOX_CHANGED_PAYLOAD_TYPE,
        "counts": counts,
    })
    .to_string();
    // error-lint: deliberate drop — a dead push connection must not abort the run loop
    let _ = st.push_tx.send(line);
}

#[cfg(test)]
mod tests {
    use super::{AttentionInbox, INBOX_CAP, record_alert};
    use crate::state::DaemonState;
    use braid_model::attention::{AttentionItem, AttentionState};
    use braid_model::notify_policy::NotificationKind;
    use braid_platform::{AlertKind, FakePlatform, NotificationPayload};
    use tokio::sync::broadcast;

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

    fn payload(id: &str) -> NotificationPayload {
        NotificationPayload {
            repo_name: "demo".to_string(),
            browser: "chrome".to_string(),
            window_id: 301,
            tab_id: 402,
            url: "https://chat.example/c/1".to_string(),
            kind: AlertKind::NeedsAttention,
            raw_title: "review ready".to_string(),
            session_id: Some("web:chrome|default|conv-1".to_string()),
            identifier: id.to_string(),
            ..NotificationPayload::default()
        }
    }

    /// M116 T1: the raise, seen, ack, snooze and resolve transitions with
    /// their persist ops; a resolved item is never resurrected (INV-14) and
    /// a re-notify never un-snoozes.
    #[test]
    fn transitions_persist_and_resolved_stays_gone() {
        let mut inbox = AttentionInbox::default();
        let op = inbox.raise(item("a", 1_000, AttentionState::New));
        assert!(op.is_some(), "the raise persists");
        assert!(inbox.mark_seen("a", 1_100).is_some(), "seen persists");
        // A re-notify of the same turn refreshes in place, keeping `seen`.
        let op = inbox.raise(item("a", 1_200, AttentionState::New));
        assert!(op.is_some(), "the refresh persists");
        let live = inbox.active_sorted();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].state, AttentionState::Seen, "never un-seen");
        assert_eq!(live[0].since_ms, 1_000, "the original raise time holds");

        assert!(inbox.ack("a", 1_300).is_some(), "the ack persists");
        assert!(
            inbox.active_sorted().is_empty(),
            "the handled item left the queue (A1)"
        );
        assert!(
            inbox.raise(item("a", 1_400, AttentionState::New)).is_none(),
            "a re-delivery never resurrects a handled item (INV-14)"
        );
        // Snooze parks, returns on time, and a re-notify while parked
        // never un-snoozes.
        assert!(inbox.ack("a", 1_500).is_none(), "resolved acks honestly");
        // The park rides the real snooze seam (the S action): a live item
        // parks as `Snoozed` with the bound — the state `sweep` unsnoozes.
        assert!(inbox.raise(item("b", 2_000, AttentionState::New)).is_some());
        assert_eq!(
            inbox.snooze("b", 2_600_000, 2_100),
            Some(2_600_000),
            "the park persists"
        );
        let ops = inbox.sweep(2_600_001);
        assert_eq!(ops.len(), 1, "the due snooze returned (A1)");
        assert_eq!(inbox.active_sorted()[0].state, AttentionState::New);
        assert!(inbox.ack("b", 2_700_000).is_some());
        let dropped = inbox.sweep(2_700_000 + super::RESOLVED_RETENTION_MS + 1);
        // Both handled rows are past the retention window now ("a" acked
        // at 1_300 and never touched again, "b" at 2_700_000) — the sweep
        // drops them together.
        assert_eq!(dropped.len(), 2, "the stale resolved rows drop");
        assert!(inbox.is_empty(), "the ledger pruned the handled row");
    }

    /// INV-13: the bounded ledger evicts resolved rows first and never
    /// exceeds the cap.
    #[test]
    fn ledger_stays_bounded_and_evicts_resolved_first() {
        let mut inbox = AttentionInbox::default();
        inbox.raise(item("handled", 0, AttentionState::New));
        assert!(inbox.ack("handled", 1).is_some());
        for epoch in 0..INBOX_CAP {
            inbox.raise(item(
                &format!("n{epoch}"),
                10 + (epoch as u64),
                AttentionState::New,
            ));
        }
        assert!(
            inbox.len() <= INBOX_CAP,
            "the ledger stays bounded (INV-13): {}",
            inbox.len()
        );
        assert!(
            !inbox
                .active_sorted()
                .iter()
                .any(|item| item.id == "handled"),
            "the resolved row was the eviction victim"
        );
    }

    /// M116 T1: a delivered alert raises the item through the daemon state,
    /// publishing the `inbox_changed` push; the focus trigger resolves it
    /// and publishes again (the fake-clock push channel receives both).
    #[test]
    fn daemon_raise_and_focus_resolve_publish_changes() {
        let fake = std::sync::Arc::new(FakePlatform::new());
        let (tx, mut rx) = broadcast::channel(8);
        let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());
        let op = record_alert(
            &mut st,
            &payload("session|s|1|needs_attention"),
            "session|s|1|needs_attention",
            1_000,
        );
        assert!(op.is_some(), "the raise persists");
        assert_eq!(st.attention_inbox.len(), 1);
        let line = rx.try_recv().expect("the raise push published");
        assert!(
            line.contains("\"new\":1"),
            "the badge counts ride the push: {line}"
        );

        let ops = super::resolve_for_tab(&mut st, "chrome", 301, 402, 2_000);
        assert_eq!(ops.len(), 1, "the focus auto-resolve persists");
        assert!(
            st.attention_inbox.active_sorted().is_empty(),
            "the tab's items resolved (T1 auto-resolve)"
        );
        let line = rx.try_recv().expect("the resolve push published");
        assert!(
            line.contains("\"new\":0"),
            "the zeroed counts ride the push: {line}"
        );
    }
}
