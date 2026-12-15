//! The M177 event bus (`docs/milestones/M177.md`): a typed, persisted,
//! replayable internal event stream that rules, analytics, plugins and
//! the local API consume.
//!
//! > **T2.** Implement an in-process bus with bounded retention in the
//! > store (e.g. 7 days), replay by cursor, and back-pressure.
//!
//! This is the daemon-side twin of [`braid_model::event_catalogue`]: it
//! wraps the typed [`Event`] catalogue in a bounded broadcast ring (the
//! `TurnEventsHandle` / `SessionEventsHandle` pattern from M40/M72,
//! INV-13) **and** a durable cursor-replay arm layered over the
//! [`braid_store::BraidStore`] event log. The broadcast arm is for live
//! subscribers (rules, the `braid events` tail); the replay arm is the
//! source of truth — a lagging subscriber that overflowed the ring
//! recovers the missed sequence from the store by cursor (A2).
//!
//! ## Exactly-once (A1)
//!
//! Every `publish` appends exactly one row to the durable log and sends
//! exactly one envelope to the broadcast ring. A flapping caller that
//! re-publishes the *same logical change* within the coalescing window is
//! coalesced to one event (the daemon's sync path keeps the existing
//! transition guards as a second defence). The bus itself never coalesces
//! across distinct kinds/subjects, never drops a published event from the
//! log, and never fans a single publish out to more than one broadcast
//! send. A subscriber therefore sees at most one envelope per `publish`.
//!
//! ## Back-pressure (INV-13)
//!
//! The broadcast ring is bounded ([`EventBusCap::broadcast`]); a lagging
//! subscriber receives `Lagged(n)` instead of growing the channel. The
//! durable log is bounded by the store's `prune_events` retention job
//! (M13: 7 days); the bus exposes [`EventBus::prune`] to drive it.

use anyhow::Result;
use braid_model::event_catalogue::{Event, EventEnvelope, EventKind, EventSubject};
use braid_store::BraidStore;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// Default bounded broadcast ring (INV-13: the same cap family as the
/// agent/turn/session channels).
pub const DEFAULT_BROADCAST_CAP: usize = 256;

/// Default durable retention (T2: "bounded retention in the store (e.g.
/// 7 days)").
pub const DEFAULT_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Default coalescing window (A1: a flapping source re-firing the same
/// `(kind, subject)` within this window is one underlying change). The
/// daemon's sync path already runs on a sub-second cadence, so 1 s
/// collapses a fast flap without hiding a real second change.
pub const DEFAULT_COALESCE_MS: u64 = 1_000;

/// The coalescing cache cap (INV-13: bounded). Entries beyond the cap
/// evict the oldest fire; a real flap survives eviction only past this
/// many distinct `(kind, subject)` pairs.
pub const COALESCE_CACHE_CAP: usize = 128;

/// The bus capacity knobs (INV-13: bounded).
#[derive(Debug, Clone, Copy)]
pub struct EventBusCap {
    /// The broadcast ring size; a lagging subscriber overflows at this
    /// many unread envelopes and recovers via replay.
    pub broadcast: usize,
    /// The coalescing window (A1): a re-fire of the same `(kind, subject)`
    /// within this many milliseconds of the last fire is one underlying
    /// change and is dropped (not persisted, not broadcast).
    pub coalesce_ms: u64,
}

impl Default for EventBusCap {
    fn default() -> Self {
        Self {
            broadcast: DEFAULT_BROADCAST_CAP,
            coalesce_ms: DEFAULT_COALESCE_MS,
        }
    }
}

/// A replay cursor (T2): "replay by cursor". Points *after* a sequence id
/// — replay returns every envelope with `seq > after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayCursor {
    after: i64,
}

impl ReplayCursor {
    /// The start cursor: replay from the very first event. The store's
    /// monotonic ids are 0-based, so "before everything" is `-1`.
    #[must_use]
    pub fn start() -> Self {
        Self { after: -1 }
    }

    /// A cursor pointing after a raw sequence id — the resume seam the
    /// M199 streaming surfaces (`GET /v1/events?cursor=N`, `braid events
    /// --after S`) hand back from their last read
    /// (`docs/milestones/M199.md` A1: a reconnecting client receives
    /// every missed event within retention).
    #[must_use]
    pub fn from_seq(after: i64) -> Self {
        Self { after }
    }

    /// A cursor pointing after `envelope`'s sequence id (replay the tail).
    #[must_use]
    pub fn after(envelope: &EventEnvelope) -> Self {
        Self {
            after: envelope.seq,
        }
    }

    /// The raw `after` sequence id (test seam / CLI display).
    #[must_use]
    pub fn after_seq(self) -> i64 {
        self.after
    }
}

/// The M177 event bus (T2): bounded broadcast + durable cursor replay.
///
/// Holds an `Arc<dyn BraidStore>` so the daemon's owned store is shared
/// with the rest of the effects executor (M13), and so tests inject the
/// in-memory store. The `last_fired` cache drives A1 coalescing (a
/// flapping source re-firing the same `(kind, subject)` within the
/// coalescing window is one underlying change).
pub struct EventBus {
    tx: broadcast::Sender<EventEnvelope>,
    store: Arc<dyn BraidStore>,
    coalesce_ms: u64,
    /// The per-`(kind, subject)` last-fire stamps (INV-13: bounded by
    /// [`COALESCE_CACHE_CAP`], oldest evicted).
    last_fired: Mutex<HashMap<(EventKind, EventSubject), u64>>,
}

