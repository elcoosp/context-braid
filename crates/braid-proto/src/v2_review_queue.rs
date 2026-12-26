//! The `queue.*` wire methods (M159, `docs/milestones/M159.md`): the
//! review queue's protocol surface — the keyboard-driven triage queue for
//! finished agent work — served over the same schema-first projection as
//! the `artifact.*` group (own file for the M1 A3 source budget,
//! re-exported from `v2` like the other catalogue groups).
//!
//! Three methods:
//!
//! - `queue.list` (Read) — the derived triage queue in the T1 order
//!   (repo focus, CI status, age) with the badge counts;
//! - `queue.view` (Read) — the T2 time-boxed review payload: the artifact
//!   document, the M134 safety verdict, the M142 test record and the M83
//!   diff stats side by side;
//! - `queue.decide` (Act) — the one-key actions and batch operations: a
//!   list of artifact ids, one [`QueueDecision`] — apply (M140/M141),
//!   discard (M132) or run tests (M142).
//!
//! The row type ([`braid_model::review_queue::ReviewQueueItem`]) and the
//! decision vocabulary live in `braid-model` — one type, no mirrors (the
//! M116 attention precedent).

use crate::v2_artifacts::{MAX_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_WIRE_FIELD_LEN};
use braid_model::artifact::Artifact;
use braid_model::review_queue::{QueueDecision, ReviewQueueItem};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The page size bound for `queue.list` (INV-13; the `artifact.list`
/// budget — the queue is a page over the same store).
pub const MAX_QUEUE_LIST_LIMIT: u32 = MAX_ARTIFACT_LIST_LIMIT;

/// The page size used when `queue.list` omits `limit`.
pub const DEFAULT_QUEUE_LIST_LIMIT: u32 = 50;

/// The batch bound for `queue.decide` (INV-13): one call triages at most
/// fifty artifacts — a whole honest work session, never the whole queue.
pub const MAX_QUEUE_BATCH: usize = 50;

/// `queue.list` params (M159 T1): one bounded page over the triage queue
/// in the shared order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueListParams {
    /// The page size (INV-13 bound; defaults to
    /// [`DEFAULT_QUEUE_LIST_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl QueueListParams {
    /// Whether the request respects the page budget (INV-13); the handler
    /// rejects the whole request otherwise (REQ-022).
    #[must_use]
    pub fn limit_bounded(&self) -> bool {
        self.limit.is_none_or(|limit| limit <= MAX_QUEUE_LIST_LIMIT)
    }
}

/// The badge counts of the triage queue (T1): the total, the rows of the
/// focused repo and the rows of a failing-CI repo — the three ordering
/// dimensions the list ranks by, rendered as the section title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueCounts {
    /// The rows on this page (the queue depth the insights backlog reads).
    pub queued: u32,
    /// The rows of the focused repo (rank 0–1).
    pub focused: u32,
    /// The rows of a failing-CI repo (rank 0 and 2).
    pub failing: u32,
}

/// `queue.list` result (M159 T1): the triage queue in the shared order
/// plus the badge counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueListResult {
    /// The queued artifacts in the T1 order (focus, CI, age — one
    /// ordering function for the list, the batch and the "next" flow).
    pub items: Vec<ReviewQueueItem>,
    /// The badge counts (T1).
    pub counts: QueueCounts,
}

/// `queue.view` params (M159 T2): one queued artifact by its stable id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueViewParams {
    /// The stable artifact id.
    pub id: String,
}

impl QueueViewParams {
    /// Whether the id respects the wire field bound (REQ-022).
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        self.id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN
    }
}

/// The M142 test record's wire face (T2: the "tests" pane): the loop
/// verdict, the summary line, the first failure excerpt and the wall-clock
/// cost — the bounded log stays off the wire (the CLI's `artifacts review`
/// surfaces it; INV-13 wire economy).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReviewSummary {
    /// The loop verdict (`passed` / `failed` / `no_commands`).
    pub status: String,
    /// The one-line summary the cockpit renders.
    pub summary: String,
    /// The first failure excerpt when the run failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_failure: Option<String>,
    /// Total wall-clock cost of the loop.
    pub duration_ms: u64,
    /// When the review was recorded (epoch ms).
    pub reviewed_ms: u64,
}

