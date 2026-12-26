//! The M129 usability-study instrument (`docs/milestones/M129.md`): the
//! pure scoring and ledger model behind `braid research`.
//!
//! > **A1.** Task success ≥ 90 % and SUS ≥ 80 after the fix pass.
//! > **A2.** Top issues are tracked and closed or scheduled.
//!
//! > **T1.** … run task-based sessions (setup, find agent needing
//! > attention, apply result); collect SUS and task success.
//! > **T2.** Synthesize findings; prioritize; fix the top 15 issues;
//! > re-test.
//!
//! The scoring is the standard Brooke (1996) System Usability Scale
//! arithmetic — ten 1–5 Likert answers; odd-numbered items contribute
//! `score − 1`, the negatively worded even items contribute `5 − score`,
//! and the sum scales by 2.5 into a 0–100 per-participant score — with
//! the plan's own ≥ 80 bar as the report's acceptability flag (A1). Task
//! records fold into per-task completion rates, mean durations and mean
//! error counts; the same report carries the plan's ≥ 90 % bar as a
//! flag, never as a rounding. The findings ledger gives A2 a
//! machine-checkable shape: every finding names a surface, a heuristic
//! id, the repo's severity vocabulary (`docs/milestones/M0.md`: S1
//! critical … S4 low), a status of `fixed` | `scheduled` | `open` and an
//! owning milestone, and [`findings_problems`] reduces a ledger to its
//! coded violations.
//!
//! Numeric discipline (the M27/M0 gate convention): the 0–100 scores are
//! exact (every SUS score is an integer sum × 2.5, and `u32 → f64` is
//! exact), while the bar flags are exact *integer* comparisons — the
//! f64 rate fields are display-only, so a boundary roster (a mean of
//! exactly 80.0, a rate of exactly 90 %) can never flip on float
//! rounding. Conversions ride `From`/`try_from` with saturating
//! fallbacks (the `notify_policy` convention) — no `as f64` casts, the
//! pedantic `cast_precision_loss` lint stays out of the module.
//!
//! Everything here is pure (the M1 crate-boundary rule): no clock, no
//! filesystem, no network. The filesystem edges — reading the response
//! file, checking evidence paths, listing milestone files — are the CLI's
//! (`crates/braid-cli/src/research_cmd.rs`), injected here as closures.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

/// The plan's SUS acceptability bar (A1: "SUS ≥ 80 after the fix pass").
pub const SUS_BAR: f64 = 80.0;

/// The plan's task-success bar (A1: "Task success ≥ 90 %") in integer
/// form: `successes × 10 ≥ attempts × TASK_BAR_NUM`.
const TASK_BAR_NUM: u64 = 9;

/// The protocol's session-script task ids (`docs/usability/protocol.md`
/// §session script): the three tasks every moderated session walks, in
/// script order. A task log naming anything else is a moderator typo that
/// would silently open a phantom task row and skew the ≥ 90 % fold, so
/// [`score_tasks`] fails closed on it (the honest-data rule the
/// instrument applies to its own intake).
pub const PROTOCOL_TASKS: &[&str] = &["setup", "find-attention", "apply-result"];

/// The surfaces a finding may name (the shipped UIs and the surfaces the
/// dependency milestones own; `docs/usability/protocol.md` maps each to
/// its scope).
pub const USABILITY_SURFACES: &[&str] = &[
    "onboarding",
    "cockpit",
    "menu-bar",
    "settings",
    "permissions-center",
    "extension-popup",
    "raycast",
    "cli",
    "daemon",
    "docs",
];

/// The heuristic ids a finding may cite (Nielsen's ten usability
/// heuristics; `docs/usability/protocol.md` maps each id to the full
/// name).
pub const USABILITY_HEURISTICS: &[&str] = &[
    "status-visibility",
    "real-world-match",
    "user-control",
    "consistency",
    "error-prevention",
    "recognition",
    "efficiency",
    "minimalism",
    "error-recovery",
    "help-docs",
];

/// The repo's severity vocabulary (`docs/milestones/M0.md`).
pub const FINDING_SEVERITIES: &[&str] = &["S1", "S2", "S3", "S4"];

/// The A2 status vocabulary: closed ("fixed"), scheduled against an
/// owner, or tracked-open.
pub const FINDING_STATUSES: &[&str] = &["fixed", "scheduled", "open"];

/// One participant's completed SUS form: the ten 1–5 answers in item
/// order (item 1 first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SusResponse {
    /// The anonymized participant code (the protocol assigns `p1…p12`;
    /// no names, INV-08).
    pub participant: String,
    /// The ten answers, 1 (strongly disagree) … 5 (strongly agree).
    pub answers: [u8; 10],
}

