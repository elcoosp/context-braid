//! M199 — Event streaming interface (`docs/milestones/M199.md`).
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M199 A1** — "A client reconnecting with a cursor receives all
//!   missed events within retention."
//!   (see `a1_reconnecting_client_receives_missed_events` — a real
//!   HTTP-over-UDS client reads the stream to seq 3, disconnects, two
//!   more events publish, and the reconnect with `cursor=3` replays
//!   exactly the missed envelopes)
//! - **M199 A2** — "Slow clients cannot affect the daemon."
//!   (see `a2_slow_clients_cannot_affect_the_daemon` — a stalled follower
//!   holds only its own stream slot; publishes keep landing and the
//!   accept loop keeps answering; the bounded slot cap refuses with
//!   `503` instead of queueing (INV-13))
//! - **M199 T1** — "SSE/NDJSON streaming over the local API; `braid
//!   events --follow --filter`; resume with cursors; per-client
//!   backpressure." (see `t1_ndjson_sse_filters_and_resume` and
//!   `t1_stream_events_follows_until_stop` — the follow core the CLI's
//!   `braid events --follow --filter` drives)
//! - **M199 T2** — "Scopes limit which events a client may read."
//!   (see `t2_scopes_limit_event_reads`)

use anyhow::Result;
use braid_cli::cli_events::{
    EventFeed, EventStreamFormat, EventStreamOptions, StoreEventFeed, encode_envelope,
    matches_filters, stream_events,
};
use braid_cli::local_api::{LocalApiConfig, LocalApiServer, SCOPE_EVENTS, SCOPE_READ};
use braid_cli::mcp_server::{McpBackend, McpToolError};
use braid_model::event_catalogue::{Event, EventEnvelope, EventKind, EventSubject};
use braid_store::InMemoryStore;
use std::io::{BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A deterministic backend — the events stream rides the same server as
/// the REST routes, so the shape matches the M198 acceptance fake.
#[derive(Default)]
struct FakeBackend;

impl McpBackend for FakeBackend {
    fn list_workspaces(
        &self,
    ) -> Result<Vec<braid_cli::mcp_server::WorkspaceSummary>, McpToolError> {
        Ok(Vec::new())
    }

    fn get_session_status(
        &self,
        session_ref: &str,
    ) -> Result<braid_cli::mcp_server::SessionStatusSummary, McpToolError> {
        Err(McpToolError::new(
            "not_found",
            format!("no session matches {session_ref:?}"),
        ))
    }

    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError> {
        Ok(format!("# Context pack: {repo_name}\n"))
    }

    fn list_artifacts(
        &self,
        _limit: usize,
    ) -> Result<Vec<braid_cli::mcp_server::ArtifactSummary>, McpToolError> {
        Ok(Vec::new())
    }

    fn focus_workspace(&self, _repo_name: &str) -> Result<(), McpToolError> {
        Ok(())
    }

    fn read_resource(&self, uri: &str) -> Result<String, McpToolError> {
        Err(McpToolError::new(
            "not_found",
            format!("unknown resource: {uri}"),
        ))
    }
}

/// Publishes one synthetic event and returns it.
fn publish(feed: &StoreEventFeed, kind: EventKind, id: &str, at_ms: u64) {
    let event = Event::new(kind, EventSubject::session(id), at_ms);
    // The test bus is in-memory: a publish cannot fail.
    let _published = feed.bus().publish(&event);
}

/// An events-scoped server over `feed` (the documented `--scope events`
/// surface).
fn events_server(feed: Arc<StoreEventFeed>) -> LocalApiServer<FakeBackend> {
    let feed: Arc<dyn EventFeed> = feed;
    LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            scopes: vec![SCOPE_READ.to_string(), SCOPE_EVENTS.to_string()],
            ..LocalApiConfig::default()
        },
    )
    .with_events(feed)
}

/// Binds a test socket inside `dir`.
fn bind_socket(dir: &tempfile::TempDir) -> Result<(std::path::PathBuf, UnixListener)> {
    let path = dir.path().join("events.sock");
    let listener = UnixListener::bind(&path)?;
    Ok((path, listener))
}

