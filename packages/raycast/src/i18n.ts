import { i18n } from "@lingui/core";
import { getPreferenceValues } from "@raycast/api";
import { messages as enMessages } from "./locales/en/messages";
import { messages as frMessages } from "./locales/fr/messages";
import { messages as zhCnMessages } from "./locales/zh-CN/messages";
import { messages as zhTwMessages } from "./locales/zh-TW/messages";
import { messages as jaMessages } from "./locales/ja/messages";
import { messages as deMessages } from "./locales/de/messages";
import { messages as esMessages } from "./locales/es/messages";
import { messages as itMessages } from "./locales/it/messages";
import { messages as nlMessages } from "./locales/nl/messages";
import { messages as plMessages } from "./locales/pl/messages";
import { messages as ptBrMessages } from "./locales/pt-BR/messages";
import { messages as ruMessages } from "./locales/ru/messages";
import { messages as trMessages } from "./locales/tr/messages";
import { messages as koMessages } from "./locales/ko/messages";

/**
 * M122 wave 1 (`docs/milestones/M122.md`) — the compiled catalog locales
 * (AGENTS.md §5 — 14 locales). A1: "All catalogs complete (CI)" —
 * `lingui.config.js` and `scripts/i18n/check.mjs` enforce the same list.
 */
export const CATALOG_LOCALES = [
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
] as const;

const CATALOGS: Record<string, typeof enMessages> = {
  en: enMessages,
  fr: frMessages,
  "zh-CN": zhCnMessages,
  "zh-TW": zhTwMessages,
  ja: jaMessages,
  de: deMessages,
  es: esMessages,
  it: itMessages,
  nl: nlMessages,
  pl: plMessages,
  "pt-BR": ptBrMessages,
  ru: ruMessages,
  tr: trMessages,
  ko: koMessages,
};

/**
 * The rule table mirrored from `scripts/i18n/lib.mjs`
 * (`resolveCatalogLocale`) and `crates/braid-platform/src/locale.rs`; the
 * shared vector tables in the sibling test suites pin all four. `null`
 * marks the final unknown-tag fallback.
 */
function resolveTagged(tag: string): string | null {
  const norm = tag.trim().replaceAll("_", "-").toLowerCase();
  if (norm === "") return "en";
  for (const locale of CATALOG_LOCALES) {
    if (norm === locale.toLowerCase()) return locale;
  }
  const subtags = norm.split("-");
  if (subtags[0] === "zh") {
    // M122 T1: script subtags separate Traditional Chinese from Simplified —
    // "Locale detection collapses every `zh*` to Simplified Chinese … so
    // Traditional Chinese users get the wrong script" is the audited bug.
    if (
      subtags.includes("hant") ||
      subtags.includes("tw") ||
      subtags.includes("hk") ||
      subtags.includes("mo")
    ) {
      return "zh-TW";
    }
    return "zh-CN";
  }
  if (subtags[0] === "pt") return "pt-BR";
  for (const locale of CATALOG_LOCALES) {
    if (locale.split("-")[0] === subtags[0]) return locale;
  }
  return null;
}

/**
 * M122 T1/A2 — resolves a raw locale tag to a catalog locale; the optional
 * override (the user's Language preference) is resolved through the same
 * rules and wins over the system tag. An unresolvable override is ignored
 * so a stale preference cannot blank the UI; an empty one means "follow
 * the system".
 */
export function resolveLocaleFromTag(tag: string, override = ""): string {
  const chosen = override.trim();
  if (chosen !== "") {
    const forced = resolveTagged(chosen);
    if (forced !== null) return forced;
  }
  return resolveTagged(tag) ?? "en";
}

/** The Language preference value ('' when unset, "system", or unavailable). */
function preferredLocale(): string {
  try {
    const prefs = getPreferenceValues<{ language?: string }>();
    const language = prefs.language;
    if (
      typeof language !== "string" ||
      language === "" ||
      language === "system"
    )
      return "";
    return language;
  } catch {
    return "";
  }
}

function resolveLocale(): string {
  let raw = "en";
  try {
    raw = Intl.DateTimeFormat().resolvedOptions().locale || "en";
  } catch {
    // fallback to English
  }
  return resolveLocaleFromTag(raw, preferredLocale());
}

export function initI18n(): string {
  const locale = resolveLocale();
  i18n.load(locale, CATALOGS[locale] ?? enMessages);
  i18n.activate(locale);
  return locale;
}

initI18n();

export { i18n };
