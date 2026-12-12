//! M177 demo (`docs/milestones/M177.md`): drives the typed event bus over
//! the in-memory store — publishes a small catalogue trace, shows the live
//! broadcast subscribers receiving one envelope per underlying change (A1),
//! and replays the durable log from a cursor deterministically (A2).
//!
//! ```sh
//! cargo run -p braid-daemon --example event_bus_demo
//! ```

use anyhow::Result;
use braid_daemon::event_bus::{EventBus, EventBusCap, ReplayCursor};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_store::InMemoryStore;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

fn main() -> Result<()> {
    let store = Arc::new(InMemoryStore::new());
    let bus = EventBus::new(EventBusCap::default(), store);
    let mut live = bus.subscribe();

    println!("M177 event bus — publish, subscribe, replay\n");

    // A small catalogue trace: one session, one turn, one artifact, one
    // config change.
    let trace = [
        Event::new(EventKind::SessionStarted, EventSubject::session("s1"), T0),
        Event::new(EventKind::TurnStarted, EventSubject::turn("t1"), T0 + 1_000),
        Event::new(
            EventKind::TurnCompleted,
            EventSubject::turn("t1"),
            T0 + 4_500,
        ),
        Event::new(
            EventKind::ArtifactReceived,
            EventSubject::artifact("sha-9f2a"),
            T0 + 5_000,
        ),
        Event::new(
            EventKind::ConfigChanged,
            EventSubject::config("notifications.enabled"),
            T0 + 6_000,
        ),
    ];
    for ev in &trace {
        bus.publish(ev)?;
    }

    // A1 — flapping: the same git.dirty observation re-fires three times
    // within the coalescing window. The bus surfaces exactly one event.
    let repo = EventSubject::repo("braid");
    for i in 0..3 {
        bus.publish(&Event::new(
            EventKind::GitDirty,
            repo.clone(),
            T0 + 7_000 + i,
        ))?;
    }
    println!("A1 — flapping git.dirty x3 coalesced to one underlying change:");

    // Drain the live broadcast ring.
    let mut broadcast_count = 0usize;
    while let Ok(envelope) = live.try_recv() {
        broadcast_count += 1;
        println!(
            "  live  seq={} {} {} @{}ms",
            envelope.seq,
            envelope.payload.kind.as_str(),
            envelope.payload.subject,
            envelope.payload.at_ms - T0,
        );
    }
    println!("  -> {broadcast_count} envelopes delivered to the live subscriber\n");

    // A2 — replay from the start cursor reproduces the full durable
    // sequence deterministically (the flapped duplicate is not in the log).
    let replayed = bus.replay(&ReplayCursor::start(), 64)?;
    println!("A2 — replay from the start cursor (durable log):");
    for envelope in &replayed {
        println!(
            "  replay seq={} {} {} @{}ms",
            envelope.seq,
            envelope.payload.kind.as_str(),
            envelope.payload.subject,
            envelope.payload.at_ms - T0,
        );
    }
    println!(
        "  -> {} envelopes replayed (flapped duplicate excluded)\n",
        replayed.len()
    );

    // A cursor advanced past the turn events replays only the tail.
    let after_turn = ReplayCursor::after(&replayed[2]);
    let tail = bus.replay(&after_turn, 64)?;
    println!(
        "Replay from a cursor after seq={} (the tail):",
        after_turn.after_seq()
    );
    for envelope in &tail {
        println!(
            "  replay seq={} {} {} @{}ms",
            envelope.seq,
            envelope.payload.kind.as_str(),
            envelope.payload.subject,
            envelope.payload.at_ms - T0,
        );
    }
    println!("  -> {} envelopes in the tail", tail.len());
    Ok(())
}
