import { describe, expect, it } from 'vitest';
import type { AdapterManifest } from './types.ts';
import { adapterHostSuffixes, compileMatchPattern, urlMatchesAdapter, urlMatchesAdapterHost } from './match.ts';

/**
 * M34 T1/T3 helper — the adapter URL matcher the runtime uses to decide
 * whether an adapter pack is injected on a URL ("the runtime and adapter
 * pack are injected only on matched URLs; unload on navigation away",
 * `docs/milestones/M34.md` T3) and whether it stays active after SPA
 * navigation (path rules).
 */
function adapter(partial: Partial<AdapterManifest>): AdapterManifest {
  return {
    format: 'context-braid/adapter',
    formatVersion: 1,
    id: 'test',
    name: 'Test',
    urls: [{ match: 'https://*.z.ai/*' }],
    capabilities: [],
    signals: [],
    artifacts: { allowedDownloadHosts: [] },
    health: { checks: [] },
    i18n: { displayName: 'Test' },
    ...partial,
  };
}

describe('compileMatchPattern (M34 T3 lazy loading)', () => {
  it('matches the bare host and every subdomain for a `*.` host pattern', () => {
    const pattern = compileMatchPattern('https://*.z.ai/*');
    expect(pattern.scheme).toBe('https');
    expect(pattern.matchesHost('z.ai')).toBe(true);
    expect(pattern.matchesHost('chat.z.ai')).toBe(true);
    expect(pattern.matchesHost('deep.chat.z.ai')).toBe(true);
  });

  it('never matches look-alike hosts (M35 A2 pre-cursor, H-044 semantics)', () => {
    const pattern = compileMatchPattern('https://*.z.ai/*');
    expect(pattern.matchesHost('buzz.ai')).toBe(false);
    expect(pattern.matchesHost('notz.ai')).toBe(false);
    expect(pattern.matchesHost('z.ai.evil.com')).toBe(false);
  });

  it('matches exact hosts without a wildcard', () => {
    const pattern = compileMatchPattern('https://www.google.com/*');
    expect(pattern.matchesHost('www.google.com')).toBe(true);
    expect(pattern.matchesHost('google.com')).toBe(false);
    expect(pattern.matchesHost('www.google.com.evil.io')).toBe(false);
  });

  it('is https-only (ADR 0010: adapters are https-only)', () => {
    const pattern = compileMatchPattern('https://*.z.ai/*');
    expect(pattern.matchesScheme('https:')).toBe(true);
    expect(pattern.matchesScheme('http:')).toBe(false);
  });

  it('narrows by path segment of the match pattern', () => {
    const pattern = compileMatchPattern('https://www.google.com/search*');
    expect(pattern.matchesPath('/search?q=test+ai&udm=50')).toBe(true);
    expect(pattern.matchesPath('/search')).toBe(true);
    expect(pattern.matchesPath('/maps')).toBe(false);
    expect(pattern.matchesPath('/')).toBe(false);
  });
});

describe('adapterHostSuffixes', () => {
  it('derives the product host suffixes from the url rules', () => {
    expect(adapterHostSuffixes(adapter({}))).toEqual(['z.ai']);
    expect(adapterHostSuffixes(adapter({ urls: [{ match: 'https://www.google.com/search*' }] }))).toEqual([
      'www.google.com',
    ]);
  });
});

describe('urlMatchesAdapterHost (T3: injection gating)', () => {
  it('matches any host-level URL of the adapter, regardless of path rules', () => {
    const zai = adapter({});
    expect(urlMatchesAdapterHost(zai, 'https://chat.z.ai/c/123')).toBe(true);
    expect(urlMatchesAdapterHost(zai, 'https://z.ai/')).toBe(true);
    expect(urlMatchesAdapterHost(zai, 'https://buzz.ai/')).toBe(false);
    expect(urlMatchesAdapterHost(zai, 'http://chat.z.ai/c/123')).toBe(false);
  });
});

describe('urlMatchesAdapter (T3: activation incl. path rules)', () => {
  it('requires the path rules to hold when present', () => {
    const zai = adapter({ urls: [{ match: 'https://*.z.ai/*', pathRules: ['^/c/[^/?#]+'] }] });
    expect(urlMatchesAdapter(zai, 'https://chat.z.ai/c/abc-123')).toBe(true);
    expect(urlMatchesAdapter(zai, 'https://chat.z.ai/')).toBe(false);
    expect(urlMatchesAdapter(zai, 'https://chat.z.ai/c/abc/extra')).toBe(false);
  });

  it('activates without path rules on any path of the matched host', () => {
    const qwen = adapter({ id: 'qwen', urls: [{ match: 'https://*.qwen.ai/*' }] });
    expect(urlMatchesAdapter(qwen, 'https://chat.qwen.ai/some/where')).toBe(true);
  });

  it('rejects malformed URLs instead of throwing', () => {
    expect(urlMatchesAdapter(adapter({}), 'not-a-url')).toBe(false);
  });
});
