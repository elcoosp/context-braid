/**
 * M41 — Adapters wave 1: Claude and ChatGPT, extension side
 * (`docs/milestones/M41.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M41 A1** — "Fixtures cover idle, working, completed, error, login,
 *   limit states per site with passing tests."
 * - **M41 A3** — "No permission is requested until the user enables the
 *   platform."
 * - **M41 T2** — "Declare optional host permissions and request them on
 *   first use (wired up by M45; until then they are listed in a
 *   feature-flagged manifest)."
 *
 * The registry promotes `claude` and `chatgpt` from Raycast-only identities
 * to adapter-backed platforms whose host permissions live in the OPTIONAL
 * list (INV-09: least privilege — the install-time manifest never grows).
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { parseHTML } from 'linkedom';
import {
  AI_HOST_PERMISSIONS,
  AI_MATCH_PATTERNS,
  AI_OPTIONAL_HOST_PERMISSIONS,
  PLATFORMS,
  isSupportedAiUrl,
  platformForUrl,
} from '../../src/core/registry.gen';
import { extractPageState } from '../../src/core/extractor';
import {
  buildMockPage,
  listMockPlatforms,
  listMockStates,
} from '@context-braid/testkit/mock-sites';

const WAVE_1 = ['claude', 'chatgpt'] as const;

describe('M41 T2/A3 — wave-1 permissions stay optional until the user enables the platform', () => {
  it('promotes claude and chatgpt to adapter-backed extension platforms', () => {
    for (const id of WAVE_1) {
      const platform = PLATFORMS.find((p) => p.id === id);
      expect(platform, `platform ${id} in the registry`).toBeDefined();
      expect(platform!.raycastOnly, `${id} is no longer raycast-only`).toBe(false);
      expect(platform!.adapterId, `${id} carries an adapter`).toBe(id);
      expect(platform!.hostPermissions.length, `${id} declares host permissions`).toBeGreaterThan(0);
    }
  });

  it('never lists the wave-1 hosts in the install-time manifest lists (A3, INV-09)', () => {
    for (const pattern of AI_MATCH_PATTERNS) {
      expect(pattern, 'install-time content-script matches').not.toMatch(
        /claude\.ai|chatgpt\.com|openai\.com/,
      );
    }
    for (const pattern of AI_HOST_PERMISSIONS) {
      expect(pattern, 'install-time host permissions').not.toMatch(
        /claude\.ai|chatgpt\.com|openai\.com/,
      );
    }
  });

  it('declares the wave-1 host permissions in the optional list (T2)', () => {
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://claude.ai/*');
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://chatgpt.com/*');
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://openai.com/*');
  });

  it('classifies the wave-1 hosts through the registry detectors', () => {
    expect(platformForUrl('https://claude.ai/chat/abc')?.id).toBe('claude');
    expect(platformForUrl('https://chatgpt.com/c/abc')?.id).toBe('chatgpt');
    expect(isSupportedAiUrl('https://claude.ai/chat/abc')).toBe(true);
    expect(isSupportedAiUrl('https://chatgpt.com/c/abc')).toBe(true);
    // Look-alike hosts stay unclassified (M35 A2 discipline carries over).
    expect(isSupportedAiUrl('https://claude.ai.evil.com/chat/abc')).toBe(false);
    expect(isSupportedAiUrl('https://chatgpt.com.evil.io/c/abc')).toBe(false);
  });
});

describe('M41 A1 — fixtures cover idle, working, completed, error, login, limit per site', () => {
  const M41_STATES = [
    'idle',
    'working',
    'completed_button_zip',
    'completed_direct_zip',
    'error',
    'login',
    'limit',
  ] as const;

  const EXPECTED_STATUS: Record<string, 'idle' | 'working' | 'needs_attention' | 'completed'> = {
    idle: 'idle',
    working: 'working',
    completed_button_zip: 'completed',
    completed_direct_zip: 'completed',
    error: 'needs_attention',
    login: 'needs_attention',
    limit: 'needs_attention',
  };

  it('the mock corpus renders the wave-1 platforms with every M41 state', () => {
    for (const platform of WAVE_1) {
      expect(listMockPlatforms(), `${platform} in the mock corpus`).toContain(platform);
      for (const state of M41_STATES) {
        expect(listMockStates(), `state ${state} in the mock corpus`).toContain(state);
      }
    }
  });

  it.each(WAVE_1)(
    '%s: every committed state fixture exists and the extractor reads its declared status (A1)',
    (platform) => {
      const fixtureDir = path.join(__dirname, '../fixtures');
      for (const state of M41_STATES) {
        const file = path.join(fixtureDir, platform, `${state}.html`);
        const html = readFileSync(file, 'utf8');
        expect(html.length, `${platform}/${state} fixture exists and is non-empty`).toBeGreaterThan(0);
        expect(html, `${platform}/${state} fixture is sanitized`).not.toContain('<script');
        const { document } = parseHTML(html);
        const result = extractPageState(document as unknown as Document);
        expect(
          result.status,
          `${platform}/${state}: M41 A1 — extractor must read "${EXPECTED_STATUS[state]}"`,
        ).toBe(EXPECTED_STATUS[state]);
      }
    },
  );
});
