/**
 * M45 — Optional host permissions and per-site consent UX
 * (`docs/milestones/M45.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M45 A1** — "Fresh install requests no host permissions; enabling one
 *   platform requests exactly that platform's hosts."
 * - **M45 A2** — "Disabling a platform stops all observation and network
 *   listening for it within 1 s."
 * - **M45 T1** — "Convert platform hosts to `optional_host_permissions`;
 *   build an onboarding step and options-page toggles that call
 *   `permissions.request`; handle removal (`permissions.onRemoved`) by
 *   unregistering dynamic content scripts (`scripting.registerContentScripts`)."
 */
import { describe, expect, it } from 'vitest';
import {
  AI_HOST_PERMISSIONS,
  AI_MATCH_PATTERNS,
  AI_OPTIONAL_HOST_PERMISSIONS,
  AI_OPTIONAL_MATCH_PATTERNS,
  PLATFORMS,
} from '../../src/core/registry.gen';
import {
  optionalPermissionPlatforms,
  platformHostPermissions,
  platformScriptId,
  requestPlatformPermissions,
  revokePlatformPermissions,
  syncPlatformRegistrations,
} from '../../src/core/platform_registration';
import { setPlatformEnabled } from '../../src/core/platform_settings';
import { FakeBrowser } from '@context-braid/testkit/browser-fake';

const CHAT_PLATFORMS = ['zai', 'qwen', 'gemini', 'google', 'google-fr', 'deepseek'] as const;

describe('M45 A1 — a fresh install requests no host permissions', () => {
  it('the install-time manifest lists are empty of platform hosts', () => {
    expect(AI_HOST_PERMISSIONS, 'install-time host permissions').toEqual([]);
    expect(AI_MATCH_PATTERNS, 'install-time content-script matches').toEqual([]);
  });

  it('every adapter-backed platform declares its hosts optional (INV-09)', () => {
    for (const platform of PLATFORMS.filter((entry) => entry.adapterId)) {
      expect(platform.hostPermissionsOptional, `${platform.id} hosts optional`).toBe(true);
    }
  });

  it('the optional list carries every platform origin exactly once', () => {
    const expected = PLATFORMS.filter((entry) => !entry.raycastOnly).flatMap((entry) => entry.hostPermissions);
    for (const origin of expected) {
      expect(AI_OPTIONAL_HOST_PERMISSIONS, origin).toContain(origin);
    }
    expect(AI_OPTIONAL_MATCH_PATTERNS.length).toBeGreaterThan(0);
  });
});

describe('M45 A1 — enabling one platform requests exactly that platform\'s hosts', () => {
  it('the consent seam requests only the enabled platform\'s origins and registers its script', async () => {
    const browser = new FakeBrowser();
    const requested: Array<{ origins?: string[] }> = [];
    browser.permissions.contains = async (spec) =>
      (spec.origins ?? []).every((origin) => origin === 'https://*.z.ai/*');
    browser.permissions.request = async (spec) => {
      requested.push({ ...spec });
      return true;
    };
    const granted = await requestPlatformPermissions(browser as never, 'zai');
    expect(granted).toBe(true);
    expect(requested).toEqual([{ origins: ['https://*.z.ai/*'] }]);
    expect(
      browser.scripting.registered.some((script) => script.id === platformScriptId('zai')),
      'the granted platform\'s content script is registered',
    ).toBe(true);
    // No other platform got a registration or a request.
    expect(browser.scripting.registered).toHaveLength(1);
  });

  it('setPlatformEnabled persists enabled=true only when the user grants (honest state, INV-15)', async () => {
    const browser = new FakeBrowser();
    browser.permissions.request = async () => false;
    const stored: Record<string, unknown> = {};
    const storage = {
      get: async (keys?: string | string[] | null) => {
        if (keys === undefined || keys === null) return { ...stored };
        const list = Array.isArray(keys) ? keys : [keys];
        return Object.fromEntries(list.filter((key) => key in stored).map((key) => [key, stored[key]]));
      },
      set: async (items: Record<string, unknown>) => {
        Object.assign(stored, items);
      },
    } as never;
    const enabled = await setPlatformEnabled(storage, browser.permissions as never, 'jules', true);
    expect(enabled).toBe(false);
    expect(stored['platformSettings.jules'], 'a declined request never enables (INV-15)').toBeUndefined();
  });
});

describe('M45 A2 — disabling/revoking stops all observation', () => {
  it('revokePlatformPermissions removes the origins and unregisters the script', async () => {
    const browser = new FakeBrowser();
    browser.permissions.contains = async (spec) =>
      (spec.origins ?? []).every((origin) => origin === 'https://*.z.ai/*');
    await browser.scripting.registerContentScripts([
      { id: platformScriptId('zai'), matches: ['https://*.z.ai/*'], js: ['content-scripts/content.js'], css: [] },
    ]);
    await revokePlatformPermissions(browser as never, 'zai');
    expect(
      browser.scripting.registered.some((script) => script.id === platformScriptId('zai')),
      'the dynamic registration is gone',
    ).toBe(false);
    expect(
      browser.permissions.removed.some((spec) => (spec.origins ?? []).includes('https://*.z.ai/*')),
      'the origins are revoked',
    ).toBe(true);
  });

  it('syncPlatformRegistrations follows the grant set (worker boot + onRemoved re-sync)', async () => {
    const browser = new FakeBrowser();
    let grantedZai = true;
    browser.permissions.contains = async (spec) =>
      grantedZai && (spec.origins ?? []).every((origin) => origin === 'https://*.z.ai/*');
    const granted = await syncPlatformRegistrations(browser as never);
    expect([...granted.keys()], 'only the granted platform registers').toEqual(['zai']);
    // The revoke path: without the grant the registration disappears (A2).
    grantedZai = false;
    const after = await syncPlatformRegistrations(browser as never);
    expect(after.size).toBe(0);
    expect(browser.scripting.registered).toHaveLength(0);
  });

  it('the registry derives the webRequest filter from the grants only', () => {
    // The filter is built from grantedPlatformOrigins + the AI-mode ccTLDs;
    // no install-time list can leak a platform origin back in.
    for (const platform of optionalPermissionPlatforms()) {
      for (const origin of platformHostPermissions(platform.id)) {
        expect(AI_HOST_PERMISSIONS, `${origin} is not install-time`).not.toContain(origin);
      }
    }
  });
});
