//! M177 — Event bus and event catalogue (`docs/milestones/M177.md`):
//! a typed, persisted, replayable internal event stream.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Events are emitted exactly once per underlying change (tests
//! > with simulated flapping).
//! > **A2.** Replay from a cursor reproduces the same sequence
//! > deterministically.
//!
//! The deterministic `InMemoryStore` (M12 T3) and a fake clock drive every
//! timestamp; no sleeps, no macOS.

use braid_daemon::event_bus::{EventBus, EventBusCap, ReplayCursor};
use braid_model::event_catalogue::{Event, EventEnvelope, EventKind, EventSubject};
use braid_store::{BraidStore, InMemoryStore};
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

fn store() -> std::sync::Arc<InMemoryStore> {
    std::sync::Arc::new(InMemoryStore::new())
}

#[tokio::test]
async fn a1_exactly_once_per_underlying_change_with_flapping() {
    // A1: "Events are emitted exactly once per underlying change (tests
    // with simulated flapping)." A git.dirty observation that flaps — the
    // source re-fires the *same* (kind, subject) within the coalescing
    // window — must surface exactly one `git.dirty` event, not three.
    // Distinct state transitions (dirty → clean → dirty) are distinct
    // changes and each fires once.
    let st = store();
    let bus = EventBus::new(EventBusCap::default(), st.clone());
    let mut rx = bus.subscribe();

    let repo = EventSubject::repo("braid");
    // Flapping: the same dirty observation re-fires three times. One
    // underlying change → one event.
    bus.publish(&Event::new(EventKind::GitDirty, repo.clone(), T0))
        .unwrap();
    bus.publish(&Event::new(EventKind::GitDirty, repo.clone(), T0 + 1))
        .unwrap();
    bus.publish(&Event::new(EventKind::GitDirty, repo.clone(), T0 + 2))
        .unwrap();

    let mut seen_dirty = 0usize;
    while let Ok(envelope) = rx.try_recv() {
        if envelope.payload.kind == EventKind::GitDirty {
            seen_dirty += 1;
        }
    }
    // Exactly-once per underlying change: a flapping re-fire is coalesced
    // to one event on the broadcast ring.
    assert_eq!(
        seen_dirty, 1,
        "flapping must not duplicate git.dirty events"
    );

    // The durable log records the coalesced change exactly once (the
    // persisted arm of exactly-once): one append for one underlying change.
    let recent = st.recent_events(64).expect("read events");
    assert_eq!(
        recent.len(),
        1,
        "a flapped re-fire is persisted once, not three times"
    );

    // A distinct state transition (dirty → clean) is a new change and
    // fires once.
    bus.publish(&Event::new(EventKind::GitClean, repo.clone(), T0 + 3))
        .unwrap();
    let recent = st.recent_events(64).expect("read events");
    assert_eq!(recent.len(), 2, "a distinct transition is a new change");
}

#[tokio::test]
async fn a2_replay_from_cursor_reproduces_sequence_deterministically() {
    // A2: "Replay from a cursor reproduces the same sequence
    // deterministically."
    let st = store();
    let bus = EventBus::new(EventBusCap::default(), st.clone());

    let events = [
        Event::new(EventKind::SessionStarted, EventSubject::session("s1"), T0),
        Event::new(
            EventKind::TurnCompleted,
            EventSubject::session("s1"),
            T0 + 100,
        ),
        Event::new(
            EventKind::ArtifactReceived,
            EventSubject::artifact("art-1"),
            T0 + 200,
        ),
        Event::new(EventKind::ConfigChanged, EventSubject::global(), T0 + 300),
    ];
    for ev in &events {
        bus.publish(ev).unwrap();
    }

    // Replay from the start cursor: the full sequence, in order.
    let cursor = ReplayCursor::start();
    let replayed: Vec<EventEnvelope> = bus.replay(&cursor, 64).expect("replay");
    assert_eq!(replayed.len(), events.len());
    for (got, want) in replayed.iter().zip(events.iter()) {
        assert_eq!(got.payload.kind, want.kind);
        assert_eq!(got.payload.subject, want.subject);
        assert_eq!(got.payload.at_ms, want.at_ms);
    }

    // The replayed sequence ids are monotonically increasing and stable
    // across a second replay (deterministic).
    let replayed2 = bus.replay(&cursor, 64).expect("replay again");
    assert_eq!(
        replayed, replayed2,
        "replay from the same cursor is deterministic"
    );
    let seqs: Vec<i64> = replayed.iter().map(|e| e.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(seqs, sorted, "replay preserves append order");

    // A cursor advanced past the first two events replays only the tail.
    let after_two = ReplayCursor::after(&replayed[1]);
    let tail = bus.replay(&after_two, 64).expect("replay tail");
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].payload.kind, EventKind::ArtifactReceived);
    assert_eq!(tail[1].payload.kind, EventKind::ConfigChanged);
}

#[tokio::test]
async fn bounded_ring_backpressure_drops_for_lagging_subscribers() {
    // INV-13: a lagging subscriber receives a Lagged(n) error instead of
    // unbounded growth; the durable log still records every event.
    let st = store();
    // A cap of 2 so a third publish overflows a slow subscriber's ring.
    // Coalescing disabled (0 ms) so the three distinct subjects all fire.
    let bus = EventBus::new(
        EventBusCap {
            broadcast: 2,
            coalesce_ms: 0,
        },
        st.clone(),
    );
    let mut rx = bus.subscribe();

    for i in 0..3 {
        bus.publish(&Event::new(
            EventKind::ConfigChanged,
            EventSubject::config(&format!("k{i}")),
            T0 + i,
        ))
        .unwrap();
    }

    // The slow subscriber lags; broadcast guarantees at most `cap` events
    // before a Lagged error. The exact count is unspecified, but it must
    // surface the back-pressure (Err), never silently grow.
    let mut ok = 0usize;
    let mut lagged = false;
    loop {
        match rx.try_recv() {
            Ok(_) => ok += 1,
            Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                break;
            }
        }
    }
    assert!(lagged, "a lagging subscriber must see Lagged back-pressure");
    assert!(ok <= 2, "the bounded ring caps delivered events");

    // The durable log is the source of truth: replay recovers the full
    // sequence even after the broadcast ring overflowed.
    let replayed = bus
        .replay(&ReplayCursor::start(), 64)
        .expect("replay after overflow");
    assert_eq!(replayed.len(), 3, "replay recovers overflowed broadcasts");
}

#[tokio::test]
async fn events_carry_ids_and_metadata_never_content() {
    // T3: "Redaction at the source (events carry ids and metadata, never
    // content)." No event payload field is named `content`, `body`,
    // `prompt`, `title` or `url`; the subject is an opaque id.
    let st = store();
    let bus = EventBus::new(EventBusCap::default(), st);
    let mut rx = bus.subscribe();
    bus.publish(&Event::new(
        EventKind::ArtifactReceived,
        EventSubject::artifact("sha-abc"),
        T0,
    ))
    .unwrap();
    let envelope = rx.try_recv().expect("one event");
    let json = serde_json::to_string(&envelope).expect("serialize");
    assert!(!json.contains("content"), "no content field leaks");
    assert!(!json.contains("prompt"), "no prompt field leaks");
    assert!(!json.contains("\"title\""), "no title field leaks");
    assert!(envelope.payload.subject.as_str().contains("sha-abc"));
}