/// An error raised by the M129 scoring and ledger model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResearchError {
    /// The roster carried no responses (an empty form scores nothing).
    EmptyRoster,
    /// An answer outside the 1–5 Likert range, naming the participant,
    /// the 1-based item and the offending value.
    AnswerOutOfRange {
        /// The participant whose form is malformed.
        participant: String,
        /// The 1-based item index.
        item: usize,
        /// The offending value.
        answer: u8,
    },
    /// The same participant code appears twice (one form per
    /// participant — a retake is a new session, not a duplicate row).
    DuplicateParticipant(String),
    /// The task log carried no records.
    EmptyRecords,
    /// A task id outside the protocol's session-script vocabulary,
    /// naming the offending id (the fold refuses to invent a task row).
    UnknownTask {
        /// The offending task id.
        task: String,
    },
}

impl fmt::Display for ResearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRoster => write!(f, "the response file carries no participants"),
            Self::AnswerOutOfRange {
                participant,
                item,
                answer,
            } => write!(
                f,
                "participant {participant} answered {answer} on item {item}; SUS answers are 1–5"
            ),
            Self::DuplicateParticipant(id) => {
                write!(f, "participant {id} appears more than once")
            }
            Self::EmptyRecords => write!(f, "the task log carries no records"),
            Self::UnknownTask { task } => write!(
                f,
                "unknown task id {task:?}; the protocol assigns {}",
                PROTOCOL_TASKS.join(", ")
            ),
        }
    }
}

impl std::error::Error for ResearchError {}

/// The `usize → f64` display conversion (the `notify_policy`
/// `try_from`-with-saturating-fallback convention: an absurd roster
/// degrades the *displayed* mean, never the exact integer bar flag).
#[must_use]
fn display_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

/// The `u64 → f64` display conversion, same convention.
#[must_use]
fn display_u64(value: u64) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

/// One participant's score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticipantScore {
    /// The anonymized participant code.
    pub participant: String,
    /// The 0–100 SUS score (an integer sum × 2.5 — exact in `f64`).
    pub score: f64,
}

/// The SUS report: per-participant scores, the roster mean and the
/// plan-bar flag (A1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SusReport {
    /// One score per participant, in roster order.
    pub participants: Vec<ParticipantScore>,
    /// The arithmetic mean over the roster (display value).
    pub mean: f64,
    /// The roster size (echoed for the summary's n).
    pub n: usize,
    /// `mean >= SUS_BAR` — the plan's "SUS ≥ 80" (A1), decided by the
    /// exact integer comparison, never by float rounding.
    pub meets_plan_bar: bool,
}

/// Scores a SUS roster (T1: "collect SUS"). Pure; deterministic;
/// `Err` on a malformed form or an empty roster.
///
/// # Errors
///
/// [`ResearchError::EmptyRoster`] on an empty roster,
/// [`ResearchError::AnswerOutOfRange`] on any answer outside 1–5 and
/// [`ResearchError::DuplicateParticipant`] on a repeated code.
#[must_use = "the scored report is the instrument's output"]
pub fn score_sus(responses: &[SusResponse]) -> Result<SusReport, ResearchError> {
    if responses.is_empty() {
        return Err(ResearchError::EmptyRoster);
    }
    let mut seen = BTreeSet::new();
    let mut participants = Vec::with_capacity(responses.len());
    // The summed per-participant contributions (0–40 each), kept exact
    // for the integer bar comparison.
    let mut contributions = Vec::with_capacity(responses.len());
    for response in responses {
        if !seen.insert(response.participant.as_str()) {
            return Err(ResearchError::DuplicateParticipant(
                response.participant.clone(),
            ));
        }
        for (index, &answer) in response.answers.iter().enumerate() {
            if !((1..=5).contains(&answer)) {
                return Err(ResearchError::AnswerOutOfRange {
                    participant: response.participant.clone(),
                    item: index + 1,
                    answer,
                });
            }
        }
        // The standard scoring: odd items (1-based) contribute
        // `answer − 1`, even items contribute `5 − answer`; the sum
        // scales by 2.5.
        let summed: u32 = response
            .answers
            .iter()
            .enumerate()
            .map(|(index, &answer)| {
                if index % 2 == 0 {
                    u32::from(answer - 1)
                } else {
                    u32::from(5 - answer)
                }
            })
            .sum();
        contributions.push(u64::from(summed));
        participants.push(ParticipantScore {
            participant: response.participant.clone(),
            score: f64::from(summed) * 2.5,
        });
    }
    let total: u64 = contributions.iter().sum();
    // A1 exactly: mean ≥ 80 ⇔ (total × 2.5) ≥ 80 × n ⇔ total × 5 ≥ 160 × n.
    let n = responses.len();
    let n_u64 = u64::try_from(n).unwrap_or(u64::MAX);
    let meets_plan_bar = total * 5 >= 160 * n_u64;
    Ok(SusReport {
        mean: (display_u64(total) * 2.5) / display_f64(n),
        n,
        meets_plan_bar,
        participants,
    })
}

