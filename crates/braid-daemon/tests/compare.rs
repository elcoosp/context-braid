//! M187 (`docs/milestones/M187.md`) — the daemon join half of the
//! outcome-linked agent comparison: the M185 collector records and the
//! artifact store's per-artifact facts fold into the pure engine's
//! sample rows.
//!
//! The acceptance criterion the suite pins, quoted for plan-fidelity:
//!
//! > **A1.** Statistics hide results with < 10 samples; confidence
//! > intervals are shown.
//! > **A2.** Computation is deterministic and tested on synthetic data.
//!
//! (The engine-level pins live in `crates/braid-model/tests/compare.rs`;
//! this suite exercises the join — T1 "Join turns ↔ artifacts ↔ tests ↔
//! PR results" — over synthetic records and facts.)

#![forbid(unsafe_code)]

use anyhow::{Result, ensure};
use braid_daemon::analytics::AnalyticsCollector;
use braid_daemon::compare::{
    ArtifactFacts, ReviewVerdict, outcome_samples, outcome_samples_by_repo,
    outcome_samples_from_collector,
};
use braid_model::analytics::{AnalyticsConfig, AnalyticsRecord};
use braid_model::compare::{MIN_SAMPLE_SIZE, TaskTag, compare, compare_per_repo, export_csv};

/// One receipting fact (collector counted the receipt itself).
fn fact(session: &str, applied: bool, passed: bool, merged: bool) -> ArtifactFacts {
    ArtifactFacts {
        session_id: Some(session.to_string()),
        repo: Some("oxide-core".to_string()),
        applied,
        review: Some(if passed {
            ReviewVerdict::Passed
        } else {
            ReviewVerdict::Failed
        }),
        published: applied,
        merged,
        collector_counted_receipt: true,
    }
}

/// **M187 T1** — the join folds records + facts into per-agent rows:
/// turns and durations ride the records, apply/review/PR outcomes ride
/// the facts, and the agent parses from the M72 session grammar.
#[test]
fn the_join_folds_records_and_facts_by_agent() -> Result<()> {
    let mut record = AnalyticsRecord::new("web:zai|default|conv-1".to_string(), 1_000);
    record.fold_turn_completed(4_000, 2_000);
    record.fold_artifact_received(2_100);
    let facts = vec![
        fact("web:zai|default|conv-1", true, true, true),
        fact("web:zai|default|conv-1", true, true, false),
        fact("web:zai|default|conv-1", false, false, false),
    ];

    let rows = outcome_samples(&[record], &facts);
    ensure!(rows.len() == 1, "one agent: {}", rows.len());
    let row = &rows[0];
    ensure!(row.agent_id == "zai", "the agent id parses");
    ensure!(row.turns == 1, "the record's turn folded");
    ensure!(row.turn_duration_total_ms == 4_000, "the duration folded");
    ensure!(
        row.artifacts_received == 1,
        "the collector counted the receipt"
    );
    ensure!(
        row.artifacts_applied == 2,
        "two applies folded: {}",
        row.artifacts_applied
    );
    ensure!(row.review_passed == 2, "two passes folded");
    ensure!(row.review_failed == 1, "one failure folded");
    ensure!(row.prs_opened == 2, "two publishes folded");
    ensure!(row.prs_merged == 1, "one merge folded");
    Ok(())
}

/// **M187 T1** — with the collector opted out (M185 T2 default), the
/// receipts ride the facts, so the apply-rate denominator stays honest.
#[test]
fn uncounted_receipts_ride_the_facts() -> Result<()> {
    let mut facts = vec![fact("cli:claude-code|conv-2", true, true, true)];
    facts[0].collector_counted_receipt = false;
    for _ in 0..(MIN_SAMPLE_SIZE - 1) {
        let mut extra = fact("cli:claude-code|conv-2", false, false, false);
        extra.collector_counted_receipt = false;
        extra.applied = true;
        facts.push(extra);
    }
    let rows = outcome_samples(&[], &facts);
    ensure!(rows.len() == 1, "one agent");
    let row = &rows[0];
    ensure!(
        row.artifacts_received == MIN_SAMPLE_SIZE,
        "the receipts ride the facts: {}",
        row.artifacts_received
    );
    let stats = compare(&rows);
    ensure!(!stats[0].hidden, "at the floor the row shows");
    let rate = stats[0].apply_rate.expect("the rate shows at the floor");
    ensure!(rate.numerator == MIN_SAMPLE_SIZE, "every receipt applied");
    Ok(())
}

