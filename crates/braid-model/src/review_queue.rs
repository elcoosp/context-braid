//! The review queue model (M159, `docs/milestones/M159.md`): the
//! keyboard-driven triage queue for finished agent work — "next artifact →
//! review → apply/discard" — as one wire shape shared by the daemon's
//! `queue.*` methods and every client (the M116 attention precedent: one
//! type, no mirrors).
//!
//! The queue is a derived view over the durable artifact store, not a
//! second ledger: received/inspected/applied artifacts that are neither
//! discarded nor published *are* the queue (INV-15: the honest state is
//! computed from the single source of truth, so a decision made in the
//! inbox, the CLI or the cockpit leaves the queue with no reconciliation
//! pass — and the queue state survives restarts because the artifacts
//! table does, A2).
//!
//! Ordering (T1): "priority by repo focus, CI status, age" — one total,
//! deterministic key decides the list order, the batch iteration order and
//! the "next" flow: the focused repo first, failing CI first inside that,
//! oldest work first, then the stable id.

use crate::artifact::{ArtifactKind, ArtifactState, SafetyVerdict};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The branch-CI signal a queue row carries (T1's "CI status" input),
/// folded from the workspace's M75 `branch_ci` payload — the daemon maps
/// the forge's free-form `state` token onto this three-word vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CiSignal {
    /// The repo's checked-out branch is failing CI — its artifacts are
    /// triaged first (a fix lands on top of the failure, not under it).
    Failing,
    /// The branch is green (or the forge reported any non-failing,
    /// non-running state).
    Passing,
    /// No forge answer yet (honest absence, INV-15 — never guessed).
    Unknown,
}

impl CiSignal {
    /// The stable `snake_case` wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failing => "failing",
            Self::Passing => "passing",
            Self::Unknown => "unknown",
        }
    }

    /// Folds one M75 `branch_ci.state` token (the forge vocabulary the
    /// workspace carries) onto the queue's three-word signal. An
    /// unrecognized token folds to [`CiSignal::Unknown`] — a new forge
    /// state degrades honestly instead of mis-ranking the queue.
    #[must_use]
    pub fn fold(state: &str) -> Self {
        match state {
            "failure" | "error" | "failing" => Self::Failing,
            "success" | "passed" | "passing" => Self::Passing,
            _ => Self::Unknown,
        }
    }
}

/// The triage decision (T1's one-key actions that mutate the queue):
/// `apply` runs the M140/M141 pipeline, `discard` moves the lifecycle
/// state, `run_tests` triggers the M142 review loop over the applied
/// worktree. `open_diff` is a read (the `queue.view` payload already
/// carries the diff stats), not a state mutation, so it is deliberately
/// not a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QueueDecision {
    /// A apply — apply the artifact into an isolated worktree (M140).
    Apply,
    /// D discard — the lifecycle move (M132; INV-12 reversible on the
    /// retention window).
    Discard,
    /// T run tests — the M142 review loop over the applied worktree.
    RunTests,
}

impl QueueDecision {
    /// The stable `snake_case` wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apply => "apply",
            Self::Discard => "discard",
            Self::RunTests => "run_tests",
        }
    }

    /// Parses the stable wire token (the wire params' decoder).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "apply" => Some(Self::Apply),
            "discard" => Some(Self::Discard),
            "run_tests" => Some(Self::RunTests),
            _ => None,
        }
    }
}

