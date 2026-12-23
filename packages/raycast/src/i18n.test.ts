/**
 * M122 — Locale wave 1 (`docs/milestones/M122.md`): Raycast locale
 * resolution with script subtags and the language preference override.
 *
 * The first failing tests encode the milestone's acceptance criteria,
 * quoted for plan-fidelity:
 *
 * > **T1.** Correct locale resolution using `Locale.preferredLanguages` and
 * > script subtags; add Traditional Chinese separately.
 * > **A2.** Language can be overridden independently of the system language.
 *
 * The zh pins guard the "why this matters" line: "Locale detection collapses
 * every `zh*` to Simplified Chinese … so Traditional Chinese users get the
 * wrong script." The vectors mirror `scripts/i18n/check.test.mjs` (M122
 * block), `crates/braid-platform/tests/locale_resolution.rs` and
 * `packages/extension/tests/unit/m122_locales.test.ts` so every resolver
 * stays behaviour-identical.
 */
import { describe, expect, it } from "vitest";
import { CATALOG_LOCALES, resolveLocaleFromTag } from "./i18n";

const RESOLUTION_VECTORS: Array<[string, string]> = [
  ["de", "de"],
  ["en", "en"],
  ["es", "es"],
  ["fr", "fr"],
  ["ja", "ja"],
  ["ko", "ko"],
  ["zh-CN", "zh-CN"],
  ["zh_TW", "zh-TW"],
  ["IT", "it"],
  ["zh-TW", "zh-TW"],
  ["zh_Hant", "zh-TW"],
  ["zh-Hant-TW", "zh-TW"],
  ["zh-HK", "zh-TW"],
  ["zh-MO", "zh-TW"],
  ["zh-Hans", "zh-CN"],
  ["zh-Hans-CN", "zh-CN"],
  ["zh-SG", "zh-CN"],
  ["zh-MY", "zh-CN"],
  ["zh", "zh-CN"],
  ["pt-BR", "pt-BR"],
  ["pt_BR", "pt-BR"],
  ["pt", "pt-BR"],
  ["pt-PT", "pt-BR"],
  ["it-IT", "it"],
  ["nl-NL", "nl"],
  ["pl-PL", "pl"],
  ["ru-RU", "ru"],
  ["tr-TR", "tr"],
  ["fr-CA", "fr"],
  ["nn-NO", "en"],
  ["", "en"],
];

describe("M122 T1 — script-subtag locale resolution (Raycast)", () => {
  it("resolves Traditional Chinese separately from Simplified Chinese", () => {
    for (const [tag, expected] of RESOLUTION_VECTORS) {
      expect(resolveLocaleFromTag(tag)).toBe(expected);
    }
  });

  it("ships a compiled catalog for every supported locale", () => {
    // A1: "All catalogs complete (CI)" — the Raycast surface.
    expect([...CATALOG_LOCALES].sort()).toEqual([
      "de",
      "en",
      "es",
      "fr",
      "it",
      "ja",
      "ko",
      "nl",
      "pl",
      "pt-BR",
      "ru",
      "tr",
      "zh-CN",
      "zh-TW",
    ]);
  });
});

describe("M122 A2 — the language preference overrides the system locale", () => {
  it("the preference value wins over the system tag", () => {
    expect(resolveLocaleFromTag("fr", "zh-TW")).toBe("zh-TW");
    expect(resolveLocaleFromTag("de", "pt-BR")).toBe("pt-BR");
  });

  it("an unresolvable override is ignored; empty means system", () => {
    expect(resolveLocaleFromTag("fr", "xx-Invalid")).toBe("fr");
    expect(resolveLocaleFromTag("fr", "")).toBe("fr");
  });
});
