import { describe, expect, it } from 'vitest';
import { AGENT_STATUS_VECTORS } from '@context-braid/testkit/status-vectors';
import {
  type AttentionKind,
  type CompletionKind,
  type MachineConfig,
  type ObservedKind,
  type ObservationSource,
  type ObservedStatus,
  type StatusV2,
  StatusMachineV2,
} from '../../src/core/status_machine';

/**
 * M38 T2/A1 — the shared test-vector replay against the TypeScript machine
 * (`docs/milestones/M38.md`).
 *
 * The plan pins, quoted verbatim from the roadmap:
 *
 * - **T2** "Implement the machine once in TypeScript (extension) and once
 *   in Rust (daemon revalidation) from a shared test-vector file"
 * - **A1** "Shared test vectors (≥ 80) pass in both implementations."
 * - **A2** "Network completion can never downgrade `completed` or
 *   `needs_attention`."
 *
 * The same file is replayed by the Rust twin in
 * `crates/braid-model/tests/status_machine_vectors.rs`; a failure here or
 * there means the two implementations diverged.
 */

function parseSource(value: string): ObservationSource {
  const sources: ObservationSource[] = [
    'dom',
    'network',
    'title',
    'visibility',
    'reported',
    'artifact',
  ];
  const source = sources.find((candidate) => candidate === value);
  if (!source) throw new Error(`unknown vector source: ${value}`);
  return source;
}

function parseObserved(value: string): ObservedStatus {
  const statuses: ObservedStatus[] = ['idle', 'working', 'needs_attention', 'completed'];
  const status = statuses.find((candidate) => candidate === value);
  if (!status) throw new Error(`unknown observed status: ${value}`);
  return status;
}

function parseKind(status: ObservedStatus, raw: string | undefined): ObservedKind | undefined {
  if (raw === undefined) return undefined;
  if (status === 'needs_attention') {
    return { type: 'attention', kind: raw as AttentionKind };
  }
  if (status === 'completed') {
    return { type: 'completion', kind: raw as CompletionKind };
  }
  throw new Error(`kind on a non-attention/completed observation: ${raw}`);
}

function replay(vector: (typeof AGENT_STATUS_VECTORS)['vectors'][number]): StatusV2 {
  const config: MachineConfig | undefined = vector.config
    ? {
        completedFocusClearMs: vector.config.completedFocusClearMs ?? 5_000,
      }
    : undefined;
  const machine = new StatusMachineV2(config);
  for (const event of vector.events) {
    machine.observe({
      atMs: event.atMs,
      source: parseSource(event.source),
      status: parseObserved(event.status),
      kind: parseKind(parseObserved(event.status), event.kind),
      turnId: event.turnId,
      hidden: event.hidden,
    });
  }
  const tick = vector.tickAtMs ?? vector.events.at(-1)?.atMs ?? 0;
  machine.tick(tick);
  return machine.status();
}

function expectMatches(
  vectorId: string,
  final: StatusV2,
  expected: { state: string; kind?: string; turnId?: string },
): void {
  const shape = `${final.state}${
    final.state === 'needs_attention' || final.state === 'completed' ? `:${final.kind}` : ''
  }`;
  const expectedShape = `${expected.state}${expected.kind ? `:${expected.kind}` : ''}`;
  expect(shape, `vector ${vectorId}`).toBe(expectedShape);
  if (expected.turnId !== undefined) {
    expect(
      final.state === 'completed' ? final.turnId : null,
      `vector ${vectorId} turnId`,
    ).toBe(expected.turnId);
  }
}

describe('M38 shared status vectors (A1: both implementations agree)', () => {
  it('replays every shared vector through the TypeScript machine', () => {
    expect(AGENT_STATUS_VECTORS.meta.spec).toBe('context-braid/status-machine-v2');
    for (const vector of AGENT_STATUS_VECTORS.vectors) {
      const final = replay(vector);
      expectMatches(vector.id, final, vector.expect);
    }
  });

  it('meets the A1 floor of ≥ 80 shared vectors', () => {
    expect(AGENT_STATUS_VECTORS.vectors.length).toBeGreaterThanOrEqual(80);
  });

  it('pins A2 verbatim: network completion can never downgrade completed or needs_attention', () => {
    const a2Ids = [
      'a2-network-idle-never-downgrades-completed',
      'a2-network-working-never-clears-completed',
      'a2-network-idle-never-downgrades-attention',
      'a2-network-working-never-downgrades-attention',
      'a2-network-request-end-never-forces-idle',
    ];
    for (const id of a2Ids) {
      const vector = AGENT_STATUS_VECTORS.vectors.find((candidate) => candidate.id === id);
      expect(vector, `missing A2 vector ${id}`).toBeDefined();
      expectMatches(id, replay(vector!), vector!.expect);
    }
  });
});