/// One row of the review queue (T1): the triage facts of one queued
/// artifact, joined daemon-side from the artifact store, the apply
/// mapping, the review record and the dashboard's focus/CI state. The
/// ordering inputs (`focused`, `ci`, `created_at_ms`) ride the row so the
/// client renders the rank's *why* instead of guessing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewQueueItem {
    /// The queued artifact's stable id (the decide verbs' target).
    pub artifact_id: String,
    /// The capture name (the row's display text).
    pub name: String,
    /// The artifact kind (the row's icon/verb gating — patches place, not
    /// extract).
    pub kind: ArtifactKind,
    /// The lifecycle state (`received`/`inspected`/`applied` — discarded
    /// artifacts are never queued; applied rows carry the mapping facts).
    pub state: ArtifactState,
    /// The artifact's repo label, when the capture carried one.
    pub repo: Option<String>,
    /// The applied branch, when the M140 mapping exists (the T2 review
    /// mode shows it next to the diff stats).
    pub branch: Option<String>,
    /// The M142 loop verdict, when the artifact was already reviewed
    /// (`passed`/`failed`/`no_commands`).
    pub review_status: Option<String>,
    /// The M134 safety verdict (`pending`/`clean`/`suspicious`/
    /// `blocked`).
    pub safety_verdict: SafetyVerdict,
    /// When the artifact entered the store (epoch ms — T1's age input).
    pub created_at_ms: u64,
    /// Whether one of the repo's tabs is focused right now (T1's "repo
    /// focus" input, from the dashboard snapshot).
    pub focused: bool,
    /// The repo's folded CI signal (T1's "CI status" input).
    pub ci: CiSignal,
}

impl ReviewQueueItem {
    /// The total queue ordering key (T1: "priority by repo focus, CI
    /// status, age"): the focused repo first, failing CI first inside
    /// that, oldest artifact first inside that, then the stable id for a
    /// total, deterministic order. One function decides the list order,
    /// the batch order and the "next" flow.
    #[must_use]
    pub fn ordering_key(&self) -> (u8, u64, String) {
        let rank = match (self.focused, self.ci) {
            (true, CiSignal::Failing) => 0,
            (true, CiSignal::Passing | CiSignal::Unknown) => 1,
            (false, CiSignal::Failing) => 2,
            (false, CiSignal::Passing | CiSignal::Unknown) => 3,
        };
        (rank, self.created_at_ms, self.artifact_id.clone())
    }
}

/// The default review-mode time box (T2: "Time-boxed review mode"): five
/// minutes of reviewer attention per artifact. The daemon serves the
/// budget in the `queue.view` payload as a rendering hint; the state
/// machine below is pure so tests pin it without a clock.
pub const REVIEW_TIMEBOX_BUDGET_MS: u64 = 5 * 60 * 1000;

/// The time-box state of an open review (T2): on track inside 80 % of the
/// box, near limit from 80 %, over budget past 100 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TimeboxState {
    /// Inside the first 80 % of the box.
    OnTrack,
    /// From 80 % of the box up to the bound.
    NearLimit,
    /// Past the bound — the reviewer is spending more than the box.
    OverBudget,
}

/// Computes the time-box state for one open review (T2): `elapsed_ms` of
/// reviewer attention against `budget_ms` of box.
#[must_use]
pub fn timebox_state(elapsed_ms: u64, budget_ms: u64) -> TimeboxState {
    if elapsed_ms > budget_ms {
        TimeboxState::OverBudget
    } else if budget_ms / 5 * 4 <= elapsed_ms {
        TimeboxState::NearLimit
    } else {
        TimeboxState::OnTrack
    }
}

#[cfg(test)]
mod tests {
    use super::{CiSignal, QueueDecision, ReviewQueueItem, TimeboxState, timebox_state};
    use crate::artifact::{ArtifactKind, ArtifactState, SafetyVerdict};

    fn item(id: &str, created_ms: u64, focused: bool, ci: CiSignal) -> ReviewQueueItem {
        ReviewQueueItem {
            artifact_id: id.to_string(),
            name: format!("{id}.zip"),
            kind: ArtifactKind::Archive,
            state: ArtifactState::Inspected,
            repo: Some("demo".to_string()),
            branch: None,
            review_status: None,
            safety_verdict: crate::artifact::SafetyVerdict::Clean,
            created_at_ms: created_ms,
            focused,
            ci,
        }
    }

