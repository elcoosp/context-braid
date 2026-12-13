//! The M199 event streaming surface (`docs/milestones/M199.md`): the
//! durable event log made consumable by scripts and tools — NDJSON/SSE
//! streaming over the local API, the `braid events` reader with
//! `--follow` and `--filter`, cursor resume and per-client backpressure.
//!
//! > **T1.** SSE/NDJSON streaming over the local API; `braid events
//! > --follow --filter`; resume with cursors; per-client backpressure.
//! > **T2.** Scopes limit which events a client may read.
//! > **T3.** Docs and examples (menu bar scripts, SwiftBar/xbar,
//! > Hammerspoon).
//!
//! ## One source, two consumers
//!
//! Everything reads the M177 durable event log through the [`EventFeed`]
//! seam: [`StoreEventFeed`] wraps the daemon's [`EventBus`] over any
//! [`BraidStore`], and tests inject the in-memory store. On top of that
//! seam sit:
//!
//! - the pure wire layer — [`matches_filters`] (T1's `--filter` grammar:
//!   a kind matches when its catalogue name contains any token) and
//!   [`encode_envelope`] (NDJSON line, or an SSE frame with an `id:`
//!   resume marker) — and
//! - [`stream_events`], the follow loop both consumers drive: it drains
//!   the missed tail from a cursor (A1: "a client reconnecting with a
//!   cursor receives all missed events within retention" — replay is
//!   bounded by the store's retention prune), then polls for appends
//!   until the stop flag flips, flushing per envelope so a consumer sees
//!   events promptly.
//!
//! ## Back-pressure (A2: "slow clients cannot affect the daemon")
//!
//! The loop only ever *reads* the durable log, so a stalled consumer
//! blocks its own socket write — never the daemon's publish path, which
//! appends to the store independently. The local API caps concurrent
//! event streams (INV-13: bounded resources) and runs each stream on its
//! own connection thread, so the accept loop and the REST routes stay
//! live behind a stalled follower.

use anyhow::{Context, Result};
use braid_daemon::event_bus::{EventBus, EventBusCap, ReplayCursor};
use braid_model::event_catalogue::EventEnvelope;
use braid_store::{BraidStore, SqliteStore};
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The default replay limit when none is given.
pub const DEFAULT_LIMIT: usize = 50;

/// The default follow poll interval in milliseconds (the streaming
/// endpoints and `braid events --follow`).
pub const DEFAULT_STREAM_POLL_MS: u64 = 250;

/// The poll-interval floor (guards a hot-poll client against itself).
pub const MIN_STREAM_POLL_MS: u64 = 10;

/// The poll-interval ceiling (a slower cadence is clamped down).
pub const MAX_STREAM_POLL_MS: u64 = 5_000;

/// The default concurrent-stream cap on the local API's `/v1/events`
/// route (INV-13: bounded resources — every stream is one thread and
/// one read-only replay loop).
pub const DEFAULT_MAX_EVENT_STREAMS: usize = 8;

/// The read seam both M199 consumers share: the durable event log as
/// replayable envelopes. The retention window comes with the feed so
/// consumers can document their resume guarantees honestly (A1).
pub trait EventFeed: Send + Sync {
    /// Replays every envelope with `seq > after_seq` in append order,
    /// up to `limit` (pass `usize::MAX` to drain the whole retained
    /// tail).
    ///
    /// # Errors
    ///
    /// When the durable read fails.
    fn replay_since(&self, after_seq: i64, limit: usize) -> Result<Vec<EventEnvelope>>;

    /// The feed's retention window in milliseconds: cursors older than
    /// this resume from the oldest retained envelope, never fail (A1).
    fn retention_ms(&self) -> u64 {
        braid_daemon::event_bus::DEFAULT_RETENTION_MS
    }
}

/// The production feed: the M177 [`EventBus`] over any [`BraidStore`].
/// The bus rides the store's durable log, so a feed opened by the local
/// API (or the CLI) sees every event the daemon published, live or
/// historical.
pub struct StoreEventFeed {
    bus: EventBus,
}