/// Sends one HTTP request over `stream` and returns the raw response
/// (head + body) read to EOF — for non-follow streams the server closes,
/// so EOF is the natural end.
fn request_raw(stream: &mut UnixStream, request: &str) -> Result<String> {
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut response = String::new();
    let mut reader = BufReader::new(stream.try_clone()?);
    reader.read_to_string(&mut response)?;
    Ok(response)
}

/// Splits one raw HTTP response into (head, body).
fn split_response(raw: &str) -> (&str, &str) {
    raw.split_once("\r\n\r\n").unwrap_or((raw, ""))
}

/// Extracts the `seq` of every streamed payload in `body` — NDJSON lines
/// and SSE `data:` frames both.
fn seqs_of(body: &str) -> Vec<i64> {
    body.lines()
        .filter(|line| !line.is_empty() && !line.starts_with("id: "))
        .map(|line| line.strip_prefix("data: ").unwrap_or(line))
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|value| value.get("seq").and_then(serde_json::Value::as_i64))
        .collect()
}

/// Flips the server's stop flag and unblocks its accept loop on drop —
/// so a failing assertion (panic while unwinding the scope) cannot
/// deadlock `thread::scope` against the still-accepting server thread.
struct StopGuard<'a> {
    stop: &'a AtomicBool,
    path: std::path::PathBuf,
}

impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.path);
    }
}

/// M199 A1 — "A client reconnecting with a cursor receives all missed
/// events within retention." Client one drains the stream to seq 3 and
/// disconnects; two more events publish; the reconnect with `cursor=3`
/// replays exactly the two missed envelopes in append order.
#[test]
fn a1_reconnecting_client_receives_missed_events() -> Result<()> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    let feed = Arc::new(StoreEventFeed::new(store));
    publish(&feed, EventKind::SessionStarted, "s1", 1_000);
    publish(&feed, EventKind::TurnStarted, "s1", 1_100);
    publish(&feed, EventKind::TurnCompleted, "s1", 1_200);

    let dir = tempfile::tempdir()?;
    let (path, listener) = bind_socket(&dir)?;
    let stop = AtomicBool::new(false);
    let server = events_server(Arc::clone(&feed));

    std::thread::scope(|scope| -> Result<()> {
        let guard = StopGuard {
            stop: &stop,
            path: path.clone(),
        };
        scope.spawn(|| server.serve_until(&listener, &stop));

        // First client: drain the whole durable tail, note the last seq.
        let mut first = UnixStream::connect(&path)?;
        let raw = request_raw(&mut first, "GET /v1/events HTTP/1.1\r\nHost: braid\r\n\r\n")?;
        let (head, body) = split_response(&raw);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
        assert!(
            head.contains("application/x-ndjson"),
            "NDJSON is the default format: {head}"
        );
        let first_seqs = seqs_of(body);
        assert_eq!(first_seqs.len(), 3, "append order: {body}");
        assert!(
            first_seqs.windows(2).all(|window| window[0] < window[1]),
            "the store's monotonic seq order: {first_seqs:?}"
        );
        drop(first);

        // Two more events land while nobody is connected.
        publish(&feed, EventKind::NeedsAttention, "s1", 1_300);
        publish(&feed, EventKind::SessionUpdated, "s1", 1_400);

        // The reconnect: `cursor=<last seen>` must deliver exactly the
        // missed events (A1, within retention).
        let cursor = first_seqs[2];
        let mut second = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut second,
            &format!("GET /v1/events?cursor={cursor} HTTP/1.1\r\nHost: braid\r\n\r\n"),
        )?;
        let (_, body) = split_response(&raw);
        let missed = seqs_of(body);
        assert_eq!(
            missed.len(),
            2,
            "A1: exactly the missed events replay within retention: {body}"
        );
        assert!(
            missed.windows(2).all(|window| window[0] < window[1])
                && missed.iter().all(|seq| *seq > cursor),
            "the missed events replay in append order after the cursor: {missed:?}"
        );

        drop(guard);
        Ok(())
    })?;
    Ok(())
}

