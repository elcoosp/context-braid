#!/usr/bin/env node
/**
 * M127 — the shortcut-map gate (`docs/milestones/M127.md` T1/T2/A2).
 *
 * Runs on top of `sync.mjs --check` (drift) and fails the pipeline when
 * the map itself is dishonest: a context where two actions share one
 * shortcut (A2), an alignment pin whose keys disagree, or a schema
 * violation. Everything the pure helpers decide lives in `lib.mjs`; this
 * file is the CLI shell the CI step runs:
 *
 *   node scripts/shortcuts/sync.mjs --check
 *   node scripts/shortcuts/check.mjs
 *   node --test scripts/shortcuts/check.test.mjs
 */

import path from "node:path";
import {
  alignmentViolations,
  conflictsIn,
  loadShortcuts,
  validateShortcuts,
} from "./lib.mjs";

const rootIndex = process.argv.indexOf("--root");
const ROOT = rootIndex >= 0
  ? path.resolve(process.argv[rootIndex + 1])
  : path.resolve(import.meta.dirname, "..", "..");

const doc = loadShortcuts(path.join(ROOT, "design", "shortcuts.json"));

let failed = false;
try {
  validateShortcuts(doc);
} catch (error) {
  console.error(String(error.message ?? error));
  failed = true;
}

for (const context of doc.contexts) {
  for (const conflict of conflictsIn(doc, context.id)) {
    console.error(
      `M127 A2: context ${conflict.context}: "${conflict.a}" and "${conflict.b}" both bind ${conflict.shortcut}`
    );
    failed = true;
  }
}

for (const violation of alignmentViolations(doc)) {
  console.error(
    `M127 T1: alignment ${violation.from} → ${violation.target}: ${violation.reason}`
  );
  failed = true;
}

if (!failed) {
  console.log(
    `shortcut map ok: ${doc.contexts.length} contexts, ` +
      `${doc.contexts.reduce((n, c) => n + c.entries.length, 0)} entries, ` +
      "0 conflicts, 0 alignment violations"
  );
}
process.exit(failed ? 1 : 0);
