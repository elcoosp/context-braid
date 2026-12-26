/**
 * M122 — Locale wave 1 (`docs/milestones/M122.md`): the extension UI-locale
 * seam. T1 fixes script-subtag resolution so Traditional Chinese reaches the
 * `zh_TW` catalog (the audited bug: "locale detection collapses every `zh*`
 * to Simplified Chinese, so Traditional Chinese users get the wrong
 * script"). A2 lets the language be overridden independently of the browser
 * language: the options page persists a choice under `uiLocale` in
 * `storage.local`, and `loadUiCatalog` resolves messages from that locale's
 * `_locales` bundle — falling back to the browser-resolved messages when no
 * override is set or the bundle cannot be fetched (INV-15: honest state, no
 * silent guessing).
 *
 * The resolution rule table mirrors `scripts/i18n/lib.mjs`
 * (`resolveCatalogLocale`), `crates/braid-platform/src/locale.rs` and
 * `packages/raycast/src/i18n.ts`; the identical vector tables in
 * `tests/unit/m122_locales.test.ts`, `scripts/i18n/check.test.mjs`,
 * `crates/braid-platform/tests/locale_resolution.rs` and
 * `packages/raycast/src/i18n.test.ts` pin all four.
 */

/** `storage.local` key holding the override ('' = follow the browser). */
export const UI_LOCALE_STORAGE_KEY = 'uiLocale';

/** The canonical catalog locales (AGENTS.md §5 — 14 since M122 wave 1). */
export const SUPPORTED_UI_LOCALES = [
  'de',
  'en',
  'es',
  'fr',
  'it',
  'ja',
  'ko',
  'nl',
  'pl',
  'pt-BR',
  'ru',
  'tr',
  'zh-CN',
  'zh-TW',
] as const;

/** Maps a canonical locale to its WebExtension directory code (`zh-TW` → `zh_TW`). */
export function webextDirFor(locale: string): string {
  return locale.replaceAll('-', '_');
}

/** The rule table; `null` marks the final unknown-tag fallback. */
function resolveTagged(tag: string): string | null {
  const norm = tag.trim().replaceAll('_', '-').toLowerCase();
  if (norm === '') return 'en';
  for (const locale of SUPPORTED_UI_LOCALES) {
    if (norm === locale.toLowerCase()) return locale;
  }
  const subtags = norm.split('-');
  if (subtags[0] === 'zh') {
    // T1: script subtags separate Traditional Chinese from Simplified.
    if (subtags.includes('hant') || subtags.includes('tw') || subtags.includes('hk') || subtags.includes('mo')) {
      return 'zh-TW';
    }
    // Bare `zh` and every other region/script keep the Simplified catalog.
    return 'zh-CN';
  }
  if (subtags[0] === 'pt') return 'pt-BR';
  for (const locale of SUPPORTED_UI_LOCALES) {
    if (locale.split('-')[0] === subtags[0]) return locale;
  }
  return null;
}

/**
 * Resolves a raw locale tag to a catalog locale (M122 T1); the optional
 * override is resolved through the same rules and wins over the system tag
 * (A2) — an unresolvable override is ignored so a typo cannot blank the UI.
 */
export function resolveUiLocale(tag: string, override = ''): string {
  const chosen = override.trim();
  if (chosen !== '') {
    const forced = resolveTagged(chosen);
    if (forced !== null) return forced;
  }
  return resolveTagged(tag) ?? 'en';
}

/**
 * Loads the stored override ('' when unset or malformed). Never throws: a
 * rejected storage read resolves to "follow the browser".
 */
export async function loadUiLocale(storage: {
  get: (keys?: string | string[] | null) => Promise<Record<string, unknown>>;
}): Promise<string> {
  try {
    const stored = await storage.get(UI_LOCALE_STORAGE_KEY);
    const raw = stored[UI_LOCALE_STORAGE_KEY];
    return typeof raw === 'string' ? raw : '';
  } catch {
    return '';
  }
}

/**
 * Persists the override ('' clears it back to the browser language).
 */
export async function saveUiLocale(
  storage: { set: (items: Record<string, unknown>) => Promise<void> },
  locale: string,
): Promise<void> {
  await storage.set({ [UI_LOCALE_STORAGE_KEY]: locale });
}

/** The outcome one language-switch renders (M129 round 2, U-009): the
 * choice applies immediately — the page re-renders from the stored
 * catalog — or the select reverts to what is actually stored, because a
 * save that did not take must not present the chosen locale as applied
 * (INV-15 honest state). */
export interface LocaleSwitchOutcome {
  /** True when the stored override now equals the choice. */
  applied: boolean;
  /** The value the select shows after the outcome. */
  selectValue: string;
}

/** Decides the language-switch outcome from the chosen value and the
 * override actually stored after the save (`storedAfterSave` comes from
 * re-reading storage, so a failed save compares against the old value). */
export function localeSwitchOutcome(chosen: string, storedAfterSave: string): LocaleSwitchOutcome {
  return chosen === storedAfterSave
    ? { applied: true, selectValue: chosen }
    : { applied: false, selectValue: storedAfterSave };
}

/** The override-aware message surface the popup and options pages render with. */
export interface UiCatalog {
  /** The message for `key`: the override catalog first, then the
   * browser-resolved message, then the key itself (never empty). */
  get(key: string): string;
}

function isMessageMap(value: unknown): value is Record<string, { message?: string }> {
  if (typeof value !== 'object' || value === null) return false;
  return Object.values(value as Record<string, unknown>).every(
    (entry) => typeof entry === 'object' && entry !== null,
  );
}

/**
 * Builds the UI catalog: with an override the locale's `_locales` bundle is
 * fetched and wins; without one (or when the fetch fails) the browser keeps
 * resolving messages — the degrade path is explicit, never a blank UI.
 */
export async function loadUiCatalog(
  storage: { get: (keys?: string | string[] | null) => Promise<Record<string, unknown>> },
  options: {
    fetchJson?: (url: string) => Promise<unknown>;
    systemMessage: (key: string) => string;
  },
): Promise<UiCatalog> {
  const systemBacked: UiCatalog = {
    get: (key) => options.systemMessage(key) || key,
  };
  const override = await loadUiLocale(storage);
  if (override === '') {
    return systemBacked;
  }
  try {
    const fetchJson = options.fetchJson ?? ((url: string) => fetch(url).then((res) => res.json()));
    const fetched = await fetchJson(`/_locales/${webextDirFor(override)}/messages.json`);
    if (!isMessageMap(fetched)) {
      return systemBacked;
    }
    return {
      get: (key) => {
        const message = fetched[key]?.message;
        return (typeof message === 'string' && message !== '' ? message : undefined) ?? systemBacked.get(key);
      },
    };
  } catch {
    return systemBacked;
  }
}