/// One observed task attempt (T1: "collect … task success").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    /// The anonymized participant code.
    pub participant: String,
    /// The task id the protocol assigns (one of [`PROTOCOL_TASKS`]).
    pub task: String,
    /// Whether the participant completed the task unassisted.
    pub success: bool,
    /// The wall-clock duration, when the moderator timed it.
    pub seconds: Option<u64>,
    /// The assistant prompts / wrong turns the moderator counted.
    pub errors: u32,
}

/// One task's folded statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskStat {
    /// The task id.
    pub task: String,
    /// How many attempts were observed.
    pub attempts: usize,
    /// How many succeeded.
    pub successes: usize,
    /// `successes / attempts` (display value; the bar flag is integer).
    pub completion_rate: f64,
    /// The mean timed duration (`None` when no attempt was timed).
    pub mean_seconds: Option<f64>,
    /// The mean error count over all attempts.
    pub mean_errors: f64,
}

/// The task-success report (T1/A1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskReport {
    /// One stat per task id, sorted by id (deterministic output).
    pub tasks: Vec<TaskStat>,
    /// The overall completion rate over every record (display value).
    pub overall_rate: f64,
    /// `overall_rate >= TASK_BAR` — the plan's "task success ≥ 90 %"
    /// (A1), decided by the exact integer comparison `successes × 10 ≥
    /// attempts × 9`.
    pub meets_task_bar: bool,
}

/// Folds task records into per-task statistics (T1: "collect … task
/// success"). Pure; deterministic; `Err` on an empty log or a task id
/// outside the protocol's session-script vocabulary
/// ([`PROTOCOL_TASKS`]).
///
/// # Errors
///
/// [`ResearchError::EmptyRecords`] on an empty log and
/// [`ResearchError::UnknownTask`] on a task id the protocol does not
/// assign.
#[must_use = "the folded report is the instrument's output"]
pub fn score_tasks(records: &[TaskRecord]) -> Result<TaskReport, ResearchError> {
    if records.is_empty() {
        return Err(ResearchError::EmptyRecords);
    }
    for record in records {
        if !PROTOCOL_TASKS.contains(&record.task.as_str()) {
            return Err(ResearchError::UnknownTask {
                task: record.task.clone(),
            });
        }
    }
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for record in records {
        ids.insert(record.task.as_str());
    }
    let mut tasks = Vec::with_capacity(ids.len());
    for id in ids {
        let attempts: Vec<&TaskRecord> =
            records.iter().filter(|record| record.task == id).collect();
        let successes = attempts.iter().filter(|record| record.success).count();
        let timed: Vec<u64> = attempts
            .iter()
            .filter_map(|record| record.seconds)
            .collect();
        let timed_total: u64 = timed.iter().sum();
        let mean_seconds = if timed.is_empty() {
            None
        } else {
            Some(display_u64(timed_total) / display_f64(timed.len()))
        };
        let errors_total: u64 = attempts.iter().map(|record| u64::from(record.errors)).sum();
        let mean_errors = display_u64(errors_total) / display_f64(attempts.len());
        tasks.push(TaskStat {
            task: id.to_string(),
            attempts: attempts.len(),
            successes,
            completion_rate: display_f64(successes) / display_f64(attempts.len()),
            mean_seconds,
            mean_errors,
        });
    }
    let successes: u64 = records.iter().filter(|record| record.success).count() as u64;
    let successes_usize = records.iter().filter(|record| record.success).count();
    let attempts = records.len();
    // A1 exactly: 90 % ⇔ successes × 10 ≥ attempts × 9.
    let attempts_u64 = u64::try_from(attempts).unwrap_or(u64::MAX);
    let meets_task_bar = successes * 10 >= TASK_BAR_NUM * attempts_u64;
    Ok(TaskReport {
        overall_rate: display_f64(successes_usize) / display_f64(attempts),
        meets_task_bar,
        tasks,
    })
}

/// One finding in the usability ledger (A2: "Top issues are tracked and
/// closed or scheduled") — the TOML row the protocol and the summary
/// cite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The ledger id (`U-nnn`, unique).
    pub id: String,
    /// One of [`USABILITY_SURFACES`].
    pub surface: String,
    /// One of [`USABILITY_HEURISTICS`].
    pub heuristic: String,
    /// One of [`FINDING_SEVERITIES`] (the `M0.md` vocabulary).
    pub severity: String,
    /// The one-line statement of the problem.
    pub title: String,
    /// Why it hurts the task flow the plan pins (setup / find attention
    /// / apply result).
    pub detail: String,
    /// The evidence pointer, `path[:line]`, inside the repository.
    pub evidence: String,
    /// One of [`FINDING_STATUSES`].
    pub status: String,
    /// The owning milestone id (`M-nnn`) or `M129` when fixed in this
    /// milestone's own pass.
    pub owner: String,
}

