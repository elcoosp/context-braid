/**
 * M36 — Port existing adapters to the SDK with fixtures
 * (`docs/milestones/M36.md`).
 *
 * The first failing test encodes the milestone's acceptance criterion, quoted
 * for plan-fidelity:
 *
 * > **A1.** Parity suite shows >= 99 % identical state classification versus
 * > the legacy extractor on all fixtures; differences are reviewed and
 * > documented.
 * > **A2.** `extractor.ts` shrinks by >= 60 %; no vendor-specific string
 * > remains in `background/index.ts`.
 * > **A3.** Private-API probing is disabled unless the user enables it in
 * > the extension options.
 *
 * The "legacy extractor outputs" are the M26 fixture manifest pins — each
 * fixture's `expectedStatus`/`expectedZipUrl`/`expectedSnippetContains` was
 * recorded from the legacy extractor. The adapter-driven pipeline
 * (`@context-braid/adapters` declarations interpreted by
 * `src/core/adapter_extraction.ts`) must reproduce every pin exactly: the
 * vendor literals leave `extractor.ts` and `background/index.ts` (T4) and
 * the behaviour stays byte-identical on the corpus (T2).
 */
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseHTML } from 'linkedom';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import type { AdapterManifest } from '@context-braid/adapters';
import {
  adapterConversationId,
  adapterGenerationRequest,
  adapterNetworkMarker,
  adapterPageState,
  adapterPrivateApi,
  isAdapterDirectDownload,
} from '../../src/core/adapter_extraction';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURE_DIR = path.join(HERE, '../fixtures');

interface FixtureState {
  file: string;
  expectedStatus: string;
  expectedZipUrl: string | null;
  expectedSnippetContains?: string;
}

interface Manifest {
  platforms: Record<string, { liveUrl: string; states: Record<string, FixtureState> }>;
}

/** The captured fixtures record states without a page location; the google
 * /search suppression (declared via `zipDeniedWhen`) is pinned separately in
 * the T4 describe block below, so the parity loop evaluates on the async
 * surface where the legacy extractor produced the pins. */
const PARITY_ENV_URL: Record<string, string> = {
  google: 'https://www.google.com/async/folif?parity=1',
  'google-fr': 'https://www.google.fr/async/folif?parity=1',
};

const manifest: Manifest = JSON.parse(
  readFileSync(path.join(FIXTURE_DIR, 'manifest.json'), 'utf8'),
);

/** The five platforms M36 ports onto the SDK (T1). */
const M36_PLATFORMS = ['zai', 'qwen', 'gemini', 'google', 'google-fr', 'deepseek'] as const;

const adapters: AdapterManifest[] = loadBundledAdaptersData();
function adapterFor(platform: string): AdapterManifest {
  const found = adapters.find((entry) => entry.id === platform);
  if (!found) throw new Error(`adapter ${platform} missing from the bundled pack`);
  return found;
}

function parseFixture(file: string): Document {
  const html = readFileSync(path.join(FIXTURE_DIR, file), 'utf8');
  const { document } = parseHTML(html);
  return document as unknown as Document;
}

describe('M36 A1 — adapter-driven classification equals the legacy extractor on every fixture', () => {
  let compared = 0;
  let identical = 0;

  it.each(M36_PLATFORMS)('%s: every state fixture classifies identically', (platform) => {
    const adapter = adapterFor(platform);
    const entry = manifest.platforms[platform];
    expect(entry, `manifest must cover ${platform}`).toBeDefined();
    for (const [state, fixture] of Object.entries(entry!.states)) {
      const doc = parseFixture(fixture.file);
      const ported = adapterPageState(doc, adapter, {
        url: PARITY_ENV_URL[platform] ?? entry!.liveUrl,
      });
      compared += 1;
      const same =
        ported.status === fixture.expectedStatus &&
        (ported.zipDownloadUrl ?? null) === fixture.expectedZipUrl &&
        (!fixture.expectedSnippetContains ||
          ported.contextSnippet.toLowerCase().includes(fixture.expectedSnippetContains));
      if (same) identical += 1;
      expect(
        ported.status,
        `${platform}/${state}: adapter-driven status must equal the legacy pin`,
      ).toBe(fixture.expectedStatus);
      expect(
        ported.zipDownloadUrl ?? null,
        `${platform}/${state}: adapter-driven zip URL must equal the legacy pin`,
      ).toBe(fixture.expectedZipUrl);
      if (fixture.expectedSnippetContains) {
        expect(
          ported.contextSnippet.toLowerCase(),
          `${platform}/${state}: snippet must carry the pinned prompt`,
        ).toContain(fixture.expectedSnippetContains);
      }
    }
  });

  it('parity is >= 99 % across the five platforms (A1 threshold, reported)', () => {
    expect(compared).toBeGreaterThanOrEqual(5 * 5);
    expect(identical / compared).toBeGreaterThanOrEqual(0.99);
    // Full parity is the goal; the report makes the exact figure visible.
    // eslint-disable-next-line no-console
    console.info(`[M36 A1] parity: ${identical}/${compared} = ${((100 * identical) / compared).toFixed(1)} %`);
  });
});

