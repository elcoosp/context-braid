//! The M187 outcome-linked agent comparison model
//! (`docs/milestones/M187.md`): compare agents by the outcomes that
//! matter, with honest statistics.
//!
//! > **T1.** Join turns ↔ artifacts ↔ tests ↔ PR results; compute
//! > per-platform/agent stats with confidence intervals and minimum
//! > sample sizes.
//! > **T2.** Present with caveats (task mix differs); allow tagging
//! > tasks (bugfix/refactor/new feature).
//! > **T3.** Export and per-repo views.
//!
//! ## Acceptance criteria (the tests pin them)
//!
//! > **A1.** Statistics hide results with < 10 samples; confidence
//! > intervals are shown.
//! > **A2.** Computation is deterministic and tested on synthetic data.
//!
//! This module is pure domain like the rest of the crate: no runtime, no
//! clock, no platform. The input is the [`OutcomeSample`] row — the
//! daemon's join (`crates/braid-daemon/src/compare.rs`) folds the M185
//! [`AnalyticsRecord`]s (turns, artifact outcomes) and the artifact
//! store's review/publish facts into it, so the engine never touches the
//! store and stays deterministic by construction (A2). Grouping is a
//! `BTreeMap` over `(agent, repo, tag)` and the output is sorted — the
//! row order never depends on the input order.
//!
//! ## Privacy posture (A2 scanner rule)
//!
//! Like the M185 analytics, no field here carries content: the only
//! strings are the agent id, the repo label and the tag vocabulary — all
//! content-free identifiers. Every number is a count, a duration or a
//! rate over counts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;

/// The minimum sample size (A1: "Statistics hide results with < 10
/// samples"). Below the floor the row keeps its identity but carries no
/// statistics.
pub const MIN_SAMPLE_SIZE: u64 = 10;

/// The 95 % two-sided normal quantile the Wilson intervals use (A1:
/// "confidence intervals are shown"). Pinned as a constant so the
/// intervals are reproducible across versions.
pub const WILSON_Z_95: f64 = 1.959_963_984_540_054;

/// The caveat the comparison surfaces carry (T2: "Present with caveats
/// (task mix differs)"). The UI renders it next to every comparison; the
/// API keeps it as data so the wording ships with the engine.
pub const COMPARISON_CAVEATS: &str = "Outcomes are comparable only within a similar task mix \
(task mix differs across agents); tag the tasks (bugfix/refactor/feature) and compare within a \
tag. Small samples are hidden below the floor; the intervals are two-sided 95% Wilson intervals, \
not guarantees.";

/// The task vocabulary (T2: "allow tagging tasks (bugfix/refactor/new
/// feature)").
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum TaskTag {
    /// A bug fix.
    Bugfix,
    /// A refactor.
    Refactor,
    /// A new feature.
    Feature,
}

impl TaskTag {
    /// The wire vocabulary (`bugfix` / `refactor` / `feature`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bugfix => "bugfix",
            Self::Refactor => "refactor",
            Self::Feature => "feature",
        }
    }

    /// Parses the wire vocabulary (the CLI/store carry these strings).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "bugfix" => Some(Self::Bugfix),
            "refactor" => Some(Self::Refactor),
            "feature" => Some(Self::Feature),
            _ => None,
        }
    }
}

/// One outcome sample (T1): one agent's outcome inputs over the
/// comparison window, optionally scoped to a repo and a task tag. The
/// daemon's join builds these from the M185 records plus the artifact
/// store's review/publish facts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct OutcomeSample {
    /// The agent/platform id (the M72 session grammar's platform part).
    pub agent_id: String,
    /// The repository label, when the sample is repo-scoped.
    pub repo: Option<String>,
    /// The task tag, when the sample is tag-scoped (T2).
    pub task_tag: Option<TaskTag>,
    /// Completed turns.
    pub turns: u64,
    /// Sum of completed turn durations (epoch-ms).
    pub turn_duration_total_ms: u64,
    /// Artifacts received (the apply pipeline's input).
    pub artifacts_received: u64,
    /// Artifacts applied into a worktree.
    pub artifacts_applied: u64,
    /// Review-loop runs that passed (M142 verdicts).
    pub review_passed: u64,
    /// Review-loop runs that failed (M142 verdicts).
    pub review_failed: u64,
    /// Pull requests opened from artifacts (M143 publishes).
    pub prs_opened: u64,
    /// Pull requests merged (the M77 receipts).
    pub prs_merged: u64,
}

/// One rate statistic with its two-sided 95 % Wilson interval (A1).
/// `rate` is the exact `numerator / denominator` point; `low`/`high`
/// bracket it inside `[0, 1]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RateStat {
    /// The successes.
    pub numerator: u64,
    /// The trials.
    pub denominator: u64,
    /// The point rate in `[0, 1]`.
    pub rate: f64,
    /// The Wilson interval's lower bound in `[0, 1]`.
    pub low: f64,
    /// The Wilson interval's upper bound in `[0, 1]`.
    pub high: f64,
}

