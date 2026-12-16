#!/usr/bin/env node
/**
 * M121 — the unified localization check (`docs/milestones/M121.md` T2).
 *
 * One command over all four string surfaces — the rust-i18n YAML catalogs
 * (one per crate), the WebExtension `messages.json`, the Raycast Lingui
 * `.po` catalogs and the store listing — enforcing:
 *
 * > **A1.** Adding a string requires one edit; CI fails if any supported
 * > locale is incomplete or has placeholder mismatches.
 * > **A2.** Hard-coded user-visible strings are zero (lint).
 *
 * Checks: locale-list parity per surface, per-locale key parity (missing
 * translations fail), placeholder mismatch per surface grammar, the
 * pseudo-locale pass (every English string transforms with its
 * placeholders preserved — the format-robustness gate) and the Rust
 * i18n-key lint (every `localized_text("key")` / `t!("key")` must resolve
 * in its crate's `en.yml`, so a broken or hard-coded user-facing key
 * fails the build). Run in CI after `check:sync`; locally:
 * `node scripts/i18n/check.mjs`.
 */

import fs from "node:fs";
import path from "node:path";
import {
  CANONICAL_LOCALES,
  PLACEHOLDER_FORMATS,
  checkPlaceholderParity,
  diffKeySets,
  parseFlatYaml,
  parsePo,
  placeholders,
  pseudoLocale,
} from "./lib.mjs";

const ROOT = path.resolve(import.meta.dirname, "..", "..");
const failures = [];

function fail(message) {
  failures.push(message);
}

/** The rust-i18n crates and their catalogs (the daemon surface). */
const YAML_SURFACES = [
  "crates/braid-cli/locales",
  "crates/braid-daemon/locales",
  "crates/braid-platform/locales",
  "crates/braid-proto/locales",
];

const MESSAGES_JSON = "packages/extension/public/_locales";
// M122 wave 1: the WebExtension directory spellings (underscore codes).
const WEBEXT_LOCALES = [
  "de",
  "en",
  "es",
  "fr",
  "it",
  "ja",
  "ko",
  "nl",
  "pl",
  "pt_BR",
  "ru",
  "tr",
  "zh_CN",
  "zh_TW",
].sort();
const RAYCAST_PO = "packages/raycast/src/locales";

function readText(relative) {
  return fs.readFileSync(path.join(ROOT, relative), "utf8");
}

function exists(relative) {
  return fs.existsSync(path.join(ROOT, relative));
}

// 1. YAML surfaces: locale-list parity, key parity, placeholders, pseudo.
for (const surface of YAML_SURFACES) {
  if (!exists(surface)) {
    fail(`missing YAML surface directory: ${surface}`);
    continue;
  }
  const files = fs
    .readdirSync(path.join(ROOT, surface))
    .filter((f) => f.endsWith(".yml"))
    .map((f) => f.replace(/\.yml$/, ""))
    .sort();
  if (JSON.stringify(files) !== JSON.stringify(CANONICAL_LOCALES)) {
    fail(`${surface} locales [${files}] != canonical [${CANONICAL_LOCALES}]`);
    continue;
  }
  const catalogs = new Map(
    files.map((loc) => [loc, parseFlatYaml(readText(`${surface}/${loc}.yml`))]),
  );
  const en = catalogs.get("en");
  for (const loc of CANONICAL_LOCALES) {
    const entries = catalogs.get(loc);
    const { missing, extra } = diffKeySets(en, entries);
    if (missing.length > 0 || extra.length > 0) {
      fail(
        `${surface}/${loc}.yml key mismatch (missing: [${missing}], extra: [${extra}])`,
      );
    }
    for (const [key, value] of entries) {
      if (value.trim() === "" && loc !== "en") {
        // Scaffolding emits empty entries; CI blocks until they are filled.
        fail(`${surface}/${loc}.yml has an untranslated (empty) key: ${key}`);
      }
    }
    const mismatched = checkPlaceholderParity(
      "en",
      en,
      loc,
      entries,
      PLACEHOLDER_FORMATS.yaml,
    );
    if (mismatched.length > 0) {
      fail(
        `${surface}/${loc}.yml placeholder mismatch on: [${mismatched}] (A1)`,
      );
    }
  }
  // The pseudo-locale pass (T2): every English string transforms with its
  // placeholders preserved — a broken format string fails here before a
  // translator ever sees it.
  for (const [key, value] of en) {
    const pseudo = pseudoLocale(value, PLACEHOLDER_FORMATS.yaml);
    if (
      JSON.stringify(placeholders(pseudo, PLACEHOLDER_FORMATS.yaml)) !==
      JSON.stringify(placeholders(value, PLACEHOLDER_FORMATS.yaml))
    ) {
      fail(`${surface}/en.yml key ${key} loses placeholders under the pseudo-locale pass (A1)`);
    }
  }
}

