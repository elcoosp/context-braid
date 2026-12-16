/**
 * M121 — Localization pipeline unification (`docs/milestones/M121.md`).
 *
 * The first failing test encodes the milestone's acceptance criterion,
 * quoted for plan-fidelity:
 *
 * > **A1.** Adding a string requires one edit; CI fails if any supported
 * > locale is incomplete or has placeholder mismatches.
 * > **A2.** Hard-coded user-visible strings are zero (lint).
 *
 * The suite drives the pure pipeline library (`lib.mjs`) over fixture
 * catalogs: locale-list parity, per-locale key parity, placeholder
 * mismatch detection per surface format (YAML `%{var}`, WebExtension
 * `$VAR$`, Lingui `{var}`), the pseudo-locale pass (the transform must
 * preserve every placeholder — that is what catches broken formats) and
 * the scaffold generator (one en edit ⇒ empty entries in every other
 * locale, which CI then blocks on until they are translated).
 */

import test from "node:test";
import assert from "node:assert/strict";
import {
  parseFlatYaml,
  parsePo,
  placeholders,
  PLACEHOLDER_FORMATS,
  pseudoLocale,
  diffKeySets,
  scaffoldLocaleEntries,
  checkPlaceholderParity,
} from "./lib.mjs";

const YAML_SAMPLE = `remedy.a: "Run %{tool} with %{mode}"
remedy.b: "Plain text"
`;

test("flat YAML parsing reads every key and quoted value", () => {
  const entries = parseFlatYaml(YAML_SAMPLE);
  assert.equal(entries.get("remedy.a"), "Run %{tool} with %{mode}");
  assert.equal(entries.get("remedy.b"), "Plain text");
});

test("placeholder extraction per surface format", () => {
  assert.deepEqual(placeholders("Run %{tool} with %{mode}", PLACEHOLDER_FORMATS.yaml), ["mode", "tool"]);
  assert.deepEqual(placeholders("Open $URL$ now", PLACEHOLDER_FORMATS.webext), ["URL"]);
  assert.deepEqual(placeholders("Hello {name}, you owe {amount}", PLACEHOLDER_FORMATS.lingui), ["amount", "name"]);
  assert.deepEqual(placeholders("no placeholders here", PLACEHOLDER_FORMATS.yaml), []);
});

test("the pseudo-locale pass preserves every placeholder (A1 gate)", () => {
  const source = "Run %{tool} with %{mode} — 42%";
  const pseudo = pseudoLocale(source, PLACEHOLDER_FORMATS.yaml);
  assert.deepEqual(placeholders(pseudo, PLACEHOLDER_FORMATS.yaml), ["mode", "tool"], "placeholders survive");
  assert.notEqual(pseudo, source, "the transform actually accented the text");
  assert.ok(pseudo.startsWith("["), "pseudo text is visually marked");
});

test("placeholder parity fails on a mismatched translation (A1)", () => {
  const en = new Map([["k", "Run %{tool} now"]]);
  const bad = new Map([["k", "Run tool now"]]);
  const good = new Map([["k", "Lance %{tool} maintenant"]]);
  assert.deepEqual(checkPlaceholderParity("en", en, "fr", bad, PLACEHOLDER_FORMATS.yaml), [
    "k",
  ]);
  assert.deepEqual(
    checkPlaceholderParity("en", en, "fr", good, PLACEHOLDER_FORMATS.yaml),
    [],
    "matching placeholders pass",
  );
});

test("key parity diff reports missing and extra keys", () => {
  const base = new Map([
    ["a", "1"],
    ["b", "2"],
  ]);
  const other = new Map([
    ["a", "uno"],
    ["c", "tres"],
  ]);
  const diff = diffKeySets(base, other);
  assert.deepEqual(diff.missing, ["b"]);
  assert.deepEqual(diff.extra, ["c"]);
});

test("scaffold emits empty entries for every missing locale key (A1: one edit)", () => {
  const en = new Map([
    ["existing", "kept"],
    ["fresh", "brand new"],
  ]);
  const current = new Map([["existing", "behalten"]]);
  const scaffolded = scaffoldLocaleEntries(en, current);
  assert.equal(scaffolded.get("existing"), "behalten", "translated entries stay");
  assert.equal(scaffolded.get("fresh"), "", "the fresh key scaffolds empty for CI to block");
});