/// One coded ledger violation, naming the finding and the rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingProblem {
    /// The id appears more than once.
    DuplicateId {
        /// The duplicated id.
        id: String,
    },
    /// The severity is outside the S1–S4 vocabulary.
    UnknownSeverity {
        /// The finding's id.
        id: String,
        /// The offending value.
        value: String,
    },
    /// The status is outside `fixed | scheduled | open`.
    UnknownStatus {
        /// The finding's id.
        id: String,
        /// The offending value.
        value: String,
    },
    /// The surface is outside [`USABILITY_SURFACES`].
    UnknownSurface {
        /// The finding's id.
        id: String,
        /// The offending value.
        value: String,
    },
    /// The heuristic is outside [`USABILITY_HEURISTICS`].
    UnknownHeuristic {
        /// The finding's id.
        id: String,
        /// The offending value.
        value: String,
    },
    /// The evidence path does not exist in the tree.
    DeadEvidence {
        /// The finding's id.
        id: String,
        /// The offending pointer.
        value: String,
    },
    /// The owner is not a milestone row of the roadmap.
    UnknownOwner {
        /// The finding's id.
        id: String,
        /// The offending value.
        value: String,
    },
}

impl fmt::Display for FindingProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId { id } => write!(f, "{id}: duplicate finding id"),
            Self::UnknownSeverity { id, value } => {
                write!(f, "{id}: unknown severity {value:?} (S1–S4)")
            }
            Self::UnknownStatus { id, value } => {
                write!(f, "{id}: unknown status {value:?} (fixed|scheduled|open)")
            }
            Self::UnknownSurface { id, value } => write!(f, "{id}: unknown surface {value:?}"),
            Self::UnknownHeuristic { id, value } => {
                write!(f, "{id}: unknown heuristic {value:?}")
            }
            Self::DeadEvidence { id, value } => {
                write!(f, "{id}: evidence path does not exist: {value:?}")
            }
            Self::UnknownOwner { id, value } => {
                write!(f, "{id}: owner is not a milestone row: {value:?}")
            }
        }
    }
}

impl std::error::Error for FindingProblem {}

/// Reduces a ledger to its coded violations (A2's machine-checkable
/// half). The filesystem edges are injected: `path_exists` answers for
/// an evidence pointer's `path` prefix, `milestone_exists` for an owner
/// id. Problems come back in ledger order, one per violated rule.
#[must_use = "the problems are the validator's output"]
pub fn findings_problems<P, M>(
    ledger: &[Finding],
    path_exists: P,
    milestone_exists: M,
) -> Vec<FindingProblem>
where
    P: Fn(&str) -> bool,
    M: Fn(&str) -> bool,
{
    let mut problems = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for finding in ledger {
        if !seen.insert(finding.id.as_str()) {
            problems.push(FindingProblem::DuplicateId {
                id: finding.id.clone(),
            });
        }
        if !FINDING_SEVERITIES.contains(&finding.severity.as_str()) {
            problems.push(FindingProblem::UnknownSeverity {
                id: finding.id.clone(),
                value: finding.severity.clone(),
            });
        }
        if !FINDING_STATUSES.contains(&finding.status.as_str()) {
            problems.push(FindingProblem::UnknownStatus {
                id: finding.id.clone(),
                value: finding.status.clone(),
            });
        }
        if !USABILITY_SURFACES.contains(&finding.surface.as_str()) {
            problems.push(FindingProblem::UnknownSurface {
                id: finding.id.clone(),
                value: finding.surface.clone(),
            });
        }
        if !USABILITY_HEURISTICS.contains(&finding.heuristic.as_str()) {
            problems.push(FindingProblem::UnknownHeuristic {
                id: finding.id.clone(),
                value: finding.heuristic.clone(),
            });
        }
        let path = match finding.evidence.split_once(':') {
            Some((path, _line)) => path,
            None => finding.evidence.as_str(),
        };
        if !path_exists(path) {
            problems.push(FindingProblem::DeadEvidence {
                id: finding.id.clone(),
                value: finding.evidence.clone(),
            });
        }
        if !milestone_exists(&finding.owner) {
            problems.push(FindingProblem::UnknownOwner {
                id: finding.id.clone(),
                value: finding.owner.clone(),
            });
        }
    }
    problems
}
