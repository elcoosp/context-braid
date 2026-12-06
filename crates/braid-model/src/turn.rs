//! Turn lifecycle events (M40 T3, `docs/milestones/M40.md`): the daemon
//! derives `turn.started` / `turn.completed` events from the validated
//! status transitions on every `sync_tabs` burst and publishes them on a
//! bounded broadcast channel for later analytics (M185). The turn ids
//! correlate with the notification-dedup ids (`TabKey::alert_dedup_id`) so
//! an analytics consumer can join turns to alerts (H-071).

use serde::Serialize;

/// A turn lifecycle event (M40 T3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnEvent {
    /// A working streak opened (the turn started).
    TurnStarted {
        /// Stable turn id (`TabKey::turn_id` — alert-correlatable).
        turn_id: String,
        /// Epoch-ms of the streak start.
        at_ms: u64,
    },
    /// A confirmed turn completed (the alert path's `turn_completed`).
    TurnCompleted {
        /// Stable turn id — matches the matching [`TurnEvent::TurnStarted`].
        turn_id: String,
        /// Epoch-ms of the completion.
        at_ms: u64,
        /// `at_ms − started_at_ms`: the turn duration (T3).
        duration_ms: u64,
    },
}