test("PO parsing reads msgid/msgstr pairs", () => {
  const po = `msgid "Welcome"
msgstr "Bienvenue"

msgid "Hi {name}"
msgstr "Salut {name}"
`;
  const entries = parsePo(po);
  assert.equal(entries.get("Welcome"), "Bienvenue");
  assert.equal(entries.get("Hi {name}"), "Salut {name}");
});

/**
 * M122 — Locale wave 1 (`docs/milestones/M122.md`). The first failing tests
 * encode the milestone's acceptance criteria, quoted for plan-fidelity:
 *
 * > **A1.** All catalogs complete (CI); layout checks pass with long
 * > strings (German/Russian) and CJK.
 * > **T1.** Correct locale resolution using `Locale.preferredLanguages` and
 * > script subtags; add Traditional Chinese separately.
 * > **A2.** Language can be overridden independently of the system language.
 *
 * The "why this matters" line the zh pins guard against:
 * "Locale detection collapses every `zh*` to Simplified Chinese … so
 * Traditional Chinese users get the wrong script."
 */
import { CANONICAL_LOCALES, resolveCatalogLocale } from "./lib.mjs";

const M122_RESOLUTION_VECTORS = [
  // Exact canonical matches (case/separator insensitive).
  ["de", "de"], ["en", "en"], ["es", "es"], ["fr", "fr"], ["ja", "ja"],
  ["ko", "ko"], ["zh-CN", "zh-CN"], ["zh_TW", "zh-TW"],
  ["IT", "it"], ["RU", "ru"],
  // T1: script subtags separate Traditional Chinese from Simplified.
  ["zh-TW", "zh-TW"], ["zh_Hant", "zh-TW"], ["zh-Hant-TW", "zh-TW"],
  ["zh-HK", "zh-TW"], ["zh-MO", "zh-TW"], ["zh-Hant-HK", "zh-TW"],
  ["zh-Hans", "zh-CN"], ["zh-Hans-CN", "zh-CN"], ["zh-SG", "zh-CN"],
  ["zh-MY", "zh-CN"], ["zh", "zh-CN"],
  // T2: the pt-BR variant and the new base languages.
  ["pt-BR", "pt-BR"], ["pt_BR", "pt-BR"], ["pt", "pt-BR"], ["pt-PT", "pt-BR"],
  ["it-IT", "it"], ["nl-NL", "nl"], ["nl", "nl"], ["pl-PL", "pl"], ["pl", "pl"],
  ["ru-RU", "ru"], ["tr-TR", "tr"], ["tr", "tr"],
  // Regional variants of a supported language keep the base catalog.
  ["fr-CA", "fr"],
  // Unknown locales fall back to English.
  ["nn-NO", "en"], ["", "en"],
];

test("M122 A1: the canonical list carries the wave-1 locales (14 total)", () => {
  assert.equal(CANONICAL_LOCALES.length, 14);
  for (const added of ["it", "nl", "pl", "pt-BR", "ru", "tr", "zh-TW"]) {
    assert.ok(CANONICAL_LOCALES.includes(added), `missing wave-1 locale ${added}`);
  }
});

test("M122 T1: script subtags resolve Traditional Chinese separately", () => {
  for (const [tag, expected] of M122_RESOLUTION_VECTORS) {
    assert.equal(resolveCatalogLocale(tag), expected, `tag ${JSON.stringify(tag)}`);
  }
});

test("M122 A2: an explicit override wins over the system locale", () => {
  assert.equal(resolveCatalogLocale("fr", "zh-TW"), "zh-TW");
  assert.equal(resolveCatalogLocale("de", "pt-BR"), "pt-BR");
  assert.equal(resolveCatalogLocale("fr", "tr"), "tr");
  // An unresolvable override is ignored and the system tag decides.
  assert.equal(resolveCatalogLocale("fr", "xx-Invalid"), "fr");
  // An empty override means "no override".
  assert.equal(resolveCatalogLocale("fr", ""), "fr");
});