/// The M83 diff stats' wire face (T2: the "diff stats" pane, content-free
/// — the patch text stays on `diff.get`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueDiffStats {
    /// Files changed (additions + modifications + deletions + rewrites).
    pub files_changed: u32,
    /// Total lines added across the change set.
    pub additions: u32,
    /// Total lines deleted across the change set.
    pub deletions: u32,
}

/// The applied artifact's diff summary (T2): the stats over the applied
/// branch's `base_sha..head_sha` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueDiffSummary {
    /// The content-free totals.
    pub stats: QueueDiffStats,
    /// The base commit the branch split from.
    pub from_tree: String,
    /// The branch HEAD after the apply.
    pub to_tree: String,
}

/// `queue.view` result (M159 T2): the time-boxed review payload — the row,
/// the full artifact document, the safety verdict it carries, the M142
/// test record and the M83 diff stats side by side, plus the review-mode
/// time box the client renders. Absent panes are honest `null`s (INV-15):
/// no apply mapping → no diff; no M142 run yet → no review record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueViewResult {
    /// The triage row (the ordering facts ride along).
    pub item: ReviewQueueItem,
    /// The full artifact document (the M134 safety report rides inside).
    pub artifact: Option<Artifact>,
    /// The M142 record, when the artifact was reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<QueueReviewSummary>,
    /// The applied branch's diff stats, when the M140 mapping exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<QueueDiffSummary>,
    /// The review-mode time box the client renders (T2; the
    /// [`braid_model::review_queue::REVIEW_TIMEBOX_BUDGET_MS`] default).
    pub timebox_budget_ms: u64,
}

/// `queue.decide` params (M159 T1): one triage decision over a batch of
/// queued artifacts — a single id is the one-key action, a list is the
/// batch operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueDecideParams {
    /// The queued artifact ids to decide (bounded by [`MAX_QUEUE_BATCH`],
    /// INV-13; the batch order is the caller's list order).
    pub ids: Vec<String>,
    /// The decision (A apply, D discard, T run tests).
    pub decision: QueueDecision,
    /// The repository to apply into (`apply` only; the queue resolves the
    /// artifact's own repo label against the dashboard when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    /// The M140 deletion semantics for `apply` (`overlay` default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Preview the apply plan without writing (INV-12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_run: Option<bool>,
    /// Confirm the M141/M158 sensitive-path gate (INV-12).
    #[serde(default)]
    pub confirm_sensitive: bool,
    /// Confirm the M158 pipeline-critical gate (INV-12).
    #[serde(default)]
    pub confirm_pipeline_critical: bool,
}

impl QueueDecideParams {
    /// Whether the batch respects the INV-13 bound and every id respects
    /// the wire field bound (REQ-022: params validated before side
    /// effects).
    #[must_use]
    pub fn params_bounded(&self) -> bool {
        self.ids.len() <= MAX_QUEUE_BATCH
            && self
                .ids
                .iter()
                .all(|id| id.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN)
            && self
                .repo_path
                .as_ref()
                .is_none_or(|repo| repo.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN)
            && self
                .mode
                .as_ref()
                .is_none_or(|mode| mode.len() <= MAX_ARTIFACT_WIRE_FIELD_LEN)
    }
}

/// One decision's outcome (T1): the honest per-id answer — `accepted`
/// with the landed facts (the applied branch/worktree, the discard, the
/// started review) or the refusal reason (unknown id, already discarded,
/// nothing to test). A batch never stops at the first refusal (INV-14:
/// each id is decided exactly once, the failures ride their own rows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueDecisionOutcome {
    /// The decided artifact id.
    pub id: String,
    /// The decision that was attempted.
    pub decision: QueueDecision,
    /// Whether the decision landed.
    pub accepted: bool,
    /// The landed facts or the refusal reason (bounded line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `queue.decide` result (M159 T1): one outcome per requested id, in the
/// request order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueDecideResult {
    /// The per-id outcomes (request order).
    pub results: Vec<QueueDecisionOutcome>,
}
