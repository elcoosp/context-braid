//! M199 example (`docs/milestones/M199.md`): the event streaming
//! surface, end to end on an in-memory store. It publishes synthetic
//! catalogue events, drains the durable tail as NDJSON (the A1
//! reconnect story), then streams an SSE-filtered pass (T1) and prints
//! the resume cursors.
//!
//! Run with `cargo run -p braid-cli --example events_follow_demo` — no
//! daemon installation, no macOS required. The CLI equivalent is
//! `braid events --follow --filter turn.completed`; the API equivalent
//! is `GET /v1/events?follow=1` over the local API socket
//! (`braid local-api --uds-http … --scope events`).

use braid_cli::cli_events::{
    EventStreamFormat, EventStreamOptions, StoreEventFeed, stream_events,
};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_store::{BraidStore, InMemoryStore};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let feed = StoreEventFeed::new(store);
    let bus = feed.bus();

    // The daemon's publish path (M177): every underlying change lands
    // exactly once in the durable log.
    let script = [
        (EventKind::SessionStarted, "s1", 1_000_u64),
        (EventKind::TurnStarted, "s1", 1_100),
        (EventKind::NeedsAttention, "s1", 1_200),
        (EventKind::TurnCompleted, "s1", 1_300),
        (EventKind::SessionUpdated, "s1", 1_400),
        (EventKind::TurnCompleted, "s2", 1_500),
    ];
    println!("publishing {} catalogue events …", script.len());
    for (kind, id, at_ms) in script {
        bus.publish(&Event::new(kind, EventSubject::session(id), at_ms))?;
    }

    // 1. A first consumer drains the tail (NDJSON, the default wire
    //    format) and notes the resume cursor.
    let stop = AtomicBool::new(false);
    let mut sink = Vec::<u8>::new();
    let cursor = stream_events(&feed, &EventStreamOptions::default(), &mut sink, &stop)?;
    println!("\n— consumer 1 drained the tail, resume cursor = {cursor}:");
    print!("{}", String::from_utf8_lossy(&sink));

    // 2. Two more events land while consumer 1 is away.
    bus.publish(&Event::new(
        EventKind::GitDirty,
        EventSubject::repo("context-braid"),
        1_600,
    ))?;
    bus.publish(&Event::new(
        EventKind::CiPassed,
        EventSubject::ci("run-42"),
        1_700,
    ))?;

    // 3. The reconnect with `cursor` receives exactly the missed events
    //    (A1), here narrowed by a filter like `?filter=ci` /
    //    `--filter ci`.
    let resume = EventStreamOptions {
        cursor,
        filters: vec!["ci".to_string()],
        ..EventStreamOptions::default()
    };
    let mut missed = Vec::<u8>::new();
    let new_cursor = stream_events(&feed, &resume, &mut missed, &stop)?;
    println!("\n— consumer 1 reconnects with cursor={cursor} + filter=ci:");
    print!("{}", String::from_utf8_lossy(&missed));
    println!("new resume cursor = {new_cursor}");

    // 4. The SSE spelling (T1) an EventSource consumer would read.
    let sse_options = EventStreamOptions {
        format: EventStreamFormat::Sse,
        ..EventStreamOptions::default()
    };
    let mut frames = Vec::<u8>::new();
    stream_events(&feed, &sse_options, &mut frames, &stop)?;
    println!("\n— SSE frames (Accept: text/event-stream):");
    print!("{}", String::from_utf8_lossy(&frames));

    println!(
        "\nTry it live: braid events --follow --filter turn.completed\n             braid local-api --uds-http /tmp/local-api.sock --scope events\n             curl --unix-socket /tmp/local-api.sock 'http://braid/v1/events?follow=1'"
    );
    Ok(())
}