/// **M187 A1** — the floor flows through the join: under ten outcome
/// units the joined row hides its statistics.
#[test]
fn the_floor_flows_through_the_join() -> Result<()> {
    let facts = vec![fact("web:zai|default|conv-1", true, true, false)];
    let stats = compare(&outcome_samples(&[], &facts));
    ensure!(stats[0].hidden, "one sample hides");
    ensure!(stats[0].apply_rate.is_none(), "no rate under the floor");
    Ok(())
}

/// **M187 A2** — determinism through the join and the export: the same
/// inputs in a different order produce the identical CSV.
#[test]
fn the_join_is_deterministic() -> Result<()> {
    let mut record = AnalyticsRecord::new("web:zai|default|conv-1".to_string(), 1_000);
    record.fold_turn_completed(4_000, 2_000);
    let facts_a = vec![
        fact("web:zai|default|conv-1", true, true, true),
        fact("web:zai|default|conv-1", false, false, false),
    ];
    let forward = export_csv(&compare(&outcome_samples(&[record.clone()], &facts_a)));
    let mut reversed = facts_a.clone();
    reversed.reverse();
    let backward = export_csv(&compare(&outcome_samples(&[record], &reversed)));
    ensure!(forward == backward, "the export is order-independent");
    Ok(())
}

/// **M187 T3** — the per-repo join scopes the rows by the facts' repo
/// and feeds `compare_per_repo`.
#[test]
fn per_repo_views_ride_the_facts() -> Result<()> {
    let facts = vec![
        fact("web:zai|default|conv-1", true, true, false),
        fact("web:zai|default|conv-1", true, true, false),
        {
            let mut other = fact("web:zai|default|conv-1", false, false, false);
            other.repo = Some("braid-site".to_string());
            other
        },
    ];
    let rows = outcome_samples_by_repo(&facts);
    ensure!(rows.len() == 2, "two repos: {}", rows.len());
    let views = compare_per_repo(&rows);
    ensure!(views.len() == 2, "two views: {}", views.len());
    ensure!(views[0].repo == "braid-site", "sorted by repo");
    ensure!(views[1].repo == "oxide-core", "sorted by repo");
    ensure!(views[1].agents[0].samples == 2, "the oxide-core basis");
    Ok(())
}

/// **M187 T2** — the task tag rides the sample surface (the daemon's
/// facts do not set tags today; the API accepts them so the tagging UI
/// lands without a model change).
#[test]
fn the_tag_surface_accepts_tags() -> Result<()> {
    let mut facts = vec![fact("web:zai|default|conv-1", true, true, false)];
    facts[0].collector_counted_receipt = false;
    let rows = outcome_samples(&[], &facts);
    ensure!(rows[0].task_tag.is_none(), "facts carry no tag yet");
    ensure!(TaskTag::parse("bugfix").is_some(), "the vocabulary parses");
    ensure!(TaskTag::parse("nope").is_none(), "unknown tags refuse");
    Ok(())
}

/// **M187 T1** — the collector convenience joins the live snapshot.
#[test]
fn the_collector_convenience_joins_the_snapshot() -> Result<()> {
    use braid_model::event_catalogue::{Event, EventKind, EventSubject};
    let collector = AnalyticsCollector::new(AnalyticsConfig::enabled());
    let subject = EventSubject::session("web:zai|default|conv-1");
    collector.ingest(&Event::new(
        EventKind::ArtifactReceived,
        subject.clone(),
        1_000,
    ));
    collector.ingest(&Event::new(EventKind::ArtifactApplied, subject, 2_000));
    let facts = vec![fact("web:zai|default|conv-1", true, false, false)];
    let rows = outcome_samples_from_collector(&collector, &facts);
    ensure!(rows.len() == 1, "one agent");
    ensure!(rows[0].artifacts_received == 1, "the collector counted it");
    ensure!(rows[0].artifacts_applied == 1, "the fact folded");
    Ok(())
}