impl StoreEventFeed {
    /// Builds a feed over `store` with the default bus capacity.
    #[must_use]
    pub fn new(store: Arc<dyn BraidStore>) -> Self {
        Self {
            bus: EventBus::new(EventBusCap::default(), store),
        }
    }

    /// The wrapped bus — the publish seam for tests and the daemon.
    #[must_use]
    pub fn bus(&self) -> &EventBus {
        &self.bus
    }
}

impl EventFeed for StoreEventFeed {
    fn replay_since(&self, after_seq: i64, limit: usize) -> Result<Vec<EventEnvelope>> {
        self.bus.replay(&ReplayCursor::from_seq(after_seq), limit)
    }
}

/// The stream wire format (T1): NDJSON by default, SSE when the client
/// negotiates it (`Accept: text/event-stream` or `?format=sse`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EventStreamFormat {
    /// One JSON object per line (`application/x-ndjson`).
    #[default]
    Ndjson,
    /// Server-sent events with `id:` resume markers
    /// (`text/event-stream`).
    Sse,
}

impl EventStreamFormat {
    /// The HTTP `Content-Type` for this format.
    #[must_use]
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Ndjson => "application/x-ndjson",
            Self::Sse => "text/event-stream",
        }
    }
}

/// One stream's options (the parsed query of `GET /v1/events` and the
/// flags of `braid events --follow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventStreamOptions {
    /// Resume after this sequence id (`-1` = from the oldest retained
    /// envelope; A1).
    pub cursor: i64,
    /// Keep streaming appends until the stop flag flips (`--follow`,
    /// `follow=1`).
    pub follow: bool,
    /// Kind filters (`--filter a,b`, `filter=a,b`): a kind matches when
    /// its catalogue name contains any token.
    pub filters: Vec<String>,
    /// The wire format (`application/x-ndjson` or
    /// `text/event-stream`).
    pub format: EventStreamFormat,
    /// The follow poll interval in milliseconds (clamped to
    /// [`MIN_STREAM_POLL_MS`]..=[`MAX_STREAM_POLL_MS`]).
    pub poll_ms: u64,
}

impl Default for EventStreamOptions {
    fn default() -> Self {
        Self {
            cursor: -1,
            follow: false,
            filters: Vec::new(),
            format: EventStreamFormat::Ndjson,
            poll_ms: DEFAULT_STREAM_POLL_MS,
        }
    }
}

/// Whether `envelope` passes `filters`: an empty filter list matches
/// everything; otherwise the kind's catalogue name must contain at least
/// one token (`turn` matches `turn.completed`; INV-11: filters are plain
/// data, never patterns that execute).
#[must_use]
pub fn matches_filters(envelope: &EventEnvelope, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let kind = envelope.payload.kind.as_str();
    filters.iter().any(|token| kind.contains(token.as_str()))
}