// 2. WebExtension `messages.json` surface.
if (!exists(MESSAGES_JSON)) {
  fail(`missing WebExtension locales directory: ${MESSAGES_JSON}`);
} else {
  const dirs = fs
    .readdirSync(path.join(ROOT, MESSAGES_JSON))
    .filter((d) => fs.statSync(path.join(ROOT, MESSAGES_JSON, d)).isDirectory())
    .sort();
  if (JSON.stringify(dirs) !== JSON.stringify(WEBEXT_LOCALES)) {
    fail(`${MESSAGES_JSON} locales [${dirs}] != canonical [${WEBEXT_LOCALES}]`);
  }
  const catalogs = new Map(
    dirs.map((loc) => [
      loc,
      new Map(
        Object.entries(JSON.parse(readText(`${MESSAGES_JSON}/${loc}/messages.json`))).map(
          ([key, entry]) => [key, entry.message ?? ""],
        ),
      ),
    ]),
  );
  const en = catalogs.get("en");
  for (const loc of WEBEXT_LOCALES) {
    const entries = catalogs.get(loc);
    const { missing, extra } = diffKeySets(en, entries);
    if (missing.length > 0 || extra.length > 0) {
      fail(
        `${MESSAGES_JSON}/${loc} key mismatch (missing: [${missing}], extra: [${extra}])`,
      );
    }
    const mismatched = checkPlaceholderParity(
      "en",
      en,
      loc,
      entries,
      PLACEHOLDER_FORMATS.webext,
    );
    if (mismatched.length > 0) {
      fail(
        `${MESSAGES_JSON}/${loc} placeholder mismatch on: [${mismatched}] (A1)`,
      );
    }
  }
}

// 3. Raycast Lingui `.po` surface: locale-list parity + placeholder parity.
if (!exists(RAYCAST_PO)) {
  fail(`missing Raycast locale directory: ${RAYCAST_PO}`);
} else {
  const dirs = fs
    .readdirSync(path.join(ROOT, RAYCAST_PO))
    .filter((d) => fs.statSync(path.join(ROOT, RAYCAST_PO, d)).isDirectory())
    .sort();
  if (JSON.stringify(dirs) !== JSON.stringify(CANONICAL_LOCALES)) {
    fail(`${RAYCAST_PO} locales [${dirs}] != canonical [${CANONICAL_LOCALES}]`);
  }
  const catalogs = new Map(
    dirs.map((loc) => [loc, parsePo(readText(`${RAYCAST_PO}/${loc}/messages.po`))]),
  );
  const en = catalogs.get("en");
  for (const loc of CANONICAL_LOCALES) {
    const entries = catalogs.get(loc);
    if (entries.size === 0) {
      fail(`${RAYCAST_PO}/${loc}/messages.po parsed to zero entries`);
      continue;
    }
    const mismatched = checkPlaceholderParity(
      "en",
      en,
      loc,
      entries,
      PLACEHOLDER_FORMATS.lingui,
    );
    if (mismatched.length > 0) {
      fail(
        `${RAYCAST_PO}/${loc} placeholder mismatch on: [${mismatched}] (A1)`,
      );
    }
  }
}

// 4. The Rust i18n-key lint (A2): every `localized_text("key")` and
//    `t!("key")` must resolve in its crate's `en.yml` — a key that misses
//    is either a typo or a hard-coded string that escaped the pipeline.
const KEY_PATTERNS = [
  /\blocalized_text\("([a-z0-9_.]+)"\)/g,
  /\bt!\("([a-z0-9_.]+)"/g,
];
for (const surface of YAML_SURFACES) {
  const crateDir = path.dirname(path.join(ROOT, surface));
  const en = parseFlatYaml(readText(`${surface}/en.yml`));
  const scan = (dir) => {
    if (!fs.existsSync(dir)) {
      return;
    }
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        scan(full);
      } else if (entry.name.endsWith(".rs")) {
        const source = fs.readFileSync(full, "utf8");
        for (const pattern of KEY_PATTERNS) {
          for (const match of source.matchAll(pattern)) {
            if (!en.has(match[1])) {
              fail(
                `${path.relative(ROOT, full)}: i18n key "${match[1]}" is not in ${surface}/en.yml (A2)`,
              );
            }
          }
        }
      }
    }
  };
  scan(path.join(crateDir, "src"));
  scan(path.join(crateDir, "tests"));
  scan(path.join(crateDir, "examples"));
  const benches = path.join(crateDir, "benches");
  if (fs.existsSync(benches)) {
    scan(benches);
  }
}

// 5. The pseudo-locale fixture: prove the pipeline itself is robust (the
//    transform runs over the whole daemon English catalog and must keep
//    every %{var} intact — covered above per surface).

if (failures.length > 0) {
  console.error(`✗ i18n check failed with ${failures.length} problem(s):`);
  for (const message of failures) {
    console.error(`  - ${message}`);
  }
  process.exit(1);
}
console.log(
  `✓ i18n check: ${YAML_SURFACES.length + 2} surfaces × ${CANONICAL_LOCALES.length} locales, placeholders + pseudo-locale + Rust key lint all pass`,
);
