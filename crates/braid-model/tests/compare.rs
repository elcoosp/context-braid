//! M187 (`docs/milestones/M187.md`) — outcome-linked agent comparison:
//! the pure comparison engine in `braid_model::compare`.
//!
//! The first failing tests pin the milestone's acceptance criteria,
//! quoted for plan-fidelity:
//!
//! > **A1.** Statistics hide results with < 10 samples; confidence
//! > intervals are shown.
//! > **A2.** Computation is deterministic and tested on synthetic data.
//!
//! and the tasks they encode:
//!
//! > **T1.** Join turns ↔ artifacts ↔ tests ↔ PR results; compute
//! > per-platform/agent stats with confidence intervals and minimum
//! > sample sizes.
//! > **T2.** Present with caveats (task mix differs); allow tagging
//! > tasks (bugfix/refactor/new feature).
//! > **T3.** Export and per-repo views.

#![forbid(unsafe_code)]

use anyhow::{Result, ensure};
use braid_model::analytics::AnalyticsRecord;
use braid_model::compare::outcome_sample_from_record;
use braid_model::compare::{
    COMPARISON_CAVEATS, MIN_SAMPLE_SIZE, OutcomeSample, RateStat, TaskTag, agent_id_of_session,
    compare, compare_by_task_tag, compare_per_repo, export_csv,
};

/// A synthetic sample row (A2: no randomness — every test builds exact
/// inputs).
fn sample(agent: &str, received: u64, applied: u64) -> OutcomeSample {
    OutcomeSample {
        agent_id: agent.to_string(),
        repo: None,
        task_tag: None,
        turns: received * 2,
        turn_duration_total_ms: received * 2 * 1_000,
        artifacts_received: received,
        artifacts_applied: applied,
        review_passed: applied,
        review_failed: 0,
        prs_opened: applied,
        prs_merged: applied / 2,
    }
}

/// **M187 A1** (the first failing test) — "Statistics hide results with
/// < 10 samples": a row under the floor keeps its identity but carries
/// no statistics, and the floor is the plan's number.
#[test]
fn samples_below_the_floor_are_hidden() -> Result<()> {
    let stats = compare(&[sample("zai", MIN_SAMPLE_SIZE - 1, 4)]);
    ensure!(stats.len() == 1, "the row still exists: {}", stats.len());
    let row = &stats[0];
    ensure!(row.hidden, "the under-floor row is hidden");
    ensure!(
        row.apply_rate.is_none()
            && row.review_pass_rate.is_none()
            && row.pr_acceptance_rate.is_none(),
        "no rate survives the floor"
    );
    ensure!(
        row.mean_turn_duration_ms.is_none(),
        "the mean is hidden with the row"
    );
    // At the floor the statistics appear.
    let stats = compare(&[sample("zai", MIN_SAMPLE_SIZE, 6)]);
    let row = &stats[0];
    ensure!(!row.hidden, "at the floor the row is shown");
    ensure!(
        row.apply_rate.is_some(),
        "the apply rate exists at the floor"
    );
    Ok(())
}

/// **M187 A1** — "confidence intervals are shown": the Wilson interval
/// brackets the point rate, stays inside `[0, 1]` and tightens as the
/// sample grows.
#[test]
fn confidence_intervals_are_shown_and_bounded() -> Result<()> {
    let small = compare(&[sample("zai", 10, 8)])[0]
        .apply_rate
        .expect("at the floor the rate exists");
    let big = compare(&[sample("zai", 1_000, 800)])[0]
        .apply_rate
        .expect("the rate exists");
    for interval in [&small, &big] {
        let RateStat {
            rate, low, high, ..
        } = interval;
        ensure!(
            (0.0..=1.0).contains(low) && (0.0..=1.0).contains(high),
            "bounded: {interval:?}"
        );
        ensure!(low <= rate && rate <= high, "bracketing: {interval:?}");
        ensure!(
            (*rate - 0.8).abs() < 1e-9,
            "the point rate is exact: {rate}"
        );
    }
    let width_small = small.high - small.low;
    let width_big = big.high - big.low;
    ensure!(
        width_big < width_small,
        "larger samples tighten the interval: {width_big} < {width_small}"
    );
    ensure!(
        small.low < 0.8 && small.high > 0.8,
        "the interval is two-sided: {small:?}"
    );
    Ok(())
}