/// M199 A2 — "Slow clients cannot affect the daemon." A stalled follower
/// holds its one stream slot; the slot cap refuses further streams with
/// `503` (INV-13, no unbounded threads); publishes keep landing while
/// the client never reads; once it disconnects the slot frees again.
#[test]
fn a2_slow_clients_cannot_affect_the_daemon() -> Result<()> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    let feed = Arc::new(StoreEventFeed::new(store));
    // Distinct subjects per publish: the bus's coalescing window (M177
    // A1) collapses re-fires of the same (kind, subject), which would
    // collapse this synthetic burst.
    for index in 0..8 {
        publish(
            &feed,
            EventKind::GitDirty,
            &format!("repo-{index}"),
            1_000 + index,
        );
    }

    let dir = tempfile::tempdir()?;
    let (path, listener) = bind_socket(&dir)?;
    let stop = AtomicBool::new(false);
    let server = events_server(Arc::clone(&feed)).with_event_stream_cap(1);

    std::thread::scope(|scope| -> Result<()> {
        let guard = StopGuard {
            stop: &stop,
            path: path.clone(),
        };
        scope.spawn(|| server.serve_until(&listener, &stop));

        // The slow client: connects with follow and never reads.
        let mut stalled = UnixStream::connect(&path)?;
        stalled.write_all(b"GET /v1/events?follow=1&poll-ms=50 HTTP/1.1\r\nHost: braid\r\n\r\n")?;
        stalled.flush()?;
        std::thread::sleep(Duration::from_millis(150));

        // A second client is refused with 503 — queued, not blocked.
        let mut second = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut second,
            "GET /v1/events?follow=1 HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, body) = split_response(&raw);
        assert!(
            head.starts_with("HTTP/1.1 503"),
            "the cap refuses with 503: {head}"
        );
        assert!(
            body.contains("stream") || body.contains("cap"),
            "the refusal explains the cap: {body}"
        );

        // The daemon-side publish path keeps landing events while the
        // slow client holds the slot — the bus and store are untouched
        // by it.
        for index in 0..300 {
            publish(
                &feed,
                EventKind::GitClean,
                &format!("repo-{index}"),
                2_000 + index,
            );
        }
        let drained = feed.replay_since(-1, usize::MAX)?;
        assert_eq!(
            drained.len(),
            308,
            "every publish lands durably regardless of the stalled client"
        );

        // Disconnecting the slow client frees the slot for the next
        // streamer.
        drop(stalled);
        std::thread::sleep(Duration::from_millis(150));
        let mut third = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut third,
            "GET /v1/events?cursor=-1 HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, _) = split_response(&raw);
        assert!(
            head.starts_with("HTTP/1.1 200 OK"),
            "the freed slot serves again: {head}"
        );

        drop(guard);
        Ok(())
    })?;
    Ok(())
}

