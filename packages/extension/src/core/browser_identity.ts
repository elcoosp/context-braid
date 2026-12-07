/**
 * M46 T1 (`docs/milestones/M46.md`): browser identity and profile
 * awareness for the extension.
 *
 * - Brand detection consults the generated registry (`BROWSERS`) with the
 *   same precedence the daemon-side matcher pins: specific fork brands
 *   (`navigator.userAgentData.brands`) win over the generic `Chromium`
 *   brand, then UA tokens (`Edg/`, `OPR/`, `Vivaldi`, ...), then the WXT
 *   build target (`firefox`); the legacy `chrome` default is the floor
 *   (A2: Arc/Vivaldi/Opera tabs are labelled correctly).
 * - The per-profile `profile_id` is a random UUID persisted in
 *   `storage.local` (profile-scoped by the browser itself, T1) — it rides
 *   every `sync_tabs` / `notify_tab_focused` message so the daemon keys
 *   sessions per `(browser, profile)` and scopes pushed commands (A1/A3).
 * - `ownsDaemonCommand` mirrors the §7/M46 routing so a command for
 *   another browser or profile is dropped client-side too (defense in
 *   depth behind the daemon's H-019 + M46 scoping).
 */

import { BROWSERS, type BrowserInfo } from './registry.gen';

/** The generic platform brand every Chromium browser reports; it only
 * matches when no specific fork brand claims the tab. */
const GENERIC_CHROMIUM_BRAND = 'Chromium';

/** Evidence the detector needs; mirrors what the two entrypoints have. */
export interface BrowserEvidence {
  userAgent: string;
  brands?: ReadonlyArray<{ brand: string } | string>;
  /** The WXT build target (`import.meta.env.BROWSER`). */
  buildTarget: string;
}

function brandNames(brands: BrowserEvidence['brands']): string[] {
  return (brands ?? [])
    .map((brand) => (typeof brand === 'string' ? brand : brand?.brand ?? ''))
    .filter((brand) => brand.length > 0);
}

function entryForBrand(brand: string): BrowserInfo | undefined {
  return BROWSERS.find((entry) => entry.uaBrands.includes(brand));
}

/** The registry browser identity for the reported evidence (M46 T1). */
export function detectBrowserId(evidence: BrowserEvidence): string {
  const brands = brandNames(evidence.brands);
  if (evidence.buildTarget === 'firefox') {
    // Firefox-family forks identify through the UA token only; the plain
    // build target covers release/ESR.
    const fork = BROWSERS.find((entry) => entry.uaToken !== undefined && evidence.userAgent.includes(entry.uaToken));
    return fork?.id ?? 'firefox';
  }
  const specific = brands.filter((brand) => brand !== GENERIC_CHROMIUM_BRAND).find((brand) => entryForBrand(brand));
  if (specific) return entryForBrand(specific)!.id;
  const tokenized = BROWSERS.find(
    (entry) => entry.uaToken !== undefined && entry.uaToken.length > 0 && evidence.userAgent.includes(entry.uaToken),
  );
  if (tokenized) return tokenized.id;
  if (brands.includes(GENERIC_CHROMIUM_BRAND)) return 'chromium';
  return 'chrome';
}

const PROFILE_ID_KEY = 'profile_id';

/** Reads the persisted per-profile id (M46 T1); generates and stores a
 * random one on first run. Storage failures degrade to an in-memory id —
 * the worker never dies over a missing profile identity. */
export async function getOrCreateProfileId(storage: {
  get: (keys: string | string[] | null) => Promise<Record<string, unknown>>;
  set: (items: Record<string, unknown>) => Promise<void>;
}): Promise<string> {
  const fallback = randomProfileId();
  try {
    const stored = await storage.get(PROFILE_ID_KEY);
    const existing = stored?.[PROFILE_ID_KEY];
    if (typeof existing === 'string' && existing.length > 0) return existing;
    await storage.set({ [PROFILE_ID_KEY]: fallback });
  } catch {
    return fallback;
  }
  return fallback;
}

/** A fresh profile id (crypto when available, math fallback otherwise). */
function randomProfileId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return crypto.randomUUID();
    }
  } catch {
    // fall through to the fallback
  }
  return `profile-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
}

/** The daemon command shape pushed over the host channel (§7 + M46 T2). */
export interface DaemonCommand {
  action: string;
  profile_id?: string;
  window_id: number;
  tab_id: number;
}

/** §7 double-check (M46 A1): a pushed `browser_command` only acts when its
 * declared `(browser, profile_id)` identity matches the receiving host.
 * Payloads without an explicit profile keep the shared default profile. */
export function ownsDaemonCommand(
  msg: { browser?: unknown; profile_id?: unknown },
  commands: readonly DaemonCommand[],
  ownBrowser: string,
  ownProfile: string,
): DaemonCommand[] {
  const browser = typeof msg.browser === 'string' ? msg.browser : '';
  const profile = typeof msg.profile_id === 'string' && msg.profile_id.length > 0 ? msg.profile_id : 'default';
  const scoped =
    browser.length > 0 &&
    browser.toLowerCase() === ownBrowser.toLowerCase() &&
    profile === ownProfile;
  if (!scoped) return [];
  return [...commands];
}
