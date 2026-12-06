//! The long-running task state machine (M43 T1, `docs/milestones/M43.md`):
//! one specified transition function per task tab. Browser coding agents
//! (`jules`, `codex`, `github-copilot`, `devin`) run for minutes to hours,
//! so the chat-turn TTLs of the M38 status machine do not apply — this
//! machine tracks the task lifecycle `queued → running → waiting_review →
//! pr_opened | failed` with explicit `unknown`, an active-phase TTL and
//! sticky terminal phases.
//!
//! The plan pins (quoted from `docs/milestones/M43.md`):
//! - **T1** "Extend the state machine with long-running task states and
//!   `task_url`, repo/branch hints and PR links extracted from the page" —
//!   the phase grammar lives here; the hints ride on the state (`repo_ref`,
//!   `pr_url`) so the matcher and the notification path consume them.
//! - **A1** "A task that completes while the tab is in the background
//!   triggers exactly one notification with the PR link" — terminal phases
//!   are sticky (INV-14: the phase-entry alert fires exactly once) and the
//!   PR link is part of the state, not the raw claim.
//! - **A2** "Local repo matching uses the extracted `owner/repo` with
//!   ≥ 95 % accuracy on fixtures" — the `repo_ref` hint persists on the
//!   state for `crate::matching`.
//!
//! This Rust implementation is the *daemon revalidation* half; the
//! TypeScript twin lives in `packages/extension/src/core/task_machine.ts`.
//! Both replay the shared vector file
//! `packages/testkit/src/vectors/agent-task-v1.json` (the M38 convention).
//! The machine is pure: no clock and no I/O — timestamps ride on the
//! observations, so `FakePlatform`-style determinism (M24) holds.

mod types;

pub use types::{TASK_ACTIVE_TTL_MS, TaskMachineConfig, TaskObservation, TaskOutcome, TaskPhase};

/// The internal lifecycle state: phase plus the hints that ride with it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskState {
    phase: Option<TaskPhase>,
    task_id: Option<String>,
    pr_url: Option<String>,
    repo_ref: Option<String>,
}

impl TaskState {
    const UNKNOWN: Self = Self {
        phase: None,
        task_id: None,
        pr_url: None,
        repo_ref: None,
    };
}

/// The per-tab task machine (M43 T1, Rust half). Pure state, no clock: every
/// method takes the observation's/tick's timestamp. The daemon keeps one
/// inside each bounded session (M13 cache), so eviction bounds the machine
/// set too (INV-13).
#[derive(Debug, Clone)]
pub struct TaskMachineV1 {
    config: TaskMachineConfig,
    state: TaskState,
    evidence_ms: Option<u64>,
}

impl Default for TaskMachineV1 {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskMachineV1 {
    /// A machine with the spec-default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(TaskMachineConfig::default())
    }

    /// A machine with a custom active-phase TTL.
    #[must_use]
    pub fn with_config(config: TaskMachineConfig) -> Self {
        Self {
            config,
            state: TaskState::UNKNOWN,
            evidence_ms: None,
        }
    }

    /// The current lifecycle phase, `None` for explicit `unknown`.
    #[must_use]
    pub fn phase(&self) -> Option<TaskPhase> {
        self.state.phase
    }

    /// The task id the machine currently tracks, if any.
    #[must_use]
    pub fn task_id(&self) -> Option<&str> {
        self.state.task_id.as_deref()
    }

    /// The PR deep link of the current task, if any (M43 A1).
    #[must_use]
    pub fn pr_url(&self) -> Option<&str> {
        self.state.pr_url.as_deref()
    }

    /// The `owner/repo` hint of the current task, if any (M43 A2).
    #[must_use]
    pub fn repo_ref(&self) -> Option<&str> {
        self.state.repo_ref.as_deref()
    }

    /// Feeds one observation; returns the outcome. Terminal phases are
    /// sticky (only a new task id resets); a new task id always resets the
    /// lifecycle.
    pub fn observe(&mut self, observation: &TaskObservation) -> TaskOutcome {
        let previous = self.state.clone();
        if self.state.task_id.is_some()
            && self.state.task_id.as_deref() != Some(observation.task_id.as_str())
        {
            self.reset();
        }
        if self.state.phase.is_some_and(TaskPhase::is_terminal) {
            // Sticky terminal: later evidence for the same task never flips
            // the state back (the phase-entry alert fired exactly once,
            // INV-14). The PR link and repo hint still refresh.
            if observation.pr_url.is_some() {
                self.state.pr_url.clone_from(&observation.pr_url);
            }
            if observation.repo_ref.is_some() {
                self.state.repo_ref.clone_from(&observation.repo_ref);
            }
            self.evidence_ms = Some(observation.at_ms);
            return TaskOutcome {
                previous: previous.phase,
                current: self.state.phase,
                changed: self.state != previous,
            };
        }
        self.state.task_id = Some(observation.task_id.clone());
        self.state.phase = Some(observation.phase);
        self.evidence_ms = Some(observation.at_ms);
        if observation.pr_url.is_some() {
            self.state.pr_url.clone_from(&observation.pr_url);
        }
        if observation.repo_ref.is_some() {
            self.state.repo_ref.clone_from(&observation.repo_ref);
        }
        TaskOutcome {
            previous: previous.phase,
            current: self.state.phase,
            changed: self.state != previous,
        }
    }

    /// Advances time without an observation (decay path, vector replay):
    /// an active phase whose evidence is stale by `active_ttl_ms` decays to
    /// explicit `unknown` (INV-15); the task id stays so the poller can
    /// revive the same task honestly.
    pub fn tick(&mut self, now_ms: u64) -> TaskOutcome {
        let previous = self.state.clone();
        if let Some(phase) = self.state.phase
            && phase.is_active()
            && let Some(evidence) = self.evidence_ms
            && now_ms.saturating_sub(evidence) >= self.config.active_ttl_ms
        {
            self.state.phase = None;
        }
        TaskOutcome {
            previous: previous.phase,
            current: self.state.phase,
            changed: self.state != previous,
        }
    }

    fn reset(&mut self) {
        self.state = TaskState::UNKNOWN;
        self.evidence_ms = None;
    }
}
