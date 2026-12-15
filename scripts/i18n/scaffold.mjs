#!/usr/bin/env node
/**
 * M121 — the scaffold generator (T1): one English edit ⇒ entries in every
 * other locale. For each YAML surface, keys present in `en.yml` but
 * missing from a sibling locale are appended as empty values — the CI
 * missing-translation check (scripts/i18n/check.mjs) then blocks until a
 * translator fills them. Run: `node scripts/i18n/scaffold.mjs`.
 *
 * > **A1.** Adding a string requires one edit; CI fails if any supported
 * > locale is incomplete or has placeholder mismatches.
 */

import fs from "node:fs";
import path from "node:path";
import { CANONICAL_LOCALES, diffKeySets, parseFlatYaml } from "./lib.mjs";

const ROOT = path.resolve(import.meta.dirname, "..", "..");
const SURFACES = [
  "crates/braid-cli/locales",
  "crates/braid-daemon/locales",
  "crates/braid-platform/locales",
  "crates/braid-proto/locales",
];

let scaffolded = 0;
for (const surface of SURFACES) {
  const en = parseFlatYaml(fs.readFileSync(path.join(ROOT, surface, "en.yml"), "utf8"));
  for (const loc of CANONICAL_LOCALES) {
    if (loc === "en") {
      continue;
    }
    const file = path.join(ROOT, surface, `${loc}.yml`);
    const current = parseFlatYaml(fs.readFileSync(file, "utf8"));
    const { missing } = diffKeySets(en, current);
    if (missing.length === 0) {
      continue;
    }
    const text = fs.readFileSync(file, "utf8");
    const additions = missing
      .map((key) => `${key}: ""`)
      .join("\n");
    fs.writeFileSync(file, `${text}${text.endsWith("\n") ? "" : "\n"}${additions}\n`);
    scaffolded += missing.length;
    console.log(`+ ${surface}/${loc}.yml: scaffolded ${missing.length} key(s): ${missing.join(", ")}`);
  }
}
console.log(scaffolded === 0 ? "✓ nothing to scaffold — all locale catalogs are key-complete" : `✗ scaffolded ${scaffolded} empty entries — translate them, then re-run scripts/i18n/check.mjs`);
