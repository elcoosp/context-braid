//! The M187 outcome-linked comparison demo (`docs/milestones/M187.md`):
//! synthetic M185 records and artifact facts fold through the daemon
//! join into the pure engine's per-agent rows — the A1 floor hides the
//! small agent, the intervals bracket the shown rates, the per-repo
//! views and the CSV export render (T2/T3), and the caveat ships with
//! the output.
//!
//! Run it with:
//!
//! ```sh
//! cargo run -p braid-daemon --example compare_demo
//! ```

use braid_daemon::compare::{
    ArtifactFacts, ReviewVerdict, outcome_samples, outcome_samples_by_repo,
};
use braid_model::analytics::AnalyticsRecord;
use braid_model::compare::{
    COMPARISON_CAVEATS, MIN_SAMPLE_SIZE, compare, compare_per_repo, export_csv,
};

fn main() -> anyhow::Result<()> {
    // Three agents; the third sits below the A1 floor and must hide.
    let mut big = AnalyticsRecord::new("web:zai|default|conv-1".to_string(), 1_000);
    for index in 0..(MIN_SAMPLE_SIZE + 6) {
        big.fold_turn_completed(4_500 + index, 2_000);
        big.fold_artifact_received(2_100);
        big.fold_artifact_applied(2_200);
    }
    let mut mid = AnalyticsRecord::new("cli:claude-code|conv-2".to_string(), 1_000);
    for _ in 0..(MIN_SAMPLE_SIZE + 2) {
        mid.fold_turn_completed(6_100, 2_000);
        mid.fold_artifact_received(2_100);
    }
    let small = AnalyticsRecord::new("web:grok|default|conv-3".to_string(), 1_000);

    // The store's facts: applies, review verdicts, publishes and merges.
    let mut facts = Vec::new();
    for index in 0..(MIN_SAMPLE_SIZE + 6) {
        facts.push(ArtifactFacts {
            session_id: Some("web:zai|default|conv-1".to_string()),
            repo: Some(if index % 2 == 0 {
                "oxide-core".to_string()
            } else {
                "braid-site".to_string()
            }),
            applied: true,
            review: Some(if index % 5 == 0 {
                ReviewVerdict::Failed
            } else {
                ReviewVerdict::Passed
            }),
            published: index % 2 == 0,
            merged: index % 4 == 0,
            collector_counted_receipt: true,
        });
    }
    for _ in 0..(MIN_SAMPLE_SIZE + 2) {
        facts.push(ArtifactFacts {
            session_id: Some("cli:claude-code|conv-2".to_string()),
            repo: Some("oxide-core".to_string()),
            applied: true,
            review: Some(ReviewVerdict::Passed),
            published: false,
            merged: false,
            collector_counted_receipt: true,
        });
    }
    facts.push(ArtifactFacts {
        session_id: Some("web:grok|default|conv-3".to_string()),
        repo: Some("oxide-core".to_string()),
        applied: true,
        review: Some(ReviewVerdict::Passed),
        published: false,
        merged: false,
        collector_counted_receipt: true,
    });

    let rows = outcome_samples(&[big, mid, small], &facts);
    println!("all-repo comparison (CSV):");
    print!("{}", export_csv(&compare(&rows)));

    println!("\nper-repo views (T3):");
    for view in compare_per_repo(&outcome_samples_by_repo(&facts)) {
        println!(
            "  {}: {} agent row(s), samples {:?}",
            view.repo,
            view.agents.len(),
            view.agents
                .iter()
                .map(|a| (a.agent_id.as_str(), a.samples, a.hidden))
                .collect::<Vec<_>>()
        );
    }

    println!("\ncaveat (T2): {COMPARISON_CAVEATS}");
    Ok(())
}