/// Builds the interval for one rate. `None` when the denominator is
/// zero (nothing to rate) — the caller hides the stat rather than
/// showing a fabricated 0 %.
#[must_use]
pub fn wilson_interval(numerator: u64, denominator: u64) -> Option<RateStat> {
    if denominator == 0 {
        return None;
    }
    let n = f64::from(u32::try_from(denominator).ok()?);
    let x = f64::from(u32::try_from(numerator).ok()?);
    let p = x / n;
    let z2 = WILSON_Z_95 * WILSON_Z_95;
    let center_denominator = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / center_denominator;
    let spread = WILSON_Z_95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / center_denominator;
    Some(RateStat {
        numerator,
        denominator,
        rate: p,
        low: (center - spread).max(0.0),
        high: (center + spread).min(1.0),
    })
}

/// One agent's (agent, repo, tag) outcome row (T1). `hidden` marks the
/// A1 floor: below [`MIN_SAMPLE_SIZE`] the identity stays visible but
/// every statistic is `None` — the UI renders "hidden", never a
/// fabricated number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentOutcomeStats {
    /// The agent/platform id.
    pub agent_id: String,
    /// The repository scope (`None` = all repos).
    pub repo: Option<String>,
    /// The task-tag scope (T2; `None` = all tasks).
    pub task_tag: Option<TaskTag>,
    /// The outcome units folded into this row (the artifacts received).
    pub samples: u64,
    /// A1: below [`MIN_SAMPLE_SIZE`] — the statistics are withheld.
    pub hidden: bool,
    /// The mean turn duration, when the turn sample reaches the floor.
    pub mean_turn_duration_ms: Option<u64>,
    /// The apply rate (`artifacts_applied / artifacts_received`).
    pub apply_rate: Option<RateStat>,
    /// The test pass rate (`review_passed / review runs`, M142).
    pub review_pass_rate: Option<RateStat>,
    /// The PR acceptance rate (`prs_merged / prs_opened`).
    pub pr_acceptance_rate: Option<RateStat>,
}

/// The comparison engine (T1/A2). Groups the samples by
/// `(agent_id, repo, task_tag)` in a `BTreeMap` and returns the rows
/// sorted by that key — deterministic in input order and in float math.
#[must_use]
pub fn compare(samples: &[OutcomeSample]) -> Vec<AgentOutcomeStats> {
    let mut grouped: BTreeMap<GroupKey, OutcomeSample> = BTreeMap::new();
    for sample in samples {
        let key = (
            sample.agent_id.clone(),
            sample.repo.clone(),
            sample.task_tag,
        );
        let folded = grouped.entry(key).or_insert_with(|| OutcomeSample {
            agent_id: sample.agent_id.clone(),
            repo: sample.repo.clone(),
            task_tag: sample.task_tag,
            ..OutcomeSample::default()
        });
        folded.turns = folded.turns.saturating_add(sample.turns);
        folded.turn_duration_total_ms = folded
            .turn_duration_total_ms
            .saturating_add(sample.turn_duration_total_ms);
        folded.artifacts_received = folded
            .artifacts_received
            .saturating_add(sample.artifacts_received);
        folded.artifacts_applied = folded
            .artifacts_applied
            .saturating_add(sample.artifacts_applied);
        folded.review_passed = folded.review_passed.saturating_add(sample.review_passed);
        folded.review_failed = folded.review_failed.saturating_add(sample.review_failed);
        folded.prs_opened = folded.prs_opened.saturating_add(sample.prs_opened);
        folded.prs_merged = folded.prs_merged.saturating_add(sample.prs_merged);
    }
    grouped.into_values().map(row_into_stats).collect()
}

type GroupKey = (String, Option<String>, Option<TaskTag>);

/// Folds one grouped row into its statistics (A1 floor + rates).
fn row_into_stats(row: OutcomeSample) -> AgentOutcomeStats {
    let hidden = row.artifacts_received < MIN_SAMPLE_SIZE;
    // A1: the floor hides the whole row's statistics — identity stays,
    // numbers go.
    let mean = if !hidden && row.turns > 0 {
        Some(row.turn_duration_total_ms / row.turns)
    } else {
        None
    };
    let apply_rate = if hidden {
        None
    } else {
        wilson_interval(row.artifacts_applied, row.artifacts_received)
    };
    let review_pass_rate = if hidden {
        None
    } else {
        wilson_interval(
            row.review_passed,
            row.review_passed.saturating_add(row.review_failed),
        )
    };
    let pr_acceptance_rate = if hidden {
        None
    } else {
        wilson_interval(row.prs_merged, row.prs_opened)
    };
    AgentOutcomeStats {
        agent_id: row.agent_id,
        repo: row.repo,
        task_tag: row.task_tag,
        samples: row.artifacts_received,
        hidden,
        mean_turn_duration_ms: mean,
        apply_rate,
        review_pass_rate,
        pr_acceptance_rate,
    }
}

