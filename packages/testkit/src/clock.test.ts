import { describe, expect, it } from 'vitest';
import { ScriptedClock } from './clock';

describe('scripted clock (M24 T2)', () => {
  it('advances deterministically and fires timers in schedule order', () => {
    const clock = new ScriptedClock(1000);
    const fired: string[] = [];
    clock.setTimeout(() => fired.push('late'), 300);
    clock.setTimeout(() => fired.push('early'), 100);
    clock.setTimeout(() => fired.push('same-a'), 200);
    clock.setTimeout(() => fired.push('same-b'), 200);

    clock.advance(200);
    expect(fired).toEqual(['early', 'same-a', 'same-b']);
    expect(clock.now()).toBe(1200);
    expect(clock.pending()).toHaveLength(1);

    clock.advance(100);
    expect(fired).toEqual(['early', 'same-a', 'same-b', 'late']);
    expect(clock.pending()).toHaveLength(0);
  });

  it('supports cancellation and cascading timers', () => {
    const clock = new ScriptedClock(0);
    const fired: string[] = [];
    const cancelled = clock.setTimeout(() => fired.push('cancelled'), 50);
    clock.clearTimeout(cancelled);
    clock.setTimeout(() => {
      fired.push('first');
      // A timer scheduled *while advancing* still fires inside the window.
      clock.setTimeout(() => fired.push('cascaded'), 25);
    }, 50);

    clock.advance(100);
    expect(fired).toEqual(['first', 'cascaded']);
  });

  it('replaces the global timers and restores them on uninstall', () => {
    const clock = new ScriptedClock(7);
    const restore = clock.install();
    const fired: string[] = [];
    const id = setTimeout(() => fired.push('via-global'), 40);
    expect(typeof id).toBe('number');
    expect(clock.now()).toBe(7);
    clock.advance(40);
    expect(fired).toEqual(['via-global']);
    restore();
    expect(clock.pending()).toEqual([]);
  });
});
