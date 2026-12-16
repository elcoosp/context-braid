/**
 * M122 — Locale wave 1 (`docs/milestones/M122.md`).
 *
 * The first failing tests encode the milestone's acceptance criteria,
 * quoted for plan-fidelity:
 *
 * > **A1.** All catalogs complete (CI); layout checks pass with long
 * > strings (German/Russian) and CJK.
 * > **T1.** Correct locale resolution using `Locale.preferredLanguages` and
 * > script subtags; add Traditional Chinese separately.
 * > **A2.** Language can be overridden independently of the system language.
 *
 * The zh pins guard the "why this matters" line: "Locale detection collapses
 * every `zh*` to Simplified Chinese … so Traditional Chinese users get the
 * wrong script." The resolution vectors mirror `scripts/i18n/check.test.mjs`
 * (M122 block) and `crates/braid-platform/tests/locale_resolution.rs` so all
 * three resolvers stay behaviour-identical.
 */
import { describe, expect, it } from 'vitest';
import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SUPPORTED_UI_LOCALES,
  UI_LOCALE_STORAGE_KEY,
  loadUiCatalog,
  loadUiLocale,
  resolveUiLocale,
  saveUiLocale,
  webextDirFor,
} from '../../src/core/ui_locale';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const LOCALES_DIR = path.join(HERE, '../../public/_locales');

const RESOLUTION_VECTORS: Array<[string, string]> = [
  ['de', 'de'], ['en', 'en'], ['es', 'es'], ['fr', 'fr'], ['ja', 'ja'],
  ['ko', 'ko'], ['zh-CN', 'zh-CN'], ['zh_TW', 'zh-TW'], ['IT', 'it'],
  ['zh-TW', 'zh-TW'], ['zh_Hant', 'zh-TW'], ['zh-Hant-TW', 'zh-TW'],
  ['zh-HK', 'zh-TW'], ['zh-MO', 'zh-TW'], ['zh-Hans', 'zh-CN'],
  ['zh-Hans-CN', 'zh-CN'], ['zh-SG', 'zh-CN'], ['zh-MY', 'zh-CN'],
  ['zh', 'zh-CN'], ['pt-BR', 'pt-BR'], ['pt_BR', 'pt-BR'], ['pt', 'pt-BR'],
  ['pt-PT', 'pt-BR'], ['it-IT', 'it'], ['nl-NL', 'nl'], ['pl-PL', 'pl'],
  ['ru-RU', 'ru'], ['tr-TR', 'tr'], ['fr-CA', 'fr'], ['nn-NO', 'en'], ['', 'en'],
];

describe('M122 T1 — script-subtag locale resolution', () => {
  it('resolves Traditional Chinese separately from Simplified Chinese', () => {
    for (const [tag, expected] of RESOLUTION_VECTORS) {
      expect(resolveUiLocale(tag)).toBe(expected);
    }
  });

  it('maps canonical locales to the WebExtension directory codes', () => {
    expect(webextDirFor('zh-TW')).toBe('zh_TW');
    expect(webextDirFor('pt-BR')).toBe('pt_BR');
    expect(webextDirFor('en')).toBe('en');
  });
});

describe('M122 A1 — all catalogs complete', () => {
  it('ships the wave-1 locales alongside the original seven', () => {
    const dirs = readdirSync(LOCALES_DIR).sort();
    const canonical = SUPPORTED_UI_LOCALES.map((loc) => webextDirFor(loc)).sort();
    expect(dirs).toEqual(canonical);
    for (const added of ['it', 'nl', 'pl', 'pt_BR', 'ru', 'tr', 'zh_TW']) {
      expect(dirs).toContain(added);
    }
  });

  it('has every locale carrying the full en key set with non-empty messages', () => {
    const en = JSON.parse(readFileSync(path.join(LOCALES_DIR, 'en/messages.json'), 'utf8')) as Record<string, { message: string }>;
    for (const locale of SUPPORTED_UI_LOCALES) {
      const catalog = JSON.parse(
        readFileSync(path.join(LOCALES_DIR, `${webextDirFor(locale)}/messages.json`), 'utf8'),
      ) as Record<string, { message: string }>;
      for (const [key, entry] of Object.entries(en)) {
        const translated = catalog[key];
        if (!translated || typeof translated.message !== 'string') {
          throw new Error(`${locale}/${key}: missing or non-string message`);
        }
        expect(translated.message.trim().length, `${locale}/${key}`).toBeGreaterThan(0);
        // Placeholder parity: every $NAME$ of the English string survives.
        const expected = [...entry.message.matchAll(/\$([A-Za-z0-9_]+)\$/g)].map((m) => m[1]).sort();
        const got = [...translated.message.matchAll(/\$([A-Za-z0-9_]+)\$/g)].map((m) => m[1]).sort();
        expect(got, `${locale}/${key} placeholders`).toEqual(expected);
      }
    }
  });
});

describe('M122 A2 — language override independent of the system language', () => {
  it('persists the override and reports it back (empty string = system)', async () => {
    const backend = new Map<string, unknown>();
    const storage = {
      get: async (keys?: string | string[] | null) => ({ [String(keys)]: backend.get(String(keys)) }),
      set: async (items: Record<string, unknown>) => {
        for (const [key, value] of Object.entries(items)) backend.set(key, value);
      },
    };
    expect(await loadUiLocale(storage)).toBe('');
    await saveUiLocale(storage, 'tr');
    expect(await loadUiLocale(storage)).toBe('tr');
    await saveUiLocale(storage, 'zh-TW');
    expect(await loadUiLocale(storage)).toBe('zh-TW');
    await saveUiLocale(storage, '');
    expect(await loadUiLocale(storage)).toBe('');
    expect(backend.has(UI_LOCALE_STORAGE_KEY)).toBe(true);
  });

  it('resolves messages from the override catalog, not the browser locale', async () => {
    const storage = {
      get: async (keys?: string | string[] | null) => ({ [String(keys)]: 'tr' }),
      set: async () => undefined,
    };
    const fetchJson = async (url: string) => {
      expect(url).toBe('/_locales/tr/messages.json');
      return { popupTabWorking: { message: 'Çalışıyor' } };
    };
    const systemMessage = (key: string) => (key === 'popupTabWorking' ? 'Working' : 'Idle');
    const catalog = await loadUiCatalog(storage, { fetchJson, systemMessage });
    expect(catalog.get('popupTabWorking')).toBe('Çalışıyor');
    // Keys missing from the fetched catalog degrade to the system message.
    expect(catalog.get('popupTabIdle')).toBe('Idle');
  });

  it('without an override, messages come from the browser-resolved locale', async () => {
    const storage = {
      get: async (keys?: string | string[] | null) => ({ [String(keys)]: undefined }),
      set: async () => undefined,
    };
    const fetchJson = async () => {
      throw new Error('no override means no catalog fetch');
    };
    const catalog = await loadUiCatalog(storage, { fetchJson, systemMessage: () => 'Idle' });
    expect(catalog.get('popupTabIdle')).toBe('Idle');
  });

  it('a failed override fetch degrades to the system messages (INV-15)', async () => {
    const storage = {
      get: async (keys?: string | string[] | null) => ({ [String(keys)]: 'ru' }),
      set: async () => undefined,
    };
    const catalog = await loadUiCatalog(storage, {
      fetchJson: async () => {
        throw new Error('offline');
      },
      systemMessage: () => 'Idle',
    });
    expect(catalog.get('popupTabIdle')).toBe('Idle');
  });
});
