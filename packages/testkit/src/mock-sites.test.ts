/**
 * M26 T2 — mock agent sites: tiny local servers replicating the DOM,
 * streaming and network endpoints of the supported agent platforms, so the
 * capture tool (T1), the fixture corpus (A1) and the background-worker
 * tests (T3) run against a live local server instead of vendor sites.
 * `docs/milestones/M26.md`
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M26 A1** — "Each supported platform has >= 5 state fixtures and
 *   tests…" — the mock sites are the deterministic source those fixtures
 *   are captured from, so the platform × state matrix must be complete.
 */
import { afterAll, describe, expect, it } from 'vitest';
import {
  buildMockPage,
  listMockPlatforms,
  listMockStates,
  MOCK_ZIP_HOST,
  startMockAgentSites,
  ZIP_BYTES,
} from './mock-sites';

const sites = await startMockAgentSites({ port: 0 });
const base = sites.url;

afterAll(() => {
  sites.close();
});

describe('M26 T2 — the mock agent site matrix is complete and deterministic', () => {
  it('exposes every supported platform with the eight canonical states', () => {
    // The matrix grows with the adapter waves (M36 port, M41 wave 1, M42
    // wave 2); the fixture manifest mirrors it platform-for-platform.
    expect(listMockPlatforms().sort()).toEqual(
      [
        'chatgpt',
        'claude',
        'deepseek',
        'gemini',
        'google',
        'google-fr',
        'grok',
        'microsoft-copilot',
        'mistral',
        'perplexity',
        'qwen',
        'zai',
      ].sort(),
    );
    expect(listMockStates()).toEqual([
      'idle',
      'working',
      'needs_attention',
      'completed_button_zip',
      'completed_direct_zip',
      'error',
      'login',
      'limit',
    ]);
  });

  it('every platform × state page declares its status and serves deterministically', () => {
    for (const platform of listMockPlatforms()) {
      for (const state of listMockStates()) {
        const page = buildMockPage(platform, state);
        // error/login/limit are needs_attention kinds (ADR 0010), matching
        // the fixture manifest the extractor tests assert against.
        const declared =
          state.startsWith('completed')
            ? 'completed'
            : state === 'error' || state === 'login' || state === 'limit'
              ? 'needs_attention'
              : state;
        expect(page.declaredStatus, `${platform}/${state}`).toBe(declared);
        const again = buildMockPage(platform, state);
        expect(again.html).toBe(page.html);
        expect(page.html).not.toContain('<script');
      }
    }
  });

  it('working pages carry the live agent step label the extractor surfaces in snippets', () => {
    const page = buildMockPage('zai', 'working');
    expect(page.html).toContain('data-slot="agent-thinking-label"');
    expect(page.html).toContain('Running tests');
  });

  it('completed_direct_zip pages point at a canonical direct-download URL on the mock host', () => {
    for (const platform of listMockPlatforms()) {
      const page = buildMockPage(platform, 'completed_direct_zip');
      expect(page.html).toContain(`https://${MOCK_ZIP_HOST}/api/`);
      expect(page.declaredZipUrl).toMatch(/^https:\/\/[^/]+\/api\/.+\.zip$/);
    }
  });
});

describe('M26 T2 — the local server replicates DOM, download and streaming endpoints', () => {
  it('serves every platform × state page over HTTP', async () => {
    for (const platform of listMockPlatforms()) {
      for (const state of listMockStates()) {
        const res = await fetch(`${base}/${platform}/${state}`);
        expect(res.status, `${platform}/${state}`).toBe(200);
        const html = await res.text();
        expect(html).toContain('<!doctype html>');
      }
    }
  });

  it('serves a real PKZIP payload on the download endpoint', async () => {
    const res = await fetch(`${base}/zip/report.zip`);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toBe('application/zip');
    const bytes = new Uint8Array(await res.arrayBuffer());
    expect(bytes.length).toBe(ZIP_BYTES.length);
    expect(bytes[0]).toBe(0x50); // 'P'
    expect(bytes[1]).toBe(0x4b); // 'K'
  });

  it('streams the AI generation endpoint in chunks', async () => {
    const res = await fetch(`${base}/stream/zai`);
    expect(res.status).toBe(200);
    const body = await res.text();
    expect(body.split('\n').length).toBeGreaterThan(1);
    expect(body).toContain('data:');
  });
});
