/**
 * M34 T2 (`docs/milestones/M34.md`): the normalized tab signal — every
 * per-tab observation the runtime emits crosses the border in this shape,
 * replacing the legacy ad-hoc `TAB_CONTEXT_UPDATE` fields. The signal is
 * pure data: priorities (900 attention / 700 working / 600 network, ADR 0010)
 * order the status candidates, reason strings keep every verdict
 * explainable, and nothing here can execute code (INV-11).
 */
import type { AgentStatus } from './extractor.ts';

export type { AgentStatus };

/** Where the content-script environment stands when the engine evaluates. */
export interface SignalEnvironment {
  /** Full page URL the tick observes. */
  url: string;
  /** Whether the tab is hidden/background (visibility atom + honest state). */
  hidden: boolean;
  /** Recent generation-ish requests seen by the background worker. */
  networkEvents: Array<{ url: string; method: string }>;
}

/** One prioritized status candidate; the top one is the reported status. */
export interface TabSignalCandidate {
  status: AgentStatus;
  /** 0..1000, higher wins (900 attention / 700 working / 600 network). */
  priority: number;
  /** Stable rule id (adapter signal id or the extractor baseline). */
  signalId: string;
  /** Where the candidate came from. */
  source: 'adapter' | 'extractor';
}

/** One ZIP download candidate the artifact pipeline can act on. */
export interface TabSignalArtifactTarget {
  /** Direct download URL, or '' for DOM-button-only targets. */
  url: string;
  /** Stable dedup key (per conversation baseline, M39). */
  key: string;
  /** Target kind ('zip' today). */
  kind: string;
  /** The anchor/button element, for DOM-click fallbacks. */
  element?: HTMLElement;
}

/** M40 T1: the adapter's turn-anchor snapshot; present when the adapter
 * declares `turn` (`docs/milestones/M40.md`). */
export interface TabSignalTurnAnchors {
  /** Any declared streaming anchor (stop button, thinking marker) is live. */
  streaming: boolean;
  /** Any declared composer-locked anchor is present. */
  composerLocked: boolean;
  /** Count of declared assistant message containers. */
  assistantCount: number;
}

/** Per-tick cost profile (M34 T4, `?cb_profile=1`). */
export interface TabSignalProfile {
  event: 'tick';
  /** DOM extraction passes in this tick — the M34 A2 invariant is 1. */
  extractions: number;
  /** Wall-clock cost of the whole tick in milliseconds. */
  totalMs: number;
  /** Cost attribution per evaluated signal. */
  signals: Array<{ signalId: string; costMs: number }>;
  /** Whether the tick blew the hard per-tick time budget. */
  overBudget: boolean;
}

/** Adapter canary verdict (M37 T1), computed from `adapter.health.checks`. */
export interface TabSignalAdapterHealth {
  adapterId: string;
  state: 'ok' | 'degraded' | 'blind';
  /** Ids of the failed canaries ('adapter-killed' when the adapter threw). */
  failedChecks: string[];
}

/** Conversation identity for the tick (M39 consumes the id). */
export interface TabSignalConversation {
  /** Adapter-derived conversation id, or null when unknown. */
  id: string | null;
  /** Capped context snippet (M0 H-013: ≤ 256 chars). */
  snippet: string;
}

/**
 * The long-running task lifecycle of a browser coding agent (M43 T1,
 * `docs/milestones/M43.md`): the phase grammar the task state machine
 * consumes, with the repo/branch hints and PR deep link the adapters
 * extract (T2).
 */
export type TaskPhase = 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed';

/** The adapter-extracted task profile one tick carries (M43 T2). */
export interface TabSignalTask {
  /** The lifecycle phase this tick observed. */
  phase: TaskPhase;
  /** The adapter/phase signal id that raised the phase. */
  signalId: string;
  /** The task/session id from the URL, when the adapter extracts one. */
  taskId: string | null;
  /** The `owner/repo` reference (M43 A2). */
  repoRef: string | null;
  /** The branch hint. */
  branch: string | null;
  /** The PR deep link (M43 A1). */
  prUrl: string | null;
  /** The progress line text (M43 T2). */
  progress: string | null;
}

/** The normalized signal one evaluation tick produces. */
export interface TabSignal {
  status: AgentStatus;
  statusCandidates: TabSignalCandidate[];
  conversation: TabSignalConversation;
  title: string;
  artifacts: {
    targets: TabSignalArtifactTarget[];
    /** Direct ZIP URL for the completed state, or null. */
    zipDownloadUrl: string | null;
  };
  /** Top-candidate priority / 1000; 0 when nothing matched. */
  confidence: number;
  /** Human-readable verdict trail (explainability, M34 T2). */
  reasons: string[];
  /** Present only when the profiler is enabled (`?cb_profile=1`, T4). */
  profile?: TabSignalProfile;
  /** Present when an adapter is active and its canaries were evaluated. */
  adapterHealth?: TabSignalAdapterHealth;
  /** Present when the active adapter declares turn anchors (M40 T1). */
  turnAnchors?: TabSignalTurnAnchors;
  /** Present when the active adapter declares a task surface and one of its
   * phase conditions held (M43 T1). */
  task?: TabSignalTask;
}
