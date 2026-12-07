/**
 * M58 T2 report-building tests (`docs/milestones/M58.md`): the companion's
 * argv carries the workspace folder, branch and focus state; session ids
 * are stable per workspace (one cockpit tab, never leaks).
 */
import { describe, expect, it } from 'vitest';
import {
  COMPANION_AGENT,
  clamp,
  fnv1a64Hex,
  reportArgs,
  sessionIdFor,
  type CompanionState,
} from '../src/report.js';

const base: CompanionState = {
  workspaceRoot: '/Users/me/Repos/context-braid',
  focused: true,
  state: 'idle',
};

describe('sessionIdFor', () => {
  it('is deterministic across calls (the M54 stable-tab contract)', () => {
    const first = sessionIdFor(COMPANION_AGENT, '/repos/alpha');
    expect(first).toBe(sessionIdFor(COMPANION_AGENT, '/repos/alpha'));
  });

  it('is distinct per workspace', () => {
    expect(sessionIdFor(COMPANION_AGENT, '/repos/alpha')).not.toBe(
      sessionIdFor(COMPANION_AGENT, '/repos/beta'),
    );
  });

  it('carries the editor identity as the prefix', () => {
    expect(sessionIdFor(COMPANION_AGENT, '/repos/alpha').startsWith('vscode:')).toBe(true);
  });
});

describe('fnv1a64Hex', () => {
  it('matches the published FNV-1a 64 test vectors', () => {
    // draft-eastlake-fnv test vectors: "a" → af63dc4c8601ec8c,
    // "abc" → e71fa2190541574b.
    expect(fnv1a64Hex('a')).toBe('af63dc4c8601ec8c');
    expect(fnv1a64Hex('abc')).toBe('e71fa2190541574b');
  });
});

describe('reportArgs', () => {
  it('carries the workspace folder, state, agent and focus (M58 A1 path)', () => {
    const args = reportArgs({ ...base, state: 'working' });
    expect(args).toContain('agent');
    expect(args).toContain('report');
    expect(args).toContain('--state');
    expect(args[args.indexOf('--state') + 1]).toBe('working');
    expect(args[args.indexOf('--agent') + 1]).toBe('vscode');
    expect(args[args.indexOf('--repo') + 1]).toBe('/Users/me/Repos/context-braid');
    expect(args[args.indexOf('--focused') + 1]).toBe('true');
    expect(args).not.toContain('--branch');
  });

  it('publishes the branch when the git extension answered (M58 T2)', () => {
    const args = reportArgs({ ...base, branch: 'feature/companion' });
    expect(args[args.indexOf('--branch') + 1]).toBe('feature/companion');
  });

  it('publishes the unfocused flag honestly', () => {
    const args = reportArgs({ ...base, focused: false });
    expect(args[args.indexOf('--focused') + 1]).toBe('false');
  });

  it('clamps the branch to the 200-char wire bound', () => {
    const args = reportArgs({ ...base, branch: 'x'.repeat(500) });
    expect(args[args.indexOf('--branch') + 1]).toHaveLength(200);
  });

  it('clamps long titles', () => {
    const args = reportArgs({ ...base, title: 't'.repeat(500) });
    expect(args[args.indexOf('--title') + 1]).toHaveLength(200);
  });
});

describe('clamp', () => {
  it('keeps in-bounds strings untouched', () => {
    expect(clamp('main', 200)).toBe('main');
  });
});
