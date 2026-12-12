//! M185 demo (`docs/milestones/M185.md`): drives the analytics collector
//! over a small event trace — opt-in, ingest turns + artifacts + CI,
//! export CSV/JSON, then disable-and-purge to show A1 (collection stops +
//! data purged) and A2 (no content in any exported value).
//!
//! ```sh
//! cargo run -p braid-daemon --example analytics_demo
//! ```

use anyhow::Result;
use braid_daemon::analytics::AnalyticsCollector;
use braid_model::analytics::AnalyticsConfig;
use braid_model::event_catalogue::{Event, EventKind, EventSubject};

const T0: u64 = 1_760_000_000_000;

fn main() -> Result<()> {
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());
    println!("M185 session analytics — opt-in, ingest, export, disable+purge\n");

    // A two-session trace: turns, an artifact apply, a CI failure. The M177
    // catalogue lets the publisher join an artifact/CI event to its session
    // by giving it a `session:` subject (the session that owns the change);
    // the collector folds by session id, so the artifact/CI counts land on
    // the right record.
    let s1 = EventSubject::session("s1");
    let s2 = EventSubject::session("s2");
    let trace = [
        Event::new(EventKind::SessionStarted, s1.clone(), T0),
        Event::new(EventKind::TurnStarted, s1.clone(), T0 + 1_000),
        Event::new(EventKind::TurnCompleted, s1.clone(), T0 + 5_000),
        Event::new(EventKind::NeedsAttention, s1.clone(), T0 + 6_000),
        Event::new(EventKind::ArtifactReceived, s1.clone(), T0 + 7_000),
        Event::new(EventKind::ArtifactApplied, s1.clone(), T0 + 8_000),
        Event::new(EventKind::CiFailed, s1.clone(), T0 + 9_000),
        Event::new(EventKind::SessionStarted, s2.clone(), T0 + 10_000),
        Event::new(EventKind::TurnStarted, s2.clone(), T0 + 11_000),
        Event::new(EventKind::TurnCompleted, s2.clone(), T0 + 15_000),
        Event::new(EventKind::CiPassed, s2.clone(), T0 + 16_000),
    ];
    for ev in &trace {
        collector.ingest(ev);
    }

    let records = collector.records();
    println!(
        "Ingested {} events → {} session records:",
        trace.len(),
        records.len()
    );
    for rec in &records {
        println!(
            "  {} turns={} dur={}ms needs_attention={} artifacts={}/{} ci={}/{}",
            rec.session_id,
            rec.aggregate.turn_count,
            rec.aggregate.total_turn_duration_ms,
            rec.aggregate.needs_attention_count,
            rec.aggregate.artifacts_received,
            rec.aggregate.artifacts_applied,
            rec.aggregate.ci_failures,
            rec.aggregate.ci_passes,
        );
    }
    println!();

    // T3: CSV export.
    let csv = collector.export_csv()?;
    println!("CSV export (first 3 lines):");
    for line in csv.lines().take(3) {
        println!("  {line}");
    }
    println!();

    // A2: scan the exported JSON for forbidden content.
    let json = collector.export_json()?;
    let forbidden = [
        "\"title\"",
        "\"url\"",
        "\"prompt\"",
        "\"content\"",
        "\"body\"",
        "https://",
    ];
    let leaks: Vec<&&str> = forbidden.iter().filter(|f| json.contains(*f)).collect();
    println!(
        "A2 privacy scan: {} forbidden field/URL leak(s) in the JSON export",
        leaks.len()
    );
    if !leaks.is_empty() {
        println!("  A2 violation: {leaks:?}");
    }
    println!();

    // A1: disable + purge.
    let purged = collector.disable_and_purge(T0 + 20_000);
    println!(
        "A1 disable+purge: removed {purged} record(s); {} remain",
        collector.records().len()
    );
    collector.ingest(&Event::new(EventKind::TurnStarted, s1, T0 + 30_000));
    println!(
        "Post-disable ingest recorded {} record(s) (collection stopped)",
        collector.records().len()
    );
    Ok(())
}
