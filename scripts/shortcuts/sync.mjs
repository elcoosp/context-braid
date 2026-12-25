#!/usr/bin/env node
/**
 * M127 — the shortcut-map sync writer (`docs/milestones/M127.md` T1/A1).
 *
 * Reads `design/shortcuts.json`, renders the three generated outputs and
 * writes them:
 *
 *   - packages/swift-client/Sources/BraidUI/ShortcutMapData.gen.swift
 *   - packages/raycast/src/shortcutMap.gen.ts
 *   - docs/keyboard.md (the marked section only — prose stays hand-written)
 *
 * `--check` regenerates into memory instead and exits 1 when a committed
 * output differs (the CI drift gate, like `xtask codegen --check` and the
 * design-token `sync --check`); `--root <dir>` redirects the repo root for
 * tests. Run: `pnpm run shortcuts:sync` (write) / `pnpm run shortcuts:check`.
 */

import fs from "node:fs";
import path from "node:path";
import { loadShortcuts, renderDocsTable, renderSwiftMap, renderTsMap } from "./lib.mjs";

const args = process.argv.slice(2);
const check = args.includes("--check");
const rootIndex = args.indexOf("--root");
const ROOT = rootIndex >= 0
  ? path.resolve(args[rootIndex + 1])
  : path.resolve(import.meta.dirname, "..", "..");

const SWIFT_OUTPUT = "packages/swift-client/Sources/BraidUI/ShortcutMapData.gen.swift";
const TS_OUTPUT = "packages/raycast/src/shortcutMap.gen.ts";
const DOCS_OUTPUT = "docs/keyboard.md";

const doc = loadShortcuts(path.join(ROOT, "design", "shortcuts.json"));
const swift = renderSwiftMap(doc);
const ts = renderTsMap(doc);
const section = renderDocsTable(doc);

/** Replaces the marked section inside the hand-written docs page. */
function applyDocsSection(page) {
  const begin = page.indexOf("<!-- shortcuts-map:begin");
  const end = page.indexOf("<!-- shortcuts-map:end -->");
  if (begin < 0 || end < 0 || end < begin) {
    throw new Error(
      `${DOCS_OUTPUT}: the shortcuts-map markers are missing — re-add them around the generated table`
    );
  }
  const before = page.slice(0, begin);
  const after = page.slice(end + "<!-- shortcuts-map:end -->".length);
  return `${before}${section}${after}`;
}

/** Whole-file replacement (the generated code files). */
function replaceWhole(_page) {
  return null;
}

let drifted = false;
for (const [rel, content, apply] of [
  [SWIFT_OUTPUT, swift, replaceWhole],
  [TS_OUTPUT, ts, replaceWhole],
  [DOCS_OUTPUT, section, applyDocsSection],
]) {
  const target = path.join(ROOT, rel);
  // `replaceWhole` signals whole-file mode: the new content replaces the
  // page entirely; the docs page keeps its hand-written prose.
  const next = () => (apply === replaceWhole ? content : apply(fs.readFileSync(target, "utf8")));
  const missing = !fs.existsSync(target);
  if (check) {
    if (missing) {
      console.error(`shortcut map output missing: ${rel} (run \`pnpm run shortcuts:sync\`)`);
      drifted = true;
    } else if (next() !== fs.readFileSync(target, "utf8")) {
      console.error(`shortcut map out of date: ${rel} (run \`pnpm run shortcuts:sync\`)`);
      drifted = true;
    }
  } else if (missing && rel === DOCS_OUTPUT) {
    console.error(`${DOCS_OUTPUT} is missing — write the prose page first`);
    drifted = true;
  } else {
    fs.writeFileSync(target, next());
    console.log(`wrote ${rel}`);
  }
}

if (drifted) process.exit(1);