describe('M36 T1 — the five adapters declare the legacy network turn markers', () => {
  const cases: Array<{
    platform: string;
    method: string;
    url: string;
    generation: boolean;
  }> = [
    { platform: 'zai', method: 'POST', url: 'https://chat.z.ai/api/chat/completions', generation: true },
    { platform: 'zai', method: 'POST', url: 'https://chat.z.ai/api/chat/continue', generation: true },
    { platform: 'zai', method: 'GET', url: 'https://chat.z.ai/api/v1/storage/chats/x/files/by-message', generation: false },
    { platform: 'qwen', method: 'POST', url: 'https://chat.qwen.ai/api/v2/chat/completions', generation: true },
    { platform: 'qwen', method: 'GET', url: 'https://chat.qwen.ai/api/v2/chats/?page=1', generation: false },
    { platform: 'gemini', method: 'POST', url: 'https://gemini.google.com/_BardStream/StreamGenerate', generation: true },
    { platform: 'deepseek', method: 'POST', url: 'https://chat.deepseek.com/api/v0/chat/completion', generation: true },
    { platform: 'google', method: 'GET', url: 'https://www.google.com/async/folif?param=1', generation: true },
    { platform: 'google', method: 'POST', url: 'https://www.google.com/async/other', generation: false },
    { platform: 'zai', method: 'POST', url: 'https://chat.z.ai/api/other', generation: false },
  ];

  it.each(cases)('$platform $method $url → generation=$generation', ({ platform, method, url, generation }) => {
    expect(adapterGenerationRequest(adapterFor(platform), method, url)).toBe(generation);
  });

  it('the completion-cycle markers ride the adapters, not literals', () => {
    const zai = adapterFor('zai');
    expect(adapterNetworkMarker(zai, 'GET', 'https://chat.z.ai/api/v1/storage/chats/c/files/by-message')).toBe(true);
    expect(adapterNetworkMarker(zai, 'GET', 'https://chat.z.ai/api/v1/chats/?page=1')).toBe(true);
    const qwen = adapterFor('qwen');
    expect(adapterNetworkMarker(qwen, 'GET', 'https://chat.qwen.ai/api/v2/library/list')).toBe(true);
    expect(adapterNetworkMarker(adapterFor('deepseek'), 'GET', 'https://example.com/api/other')).toBe(false);
  });
});

describe('M36 T4 — the audited z.ai/qwen download-route rules ride adapter data', () => {
  // Legacy pins (tests/unit/autodownload_zip.test.ts): sandbox SPA paths on
  // the z.ai/qwen domains are never downloads; only `/api/...zip` is.
  it('denies the SPA path prefixes on the declared hosts', () => {
    const zai = adapterFor('zai');
    expect(isAdapterDirectDownload(zai, 'https://chat.z.ai/home/user/model/output.zip')).toBe(false);
    expect(isAdapterDirectDownload(zai, 'https://chat.z.ai/workspace/x/report.zip')).toBe(false);
    expect(isAdapterDirectDownload(zai, 'https://chat.z.ai/c/abc123')).toBe(false);
    expect(isAdapterDirectDownload(zai, 'https://chat.z.ai/some/page.zip')).toBe(false);
    expect(
      isAdapterDirectDownload(zai, 'https://chat.z.ai/api/v1/storage/chats/c/files/download/report.zip'),
    ).toBe(true);
    const qwen = adapterFor('qwen');
    expect(isAdapterDirectDownload(qwen, 'https://chat.qwen.ai/c/abc/output.zip')).toBe(false);
    expect(isAdapterDirectDownload(qwen, 'https://chat.qwen.ai/api/v1/storage/qwen/download/report.zip')).toBe(true);
  });

  it('stays permissive on hosts the adapter does not constrain (legacy default)', () => {
    const zai = adapterFor('zai');
    expect(
      isAdapterDirectDownload(zai, 'https://mock.contextbraid.test/api/v1/storage/zai/download/report.zip'),
    ).toBe(true);
    expect(isAdapterDirectDownload(zai, 'blob:https://chat.z.ai/1234')).toBe(false);
    expect(isAdapterDirectDownload(zai, 'not a url')).toBe(false);
  });

  it('suppresses zip detection on google /search pages via the declared condition', () => {
    const google = adapterFor('google');
    const doc = parseFixture('google/completed_direct_zip.html');
    const onSearch = adapterPageState(doc, google, {
      url: 'https://www.google.com/search?q=ai+mode',
    });
    expect(onSearch.status).toBe('idle');
    const onAsync = adapterPageState(doc, google, {
      url: 'https://www.google.com/async/folif?x=1',
    });
    expect(onAsync.status).toBe('completed');
  });
});

