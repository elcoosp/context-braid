/**
 * Adapter URL matching (M34 T1/T3, `docs/milestones/M34.md`): compile the
 * adapter's Chrome-style match patterns plus optional path rules into
 * matchers the runtime uses to decide when the adapter pack is injected
 * ("only on matched URLs") and when it stays active after a SPA navigation.
 *
 * Semantics follow the audited extension behavior (M0 H-044): `*.host` covers
 * the bare host and any depth of subdomains, a bare host is exact, and a
 * look-alike host sharing a substring (`buzz.ai` vs `z.ai`) never matches.
 */

import type { AdapterManifest, AdapterUrlRule } from './types.ts';

interface CompiledPattern {
  scheme: string;
  matchesScheme: (scheme: string) => boolean;
  matchesHost: (host: string) => boolean;
  matchesPath: (path: string) => boolean;
}

/**
 * Bounded compile cache (INV-13): match patterns and condition regexes are
 * compiled once per pattern string, capped so a stream of distinct patterns
 * can never grow the cache without bound.
 */
const COMPILE_CACHE_CAP = 256;
const patternCache = new Map<string, CompiledPattern>();
const regexCache = new Map<string, RegExp>();

/**
 * Cached `RegExp` compile for validated patterns (M34 T1: cached compiled
 * selectors). Invalid patterns throw exactly like `new RegExp` would.
 */
export function compileCachedRegex(pattern: string): RegExp {
  const cached = regexCache.get(pattern);
  if (cached) {
    regexCache.delete(pattern);
    regexCache.set(pattern, cached);
    return cached;
  }
  const compiled = new RegExp(pattern);
  if (regexCache.size >= COMPILE_CACHE_CAP) {
    const oldest = regexCache.keys().next().value;
    if (oldest !== undefined) regexCache.delete(oldest);
  }
  regexCache.set(pattern, compiled);
  return compiled;
}

/** Escape a string for literal use inside a RegExp. */
function escapeRegex(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, String.fromCharCode(92) + '$&');
}

/**
 * Compiles one match pattern (`https://*.z.ai/*`) into scheme/host/path
 * matchers. The `*` host wildcard matches the bare host and any chain of
 * subdomains; the path segment keeps its own wildcards.
 */
export function compileMatchPattern(pattern: string): CompiledPattern {
  const cached = patternCache.get(pattern);
  if (cached) {
    patternCache.delete(pattern);
    patternCache.set(pattern, cached);
    return cached;
  }
  const compiled = compileMatchPatternUncached(pattern);
  if (patternCache.size >= COMPILE_CACHE_CAP) {
    const oldest = patternCache.keys().next().value;
    if (oldest !== undefined) patternCache.delete(oldest);
  }
  patternCache.set(pattern, compiled);
  return compiled;
}

function compileMatchPatternUncached(pattern: string): CompiledPattern {
  const schemeSeparator = pattern.indexOf('://');
  const scheme = schemeSeparator >= 0 ? pattern.slice(0, schemeSeparator) : 'https';
  const rest = schemeSeparator >= 0 ? pattern.slice(schemeSeparator + 3) : pattern;
  const slash = rest.indexOf('/');
  const hostPart = slash >= 0 ? rest.slice(0, slash) : rest;
  const pathPart = slash >= 0 ? rest.slice(slash) : '/';

  const wildcardHost = hostPart.startsWith('*.');
  const hostSuffix = wildcardHost ? hostPart.slice(2) : hostPart;
  const pathRegex = new RegExp(`^${escapeRegex(pathPart).replace(/\\\*/g, '.*')}$`);

  return {
    scheme,
    matchesScheme: (candidate: string) => candidate === `${scheme}:`,
    matchesHost: (candidate: string) => {
      const host = candidate.toLowerCase();
      if (wildcardHost) {
        // H-044 exact-host semantics: the domain itself or a true subdomain —
        // `buzz.ai` and `notz.ai` share a suffix but are not subdomains.
        return host === hostSuffix || host.endsWith(`.${hostSuffix}`);
      }
      return host === hostSuffix;
    },
    matchesPath: (candidate: string) => pathRegex.test(candidate || '/'),
  };
}

/**
 * Parses a URL-ish string tolerantly; returns `null` instead of throwing so
 * a malformed URL can never crash the content script (M34 A3).
 */
function parseUrl(url: string): URL | null {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'https:' ? parsed : null;
  } catch {
    return null;
  }
}

function ruleMatches(rule: AdapterUrlRule, parsed: URL): boolean {
  const pattern = compileMatchPattern(rule.match);
  if (!pattern.matchesScheme(parsed.protocol) || !pattern.matchesHost(parsed.hostname)) {
    return false;
  }
  for (const pathRule of rule.pathRules ?? []) {
    try {
      // Path rules narrow the match to whole paths: the authored regex must
      // consume the entire pathname (`^/c/[^/?#]+` matches `/c/abc` but not
      // `/c/abc/extra`), so a rule can never be satisfied by a prefix.
      const matched = new RegExp(pathRule).exec(parsed.pathname);
      if (!matched || matched[0] !== parsed.pathname) {
        return false;
      }
    } catch {
      return false;
    }
  }
  return pattern.matchesPath(parsed.pathname);
}

/**
 * Host-level match (T3 injection gating): true when the URL is https and its
 * host belongs to the adapter, ignoring path rules — the adapter pack is
 * injected on the whole product host, then stays light until activation.
 */
export function urlMatchesAdapterHost(adapter: AdapterManifest, url: string): boolean {
  const parsed = parseUrl(url);
  if (!parsed) return false;
  return adapter.urls.some((rule) => compileMatchPattern(rule.match).matchesHost(parsed.hostname));
}

/**
 * Full activation match (T3): host plus path rules — the runtime evaluates
 * signals only on pages the adapter actually describes (e.g. a conversation
 * page under `/c/…`), so product home pages stay near-zero cost.
 */
export function urlMatchesAdapter(adapter: AdapterManifest, url: string): boolean {
  const parsed = parseUrl(url);
  if (!parsed) return false;
  return adapter.urls.some((rule) => ruleMatches(rule, parsed));
}

/**
 * The product host suffixes an adapter claims (from its match patterns) —
 * the "own host" set the artifact URL verifier applies the adapter's SPA
 * deny prefixes and download path rules to.
 */
export function adapterHostSuffixes(adapter: AdapterManifest): string[] {
  const suffixes: string[] = [];
  for (const rule of adapter.urls) {
    const rest = rule.match.includes('://') ? rule.match.slice(rule.match.indexOf('://') + 3) : rule.match;
    const hostPart = rest.slice(0, Math.max(0, rest.indexOf('/')));
    const suffix = hostPart.startsWith('*.') ? hostPart.slice(2) : hostPart;
    if (suffix && !suffixes.includes(suffix)) {
      suffixes.push(suffix);
    }
  }
  return suffixes;
}
