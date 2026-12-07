import { beforeEach, describe, expect, it } from 'vitest';
import { detectBrowserId, getOrCreateProfileId, ownsDaemonCommand } from '../../src/core/browser_identity';

/**
 * M46 (`docs/milestones/M46.md`) — browser identity and profile awareness,
 * extension half. Acceptance criteria pinned here:
 *
 * - **M46 A2** — "Arc/Vivaldi/Opera tabs are labelled and focused
 *   correctly." (label half: the registry-driven brand detector; the focus
 *   half is pinned daemon-side by the registry bundle-id tests in
 *   `crates/braid-platform`.)
 * - **M46 T1** — "Determine brand via `navigator.userAgentData.brands`,
 *   `chrome.runtime` features and, authoritatively, the native host's
 *   parent process bundle id; add a per-profile random `profile_id` stored
 *   in extension storage."
 * - **M46 A1** (client half) — "A command for browser A/profile 1 never
 *   reaches browser B or profile 2": the pushed-command double-check
 *   mirrors the daemon's §7/M46 routing.
 */

const EDGE_UA =
  'Mozilla/5.0 (Macintosh) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120 Safari/537.36 Edg/120';
const VIVALDI_UA = 'Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36 Vivaldi/6.0';
const OPERA_UA = 'Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36 OPR/60';
const ARC_UA = 'Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36 Arc';
const PLAIN_CHROME_UA = 'Mozilla/5.0 (Macintosh) AppleWebKit/537.36 Chrome/120 Safari/537.36';

describe('M46 T1 — registry-driven brand detection', () => {
  it('labels Chromium forks that expose userAgentData brands', () => {
    expect(
      detectBrowserId({
        userAgent: PLAIN_CHROME_UA,
        brands: [{ brand: 'Not_A Brand' }, { brand: 'Chromium' }],
        buildTarget: 'chrome',
      }),
    ).toBe('chromium');
    expect(
      detectBrowserId({
        userAgent: EDGE_UA,
        brands: [{ brand: 'Microsoft Edge' }, { brand: 'Chromium' }],
        buildTarget: 'chrome',
      }),
    ).toBe('edge');
    expect(
      detectBrowserId({
        userAgent: PLAIN_CHROME_UA,
        brands: [{ brand: 'Brave' }, { brand: 'Chromium' }],
        buildTarget: 'chrome',
      }),
    ).toBe('brave');
  });

  it('labels Arc, Vivaldi and Opera correctly (M46 A2)', () => {
    expect(
      detectBrowserId({
        userAgent: ARC_UA,
        brands: [{ brand: 'Arc' }, { brand: 'Chromium' }],
        buildTarget: 'chrome',
      }),
    ).toBe('arc');
    expect(detectBrowserId({ userAgent: VIVALDI_UA, brands: [], buildTarget: 'chrome' })).toBe('vivaldi');
    expect(detectBrowserId({ userAgent: OPERA_UA, brands: [], buildTarget: 'chrome' })).toBe('opera');
  });

  it('falls back to UA tokens when the brand list is unavailable', () => {
    expect(detectBrowserId({ userAgent: EDGE_UA, brands: [], buildTarget: 'chrome' })).toBe('edge');
    expect(detectBrowserId({ userAgent: OPERA_UA, brands: [], buildTarget: 'chrome' })).toBe('opera');
  });

  it('keeps the Firefox build target (and forks via UA token)', () => {
    expect(detectBrowserId({ userAgent: 'Mozilla/5.0 Gecko Firefox/128.0', buildTarget: 'firefox' })).toBe('firefox');
    expect(
      detectBrowserId({ userAgent: 'Mozilla/5.0 Gecko Firefox/128.0 LibreWolf', buildTarget: 'firefox' }),
    ).toBe('librewolf');
    expect(detectBrowserId({ userAgent: PLAIN_CHROME_UA, buildTarget: 'chrome' })).toBe('chrome');
  });
});

describe('M46 T1 — per-profile profile_id (extension storage)', () => {
  let store: Map<string, unknown>;

  beforeEach(() => {
    store = new Map();
  });

  const fakeStorage = () => ({
    get: async (keys: string | string[] | null) => {
      const wanted = keys === null ? [...store.keys()] : Array.isArray(keys) ? keys : [keys];
      return Object.fromEntries(wanted.filter((key) => store.has(key)).map((key) => [key, store.get(key)]));
    },
    set: async (items: Record<string, unknown>) => {
      for (const [key, value] of Object.entries(items)) store.set(key, value);
    },
  });

  it('generates and persists a random profile id', async () => {
    const storage = fakeStorage();
    const first = await getOrCreateProfileId(storage);
    expect(first).toMatch(/^[0-9a-f-]{16,}$/);
    expect(store.get('profile_id')).toBe(first);
  });

  it('reuses the stored id across worker restarts (same profile ⇒ same id)', async () => {
    const storage = fakeStorage();
    const first = await getOrCreateProfileId(storage);
    expect(await getOrCreateProfileId(storage)).toBe(first);
  });

  it('degrades to an in-memory id when storage rejects writes', async () => {
    const failing = {
      get: async () => {
        throw new Error('storage unavailable');
      },
      set: async () => {
        throw new Error('storage unavailable');
      },
    };
    const degraded = await getOrCreateProfileId(failing);
    expect(degraded).toBeTruthy();
  });
});

describe('M46 A1 — pushed commands are scoped per (browser, profile)', () => {
  const commands = [{ action: 'focus_tab', window_id: 3, tab_id: 9 }];

  it('accepts a command for the own identity', () => {
    expect(ownsDaemonCommand({ browser: 'arc', profile_id: 'work' }, commands, 'arc', 'work')).toEqual(commands);
  });

  it('drops commands for another profile (A1: profile 2 never sees profile 1)', () => {
    expect(ownsDaemonCommand({ browser: 'arc', profile_id: 'work' }, commands, 'arc', 'personal')).toEqual([]);
  });

  it('drops commands for another browser (A1: browser B never sees browser A)', () => {
    expect(ownsDaemonCommand({ browser: 'firefox', profile_id: 'work' }, commands, 'arc', 'work')).toEqual([]);
  });

  it('matches browser names case-insensitively and defaults missing profiles', () => {
    expect(ownsDaemonCommand({ browser: 'ARC', profile_id: 'default' }, commands, 'arc', 'default')).toEqual(
      commands,
    );
    expect(ownsDaemonCommand({ browser: 'arc' }, commands, 'arc', 'default')).toEqual(commands);
  });
});
