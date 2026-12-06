import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import {
  type TurnAnchorSnapshot,
  type TurnEvent,
  type TurnPersistenceState,
  TurnTracker,
} from '../../src/core/turn_tracker';

/**
 * M40 — streaming-aware turn tracking (`docs/milestones/M40.md`).
 *
 * The plan pins, quoted verbatim from the roadmap:
 *
 * - **T1** "Use adapter-declared anchors (stop button, composer disabled,
 *   last assistant message container) to derive turn start/stop; throttle
 *   evaluation when streaming is active."
 * - **T2** "Add network-based turn tracking as a corroborating signal via
 *   per-platform request patterns, with request-id bookkeeping persisted
 *   across service-worker restarts."
 * - **T3** "Emit `turn.started/turn.completed` events with duration for
 *   later analytics (M185)."
 * - **A1** "On recorded streaming traces, turn start/end timestamps are
 *   within ±500 ms of ground truth in ≥ 95 % of turns."
 */

function readTrace(): {
  conversationId: string;
  turns: Array<{ turnId: string; startedAtMs: number; completedAtMs: number }>;
  events: Array<Record<string, unknown>>;
} {
  return JSON.parse(
    readFileSync(new URL('../fixtures/turn-traces/zai-stream.json', import.meta.url), 'utf8'),
  ) as {
    conversationId: string;
    turns: Array<{ turnId: string; startedAtMs: number; completedAtMs: number }>;
    events: Array<Record<string, unknown>>;
  };
}

const zaiPattern = (url: string, method: string): boolean =>
  method === 'POST' && url.includes('/api/chat/completions');

function replayTrace(): Array<TurnEvent & { atMs: number }> {
  const trace = readTrace();
  const tracker = new TurnTracker({
    conversationId: trace.conversationId,
    networkFilter: zaiPattern,
  });
  const events: Array<TurnEvent & { atMs: number }> = [];
  for (const event of trace.events) {
    const atMs = event.atMs as number;
    if (event.type === 'network') {
      events.push(
        ...tracker.observeNetwork({
          atMs,
          phase: event.phase as 'start' | 'end',
          requestId: event.requestId as string,
          url: event.url as string,
          method: event.method as string,
        }),
      );
    } else {
      events.push(...tracker.observeTick(atMs, event.snapshot as TurnAnchorSnapshot));
    }
  }
  return events;
}

describe('M40 — turn tracker', () => {
  it('replays the recorded trace within ±500 ms of ground truth on every turn (A1)', () => {
    const trace = readTrace();
    const events = replayTrace();
    const started = events.filter((event) => event.type === 'turn.started');
    const completed = events.filter((event) => event.type === 'turn.completed');
    expect(started, 'one start per ground-truth turn').toHaveLength(trace.turns.length);
    expect(completed, 'one completion per ground-truth turn').toHaveLength(trace.turns.length);

    const within = trace.turns.map((turn) => {
      const startDelta = Math.abs(
        (started.find((e) => e.atMs >= turn.startedAtMs - 500)?.atMs ?? Number.NaN) -
          turn.startedAtMs,
      );
      const endDelta = Math.abs(
        (completed.find((e) => e.atMs >= turn.completedAtMs - 500)?.atMs ?? Number.NaN) -
          turn.completedAtMs,
      );
      return { turnId: turn.turnId, startDelta, endDelta };
    });
    const hits = within.filter(
      (entry) => entry.startDelta <= 500 && entry.endDelta <= 500,
    ).length;
    expect(hits / trace.turns.length, 'A1 hit rate ≥ 0.95').toBeGreaterThanOrEqual(0.95);
    for (const entry of within) {
      expect(entry.startDelta, `${entry.turnId} start within ±500 ms`).toBeLessThanOrEqual(500);
      expect(entry.endDelta, `${entry.turnId} end within ±500 ms`).toBeLessThanOrEqual(500);
    }
  });

  it('emits turn.started with anchors and turn.completed with duration (T1/T3)', () => {
    const events: TurnEvent[] = [];
    const tracker = new TurnTracker({ conversationId: 'conv-9' });
    events.push(
      ...tracker.observeTick(0, { streaming: false, composerLocked: false, assistantCount: 0 }),
    );
    events.push(
      ...tracker.observeTick(1_000, { streaming: true, composerLocked: true, assistantCount: 0 }),
    );
    const start = events.find((event) => event.type === 'turn.started');
    expect(start, 'streaming anchors open the turn').toBeDefined();
    expect(start?.conversationId).toBe('conv-9');
    events.push(
      ...tracker.observeTick(4_000, { streaming: false, composerLocked: false, assistantCount: 2 }),
    );
    const done = events.find((event) => event.type === 'turn.completed');
    expect(done, 'settled anchors with new output close the turn').toBeDefined();
    expect(done?.durationMs, 'duration = completedAt − startedAt (T3)').toBe(3_000);
  });

  it('survives a service-worker restart: open turn and request ids are restored (T2)', async () => {
    let saved: TurnPersistenceState | null = null;
    const storage = {
      save: (state: TurnPersistenceState) => {
        saved = state;
      },
      load: () => saved,
    };
    const first = new TurnTracker({
      conversationId: 'conv-7',
      persistence: storage,
      networkFilter: zaiPattern,
    });
    await first.restore();
    first.observeNetwork({
      atMs: 0,
      phase: 'start',
      requestId: 'req-1',
      url: 'https://chat.z.ai/api/chat/completions',
      method: 'POST',
    });
    expect(saved, 'the open turn + in-flight ids were persisted').not.toBeNull();

    // MV3 kill: a fresh tracker restores from the same persistence seam.
    const second = new TurnTracker({
      conversationId: 'conv-7',
      persistence: storage,
      networkFilter: zaiPattern,
    });
    await second.restore();
    const events = second.observeNetwork({
      atMs: 500,
      phase: 'end',
      requestId: 'req-1',
      url: 'https://chat.z.ai/api/chat/completions',
      method: 'POST',
    });
    const done = events.find((event) => event.type === 'turn.completed');
    expect(done, 'the restored turn completes when its request drains').toBeDefined();
    expect(done?.durationMs, 'duration spans the restart').toBe(500);
  });

  it('does not complete an artifact-only turn from anchors alone, only from network quiet', () => {
    const tracker = new TurnTracker({ conversationId: 'conv-3' });
    tracker.observeNetwork({
      atMs: 0,
      phase: 'start',
      requestId: 'r1',
      url: 'https://qwen.ai/api/v2/chat/completions',
      method: 'POST',
    });
    // Streaming anchors never appear; assistantCount stays flat (a ZIP turn).
    const nothing = tracker.observeTick(3_000, {
      streaming: false,
      composerLocked: false,
      assistantCount: 0,
    });
    expect(nothing.filter((e) => e.type === 'turn.completed')).toHaveLength(0);
    const drained = tracker.observeNetwork({
      atMs: 6_000,
      phase: 'end',
      requestId: 'r1',
      url: 'https://qwen.ai/api/v2/chat/completions',
      method: 'POST',
    });
    const done = drained.find((event) => event.type === 'turn.completed');
    expect(done, 'network-quiet closes the artifact-only turn').toBeDefined();
    expect(done?.reason).toBe('network-quiet');
  });
});
