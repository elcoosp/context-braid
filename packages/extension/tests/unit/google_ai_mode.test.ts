/**
 * M44 — Locale-agnostic Google AI Mode coverage (`docs/milestones/M44.md`).
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M44 T1** — "Generate an enumerated list of Google search ccTLD host
 *   patterns from the registry; request them as optional permissions …
 *   with a single 'Enable Google AI Mode in my country' prompt."
 * - **M44 T2** — "Detect Google AI Mode by `udm=50`/path markers rather
 *   than domain alone; keep `/async/` stream detection per ccTLD."
 * - **M44 T3** — "Add tests for >= 15 ccTLDs and look-alike domains."
 * - **M44 A2** — "No permission is requested for non-AI Google pages."
 *
 * The tests run against the generated registry (`registry.gen.ts`) and the
 * `google_ai_mode` consent module over the testkit browser fake — no real
 * browser needed.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import {
  FakeBrowser,
  FakeStorageBackend,
} from '@context-braid/testkit/browser-fake';
import { PLATFORMS } from '../../src/core/registry.gen';
import {
  GOOGLE_AI_MODE_SCRIPT_ID,
  STORAGE_KEY,
  disableGoogleAiMode,
  enableGoogleAiMode,
  googleAiModeOrigins,
  googlePlatform,
  isGoogleAiAsyncUrl,
  isGoogleAiModeUrl,
  shouldPromptGoogleAiMode,
  syncGoogleAiModeRegistration,
} from '../../src/core/google_ai_mode';

/** Every Google search ccTLD the registry enumerates (M44 T3: >= 15). */
const CCTLD_HOSTS = googlePlatform()?.aiMode?.additionalHosts ?? [];

describe('M44 T3 — the registry enumerates >= 15 Google search ccTLDs', () => {
  it('lists at least 15 ccTLD hosts beyond the primary google.com entry', () => {
    expect(
      CCTLD_HOSTS.length,
      `registry lists ${CCTLD_HOSTS.length} ccTLDs`,
    ).toBeGreaterThanOrEqual(15);
  });

  it('classifies udm=50 deep links on every enumerated ccTLD as AI Mode', () => {
    expect(CCTLD_HOSTS.length).toBeGreaterThanOrEqual(15);
    for (const host of CCTLD_HOSTS) {
      expect(
        isGoogleAiModeUrl(`https://www.${host}/search?q=test&udm=50`),
        `${host} udm=50 deep link is AI Mode`,
      ).toBe(true);
    }
  });

  it('classifies the /ai conversation path on every enumerated ccTLD', () => {
    for (const host of CCTLD_HOSTS) {
      expect(
        isGoogleAiModeUrl(`https://www.${host}/ai/chat/abc`),
        `${host} /ai path is AI Mode`,
      ).toBe(true);
    }
  });

  it('never classifies a plain search as AI Mode (A2: no permission for non-AI pages)', () => {
    for (const host of CCTLD_HOSTS) {
      expect(isGoogleAiModeUrl(`https://www.${host}/search?q=plain`)).toBe(
        false,
      );
    }
    expect(isGoogleAiModeUrl('https://www.google.com/')).toBe(false);
    expect(isGoogleAiModeUrl('https://www.google.com/imghp')).toBe(false);
  });

  it('rejects look-alike domains (M35 H-044 host semantics carry over)', () => {
    expect(isGoogleAiModeUrl('https://google.evil.com/search?udm=50')).toBe(
      false,
    );
    expect(isGoogleAiModeUrl('https://www.google.ca.evil.com/search?udm=50')).toBe(
      false,
    );
    expect(isGoogleAiModeUrl('https://notgoogle.ca/search?udm=50')).toBe(false);
    expect(isGoogleAiModeUrl('https://z.ai.evil.com/search?udm=50')).toBe(false);
  });

  it('keeps the /async/ stream gate per ccTLD (T2)', () => {
    expect(CCTLD_HOSTS.length).toBeGreaterThanOrEqual(15);
    expect(isGoogleAiAsyncUrl('https://www.google.ca/async/cvp?tok=1')).toBe(
      true,
    );
    expect(isGoogleAiAsyncUrl('https://www.google.co.uk/async/folif')).toBe(
      true,
    );
    // search pages are not async stream probes
    expect(isGoogleAiAsyncUrl('https://www.google.de/search?udm=50')).toBe(
      false,
    );
    expect(isGoogleAiAsyncUrl('https://google.evil.com/async/cvp')).toBe(false);
  });

  it('derives the optional permission origins from the registry (T1)', () => {
    const origins = googleAiModeOrigins();
    expect(origins.length).toBeGreaterThanOrEqual(CCTLD_HOSTS.length);
    expect(origins).toContain('https://*.google.ca/search*');
    expect(origins).toContain('https://*.google.co.uk/search*');
    expect(origins).toContain('https://*.google.de/search*');
    for (const origin of origins) {
      expect(
        origin.includes('/search*') || origin.includes('/async/') || origin.includes('/ai*'),
        `origin is scoped to AI surfaces, not the whole ccTLD: ${origin}`,
      ).toBe(true);
    }
  });
});