/// The T2 tag filter: compares only the samples carrying the tag
/// (`None` selects the untagged samples).
#[must_use]
pub fn compare_by_task_tag(
    samples: &[OutcomeSample],
    tag: Option<TaskTag>,
) -> Vec<AgentOutcomeStats> {
    let filtered: Vec<OutcomeSample> = samples
        .iter()
        .filter(|sample| sample.task_tag == tag)
        .cloned()
        .collect();
    compare(&filtered)
}

/// One per-repo view (T3): the repo and its agents' rows, sorted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RepoOutcomeStats {
    /// The repository label.
    pub repo: String,
    /// The agent rows inside this repo, sorted by agent id.
    pub agents: Vec<AgentOutcomeStats>,
}

/// The T3 per-repo views: one [`RepoOutcomeStats`] per repo, sorted by
/// repo label.
#[must_use]
pub fn compare_per_repo(samples: &[OutcomeSample]) -> Vec<RepoOutcomeStats> {
    let mut by_repo: BTreeMap<String, Vec<OutcomeSample>> = BTreeMap::new();
    for sample in samples {
        if let Some(repo) = &sample.repo {
            by_repo
                .entry(repo.clone())
                .or_default()
                .push(sample.clone());
        }
    }
    by_repo
        .into_iter()
        .map(|(repo, rows)| RepoOutcomeStats {
            repo,
            agents: compare(&rows),
        })
        .collect()
}

/// Parses the agent/platform id out of the M72 session-id grammar
/// (`web:{platform}|{profile}|{conversation}`,
/// `cli:{platform}|{conversation}`, `editor:{platform}|{conversation}`).
/// The session id is a content-free grammar, so the platform part is
/// safe to surface (no content rides it).
#[must_use]
pub fn agent_id_of_session(session_id: &str) -> Option<String> {
    let (kind, rest) = session_id.split_once(':')?;
    if !matches!(kind, "web" | "cli" | "editor") {
        return None;
    }
    let platform = rest.split('|').next()?;
    if platform.is_empty() {
        return None;
    }
    Some(platform.to_string())
}

/// Folds one M185 record into a sample row (the daemon join's input
/// half): the agent parses out of the session grammar, the aggregate's
/// turns and artifact outcomes ride along. The review/PR counts stay
/// zero here — the daemon's join adds them from the artifact store's
/// facts (T1: the full join lives where both sides are visible).
#[must_use]
pub fn outcome_sample_from_record(record: &crate::analytics::AnalyticsRecord) -> OutcomeSample {
    OutcomeSample {
        agent_id: agent_id_of_session(&record.session_id).unwrap_or_else(|| "unknown".to_string()),
        repo: None,
        task_tag: None,
        turns: record.aggregate.turn_count,
        turn_duration_total_ms: record.aggregate.total_turn_duration_ms,
        artifacts_received: record.aggregate.artifacts_received,
        artifacts_applied: record.aggregate.artifacts_applied,
        review_passed: 0,
        review_failed: 0,
        prs_opened: 0,
        prs_merged: 0,
    }
}

/// The CSV export header (T3): the columns `export_csv` writes, in
/// order.
pub const COMPARE_CSV_HEADER: &str = "agent_id,repo,task_tag,samples,hidden,mean_turn_duration_ms,apply_rate,apply_low,apply_high,review_pass_rate,review_low,review_high,pr_acceptance_rate,pr_low,pr_high";

/// The CSV export (T3). Rates render as six-decimal fixed point with
/// their interval bounds; hidden rows render empty statistic columns.
#[must_use]
pub fn export_csv(stats: &[AgentOutcomeStats]) -> String {
    let mut out = String::from(COMPARE_CSV_HEADER);
    out.push('\n');
    for row in stats {
        out.push_str(&row.agent_id);
        out.push(',');
        out.push_str(row.repo.as_deref().unwrap_or_default());
        out.push(',');
        out.push_str(
            row.task_tag
                .map_or_else(String::new, |t| t.as_str().to_string())
                .as_str(),
        );
        out.push(',');
        out.push_str(&row.samples.to_string());
        out.push(',');
        out.push_str(if row.hidden { "true" } else { "false" });
        out.push(',');
        out.push_str(
            &row.mean_turn_duration_ms
                .map_or_else(String::new, |v| v.to_string()),
        );
        for rate in [
            row.apply_rate.as_ref(),
            row.review_pass_rate.as_ref(),
            row.pr_acceptance_rate.as_ref(),
        ] {
            match rate {
                Some(stat) => {
                    // `String`'s `Write` impl cannot fail (M29 T2)
                    let _ = write!(out, ",{:.6},{:.6},{:.6}", stat.rate, stat.low, stat.high);
                }
                None => out.push_str(",,,"),
            }
        }
        out.push('\n');
    }
    out
}
