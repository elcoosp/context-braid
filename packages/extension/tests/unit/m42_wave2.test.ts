/**
 * M42 — Adapters wave 2: Perplexity, Mistral Le Chat, Grok, Microsoft
 * Copilot, extension side (`docs/milestones/M42.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M42 A1** — "Each platform passes its fixture suite and the shared
 *   conformance suite (`adapter-conformance.test.ts`)."
 * - **M42 A2** — "Disabling a platform removes its content scripts and
 *   permissions at runtime."
 * - **M42 T1** — "Implement adapters, fixtures and registry entries for each
 *   platform; reuse shared 'chat-shell' helper patterns from wave 1."
 * - **M42 T2** — "Measure adapter cost; ensure each stays within the
 *   content-script budget."
 *
 * The registry promotes `perplexity` and `mistral` from Raycast-only
 * identities and adds `grok` and `microsoft-copilot`, following the M41
 * wave-1 pattern: host permissions stay OPTIONAL (INV-09 — the install-time
 * manifest never grows) and are requested only when the user enables the
 * platform.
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

const WAVE_2 = ['perplexity', 'mistral', 'grok', 'microsoft-copilot'] as const;

/** The wave-2 hosts, used for the look-alike and install-time-manifest pins. */
const WAVE_2_HOSTS: Record<(typeof WAVE_2)[number], RegExp> = {
  perplexity: /perplexity\.ai/,
  mistral: /mistral\.ai/,
  grok: /grok\.com/,
  'microsoft-copilot': /copilot\.microsoft\.com/,
};

describe('M42 T1 — wave-2 permissions stay optional until the user enables the platform', () => {
  it('promotes perplexity and mistral and adds grok and microsoft-copilot as adapter-backed platforms', () => {
    for (const id of WAVE_2) {
      const platform = PLATFORMS.find((entry) => entry.id === id);
      expect(platform, `platform ${id} in the registry`).toBeDefined();
      expect(platform!.raycastOnly, `${id} is no longer raycast-only`).toBe(false);
      expect(platform!.adapterId, `${id} carries an adapter`).toBe(id);
      expect(platform!.hostPermissions.length, `${id} declares host permissions`).toBeGreaterThan(0);
    }
  });

  it('never lists the wave-2 hosts in the install-time manifest lists (INV-09)', () => {
    for (const pattern of AI_MATCH_PATTERNS) {
      expect(pattern, 'install-time content-script matches').not.toMatch(
        /perplexity\.ai|mistral\.ai|grok\.com|copilot\.microsoft\.com/,
      );
    }
    for (const pattern of AI_HOST_PERMISSIONS) {
      expect(pattern, 'install-time host permissions').not.toMatch(
        /perplexity\.ai|mistral\.ai|grok\.com|copilot\.microsoft\.com/,
      );
    }
  });

  it('declares the wave-2 host permissions in the optional list', () => {
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://www.perplexity.ai/*');
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://chat.mistral.ai/*');
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://grok.com/*');
    expect(AI_OPTIONAL_HOST_PERMISSIONS).toContain('https://copilot.microsoft.com/*');
  });

  it('classifies the wave-2 hosts through the registry detectors', () => {
    expect(platformForUrl('https://www.perplexity.ai/search/abc')?.id).toBe('perplexity');
    expect(platformForUrl('https://chat.mistral.ai/chat/abc')?.id).toBe('mistral');
    expect(platformForUrl('https://grok.com/chat/abc')?.id).toBe('grok');
    expect(platformForUrl('https://copilot.microsoft.com/chats/abc')?.id).toBe('microsoft-copilot');
    expect(isSupportedAiUrl('https://www.perplexity.ai/search/abc')).toBe(true);
    expect(isSupportedAiUrl('https://copilot.microsoft.com/chats/abc')).toBe(true);
    // Look-alike hosts stay unclassified (M35 A2 discipline carries over).
    expect(isSupportedAiUrl('https://perplexity.ai.evil.com/search/abc')).toBe(false);
    expect(isSupportedAiUrl('https://notgrok.com/chat/abc')).toBe(false);
  });
});

describe('M42 A1 — fixtures cover the eight corpus states per wave-2 site', () => {
  const STATES = [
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

  it('the mock corpus renders the wave-2 platforms with every corpus state', () => {
    for (const platform of WAVE_2) {
      expect(listMockPlatforms(), `${platform} in the mock corpus`).toContain(platform);
    }
    for (const state of STATES) {
      expect(listMockStates(), `state ${state} in the mock corpus`).toContain(state);
    }
  });

  it('the deterministic builder classifies every wave-2 page as its declared status', () => {
    for (const platform of WAVE_2) {
      for (const state of STATES) {
        const page = buildMockPage(platform, state);
        expect(page.declaredStatus, `${platform}/${state}`).toBe(EXPECTED_STATUS[state]);
      }
    }
  });

  it.each(WAVE_2)(
    '%s: every committed state fixture exists and the extractor reads its declared status (A1)',
    (platform) => {
      const fixtureDir = path.join(__dirname, '../fixtures');
      for (const state of STATES) {
        const file = path.join(fixtureDir, platform, `${state}.html`);
        const html = readFileSync(file, 'utf8');
        expect(html.length, `${platform}/${state} fixture exists and is non-empty`).toBeGreaterThan(0);
        expect(html, `${platform}/${state} fixture is sanitized`).not.toContain('<script');
        const { document } = parseHTML(html);
        const result = extractPageState(document as unknown as Document);
        expect(
          result.status,
          `${platform}/${state}: M42 A1 — extractor must read "${EXPECTED_STATUS[state]}"`,
        ).toBe(EXPECTED_STATUS[state]);
      }
    },
  );
});

describe('M42 A2 — disabling a wave-2 platform removes it at runtime', () => {
  it('the platform-settings seam exists and defaults every platform to enabled', async () => {
    const { defaultPlatformSettings, loadPlatformSettings } = await import(
      '../../src/core/platform_settings'
    );
    expect(defaultPlatformSettings()).toEqual({ enabled: true, notifications: true, autoDownload: true });
    const settings = await loadPlatformSettings({
      get: async () => ({}),
    } as never, 'grok');
    expect(settings.enabled, 'grok defaults to enabled').toBe(true);
  });

  it('disabling an optional-permission platform revokes its host permissions (A2)', async () => {
    const removed: Array<{ origins?: string[] }> = [];
    const { setPlatformEnabled } = await import('../../src/core/platform_settings');
    const storage = {
      get: async () => ({}),
      set: async () => undefined,
    } as never;
    await setPlatformEnabled(storage, {
      remove: async (spec: { origins?: string[] }) => {
        removed.push(spec);
      },
      contains: async () => true,
      request: async () => true,
    } as never, 'grok', false);
    const origins = removed.flatMap((spec) => spec.origins ?? []);
    expect(origins, 'grok host permission revoked on disable').toContain('https://grok.com/*');
  });
});
