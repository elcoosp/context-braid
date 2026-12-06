//! The M43 task grammar and machine inputs (`docs/milestones/M43.md` T1):
//! phases, observations and the machine knobs. The transition rules live in
//! [`super::TaskMachineV1`]; the TypeScript twin is
//! `packages/extension/src/core/task_machine.ts` and both replay the shared
//! vector file `packages/testkit/src/vectors/agent-task-v1.json`.

/// TTL of fresh evidence for an active (`queued`/`running`) task: 30
/// minutes. Coding-agent tasks poll slowly; without any evidence for half
/// an hour the honest state is `unknown` (INV-15), never a stale `running`.
pub const TASK_ACTIVE_TTL_MS: u64 = 1_800_000;

/// The long-running task lifecycle grammar (M43 T1). Browser coding agents
/// run for minutes to hours; `waiting_review` and `pr_opened` are the
/// review-facing states the notification path alerts on (M43 T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPhase {
    /// The task was accepted but has not started working yet.
    Queued,
    /// The task is actively working (minutes to hours).
    Running,
    /// The task finished and waits for the user's review (M43 A1: the
    /// "PR ready for review" alert).
    WaitingReview,
    /// The task's pull request was opened (terminal, sticky).
    PrOpened,
    /// The task failed (terminal, sticky; M43 T3: the "task failed" alert).
    Failed,
}

impl TaskPhase {
    /// Whether the phase decays to `unknown` when evidence goes stale.
    #[must_use]
    pub(crate) fn is_active(self) -> bool {
        matches!(self, TaskPhase::Queued | TaskPhase::Running)
    }

    /// Whether the phase is terminal (sticky until a new task id).
    #[must_use]
    pub(crate) fn is_terminal(self) -> bool {
        matches!(self, TaskPhase::PrOpened | TaskPhase::Failed)
    }
}

/// One evidence event fed to the machine. Pure data: the timestamp rides on
/// the observation (M24 deterministic-test infrastructure), never a clock.
#[derive(Debug, Clone)]
pub struct TaskObservation {
    /// Epoch-milliseconds of the observation.
    pub at_ms: u64,
    /// The stable task id the evidence belongs to.
    pub task_id: String,
    /// The observed phase.
    pub phase: TaskPhase,
    /// The PR deep link carried by review/completion evidence (M43 A1).
    pub pr_url: Option<String>,
    /// The `owner/repo` hint carried by the evidence (M43 A2).
    pub repo_ref: Option<String>,
}

/// The machine configuration; the active-phase TTL is the only knob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskMachineConfig {
    /// Active-phase evidence TTL (M43 T1's long-running budget).
    pub active_ttl_ms: u64,
}

impl Default for TaskMachineConfig {
    fn default() -> Self {
        Self {
            active_ttl_ms: TASK_ACTIVE_TTL_MS,
        }
    }
}

/// What one observation/tick did to the lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    /// The phase before the event.
    pub previous: Option<TaskPhase>,
    /// The phase after the event.
    pub current: Option<TaskPhase>,
    /// Whether the state changed (phase, task id, hints).
    pub changed: bool,
}
