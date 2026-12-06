/**
 * M38 — the agent-status state machine v2, TypeScript half
 * (`docs/milestones/M38.md` T2). One specified transition function per tab:
 * DOM, network, title, visibility, reported and artifact evidence merge
 * into a stable status with explicit `unknown`, precedence
 * (`needs_attention > working > completed > idle`), per-source TTLs and
 * hysteresis.
 *
 * This module mirrors `crates/braid-model/src/status_machine/` rule for
 * rule: both implementations replay the shared vector file
 * `packages/testkit/src/vectors/agent-status-v2.json` (A1: ≥ 80 vectors
 * pass in both). The plan pins quoted there hold here verbatim:
 *
 * - **A2** "Network completion can never downgrade `completed` or
 *   `needs_attention`" — network evidence is recorded but never applied
 *   onto those states, and network idle never leaves `working` on its own
 *   (the pre-M38 bug: `markNetworkRequestEnd` overwrote any status with
 *   `idle`).
 * - **T3** `completed` is a first-class state carrying `turn_id`, ending on
 *   a new confirmed turn or a focus longer than the configurable N.
 * - **A3** hysteresis: a state younger than `MIN_STABLE_MS` cannot be left
 *   toward lower-precedence evidence, so report bursts cannot flap.
 *
 * The machine is pure: timestamps ride on the observations (M24
 * deterministic-test infrastructure), never on the wall clock.
 */

/** TTL of DOM-sourced evidence (an engine tick that saw a status signal). */
export const DOM_TTL_MS = 30_000;
/** TTL of network-sourced evidence (request start/end bookkeeping). */
export const NETWORK_TTL_MS = 15_000;
/** TTL of title-sourced evidence (window-title extraction). */
export const TITLE_TTL_MS = 60_000;
/** TTL of visibility-sourced evidence (tab focus/hidden transitions). */
export const VISIBILITY_TTL_MS = 30_000;
/** TTL of reported-sourced evidence (`sync_tabs` claims). */
export const REPORTED_TTL_MS = 180_000;
/** TTL of artifact-sourced evidence (ZIP/turn completion detection). */
export const ARTIFACT_TTL_MS = 600_000;
/** TTL of attention evidence before decay to `unknown`. */
export const ATTENTION_TTL_MS = 300_000;
/** TTL of completion evidence before decay to `unknown`. */
export const COMPLETED_TTL_MS = 600_000;
/** Hysteresis floor (A3); matches the daemon's 1.2 s anti-glitch default. */
export const MIN_STABLE_MS = 1_200;
/** Default focus window (T3's N) that clears a completed turn. */
export const DEFAULT_COMPLETED_FOCUS_CLEAR_MS = 5_000;

/** The attention kinds (T1 grammar). */
export type AttentionKind = 'captcha' | 'login' | 'rate_limit' | 'error' | 'approval';

/** The completion kinds (T1 grammar). */
export type CompletionKind = 'response' | 'artifact';

/** The T1 status grammar (explicit `unknown` included). */
export type StatusV2 =
  | { state: 'unknown' }
  | { state: 'idle' }
  | { state: 'working' }
  | { state: 'needs_attention'; kind: AttentionKind }
  | { state: 'completed'; kind: CompletionKind; turnId: string | null };

/** Where an observation originated (each source carries its own TTL). */
export type ObservationSource =
  | 'dom'
  | 'network'
  | 'title'
  | 'visibility'
  | 'reported'
  | 'artifact';

/** The v1 grammar an observation carries; the machine enriches it. */
export type ObservedStatus = 'idle' | 'working' | 'needs_attention' | 'completed';

/** The kind an observation carries, attention- or completion-typed. */
export type ObservedKind =
  | { type: 'attention'; kind: AttentionKind }
  | { type: 'completion'; kind: CompletionKind };

/** One evidence event fed to the machine. */
export interface StatusObservation {
  /** Epoch-milliseconds of the observation (no wall clock in the machine). */
  atMs: number;
  /** The originating source. */
  source: ObservationSource;
  /** The observed status. */
  status: ObservedStatus;
  /** The observation's kind, when the evidence carries one. */
  kind?: ObservedKind;
  /** Turn id carried by turn-aware evidence (T3 / M40). */
  turnId?: string;
  /** Visibility flag for visibility observations (`false` = focused). */
  hidden?: boolean;
}

/** Tunable knobs: T3 pins the focus window as the configurable N. */
export interface MachineConfig {
  /** Focus duration that clears a completed turn (T3's N). */
  completedFocusClearMs: number;
}

/** The spec-default machine configuration. */
export const DEFAULT_MACHINE_CONFIG: MachineConfig = {
  completedFocusClearMs: DEFAULT_COMPLETED_FOCUS_CLEAR_MS,
};

/** What one observation/tick did to the state. */
export interface MachineOutcome {
  previous: StatusV2;
  current: StatusV2;
  changed: boolean;
}

