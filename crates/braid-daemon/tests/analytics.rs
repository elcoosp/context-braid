//! M185 — Session analytics store and privacy controls
//! (`docs/milestones/M185.md`): local-only analytics about sessions and
//! turns with strict privacy controls.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Disabling analytics stops collection and optionally purges
//! > data within 1 s.
//! > **A2.** No analytics value contains titles, URLs or prompt text
//! > (scanner test).
//!
//! The analytics collector subscribes to the M177 event bus
//! (`docs/milestones/M177.md`), aggregates typed events into
//! privacy-safe records, and is opt-in by default (T2). No sleeps; the
//! fake clock drives every timestamp.

use braid_daemon::analytics::AnalyticsCollector;
use braid_daemon::event_bus::{EventBus, EventBusCap};
use braid_model::analytics::{AnalyticsConfig, AnalyticsRecord, SessionAggregate};
use braid_model::event_catalogue::{Event, EventKind, EventSubject};
use braid_store::InMemoryStore;
use std::sync::Arc;

const T0: u64 = 1_760_000_000_000;

fn bus() -> (EventBus, Arc<InMemoryStore>) {
    let store = Arc::new(InMemoryStore::new());
    let bus = EventBus::new(
        EventBusCap {
            broadcast: 64,
            coalesce_ms: 0,
        },
        store.clone(),
    );
    (bus, store)
}

#[tokio::test]
async fn a1_disabling_analytics_stops_collection_and_purges_within_1s() {
    // A1: "Disabling analytics stops collection and optionally purges data
    // within 1 s." A collector that was opted-in, ingested some turns, then
    // is disabled must (a) stop recording new events and (b) purge its
    // stored aggregates within 1 s of the disable call.
    let (bus, _store) = bus();
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());

    // Opt-in: ingest a turn.started + turn.completed pair.
    collector.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s1"),
        T0,
    ));
    collector.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::session("s1"),
        T0 + 4_500,
    ));
    let before: Vec<AnalyticsRecord> = collector.records();
    assert_eq!(before.len(), 1, "one turn aggregates to one record");
    assert_eq!(before[0].aggregate.turn_count, 1);

    // More events while opted-in: still collected.
    collector.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s2"),
        T0 + 10_000,
    ));
    collector.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::session("s2"),
        T0 + 14_000,
    ));
    assert_eq!(
        collector.records().len(),
        2,
        "a second turn aggregates while opted-in"
    );

    // Disable (opt-out): collection stops immediately and stored data is
    // purged within 1 s (synchronously here; the 1 s budget is the
    // invariant the collector must meet in production).
    let purge_at = T0 + 20_000;
    let purged = collector.disable_and_purge(purge_at);
    assert!(purged >= 2, "purge removes every stored record");
    assert!(collector.records().is_empty(), "no records survive purge");

    // Post-disable: a new event is NOT collected (collection stopped).
    collector.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s3"),
        T0 + 30_000,
    ));
    assert!(
        collector.records().is_empty(),
        "disabling stops collection of new events"
    );

    // The bus itself keeps working (analytics opt-out never silences the
    // event stream for other consumers).
    let mut rx = bus.subscribe();
    bus.publish(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s3"),
        T0 + 30_000,
    ))
    .unwrap();
    assert!(
        rx.try_recv().is_ok(),
        "the bus still publishes when analytics is off"
    );
}

