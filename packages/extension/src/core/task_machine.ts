/**
 * M43 T1 (`docs/milestones/M43.md`) — the long-running task state machine
 * for browser coding agents. One machine per task tab: adapter/poller phase
 * evidence merge into a stable lifecycle (`queued → running →
 * waiting_review → pr_opened | failed`) with explicit `unknown`, TTL decay
 * for active phases and sticky terminal phases.
 *
 * This module mirrors `crates/braid-model/src/task_machine/` rule for rule;
 * both implementations replay the shared vector file
 * `packages/testkit/src/vectors/agent-task-v1.json` (the M38 convention).
 * The plan pins quoted there hold here verbatim:
 *
 * - **T1** long-running task states: tasks last minutes to hours, so the
 *   chat-turn TTLs do not apply — an active phase (`queued`/`running`)
 *   decays to `unknown` after `TASK_ACTIVE_TTL_MS` without fresh evidence,
 *   `waiting_review` never decays (review-pending work must not vanish) and
 *   the terminal phases (`pr_opened`/`failed`) are sticky until a *new task
 *   id* resets the lifecycle (INV-14: exactly-once alert support).
 * - **A1** the PR deep link rides on the state so the alert path can carry
 *   it (`prUrl`), and the wire projection maps the lifecycle onto the v1
 *   status grammar (`queued`/`running` → working, `waiting_review`/`failed`
 *   → needs_attention, `pr_opened` → completed).
 * - **A2** the `owner/repo` hint persists on the state for the matcher
 *   (`repoRef`).
 *
 * The machine is pure: timestamps ride on the observations (M24
 * deterministic-test infrastructure), never on the wall clock.
 */

/** The M43 task lifecycle grammar. */
export type TaskPhase = 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed';

/**
 * TTL of fresh evidence for an active (`queued`/`running`) task: 30 minutes.
 * A coding-agent task polls slowly; without any evidence for half an hour
 * the honest state is `unknown` (INV-15), never a stale `running`.
 */
export const TASK_ACTIVE_TTL_MS = 1_800_000;

/** Where a task observation originated. */
export type TaskObservationSource = 'adapter' | 'poller';

/** One evidence event fed to the machine. */
export interface TaskObservation {
  /** Epoch-milliseconds of the observation (no wall clock in the machine). */
  atMs: number;
  /** The stable task id the evidence belongs to. */
  taskId: string;
  /** The observed phase. */
  phase: TaskPhase;
  /** The PR deep link carried by review/completion evidence (A1). */
  prUrl?: string;
  /** The `owner/repo` hint carried by the evidence (A2). */
  repoRef?: string;
  /** Where the evidence came from (the poller is the T4 fallback). */
  source: TaskObservationSource;
}

/** The machine configuration; `activeTtlMs` is the only knob. */
export interface TaskMachineConfig {
  /** Active-phase evidence TTL (default `TASK_ACTIVE_TTL_MS`). */
  activeTtlMs: number;
}

/** The spec-default machine configuration. */
export const DEFAULT_TASK_CONFIG: TaskMachineConfig = {
  activeTtlMs: TASK_ACTIVE_TTL_MS,
};

/** What one observation/tick did to the lifecycle. */
export interface TaskOutcome {
  previous: TaskPhase | 'unknown';
  current: TaskPhase | 'unknown';
  changed: boolean;
}

const TERMINAL: ReadonlySet<TaskPhase> = new Set(['pr_opened', 'failed']);
const ACTIVE: ReadonlySet<TaskPhase> = new Set(['queued', 'running']);

interface TaskState {
  phase: TaskPhase | 'unknown';
  taskId: string | null;
  prUrl: string | null;
  repoRef: string | null;
}

/** Value equality on the lifecycle state (phase + task id + hints). */
function stateEquals(a: TaskState, b: TaskState): boolean {
  return (
    a.phase === b.phase && a.taskId === b.taskId && a.prUrl === b.prUrl && a.repoRef === b.repoRef
  );
}

/** The per-tab task machine (M43 T1, TypeScript half). */
export class TaskMachineV1 {
  private config: TaskMachineConfig;
  private state: TaskState = { phase: 'unknown', taskId: null, prUrl: null, repoRef: null };
  private evidenceMs: number | null = null;

  constructor(config: TaskMachineConfig = DEFAULT_TASK_CONFIG) {
    this.config = config;
  }

  /** The current lifecycle phase. */
  phase(): TaskPhase | 'unknown' {
    return this.state.phase;
  }

  /** The task id the machine currently tracks, or null. */
  taskId(): string | null {
    return this.state.taskId;
  }

  /** The PR deep link of the current task, or null. */
  prUrl(): string | null {
    return this.state.prUrl;
  }

  /** The `owner/repo` hint of the current task, or null. */
  repoRef(): string | null {
    return this.state.repoRef;
  }

  /**
   * Feeds one observation; returns the outcome. Terminal phases are sticky
   * (only a new task id resets); a new task id always resets the lifecycle.
   */
  observe(observation: TaskObservation): TaskOutcome {
    const previous = { ...this.state };
    if (this.state.taskId !== null && this.state.taskId !== observation.taskId) {
      this.reset();
    }
    if (this.state.phase !== 'unknown' && TERMINAL.has(this.state.phase)) {
      // Sticky terminal: later evidence for the same task never flips the
      // state back (the phase-entry alert fired exactly once, INV-14). The
      // PR link and repo hint still refresh when the evidence carries them.
      if (observation.prUrl) this.state.prUrl = observation.prUrl;
      if (observation.repoRef) this.state.repoRef = observation.repoRef;
      this.evidenceMs = observation.atMs;
      return { previous: previous.phase, current: this.state.phase, changed: false };
    }
    this.state.taskId = observation.taskId;
    this.state.phase = observation.phase;
    this.evidenceMs = observation.atMs;
    if (observation.prUrl) this.state.prUrl = observation.prUrl;
    if (observation.repoRef) this.state.repoRef = observation.repoRef;
    return {
      previous: previous.phase,
      current: this.state.phase,
      changed: !stateEquals(previous, this.state),
    };
  }

  /** Advances time without an observation (decay path, vector replay). */
  tick(nowMs: number): TaskOutcome {
    const previous = { ...this.state };
    if (
      this.state.phase !== 'unknown' &&
      this.evidenceMs !== null &&
      ACTIVE.has(this.state.phase) &&
      nowMs - this.evidenceMs >= this.config.activeTtlMs
    ) {
      // Active tasks decay to explicit unknown (INV-15); the task id stays
      // so the poller can revive the same task honestly (vector
      // `evidence-after-decay-reenters`).
      this.state.phase = 'unknown';
    }
    return {
      previous: previous.phase,
      current: this.state.phase,
      changed: !stateEquals(previous, this.state),
    };
  }

  /** The wire (v1) projection for the sync payload's status grammar. */
  toWire(): 'idle' | 'working' | 'needs_attention' | 'completed' {
    switch (this.state.phase) {
      case 'queued':
      case 'running':
        return 'working';
      case 'waiting_review':
      case 'failed':
        return 'needs_attention';
      case 'pr_opened':
        return 'completed';
      default:
        return 'idle';
    }
  }

  private reset(): void {
    this.state = { phase: 'unknown', taskId: null, prUrl: null, repoRef: null };
    this.evidenceMs = null;
  }
}
