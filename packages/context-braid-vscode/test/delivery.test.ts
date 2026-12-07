/**
 * The delivery seam tests (`docs/milestones/M58.md` T2 + the M55 T4
 * posture): the argv reaches the CLI, and every failure is a silent skip.
 */
import { describe, expect, it } from 'vitest';
import { createDeliverer, type ChildProcessLike } from '../src/delivery.js';

/** A child that records its listeners and never fires them. */
function fakeChild(): ChildProcessLike & {
  listeners: Map<string, (...args: unknown[]) => void>;
} {
  const listeners = new Map<string, (...args: unknown[]) => void>();
  return {
    listeners,
    on(event, listener) {
      listeners.set(event, listener);
      return undefined;
    },
  };
}

describe('createDeliverer', () => {
  it('spawns the CLI with the given argv', () => {
    const calls: Array<{ command: string; args: string[] }> = [];
    const deliver = createDeliverer((command, args) => {
      calls.push({ command, args });
      return fakeChild();
    });
    deliver('braid', ['agent', 'report', '--state', 'idle']);
    expect(calls).toHaveLength(1);
    expect(calls[0].command).toBe('braid');
    expect(calls[0].args[0]).toBe('agent');
  });

  it('swallows spawn failures (daemon/binary absent is a silent skip)', () => {
    const deliver = createDeliverer(() => {
      throw new Error('ENOENT');
    });
    expect(() => deliver('braid', ['agent', 'report'])).not.toThrow();
  });

  it('swallows child-process errors (the M55 T4 posture)', () => {
    const child = fakeChild();
    const deliver = createDeliverer(() => child);
    expect(() => deliver('braid', ['agent', 'report'])).not.toThrow();
    expect(() => child.listeners.get('error')?.(new Error('killed'))).not.toThrow();
    expect(() => child.listeners.get('close')?.(null)).not.toThrow();
  });
});
