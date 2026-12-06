//! The daemon's turn-event channel (M40 T3, `docs/milestones/M40.md`):
//! a bounded broadcast handle the sync path publishes
//! [`TurnEvent`]s on. M185's analytics subscribe; slow consumers lag
//! instead of growing the channel (INV-13).

use braid_model::TurnEvent;
use tokio::sync::broadcast;

/// Bounded event ring (INV-13): the same cap family as the agent events.
pub const TURN_EVENTS_CHANNEL_CAP: usize = 256;

/// The bounded publish/subscribe handle owned by [`DaemonState`]
/// (`crate::state::DaemonState`).
pub struct TurnEventsHandle {
    tx: broadcast::Sender<TurnEvent>,
}

impl Default for TurnEventsHandle {
    fn default() -> Self {
        Self::new(TURN_EVENTS_CHANNEL_CAP)
    }
}

impl TurnEventsHandle {
    /// A handle with a bounded ring of `cap`.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        let (tx, _rx) = broadcast::channel(cap.max(1));
        Self { tx }
    }

    /// Subscribes to the turn events.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<TurnEvent> {
        self.tx.subscribe()
    }

    /// Publishes one event; with no subscribers the event is dropped
    /// (bounded ring, no allocation churn).
    pub fn publish(&self, event: TurnEvent) {
        // No-subscriber drops are the designed back-pressure (INV-13), not
        // an error to handle.
        let _ = self.tx.send(event);
    }

    /// The current subscriber count (test seam).
    #[must_use]
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }
}