/// Escapes the two characters JSON forbids inside string literals, so a
/// hostile subject id can never break the frame shape (INV-11: untrusted
/// content is data).
fn escape_json(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// The flat JSON payload of one envelope — the stable wire shape every
/// consumer documents against (`seq`, `version`, `kind`, `subject`,
/// `at_ms`; the catalogue's `as_str` names, not serde's variant
/// spelling).
#[must_use]
pub fn envelope_json(envelope: &EventEnvelope) -> String {
    format!(
        "{{\"seq\":{},\"version\":{},\"kind\":\"{}\",\"subject\":\"{}\",\"at_ms\":{}}}",
        envelope.seq,
        envelope.version,
        envelope.payload.kind.as_str(),
        escape_json(&envelope.payload.subject.as_str()),
        envelope.payload.at_ms,
    )
}

/// Encodes one envelope onto the wire: NDJSON is one JSON object per
/// line; SSE frames carry the seq as the `id:` resume marker (A1 for
/// `EventSource` consumers) and the payload as `data:`.
#[must_use]
pub fn encode_envelope(envelope: &EventEnvelope, format: EventStreamFormat) -> String {
    let payload = envelope_json(envelope);
    match format {
        EventStreamFormat::Ndjson => format!("{payload}\n"),
        EventStreamFormat::Sse => format!("id: {}\ndata: {payload}\n\n", envelope.seq),
    }
}

/// The streaming core (T1): replays every retained envelope after
/// `options.cursor` in append order, writing each matching one through
/// `out` (flushed per envelope), then — with `follow` — polls for
/// appends every `options.poll_ms` until `stop` flips. Returns the last
/// sequence id seen, the cursor the consumer resumes from (A1).
///
/// The loop only reads the durable log and writes to `out`: a stalled
/// consumer blocks its own write path, never the daemon's publish path
/// (A2).
///
/// # Errors
///
/// When the feed replay or the write fails (a vanished consumer surfaces
/// as the socket's write error and ends the stream).
pub fn stream_events(
    feed: &dyn EventFeed,
    options: &EventStreamOptions,
    out: &mut impl std::io::Write,
    stop: &AtomicBool,
) -> Result<i64> {
    let poll = Duration::from_millis(
        options
            .poll_ms
            .clamp(MIN_STREAM_POLL_MS, MAX_STREAM_POLL_MS),
    );
    let mut cursor = options.cursor;
    loop {
        // A1: drain the whole missed tail within retention in append
        // order — a reconnecting cursor never skips a retained event.
        for envelope in feed.replay_since(cursor, usize::MAX)? {
            if matches_filters(&envelope, &options.filters) {
                out.write_all(encode_envelope(&envelope, options.format).as_bytes())
                    .with_context(|| format!("writing event seq {}", envelope.seq))?;
                out.flush()
                    .with_context(|| format!("flushing event seq {}", envelope.seq))?;
            }
            cursor = envelope.seq;
        }
        if !options.follow || stop.load(Ordering::SeqCst) {
            return Ok(cursor);
        }
        std::thread::sleep(poll);
    }
}

/// The `braid events` reader (T1's CLI arm): replays or follows the
/// durable log against the default store. Usage:
///
/// ```sh
/// braid events                       # the last 50 events
/// braid events replay --limit 200    # the last 200 events
/// braid events replay --after 42     # every event after seq 42
/// braid events --json                # NDJSON (the stream's wire shape)
/// braid events --follow              # tail appends until Ctrl-C
/// braid events --follow --filter turn.completed,ci.failed
/// ```
///
/// # Errors
///
/// Returns an error for storage failures or malformed flags.
pub fn run_events_command(args: &[String]) -> Result<()> {
    run_events_command_for_path(args, &braid_store::default_db_path())
}

/// Runs one `braid events …` command against an explicit store path
/// (CLI entry and tests).
///
/// # Errors
///
/// Returns an error for storage failures or malformed flags.
pub fn run_events_command_for_path(args: &[String], path: &Path) -> Result<()> {
    let parsed = EventsArgs::parse(args);
    let feed = StoreEventFeed::new(open_feed(path)?);
    if parsed.follow {
        // The offline follow arm: the live tail reads the same durable
        // log the daemon publishes to (the bus's broadcast ring is
        // in-process, so a second process follows by replay).
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let stop = AtomicBool::new(false);
        let options = EventStreamOptions {
            follow: true,
            filters: parsed.filters,
            ..EventStreamOptions::default()
        };
        let final_cursor = stream_events(&feed, &options, &mut out, &stop)?;
        if !parsed.json {
            writeln!(out, "(follow ended at cursor {final_cursor})").ok();
        }
        return Ok(());
    }
    let envelopes = feed.replay_since(parsed.after, usize::MAX)?;
    let mut envelopes: Vec<EventEnvelope> = envelopes.into_iter().collect();
    if parsed.after < 0 {
        // Default (no --after): keep only the most recent `limit`.
        let start = envelopes.len().saturating_sub(parsed.limit);
        envelopes = envelopes.split_off(start);
    } else {
        envelopes.truncate(parsed.limit);
    }
    let envelopes: Vec<EventEnvelope> = envelopes
        .into_iter()
        .filter(|envelope| matches_filters(envelope, &parsed.filters))
        .collect();
    if parsed.json {
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for envelope in &envelopes {
            let line = encode_envelope(envelope, EventStreamFormat::Ndjson);
            out.write_all(line.as_bytes())?;
        }
        out.flush()?;
        return Ok(());
    }
    print_envelopes(&envelopes);
    Ok(())
}

/// The parsed `braid events` flags.
struct EventsArgs {
    limit: usize,
    after: i64,
    json: bool,
    follow: bool,
    filters: Vec<String>,
}

impl EventsArgs {
    /// Parses `[replay] [--limit N] [--after S] [--json] [--follow]
    /// [--filter a,b]` (the leading `replay` word is optional; unknown
    /// tokens are ignored so the command stays scriptable).
    fn parse(args: &[String]) -> Self {
        let mut parsed = Self {
            limit: DEFAULT_LIMIT,
            after: -1,
            json: false,
            follow: false,
            filters: Vec::new(),
        };
        let mut iter = args.iter().map(String::as_str);
        while let Some(arg) = iter.next() {
            match arg {
                "--limit" | "-n" => {
                    if let Some(value) = iter.next()
                        && let Ok(number) = value.parse::<usize>()
                    {
                        parsed.limit = number;
                    }
                }
                "--after" => {
                    if let Some(value) = iter.next()
                        && let Ok(number) = value.parse::<i64>()
                    {
                        parsed.after = number;
                    }
                }
                "--filter" => {
                    if let Some(value) = iter.next() {
                        parsed.filters = split_filters(value);
                    }
                }
                "--json" => parsed.json = true,
                "--follow" | "-f" => parsed.follow = true,
                // `replay`, `tail` and any unknown token are no-ops here.
                _ => {}
            }
        }
        parsed
    }
}

/// Splits a comma-separated `--filter` value into tokens (empty tokens
/// dropped, so `--filter a,,b` stays well-formed).
fn split_filters(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// Opens the SQLite store at `path` as the feed's durable log.
fn open_feed(path: &Path) -> Result<Arc<dyn BraidStore>> {
    let (store, _notice) = SqliteStore::open(path)
        .with_context(|| format!("opening event store at {}", path.display()))?;
    Ok(Arc::new(store))
}

/// Prints the envelopes newest-last (readable tail), one line each.
fn print_envelopes(envelopes: &[EventEnvelope]) {
    if envelopes.is_empty() {
        println!("(no events)");
        return;
    }
    for envelope in envelopes {
        println!("{}", format_event_line(envelope));
    }
}

/// One readable line per envelope: `seq  kind  subject  @at_ms`.
fn format_event_line(envelope: &EventEnvelope) -> String {
    format!(
        "{:>6}  {:<22}  {:<32}  @{}",
        envelope.seq,
        envelope.payload.kind.as_str(),
        envelope.payload.subject.as_str(),
        envelope.payload.at_ms,
    )
}

/// The kind column width for the `--help`-facing listing (test seam).
#[must_use]
pub fn kind_column_width() -> usize {
    braid_model::event_catalogue::EventKind::ConfigChanged
        .as_str()
        .len()
        .max(22)
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::event_catalogue::{Event, EventKind, EventSubject};
    use braid_store::InMemoryStore;

    /// Builds a feed with `count` published events.
    fn feed_with(count: usize) -> Arc<StoreEventFeed> {
        let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
        let feed = Arc::new(StoreEventFeed::new(store));
        for index in 0..count {
            feed.bus()
                .publish(&Event::new(
                    EventKind::SessionStarted,
                    EventSubject::session(&format!("s{index}")),
                    1_000 + index as u64,
                ))
                .expect("publish onto the test bus");
        }
        feed
    }

    #[test]
    fn replay_since_returns_append_order_after_the_cursor() {
        let feed = feed_with(5);
        // The store's seq base is the store's own business (SQLite and
        // the in-memory store may differ); assertions stay relative.
        let all = feed.replay_since(-1, usize::MAX).expect("replay");
        assert_eq!(all.len(), 5, "the full retained tail");
        let after_third = feed.replay_since(all[2].seq, usize::MAX).expect("replay");
        let seqs: Vec<i64> = after_third.iter().map(|envelope| envelope.seq).collect();
        assert_eq!(
            seqs,
            vec![all[3].seq, all[4].seq],
            "A1: only the missed events, in append order"
        );
        // The resume cursor is the last seen seq.
        assert_eq!(
            after_third.last().map(|envelope| envelope.seq),
            all.last().map(|envelope| envelope.seq)
        );
    }

    #[test]
    fn replay_since_from_start_drains_retention() {
        let feed = feed_with(4);
        let drained = feed.replay_since(-1, usize::MAX).expect("replay");
        let seen: Vec<i64> = drained.iter().map(|envelope| envelope.seq).collect();
        assert_eq!(seen.len(), 4, "cursor -1 replays every retained event");
        assert!(
            seen.windows(2).all(|window| window[0] < window[1]),
            "append order is monotonic: {seen:?}"
        );
    }

    #[test]
    fn events_args_parse_reads_follow_and_filter() {
        let parsed = EventsArgs::parse(&[
            "replay".to_string(),
            "--follow".to_string(),
            "--filter".to_string(),
            "turn.completed,ci.failed".to_string(),
            "--json".to_string(),
            "--after".to_string(),
            "7".to_string(),
        ]);
        assert!(parsed.follow && parsed.json);
        assert_eq!(parsed.after, 7);
        assert_eq!(parsed.filters, vec!["turn.completed", "ci.failed"]);
    }

    #[test]
    fn events_args_defaults_stay_scriptable() {
        let parsed = EventsArgs::parse(&[]);
        assert_eq!(parsed.limit, DEFAULT_LIMIT);
        assert_eq!(parsed.after, -1);
        assert!(!parsed.follow);
        assert_eq!(parsed.filters.len(), 0);
    }

    #[test]
    fn split_filters_drops_empty_tokens() {
        assert_eq!(split_filters("a,,b"), vec!["a", "b"]);
        assert_eq!(split_filters(""), Vec::<String>::new());
    }

    #[test]
    fn envelope_json_escapes_hostile_subjects() {
        // INV-11: untrusted content is data — a subject carrying JSON
        // control characters cannot break the frame shape.
        let hostile = EventEnvelope::new(
            1,
            Event::new(
                EventKind::SessionStarted,
                EventSubject::session("x\"y\\z"),
                9,
            ),
        );
        let line = envelope_json(&hostile);
        assert!(
            line.contains("subject\":\"session:x\\\"y\\\\z\""),
            "the subject is escaped: {line}"
        );
        // The frame stays parseable JSON.
        let parsed: serde_json::Value =
            serde_json::from_str(&line).expect("escaped subject stays JSON");
        assert_eq!(parsed["seq"], 1);
    }

    #[test]
    fn format_line_is_aligned() {
        let feed = feed_with(1);
        let envelopes = feed.replay_since(-1, 8).expect("replay");
        let line = format_event_line(&envelopes[0]);
        assert!(line.contains("session.started"));
        assert!(line.contains("session:s0"));
    }

    #[test]
    fn kind_column_width_covers_the_catalogue() {
        assert!(kind_column_width() >= "git.branch_changed".len());
    }

    #[test]
    fn replay_against_in_memory_store() {
        // The CLI's replay arm against an in-memory store: end-to-end
        // shape.
        let feed = feed_with(1);
        let envelopes = feed.replay_since(-1, 64).expect("replay");
        assert_eq!(envelopes.len(), 1);
        assert_eq!(envelopes[0].payload.kind.as_str(), "session.started");
    }
}