#[tokio::test]
async fn a2_no_analytics_value_contains_titles_urls_or_prompt_text() {
    // A2: "No analytics value contains titles, URLs or prompt text
    // (scanner test)." Serialize every analytics record/aggregate the
    // collector produces and scan the JSON for forbidden content. The
    // collector must carry only ids and counts/durations — never the
    // source event's title, url, prompt or content fields.
    let (bus, _store) = bus();
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());

    // Ingest a representative catalogue slice that, in a naive design,
    // might tempt the aggregator to copy source content. The M177
    // catalogue lets the publisher join an artifact/CI/git event to its
    // session by giving it a `session:` subject (the session that owns
    // the change); the collector folds by session id, so the counts land
    // on the right record.
    let s1 = EventSubject::session("s1");
    collector.ingest(&Event::new(EventKind::SessionStarted, s1.clone(), T0));
    collector.ingest(&Event::new(EventKind::TurnStarted, s1.clone(), T0 + 1_000));
    collector.ingest(&Event::new(
        EventKind::TurnCompleted,
        s1.clone(),
        T0 + 5_000,
    ));
    collector.ingest(&Event::new(
        EventKind::ArtifactReceived,
        s1.clone(),
        T0 + 6_000,
    ));
    collector.ingest(&Event::new(
        EventKind::ArtifactApplied,
        s1.clone(),
        T0 + 7_000,
    ));
    collector.ingest(&Event::new(EventKind::GitDirty, s1.clone(), T0 + 8_000));
    collector.ingest(&Event::new(EventKind::CiFailed, s1.clone(), T0 + 9_000));

    let records = collector.records();
    assert!(!records.is_empty(), "aggregation produced records");

    // The scanner: serialize every record and aggregate to JSON and assert
    // none of the forbidden field names or content shapes appear.
    for record in &records {
        let json = serde_json::to_string(record).expect("serialize record");
        scan_for_forbidden_content(&json);
        let agg = serde_json::to_string(&record.aggregate).expect("serialize aggregate");
        scan_for_forbidden_content(&agg);
    }

    // The aggregate carries only counts and durations (the privacy promise).
    let agg: &SessionAggregate = &records[0].aggregate;
    assert!(agg.turn_count >= 1);
    assert!(agg.total_turn_duration_ms > 0);
    assert_eq!(
        agg.artifacts_received, 1,
        "the artifact.received count landed on the session"
    );
    assert_eq!(
        agg.artifacts_applied, 1,
        "the artifact.applied count landed on the session"
    );
    assert_eq!(
        agg.ci_failures, 1,
        "the ci.failed count landed on the session"
    );
    // No field on the aggregate is a free-text content field.
    let agg_json = serde_json::to_string(agg).expect("serialize aggregate");
    assert!(
        !agg_json.contains("http"),
        "no URL leaks into the aggregate"
    );
    assert!(
        !agg_json.contains("prompt"),
        "no prompt text leaks into the aggregate"
    );

    // The bus is independent of analytics; publishing through it does not
    // change the privacy posture.
    let _ = bus;
}

/// The A2 scanner: a forbidden field name or content shape in an analytics
/// JSON blob is a hard failure. Forbidden: `title`, `url`, `prompt`,
/// `content`, `body`, `snippet`, `context_snippet`, `conversation`.
fn scan_for_forbidden_content(json: &str) {
    let forbidden = [
        "\"title\"",
        "\"url\"",
        "\"prompt\"",
        "\"content\"",
        "\"body\"",
        "\"snippet\"",
        "\"context_snippet\"",
        "\"conversation\"",
    ];
    for needle in forbidden {
        assert!(
            !json.contains(needle),
            "A2 violation: analytics JSON contains forbidden field {needle}: {json}"
        );
    }
    // No raw URL scheme either (defence in depth: even an id that happens
    // to contain `https://` would be a leak).
    assert!(
        !json.contains("https://") && !json.contains("http://"),
        "A2 violation: analytics JSON contains a URL: {json}"
    );
}

#[tokio::test]
async fn opt_in_defaults_off() {
    // T2: "Opt-in switch default off until onboarding choice." A freshly
    // built config is disabled; the collector built from it records
    // nothing until opted in.
    let config = AnalyticsConfig::default();
    assert!(!config.enabled, "analytics is opt-in (default off)");
    let collector = AnalyticsCollector::new(config);
    collector.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s1"),
        T0,
    ));
    assert!(
        collector.records().is_empty(),
        "a disabled collector records nothing"
    );
}

#[tokio::test]
async fn export_csv_and_json_round_trips() {
    // T3: "Export CSV/JSON; schema docs." The collector exports its
    // privacy-safe aggregates to CSV and JSON; the JSON round-trips back
    // into the typed records.
    let (bus, _store) = bus();
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());
    collector.ingest(&Event::new(
        EventKind::SessionStarted,
        EventSubject::session("s1"),
        T0,
    ));
    collector.ingest(&Event::new(
        EventKind::TurnStarted,
        EventSubject::session("s1"),
        T0 + 1_000,
    ));
    collector.ingest(&Event::new(
        EventKind::TurnCompleted,
        EventSubject::session("s1"),
        T0 + 5_000,
    ));

    let json = collector.export_json().expect("export json");
    assert!(json.contains("turn_count"), "json carries the aggregate");
    scan_for_forbidden_content(&json);

    let csv = collector.export_csv().expect("export csv");
    assert!(csv.contains("session_id"), "csv has a header");
    assert!(csv.contains("turn_count"), "csv carries the aggregate");
    scan_for_forbidden_content(&csv);

    let _ = bus;
}
