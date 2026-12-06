/**
 * M43 T1 — the shared task-machine test vectors
 * (`docs/milestones/M43.md`): one JSON file
 * (`vectors/agent-task-v1.json`) replayed by BOTH implementations —
 * the TypeScript machine (`packages/extension/src/core/task_machine.ts`)
 * and the Rust daemon machine (`crates/braid-model/src/task_machine/`),
 * following the M38 shared-vector convention.
 */

/** One task-evidence event inside a vector. */
export interface TaskVectorEvent {
  atMs: number;
  taskId: string;
  phase: string;
  prUrl?: string;
  repoRef?: string;
}

/** One replayable vector: events in, expected final phase out. */
export interface AgentTaskVector {
  id: string;
  events: TaskVectorEvent[];
  expect: { phase: string; taskId?: string; prUrl?: string; repoRef?: string };
  tickAtMs?: number;
  why?: string;
}

/** The vector document (meta + vectors). */
export interface AgentTaskVectorDoc {
  meta: {
    spec: string;
    milestone: string;
    source: string;
    constants: Record<string, number>;
    count: number;
  };
  vectors: AgentTaskVector[];
}

import vectorsJson from './vectors/agent-task-v1.json';

/** The parsed shared vector document. */
export const AGENT_TASK_VECTORS = vectorsJson as unknown as AgentTaskVectorDoc;