/// M199 T1 — "SSE/NDJSON streaming … resume with cursors": NDJSON is the
/// default format, `Accept: text/event-stream` switches to SSE frames
/// with `id:` resume markers, `Last-Event-ID` is honoured as the cursor,
/// `filter=` narrows kinds, a malformed cursor is `400` and the wrong
/// method `405`.
#[test]
fn t1_ndjson_sse_filters_and_resume() -> Result<()> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    let feed = Arc::new(StoreEventFeed::new(store));
    publish(&feed, EventKind::TurnStarted, "s1", 1_000);
    publish(&feed, EventKind::TurnCompleted, "s1", 1_100);
    publish(&feed, EventKind::TurnCompleted, "s2", 1_200);

    let dir = tempfile::tempdir()?;
    let (path, listener) = bind_socket(&dir)?;
    let stop = AtomicBool::new(false);
    let server = events_server(Arc::clone(&feed));

    std::thread::scope(|scope| -> Result<()> {
        let guard = StopGuard {
            stop: &stop,
            path: path.clone(),
        };
        scope.spawn(|| server.serve_until(&listener, &stop));

        // SSE via Accept: every frame carries an id: resume marker.
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events HTTP/1.1\r\nHost: braid\r\nAccept: text/event-stream\r\n\r\n",
        )?;
        let (head, body) = split_response(&raw);
        assert!(
            head.contains("text/event-stream"),
            "SSE is negotiated via Accept: {head}"
        );
        let all_seqs = seqs_of(body);
        assert_eq!(all_seqs.len(), 3, "every event frames once: {body}");
        for seq in &all_seqs {
            assert!(
                body.contains(&format!("id: {seq}")),
                "SSE frames carry the seq as id: {body}"
            );
        }
        assert!(
            body.contains("data: "),
            "SSE frames carry the payload: {body}"
        );

        // Last-Event-ID resumes where the client left off (the A1 story
        // for EventSource consumers).
        let marker = all_seqs[0];
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            &format!("GET /v1/events HTTP/1.1\r\nHost: braid\r\nLast-Event-ID: {marker}\r\n\r\n"),
        )?;
        let (_, body) = split_response(&raw);
        let resumed = seqs_of(body);
        assert_eq!(
            resumed,
            all_seqs[1..],
            "Last-Event-ID resumes after the marker: {body}"
        );

        // filter= narrows kinds (the T1 `--filter` grammar, comma
        // separated).
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events?filter=turn.completed HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (_, body) = split_response(&raw);
        assert_eq!(
            seqs_of(body).len(),
            2,
            "only the matching kinds stream: {body}"
        );
        assert!(
            !body.contains("\"kind\":\"turn.started\"")
                && body.matches("\"kind\":\"turn.completed\"").count() == 2,
            "each line is the filtered kind: {body}"
        );

        // Input hygiene: a malformed cursor is 400, the wrong method 405.
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events?cursor=not-a-number HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, _) = split_response(&raw);
        assert!(head.starts_with("HTTP/1.1 400"), "bad cursor: {head}");
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            "POST /v1/events HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, _) = split_response(&raw);
        assert!(head.starts_with("HTTP/1.1 405"), "wrong method: {head}");

        drop(guard);
        Ok(())
    })?;
    Ok(())
}

/// M199 T2 — "Scopes limit which events a client may read." The route
/// needs the explicit `events` scope: a read-only server refuses with
/// `403` naming the scope, a configured token without a bearer is `401`
/// before any scope check.
#[test]
fn t2_scopes_limit_event_reads() -> Result<()> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    let feed = Arc::new(StoreEventFeed::new(store));
    publish(&feed, EventKind::ConfigChanged, "k", 1_000);

    // Read-only server (the documented default): no events scope, no
    // event reads.
    let feed_dyn: Arc<dyn EventFeed> = feed;
    let server = LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            scopes: vec![SCOPE_READ.to_string()],
            ..LocalApiConfig::default()
        },
    )
    .with_events(Arc::clone(&feed_dyn));
    let dir = tempfile::tempdir()?;
    let (path, listener) = bind_socket(&dir)?;
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| -> Result<()> {
        let guard = StopGuard {
            stop: &stop,
            path: path.clone(),
        };
        scope.spawn(|| server.serve_until(&listener, &stop));
        let mut stream = UnixStream::connect(&path)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, body) = split_response(&raw);
        assert!(
            head.starts_with("HTTP/1.1 403"),
            "out-of-scope read: {head}"
        );
        assert!(
            body.contains("events"),
            "the refusal names the missing scope: {body}"
        );
        drop(guard);
        Ok(())
    })?;

    // Token auth gates the route before scopes (the M9 order).
    let dir2 = tempfile::tempdir()?;
    let (path2, listener2) = bind_socket(&dir2)?;
    let stop2 = AtomicBool::new(false);
    let server = LocalApiServer::new(
        FakeBackend,
        LocalApiConfig {
            token: Some("s3cret".to_string()),
            scopes: vec![SCOPE_EVENTS.to_string()],
        },
    )
    .with_events(feed_dyn);
    std::thread::scope(|scope| -> Result<()> {
        let guard = StopGuard {
            stop: &stop2,
            path: path2.clone(),
        };
        scope.spawn(|| server.serve_until(&listener2, &stop2));
        let mut stream = UnixStream::connect(&path2)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events HTTP/1.1\r\nHost: braid\r\n\r\n",
        )?;
        let (head, _) = split_response(&raw);
        assert!(head.starts_with("HTTP/1.1 401"), "missing bearer: {head}");
        let mut stream = UnixStream::connect(&path2)?;
        let raw = request_raw(
            &mut stream,
            "GET /v1/events HTTP/1.1\r\nHost: braid\r\nAuthorization: Bearer s3cret\r\n\r\n",
        )?;
        let (head, body) = split_response(&raw);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "in-scope read: {head}");
        assert!(
            body.contains("\"kind\":\"config.changed\""),
            "the scoped client reads the events: {body}"
        );
        drop(guard);
        Ok(())
    })?;
    Ok(())
}