describe('M44 T1 — the single consent prompt flow', () => {
  let browser: FakeBrowser;
  let storage: FakeStorageBackend;

  beforeEach(() => {
    storage = new FakeStorageBackend();
    browser = new FakeBrowser({ storage });
  });

  it('requests exactly the registry origins on enable and registers the ccTLD content script', async () => {
    browser.permissions.granted = [];
    const enabled = await enableGoogleAiMode(browser);
    expect(enabled).toBe(true);
    expect(browser.permissions.calls).toHaveLength(1);
    expect(browser.permissions.calls[0]).toEqual({
      origins: googleAiModeOrigins(),
    });
    const registered = browser.scripting.registered;
    expect(registered).toHaveLength(1);
    expect(registered.at(0)?.id).toBe(GOOGLE_AI_MODE_SCRIPT_ID);
    expect(registered.at(0)?.matches).toEqual(googleAiModeOrigins());
    await expect(storage.local.get(STORAGE_KEY)).resolves.toEqual({
      [STORAGE_KEY]: true,
    });
  });

  it('disable removes the permission, unregisters the script and clears the flag', async () => {
    await enableGoogleAiMode(browser);
    await disableGoogleAiMode(browser);
    expect(browser.permissions.removed).toEqual([{ origins: googleAiModeOrigins() }]);
    expect(browser.scripting.registered).toHaveLength(0);
    await expect(storage.local.get(STORAGE_KEY)).resolves.toEqual({});
  });

  it('sync restores the registration after an MV3 worker restart when granted', async () => {
    await enableGoogleAiMode(browser);
    // Simulated service-worker restart: storage persists, in-memory does not.
    await syncGoogleAiModeRegistration(browser);
    expect(browser.scripting.registered).toHaveLength(1);
    await disableGoogleAiMode(browser);
    await syncGoogleAiModeRegistration(browser);
    expect(browser.scripting.registered).toHaveLength(0);
  });

  it('revoking the permission unregisters the script (permissions.onRemoved)', async () => {
    await enableGoogleAiMode(browser);
    expect(browser.scripting.registered).toHaveLength(1);
    await browser.permissions.emitRemoved();
    expect(browser.scripting.registered).toHaveLength(0);
    await expect(storage.local.get(STORAGE_KEY)).resolves.toEqual({});
  });

  it('prompt decision fires once per worker lifetime, only on not-enabled AI Mode pages', () => {
    const aiUrl = 'https://www.google.ca/search?q=x&udm=50';
    expect(shouldPromptGoogleAiMode(aiUrl, false, false)).toBe(true);
    expect(shouldPromptGoogleAiMode(aiUrl, false, true)).toBe(false);
    expect(shouldPromptGoogleAiMode(aiUrl, true, false)).toBe(false);
    expect(shouldPromptGoogleAiMode('https://www.google.ca/search?q=x', false, false)).toBe(false);
    expect(shouldPromptGoogleAiMode('https://www.z.ai/chat', false, false)).toBe(false);
  });
});

describe('M44 — the registry keeps the google platform wired', () => {
  it('still exposes the primary google.com search patterns as required permissions', () => {
    const google = PLATFORMS.find((platform) => platform.id === 'google');
    expect(google?.hostPermissions).toContain('https://www.google.com/search*');
    expect(google?.matchPatterns).toContain('https://www.google.com/search*');
  });
});