/// **M187 A2** — "Computation is deterministic": the same input produces
/// byte-identical output, and the agent grouping is order-independent
/// (the rows come out sorted by agent id, no floats in the ordering).
#[test]
fn computation_is_deterministic() -> Result<()> {
    let agents = ["claude", "zai", "codex", "gemini", "aider"];
    let rows: Vec<OutcomeSample> = agents
        .iter()
        .map(|a| sample(a, MIN_SAMPLE_SIZE + 5, 8))
        .collect();
    let first = compare(&rows);
    let second = compare(&rows);
    ensure!(
        export_csv(&first) == export_csv(&second),
        "the same input exports identically"
    );
    // A different input order produces the same sorted rows.
    let mut shuffled = rows.clone();
    shuffled.reverse();
    let reordered = compare(&shuffled);
    ensure!(
        first
            .iter()
            .map(|r| r.agent_id.as_str())
            .collect::<Vec<_>>()
            == reordered
                .iter()
                .map(|r| r.agent_id.as_str())
                .collect::<Vec<_>>(),
        "the grouping is order-independent"
    );
    // The row order is deterministic across runs (sorted, stable).
    ensure!(
        export_csv(&first) == export_csv(&reordered),
        "the export is identical under reordering"
    );
    Ok(())
}

/// **M187 T1** — the join input can be built from the M185 records: the
/// agent id parses out of the M72 session-id grammar and the aggregate
/// folds into the sample.
#[test]
fn records_join_into_samples_by_agent() -> Result<()> {
    let mut record = AnalyticsRecord::new("web:zai|default|conv-1".to_string(), 1_000);
    record.fold_turn_completed(4_000, 2_000);
    record.fold_artifact_received(2_100);
    record.fold_artifact_applied(2_200);
    record.fold_ci_passed(2_300);

    let parsed = agent_id_of_session(&record.session_id).expect("the grammar parses");
    ensure!(parsed == "zai", "the agent id is the platform: {parsed}");
    ensure!(
        agent_id_of_session("cli:claude-code|conv-9").as_deref() == Some("claude-code"),
        "the cli grammar parses"
    );
    ensure!(
        agent_id_of_session("no-separator").is_none(),
        "garbage is None"
    );

    let fact = outcome_sample_from_record(&record);
    ensure!(fact.agent_id == "zai", "the agent rides the sample");
    ensure!(fact.turns == 1, "one turn folded");
    ensure!(fact.turn_duration_total_ms == 4_000, "the duration folded");
    ensure!(fact.artifacts_received == 1, "the artifact folded");
    ensure!(fact.artifacts_applied == 1, "the apply folded");
    Ok(())
}

/// **M187 T2** — "allow tagging tasks (bugfix/refactor/new feature)":
/// the tag filters the comparison, and the caveat is part of the API.
#[test]
fn task_tags_filter_and_caveats_ship() -> Result<()> {
    let mut tagged = sample("zai", MIN_SAMPLE_SIZE + 1, 8);
    tagged.task_tag = Some(TaskTag::Bugfix);
    let other = sample("zai", MIN_SAMPLE_SIZE + 1, 4);
    let rows = vec![tagged, other];

    let bugfix_only = compare_by_task_tag(&rows, Some(TaskTag::Bugfix));
    ensure!(bugfix_only.len() == 1, "one row matches the tag");
    ensure!(
        bugfix_only[0].apply_rate.as_ref().expect("shown").numerator == 8,
        "the tagged row's numerator rides the filter"
    );
    let untagged_only = compare_by_task_tag(&rows, None);
    ensure!(
        untagged_only[0]
            .apply_rate
            .as_ref()
            .expect("shown")
            .numerator
            == 4,
        "the untagged row is the other sample"
    );
    ensure!(
        !COMPARISON_CAVEATS.is_empty() && COMPARISON_CAVEATS.contains("task mix"),
        "the caveat text ships with the engine (T2: task mix differs)"
    );
    Ok(())
}

/// **M187 T3** — "Export and per-repo views": the per-repo grouping
/// nests the agents under their repos and the CSV export carries a
/// header.
#[test]
fn per_repo_views_and_csv_export() -> Result<()> {
    let mut in_repo = sample("zai", MIN_SAMPLE_SIZE + 1, 8);
    in_repo.repo = Some("oxide-core".to_string());
    let mut other_repo = sample("zai", MIN_SAMPLE_SIZE + 1, 6);
    other_repo.repo = Some("braid-site".to_string());
    let rows = vec![in_repo, other_repo];

    let views = compare_per_repo(&rows);
    ensure!(views.len() == 2, "two repos: {}", views.len());
    ensure!(
        views.iter().all(|v| v.agents.len() == 1),
        "each repo nests its agents"
    );
    ensure!(views[0].repo < views[1].repo, "the views are sorted");

    let csv = export_csv(&compare(&rows));
    let header = csv.lines().next().expect("the header exists");
    ensure!(
        header.starts_with("agent_id,repo,task_tag,"),
        "the export header is stable: {header}"
    );
    ensure!(csv.lines().count() == 3, "header + two rows");
    Ok(())
}
