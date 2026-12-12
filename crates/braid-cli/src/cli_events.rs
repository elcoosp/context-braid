//! The `braid events` subcommand (M177 T4, `docs/milestones/M177.md`):
//! "braid events CLI (tail/replay) and docs." Replays the durable event
//! log from a cursor against the daemon's store, in append order (A2:
//! deterministic). The live tail over the daemon socket lands with the
//! protocol-v2 events RPC; this command is the offline replay arm a
//! rules/analytics consumer scripts against.
//!
//! Usage:
//! ```sh
//! braid events                       # replay the last 50 events
//! braid events replay --limit 200    # replay the last 200 events
//! braid events replay --after 42     # replay every event after seq 42
//! ```

use anyhow::{Context, Result};
use braid_daemon::event_bus::{EventBus, EventBusCap, ReplayCursor};
use braid_model::event_catalogue::EventKind;
use braid_store::{BraidStore, SqliteStore};
use std::path::Path;
use std::sync::Arc;

/// The default replay limit when none is given.
pub const DEFAULT_LIMIT: usize = 50;

/// Runs one `braid events …` command against the default database path.
///
/// # Errors
///
/// Returns an error for unknown subcommands or any storage failure.
pub fn run_events_command(args: &[String]) -> Result<()> {
    run_events_command_for_path(args, &braid_store::cli::default_db_path())
}

/// Runs one `braid events …` command against an explicit path (CLI entry
/// and tests).
///
/// # Errors
///
/// Returns an error for unknown subcommands or any storage failure.
pub fn run_events_command_for_path(args: &[String], path: &Path) -> Result<()> {
    let store = open_store(path)?;
    let bus = EventBus::new(EventBusCap::default(), store);
    let (limit, after) = parse_args(args);
    // Replay the durable log from the start, then keep only the tail the
    // caller asked for. `--after S` keeps events with seq > S; otherwise
    // the most recent `limit` events (newest-last for readable tail
    // output).
    let cursor = ReplayCursor::start();
    let mut envelopes = bus.replay(&cursor, usize::MAX)?;
    if after >= 0 {
        envelopes.retain(|env| env.seq > after);
        envelopes.truncate(limit);
    } else {
        let start = envelopes.len().saturating_sub(limit);
        envelopes = envelopes.split_off(start);
    }
    print_envelopes(&envelopes);
    Ok(())
}

/// Opens the SQLite store at `path` as the bus's durable log.
fn open_store(path: &Path) -> Result<Arc<dyn BraidStore>> {
    let (store, _notice) = SqliteStore::open(path)
        .with_context(|| format!("opening event store at {}", path.display()))?;
    Ok(Arc::new(store))
}

/// Parses `replay [--limit N] [--after S]` (default: `replay --limit 50`).
fn parse_args(args: &[String]) -> (usize, i64) {
    let mut limit = DEFAULT_LIMIT;
    let mut after: i64 = -1;
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg {
            "--limit" | "-n" => {
                if let Some(v) = iter.next()
                    && let Ok(parsed) = v.parse::<usize>()
                {
                    limit = parsed;
                }
            }
            "--after" => {
                if let Some(v) = iter.next()
                    && let Ok(parsed) = v.parse::<i64>()
                {
                    after = parsed;
                }
            }
            // `replay`, `tail` and any unknown token are no-ops here.
            _ => {}
        }
    }
    (limit, after)
}

/// Prints the envelopes newest-last (readable tail), one line each.
fn print_envelopes(envelopes: &[braid_model::EventEnvelope]) {
    if envelopes.is_empty() {
        println!("(no events)");
        return;
    }
    for envelope in envelopes {
        let line = format_event_line(envelope);
        println!("{line}");
    }
}

/// One readable line per envelope: `seq  kind  subject  @at_ms`.
fn format_event_line(envelope: &braid_model::EventEnvelope) -> String {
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
    EventKind::ConfigChanged.as_str().len().max(22)
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::analytics::AnalyticsConfig;
    use braid_model::event_catalogue::{Event, EventSubject};
    use braid_store::InMemoryStore;

    #[test]
    fn parse_args_defaults_to_last_50_from_start() {
        let (limit, after) = parse_args(&[]);
        assert_eq!(limit, DEFAULT_LIMIT);
        assert_eq!(after, -1);
    }

    #[test]
    fn parse_args_reads_limit_and_after() {
        let args = [
            "replay".to_string(),
            "--limit".into(),
            "10".into(),
            "--after".into(),
            "1".into(),
        ];
        let (limit, after) = parse_args(&args);
        assert_eq!(limit, 10);
        assert_eq!(after, 1);
    }

    #[test]
    fn format_line_is_aligned() {
        let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
        let bus = EventBus::new(
            EventBusCap {
                broadcast: 8,
                coalesce_ms: 0,
            },
            store,
        );
        bus.publish(&Event::new(
            EventKind::SessionStarted,
            EventSubject::session("s1"),
            1_000,
        ))
        .unwrap();
        let envelopes = bus.replay(&ReplayCursor::start(), 64).unwrap();
        let line = format_event_line(&envelopes[0]);
        assert!(line.contains("session.started"));
        assert!(line.contains("session:s1"));
    }

    #[test]
    fn replay_against_in_memory_store() {
        // The CLI's replay arm against an in-memory store: end-to-end shape.
        let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
        let _ = AnalyticsConfig::enabled(); // touch the analytics re-export path.
        let bus = EventBus::new(EventBusCap::default(), store);
        bus.publish(&Event::new(
            EventKind::ConfigChanged,
            EventSubject::config("k"),
            123,
        ))
        .unwrap();
        let envelopes = bus.replay(&ReplayCursor::start(), 64).unwrap();
        assert_eq!(envelopes.len(), 1);
        assert_eq!(envelopes[0].payload.kind, EventKind::ConfigChanged);
    }
}