/// M199 T1 — the `braid events --follow --filter` core: `stream_events`
/// drains the durable tail, then keeps streaming publishes until the
/// stop flag flips; the returned cursor is the resume point (A1).
#[test]
fn t1_stream_events_follows_until_stop() -> Result<()> {
    let store: Arc<dyn braid_store::BraidStore> = Arc::new(InMemoryStore::new());
    let feed = StoreEventFeed::new(store);
    publish(&feed, EventKind::TurnStarted, "s1", 1_000);

    let sink = std::sync::Mutex::new(Vec::<u8>::new());
    let stop = AtomicBool::new(false);
    let options = EventStreamOptions {
        follow: true,
        poll_ms: 10,
        ..EventStreamOptions::default()
    };

    // The follow loop runs on a helper thread; the publisher lands a
    // second event while it is live.
    let cursor = std::thread::scope(|scope| -> Result<i64> {
        let writer = scope.spawn(|| {
            let mut guard = sink
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut sink_writer = SinkWriter(&mut guard);
            stream_events(&feed, &options, &mut sink_writer, &stop)
        });
        std::thread::sleep(Duration::from_millis(60));
        publish(&feed, EventKind::TurnCompleted, "s1", 1_100);
        std::thread::sleep(Duration::from_millis(120));
        stop.store(true, Ordering::SeqCst);
        writer
            .join()
            .map_err(|err| anyhow::anyhow!("follow thread panicked: {err:?}"))?
    })?;

    let body = String::from_utf8(sink.into_inner()?)?;
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines.len(), 2, "the follow saw both events: {body}");
    assert!(
        lines[0].contains("\"kind\":\"turn.started\"")
            && lines[1].contains("\"kind\":\"turn.completed\""),
        "append order: {body}"
    );
    // The resume cursor is the last seen seq (A1) — the store's seq base
    // is the store's business, so compare against the stream itself.
    let streamed = seqs_of(&body);
    assert_eq!(
        cursor, streamed[1],
        "the returned cursor is the resume point (A1)"
    );
    Ok(())
}

/// `Vec<u8>`-behind-a-mutex as the follow sink (the guard is the writer;
/// locking again from inside `write` would deadlock).
struct SinkWriter<'a>(&'a mut Vec<u8>);

impl Write for SinkWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The wire encoders: NDJSON is one JSON object per line; SSE frames
/// carry `id:` (the resume marker) and `data:`; `matches_filters` narrows
/// by kind name.
#[test]
fn encoders_and_filters_match_the_wire_contract() {
    let envelope = EventEnvelope::new(
        7,
        Event::new(EventKind::TurnCompleted, EventSubject::session("s1"), 5_000),
    );
    let ndjson = encode_envelope(&envelope, EventStreamFormat::Ndjson);
    assert_eq!(
        ndjson,
        "{\"seq\":7,\"version\":1,\"kind\":\"turn.completed\",\"subject\":\"session:s1\",\"at_ms\":5000}\n"
    );
    let sse = encode_envelope(&envelope, EventStreamFormat::Sse);
    assert_eq!(
        sse,
        "id: 7\ndata: {\"seq\":7,\"version\":1,\"kind\":\"turn.completed\",\"subject\":\"session:s1\",\"at_ms\":5000}\n\n"
    );

    assert!(matches_filters(&envelope, &[]), "no filters = everything");
    assert!(matches_filters(&envelope, &["turn.completed".to_string()]));
    assert!(matches_filters(
        &envelope,
        &["turn.started".to_string(), "turn.completed".to_string()]
    ));
    assert!(!matches_filters(&envelope, &["ci.failed".to_string()]));
    // A substring filter matches the kind prefix family.
    assert!(matches_filters(&envelope, &["turn".to_string()]));
}