impl EventBus {
    /// Builds a bus over `store` with the given capacity knobs.
    #[must_use]
    pub fn new(cap: EventBusCap, store: Arc<dyn BraidStore>) -> Self {
        let (tx, _rx) = broadcast::channel(cap.broadcast.max(1));
        Self {
            tx,
            store,
            coalesce_ms: cap.coalesce_ms,
            last_fired: Mutex::new(HashMap::new()),
        }
    }

    /// Subscribes to the live broadcast ring. A lagging subscriber
    /// overflows at the ring cap and recovers via [`Self::replay`]
    /// (INV-13).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    /// Publishes one event (A1: exactly once per underlying change). A
    /// re-fire of the same `(kind, subject)` within the coalescing window
    /// is a flapping source's duplicate and is dropped — neither persisted
    /// nor broadcast. A distinct kind, subject, or a fire outside the
    /// window is a new underlying change: it appends exactly one row to
    /// the durable log and sends exactly one envelope to the broadcast
    /// ring. With no subscribers the broadcast send is a designed
    /// no-subscriber drop (INV-13); the durable log still records the
    /// change.
    ///
    /// # Errors
    ///
    /// Returns an error only when the durable append fails; the broadcast
    /// arm never fails (no-subscriber drops are not errors).
    pub fn publish(&self, event: &Event) -> Result<()> {
        // A1 coalescing: a flapping re-fire of the same (kind, subject)
        // within the window is one underlying change — drop the duplicate
        // before it touches the log or the ring. This is a check only: the
        // fire is recorded *after* the durable append succeeds, so a
        // failed append never suppresses a retry inside the window.
        if self.is_flapping_duplicate(event) {
            return Ok(());
        }
        // Durable append first (A1: every underlying change is persisted
        // exactly once); the store assigns and RETURNS the monotonic
        // sequence id. Recovering the seq by re-reading "the newest row"
        // would race concurrent publishers into duplicate/crossed seqs.
        let seq =
            self.store
                .record_event(event.kind.as_str(), &event.subject.as_str(), event.at_ms)?;
        self.record_fire(event);
        // Fan the typed envelope to live subscribers; the returned id is
        // the source of truth for the seq.
        let _ = self.tx.send(EventEnvelope::new(seq, event.clone())); // no-subscriber drops: designed back-pressure.
        Ok(())
    }

    /// Replays every envelope with `seq > cursor.after` in append order
    /// (A2: deterministic). Up to `limit` envelopes; pass a large limit
    /// to drain the whole tail.
    ///
    /// # Errors
    ///
    /// Returns an error when the durable read fails.
    pub fn replay(&self, cursor: &ReplayCursor, limit: usize) -> Result<Vec<EventEnvelope>> {
        // The cursor filters in the store query (`events_after`, ascending):
        // taking the newest `limit` first would hand a reconnecting client
        // the newest slice after the cursor instead of the oldest missed
        // events, and the skipped window could never be replayed. Rows
        // whose kind is outside the catalogue are skipped — replay never
        // mis-types an unknown kind into a real one.
        Ok(self
            .store
            .events_after(cursor.after, limit)?
            .into_iter()
            .filter_map(|row| {
                EventKind::parse(&row.kind).map(|kind| {
                    EventEnvelope::new(
                        row.id,
                        Event {
                            kind,
                            subject: EventSubject::from_store(&row.subject),
                            at_ms: row.at_ms,
                        },
                    )
                })
            })
            .collect())
    }

    /// Drives the durable retention job (T2 / M13): deletes events older
    /// than `retention_ms` relative to `now_ms` and returns how many rows
    /// were removed.
    ///
    /// # Errors
    ///
    /// Returns an error when the store delete fails.
    pub fn prune(&self, retention_ms: u64, now_ms: u64) -> Result<usize> {
        self.store.prune_events(retention_ms, now_ms)
    }

    /// A1 helper: returns `true` when `event` is a flapping re-fire of the
    /// last `(kind, subject)` fire within the coalescing window. Never
    /// panics on the mutex poison (treats a poisoned lock as a
    /// non-duplicate so the event is never silently lost).
    fn is_flapping_duplicate(&self, event: &Event) -> bool {
        let Ok(guard) = self.last_fired.lock() else {
            return false; // poisoned: fail open (publish), never lose an event.
        };
        guard
            .get(&(event.kind, event.subject.clone()))
            .is_some_and(|&last_ms| event.at_ms.saturating_sub(last_ms) <= self.coalesce_ms)
    }

    /// A1 helper: records the fire stamp after a successful durable append
    /// (INV-13: the cache is bounded — at the cap, the oldest stamp is
    /// evicted).
    fn record_fire(&self, event: &Event) {
        let Ok(mut guard) = self.last_fired.lock() else {
            return; // poisoned: coalescing degrades to no-op, never blocks publishing.
        };
        if guard.len() >= COALESCE_CACHE_CAP
            && !guard.contains_key(&(event.kind, event.subject.clone()))
            && let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, at_ms)| **at_ms)
                .map(|(key, _)| key.clone())
        {
            guard.remove(&oldest);
        }
        guard.insert((event.kind, event.subject.clone()), event.at_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_start_is_before_every_seq() {
        // The store's ids are 0-based; the start cursor points before id 0.
        assert_eq!(ReplayCursor::start().after_seq(), -1);
    }
}