/** The per-source TTL table (T1: "per-source TTLs"), kept as data so the
 * vector replay and the daemon mirror stay comparable. */
export const SOURCE_TTL: Record<ObservationSource, number> = {
  dom: DOM_TTL_MS,
  network: NETWORK_TTL_MS,
  title: TITLE_TTL_MS,
  visibility: VISIBILITY_TTL_MS,
  reported: REPORTED_TTL_MS,
  artifact: ARTIFACT_TTL_MS,
};

const SOURCE_ORDER: ObservationSource[] = [
  'dom',
  'network',
  'title',
  'visibility',
  'reported',
  'artifact',
];

const CONFIRMED: ReadonlySet<ObservationSource> = new Set(['dom', 'reported', 'title']);
const CLEARS_ATTENTION: ReadonlySet<ObservationSource> = new Set(['dom', 'reported']);
const STARTS_NEW_TURN: ReadonlySet<ObservationSource> = new Set(['dom', 'reported']);

const WORKING_SLOT: Partial<Record<ObservationSource, number>> = {
  dom: 0,
  network: 1,
  reported: 2,
};

/** Value equality on the status grammar (state + kind + turn id). */
function statusEquals(a: StatusV2, b: StatusV2): boolean {
  if (a.state !== b.state) return false;
  if (a.state === 'needs_attention' && b.state === 'needs_attention') {
    return a.kind === b.kind;
  }
  if (a.state === 'completed' && b.state === 'completed') {
    return a.kind === b.kind && a.turnId === b.turnId;
  }
  return true;
}

/** The per-tab status machine (M38 T2, TypeScript half). */
export class StatusMachineV2 {
  private config: MachineConfig;
  private state: StatusV2 = { state: 'unknown' };
  private stateSinceMs = 0;
  private evidence: Partial<Record<ObservationSource, number>> = {};
  private attentionEvidenceMs: number | null = null;
  private attentionSinceMs = 0;
  private completedEvidenceMs: number | null = null;
  private workingEvidence: Array<number | null> = [null, null, null];
  private workingEpisodeConfirmed = false;
  private lastIdleConfirmed: number | null = null;
  private focusSinceMs: number | null = null;
  private turnId: string | null = null;

  constructor(config: MachineConfig = DEFAULT_MACHINE_CONFIG) {
    this.config = config;
  }

  /** The current state. */
  status(): StatusV2 {
    return this.state;
  }

  /** The turn id the machine last saw on a completion (T3). */
  currentTurnId(): string | null {
    return this.turnId;
  }

  /** The v1 wire projection (`unknown` maps to `idle` on the payload). */
  toV1(): 'idle' | 'working' | 'needs_attention' | 'completed' {
    switch (this.state.state) {
      case 'working':
        return 'working';
      case 'needs_attention':
        return 'needs_attention';
      case 'completed':
        return 'completed';
      default:
        return 'idle';
    }
  }

  /** Feeds one observation; returns the outcome (A2/A3 rules inside). */
  observe(observation: StatusObservation): MachineOutcome {
    const { atMs, source } = observation;
    this.evidence[source] = atMs;
    if (source === 'visibility') {
      if (observation.hidden === false) {
        this.focusSinceMs = this.focusSinceMs ?? atMs;
      } else {
        this.focusSinceMs = null;
      }
    }
    // Decay first: stale evidence frees the state before the new evidence
    // applies (vector `attention-then-decay`).
    this.decay(atMs);
    const previous = this.state;
    this.apply(observation);
    this.focusClear(atMs);
    return { previous, current: this.state, changed: !statusEquals(previous, this.state) };
  }

  /** Advances time without an observation (flush path, vector replay). */
  tick(nowMs: number): MachineOutcome {
    const previous = this.state;
    this.decay(nowMs);
    this.focusClear(nowMs);
    return { previous, current: this.state, changed: !statusEquals(previous, this.state) };
  }

  /** The T3 focus rule: focus for > N clears a completed turn. */
  private focusClear(now: number): void {
    if (
      this.state.state === 'completed' &&
      this.focusSinceMs !== null &&
      now - this.focusSinceMs >= this.config.completedFocusClearMs
    ) {
      this.enter({ state: 'idle' }, now);
    }
  }