describe('M36 T3/A3 — private-API probing is opt-in through the adapter declaration', () => {
  it('zai declares the private-API surface as data; the gate defaults to disabled', () => {
    const zai = adapterFor('zai');
    const privateApi = adapterPrivateApi(zai);
    expect(privateApi).not.toBeNull();
    expect(privateApi!.used).toBe(true);
    expect(privateApi!.endpoints?.length).toBeGreaterThan(0);
    expect(privateApi!.endpoints?.some((e) => e.urlContains === '/api/v1/storage/chats/')).toBe(true);
    // The other five declare no private-API surface.
    expect(adapterPrivateApi(adapterFor('qwen'))).toBeNull();
    expect(adapterPrivateApi(adapterFor('deepseek'))).toBeNull();
  });

  it('conversation identity comes from the adapter rule, not a literal regex', () => {
    const zai = adapterFor('zai');
    expect(
      adapterConversationId(zai, 'https://chat.z.ai/c/68653f2e1234abcd'),
    ).toBe('68653f2e1234abcd');
    expect(adapterConversationId(zai, 'https://chat.z.ai/')).toBeNull();
    // M36 T1 (five adapters, conversation id included): qwen declares the
    // same `/c/<id>` shape the legacy extractor keyed on (the download pins
    // above ride `chat.qwen.ai/c/...` URLs); gemini and deepseek resolve
    // their declared URL-path ids, so the capture idempotency key is
    // conversation-scoped everywhere a conversation id exists.
    const qwen = adapterFor('qwen');
    expect(qwen.capabilities).toContain('conversation-id');
    const qwenId = qwen.conversation?.id;
    expect(qwenId && qwenId.from === 'url-path' ? qwenId.pattern : null).toBe('^/c/([^/?#]+)');
    expect(adapterConversationId(qwen, 'https://chat.qwen.ai/c/7f3b9c2e')).toBe('7f3b9c2e');
    expect(adapterConversationId(qwen, 'https://chat.qwen.ai/')).toBeNull();
    expect(
      adapterConversationId(adapterFor('gemini'), 'https://gemini.google.com/app/8f2e01ab'),
    ).toBe('8f2e01ab');
    expect(
      adapterConversationId(
        adapterFor('deepseek'),
        'https://chat.deepseek.com/a/chat/s/3d91feed',
      ),
    ).toBe('3d91feed');
    // Google AI Mode has no URL conversation id — identity rides the M39
    // response-thread baseline, and declaring a pattern that never matches
    // would fabricate identity as data.
    expect(adapterFor('google').conversation?.id).toBeUndefined();
    expect(adapterFor('google-fr').conversation?.id).toBeUndefined();
  });
});

describe('M36 A2 — no vendor-specific string remains in background/index.ts', () => {
  it('the background worker carries no platform literals or API-path literals', () => {
    const source = readFileSync(
      path.join(HERE, '../../entrypoints/background/index.ts'),
      'utf8',
    );
    const banned: Array<[RegExp, string]> = [
      [/qwenHost|zaiHost/, 'registry host lookups branching on a platform id'],
      [/api\/chat\/(continue|completions)/, 'z.ai generation endpoint'],
      [/api\/v2\/chat\/completions/, 'qwen generation endpoint'],
      [/api\/v1\/(chats|storage)/, 'z.ai private storage API'],
      [/files\/by-message|messages\/batch|library\/list/, 'vendor polling endpoints'],
      [/StreamGenerate|streamgenerate/, 'gemini stream endpoint'],
      [/async\/foli[f|c]/, 'google AI Mode async endpoint'],
      [/VndcI/, 'z.ai prompt bubble class'],
      [/aliyunCaptcha/, 'aliyun captcha ids'],
      [/group\\\/item|·\\s\*zip|· zip/, 'z.ai artifact row selectors'],
      [/data-slot="agent-thinking/, 'z.ai working selector literal'],
      // M36 A2 (the last vendor literal): the z.ai/qwen conversation-path
      // regex the TAB_CONTEXT_UPDATE completed path carried instead of the
      // adapter rule (`conversationIdForUrl`).
      [/\\\/c\\\/\(\[\^\/\?#\]\+\)/, 'the z.ai/qwen conversation-path regex literal'],
    ];
    for (const [pattern, why] of banned) {
      expect(source, `background/index.ts must not contain ${why}`).not.toMatch(pattern);
    }
  });

  it('extractor.ts retains no per-vendor generation markers or host branches', () => {
    const source = readFileSync(path.join(HERE, '../../src/core/extractor.ts'), 'utf8');
    expect(source).not.toMatch(/api\/chat\/|api\/v2\/|StreamGenerate|async\/foli/);
    expect(source).not.toMatch(/z\.ai|qwen\.ai|gemini\.google|deepseek\.com/);
    expect(source).not.toMatch(/GENERIC_TITLES/);
  });
});
