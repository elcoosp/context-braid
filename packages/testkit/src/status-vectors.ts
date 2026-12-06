/**
 * M38 T2 — the shared status-machine test vectors
 * (`docs/milestones/M38.md`): one JSON file
 * (`vectors/agent-status-v2.json`) replayed by BOTH implementations —
 * the TypeScript machine (`packages/extension/src/core/status_machine.ts`)
 * and the Rust daemon machine (`crates/braid-model/src/status_machine/`).
 *
 * A1 pins: "Shared test vectors (≥ 80) pass in both implementations."
 */

/** One evidence event inside a vector. */
export interface VectorEvent {
  atMs: number;
  source: string;
  status: string;
  kind?: string;
  turnId?: string;
  hidden?: boolean;
}

/** One replayable vector: events in, expected final state out. */
export interface AgentStatusVector {
  id: string;
  events: VectorEvent[];
  expect: { state: string; kind?: string; turnId?: string };
  tickAtMs?: number;
  config?: { completedFocusClearMs?: number };
  why?: string;
}

/** The vector document (meta + vectors). */
export interface AgentStatusVectorDoc {
  meta: {
    spec: string;
    milestone: string;
    source: string;
    constants: Record<string, number>;
    count: number;
  };
  vectors: AgentStatusVector[];
}

import vectorsJson from './vectors/agent-status-v2.json';

/** The parsed shared vector document. */
export const AGENT_STATUS_VECTORS = vectorsJson as unknown as AgentStatusVectorDoc;