  /** TTL decay (T1 per-source TTLs) + the network-only working fallback. */
  private decay(now: number): void {
    switch (this.state.state) {
      case 'unknown':
        return;
      case 'needs_attention':
        if (
          this.attentionEvidenceMs === null ||
          now - this.attentionEvidenceMs >= ATTENTION_TTL_MS
        ) {
          this.enter({ state: 'unknown' }, now);
        }
        return;
      case 'completed':
        if (
          this.completedEvidenceMs === null ||
          now - this.completedEvidenceMs >= COMPLETED_TTL_MS
        ) {
          this.enter({ state: 'unknown' }, now);
        }
        return;
      case 'working': {
        const dom: number | null | undefined = this.workingEvidence[0];
        const net: number | null | undefined = this.workingEvidence[1];
        const rep: number | null | undefined = this.workingEvidence[2];
        const confirmedFresh =
          (dom != null && now - dom < DOM_TTL_MS) || (rep != null && now - rep < REPORTED_TTL_MS);
        const networkFresh = net != null && now - net < NETWORK_TTL_MS;
        if (!confirmedFresh && !networkFresh) {
          // A confirmed episode decays to explicit unknown; a network-only
          // window falls back to the last confirmed idle (the pre-turn state).
          if (this.workingEpisodeConfirmed || this.lastIdleConfirmed === null) {
            this.enter({ state: 'unknown' }, now);
          } else {
            this.enter({ state: 'idle' }, now);
          }
        }
        return;
      }
      case 'idle': {
        // Idle decays once no source has fresh evidence within the reported
        // window (matches the daemon's 180 s session TTL).
        const anyFresh = SOURCE_ORDER.some((source) => {
          const at = this.evidence[source];
          return at !== undefined && now - at < REPORTED_TTL_MS;
        });
        if (!anyFresh) {
          this.enter({ state: 'unknown' }, now);
        }
        return;
      }
    }
  }

  /** Applies one observation's evidence (A2 and the hold window live here). */
  private apply(observation: StatusObservation): void {
    const { atMs: now, source } = observation;
    switch (observation.status) {
      case 'needs_attention': {
        const kind =
          observation.kind?.type === 'attention' ? observation.kind.kind : ('error' as const);
        this.attentionEvidenceMs = now;
        const sameKind = this.state.state === 'needs_attention' && this.state.kind === kind;
        if (!sameKind) {
          this.enter({ state: 'needs_attention', kind }, now);
          this.attentionSinceMs = now;
        }
        return;
      }
      case 'working': {
        const slot = WORKING_SLOT[source];
        if (slot !== undefined) this.workingEvidence[slot] = now;
        switch (this.state.state) {
          case 'needs_attention':
            // A2 + vectors: only dom/reported clear attention, and only
            // after the hold window.
            if (CLEARS_ATTENTION.has(source) && now - this.attentionSinceMs >= MIN_STABLE_MS) {
              this.workingEpisodeConfirmed = true;
              this.enter({ state: 'working' }, now);
            }
            return;
          case 'completed':
            // A2 + T3: a new turn starts only on confirmed evidence;
            // network working is recorded, never applied onto a finished turn.
            if (STARTS_NEW_TURN.has(source)) {
              this.workingEpisodeConfirmed = true;
              this.turnId = null;
              this.enter({ state: 'working' }, now);
            }
            return;
          case 'working':
            if (CONFIRMED.has(source)) this.workingEpisodeConfirmed = true;
            return;
          default:
            if (CONFIRMED.has(source)) this.workingEpisodeConfirmed = true;
            this.enter({ state: 'working' }, now);
            return;
        }
      }
      case 'idle': {
        switch (this.state.state) {
          case 'needs_attention':
            if (CLEARS_ATTENTION.has(source) && now - this.attentionSinceMs >= MIN_STABLE_MS) {
              this.enter({ state: 'idle' }, now);
              this.lastIdleConfirmed = now;
            }
            return;
          case 'completed':
            // Completed is sticky: idle evidence (any source) is recorded
            // but never clears a finished turn (A2 family).
            return;
          case 'working':
            // The M38 bug pin: network idle never leaves working on its
            // own; confirmed idle applies after the hold window.
            if (CONFIRMED.has(source) && now - this.stateSinceMs >= MIN_STABLE_MS) {
              this.enter({ state: 'idle' }, now);
              this.lastIdleConfirmed = now;
              this.workingEvidence = [null, null, null];
              this.workingEpisodeConfirmed = false;
            }
            return;
          default:
            if (CONFIRMED.has(source)) {
              this.enter({ state: 'idle' }, now);
              this.lastIdleConfirmed = now;
            }
            return;
        }
      }
      case 'completed': {
        const kind =
          observation.kind?.type === 'completion'
            ? observation.kind.kind
            : ('artifact' as const);
        if (this.state.state === 'needs_attention') {
          // Vectors: completion evidence never displaces needs_attention.
          return;
        }
        this.completedEvidenceMs = now;
        this.turnId = observation.turnId ?? this.turnId;
        this.enter({ state: 'completed', kind, turnId: this.turnId }, now);
        return;
      }
    }
  }

  /** Enters a state; same-state calls are no-ops (hold window anchored). */
  private enter(state: StatusV2, now: number): void {
    if (statusEquals(this.state, state)) return;
    this.state = state;
    this.stateSinceMs = now;
  }
}