    /// M159 T1 ("Queue ordering (priority by repo focus, CI status, age)"):
    /// the ordering key pins the triage order — focused+failing first,
    /// focused next, then failing, then the rest; oldest first inside a
    /// rank; the id breaks exact ties into a total order.
    #[test]
    fn ordering_key_ranks_focus_then_ci_then_age() {
        let focused_failing = item("a", 4_000, true, CiSignal::Failing);
        let focused_plain = item("b", 3_000, true, CiSignal::Unknown);
        let failing = item("c", 2_000, false, CiSignal::Failing);
        let plain_old = item("d", 1_000, false, CiSignal::Passing);
        let plain_young = item("e", 5_000, false, CiSignal::Unknown);
        let mut queue = [
            plain_young,
            plain_old,
            failing,
            focused_plain,
            focused_failing,
        ];
        queue.sort_by_key(ReviewQueueItem::ordering_key);
        let ids: Vec<&str> = queue
            .iter()
            .map(|entry| entry.artifact_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["a", "b", "c", "d", "e"],
            "focused/failing < focused < failing < rest"
        );
    }

    /// Age is the second key: within one rank the oldest artifact triages
    /// first, and identical stamps order by the stable id (deterministic
    /// across restarts — A2).
    #[test]
    fn age_orders_within_a_rank_and_id_breaks_ties() {
        let old = item("z", 1_000, false, CiSignal::Unknown);
        let young = item("a", 2_000, false, CiSignal::Unknown);
        let mut queue = [young, old];
        queue.sort_by_key(ReviewQueueItem::ordering_key);
        assert_eq!(queue[0].artifact_id, "z", "oldest first inside a rank");

        let tie_first = item("a", 1_000, false, CiSignal::Unknown);
        let tie_second = item("b", 1_000, false, CiSignal::Unknown);
        let mut ties = [tie_second, tie_first];
        ties.sort_by_key(ReviewQueueItem::ordering_key);
        assert_eq!(ties[0].artifact_id, "a", "the id breaks exact ties");
    }

    /// The CI fold maps the forge vocabulary onto the three-word signal;
    /// an unknown state degrades to `unknown` (INV-15), never to failing.
    #[test]
    fn ci_signal_folds_the_forge_states() {
        assert_eq!(CiSignal::fold("failure"), CiSignal::Failing);
        assert_eq!(CiSignal::fold("error"), CiSignal::Failing);
        assert_eq!(CiSignal::fold("success"), CiSignal::Passing);
        assert_eq!(CiSignal::fold("passed"), CiSignal::Passing);
        assert_eq!(CiSignal::fold("running"), CiSignal::Unknown);
        assert_eq!(CiSignal::fold(""), CiSignal::Unknown);
        assert_eq!(CiSignal::fold("queued"), CiSignal::Unknown);
        for (signal, token) in [
            (CiSignal::Failing, "failing"),
            (CiSignal::Passing, "passing"),
            (CiSignal::Unknown, "unknown"),
        ] {
            assert_eq!(signal.as_str(), token);
        }
    }

    /// The decision vocabulary round-trips its wire tokens.
    #[test]
    fn decisions_round_trip_the_wire_tokens() {
        for (decision, token) in [
            (QueueDecision::Apply, "apply"),
            (QueueDecision::Discard, "discard"),
            (QueueDecision::RunTests, "run_tests"),
        ] {
            assert_eq!(decision.as_str(), token);
            assert_eq!(QueueDecision::parse(token), Some(decision));
        }
        assert_eq!(QueueDecision::parse("open_diff"), None);
        assert_eq!(QueueDecision::parse("apply "), None);
    }

    /// M159 T2 ("Time-boxed review mode"): the state machine is pure —
    /// on track inside 80 % of the box, near limit from 80 %, over budget
    /// past the bound.
    #[test]
    fn timebox_tracks_the_budget() {
        let budget = super::REVIEW_TIMEBOX_BUDGET_MS;
        assert_eq!(timebox_state(0, budget), TimeboxState::OnTrack);
        assert_eq!(timebox_state(budget / 2, budget), TimeboxState::OnTrack);
        assert_eq!(
            timebox_state(budget / 5 * 4, budget),
            TimeboxState::NearLimit,
            "80 % of the box is the near-limit edge"
        );
        assert_eq!(timebox_state(budget - 1, budget), TimeboxState::NearLimit);
        assert_eq!(
            timebox_state(budget + 1, budget),
            TimeboxState::OverBudget,
            "past the bound the review is over budget"
        );
    }
}
