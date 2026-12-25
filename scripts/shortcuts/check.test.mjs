/**
 * M127 — the shortcut-map pipeline tests (`docs/milestones/M127.md` T1/T2/A2).
 *
 * Everything here is deterministic and side-effect free: the tests drive
 * the pure helpers in `lib.mjs` (canonical accelerator/shortcut parsing,
 * the per-context conflict scan, the alignment pins, the validators) and
 * the shipped `design/shortcuts.json`, mirroring the design-token tests
 * (`scripts/design/check.test.mjs`). `sync.mjs` writes the generated
 * outputs; `check.mjs` gates conflicts, alignment and validation on top.
 *
 * Run: `node --test scripts/shortcuts/check.test.mjs`.
 */

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";

import {
  acceleratorShortcut,
  alignmentViolations,
  conflictsIn,
  loadShortcuts,
  normalizeRaycastShortcut,
  renderDocsTable,
  renderSwiftMap,
  renderTsMap,
  validateShortcuts,
} from "./lib.mjs";

const ROOT = path.resolve(import.meta.dirname, "..", "..");
const MAP_PATH = path.join(ROOT, "design", "shortcuts.json");

/** A minimal valid doc the mutation tests copy. */
function fixture() {
  return {
    contexts: [
      {
        id: "alpha",
        surface: "app",
        entries: [
          { id: "one", title: "One", glyph: "⌘A", accelerator: "Cmd+A" },
          { id: "two", title: "Two", glyph: "⌘B", accelerator: "Cmd+B" },
          { id: "cheatSheet", title: "Show keyboard shortcuts", glyph: "⌘/", accelerator: "Cmd+/" },
        ],
      },
      {
        id: "beta",
        surface: "raycast",
        entries: [
          { id: "copy", title: "Copy", glyph: "⌘C", raycast: { modifiers: ["cmd"], key: "c" } },
        ],
      },
    ],
  };
}

test("normalizeRaycastShortcut sorts modifiers and lowercases the key", () => {
  assert.equal(normalizeRaycastShortcut({ modifiers: ["shift", "cmd"], key: "G" }), "shift+cmd+g");
  assert.equal(normalizeRaycastShortcut({ modifiers: [], key: "e" }), "e");
  // `opt` canonicalizes to the grammar's `alt` spelling (the Raycast and
  // accelerator vocabularies agree on one comparison form).
  assert.equal(normalizeRaycastShortcut({ modifiers: ["opt"], key: "Tab" }), "alt+tab");
});

test("acceleratorShortcut parses the canonical text order-insensitively", () => {
  assert.equal(acceleratorShortcut("Cmd+Shift+5"), "shift+cmd+5");
  assert.equal(acceleratorShortcut("alt+tab"), "alt+tab");
  assert.equal(acceleratorShortcut("Shift+Cmd+O"), "shift+cmd+o");
  assert.equal(acceleratorShortcut("Ctrl+Alt+Del"), "ctrl+alt+del");
});

test("acceleratorShortcut rejects junk instead of guessing", () => {
  assert.equal(acceleratorShortcut(""), null);
  assert.equal(acceleratorShortcut("Cmd"), null);
  assert.equal(acceleratorShortcut("Cmd++"), null);
  assert.equal(acceleratorShortcut("NotAModifier+A"), null);
});

test("conflictsIn flags two actions sharing one shortcut in a context", () => {
  const doc = fixture();
  doc.contexts[0].entries[1].accelerator = "Cmd+A";
  const conflicts = conflictsIn(doc, "alpha");
  assert.equal(conflicts.length, 1);
  assert.deepEqual([conflicts[0].a, conflicts[0].b].sort(), ["one", "two"]);
  assert.equal(conflicts[0].shortcut, "cmd+a");
});

test("conflictsIn ignores modifier-less app entries and other contexts", () => {
  const doc = fixture();
  doc.contexts[0].entries[0].accelerator = null;
  doc.contexts[0].entries[1].accelerator = null;
  assert.deepEqual(conflictsIn(doc, "alpha"), []);
  // The raycast context's ⌘C never collides with anything in alpha.
  assert.deepEqual(conflictsIn(doc, "beta"), []);
});

test("conflictsIn compares raycast shortcuts per context", () => {
  const doc = fixture();
  doc.contexts[1].entries.push({
    id: "copyAgain",
    title: "Copy Again",
    glyph: "⌘C",
    raycast: { modifiers: ["cmd"], key: "C" },
  });
  const conflicts = conflictsIn(doc, "beta");
  assert.equal(conflicts.length, 1);
  assert.equal(conflicts[0].shortcut, "cmd+c");
});

test("alignmentViolations flags a missing target and a key disagreement", () => {
  const doc = fixture();
  doc.contexts[1].entries[0].aligns = "alpha.missing";
  let violations = alignmentViolations(doc);
  assert.equal(violations.length, 1);
  assert.match(violations[0].reason, /no such target/);

  doc.contexts[1].entries[0].aligns = "alpha.one";
  violations = alignmentViolations(doc);
  assert.equal(violations.length, 1);
  assert.match(violations[0].reason, /disagree/);
});

test("alignmentViolations passes when the keys agree", () => {
  const doc = fixture();
  doc.contexts[1].entries[0].aligns = "alpha.one";
  doc.contexts[1].entries[0].raycast = { modifiers: ["cmd"], key: "a" };
  assert.deepEqual(alignmentViolations(doc), []);
});

test("validateShortcuts enforces the map schema", () => {
  const doc = fixture();
  validateShortcuts(doc);

  // Duplicate ids inside one context are a schema violation.
  doc.contexts[0].entries.push({ id: "one", title: "Dup", glyph: "⌘X", accelerator: null });
  assert.throws(() => validateShortcuts(doc), /duplicate entry id/);
});

test("validateShortcuts requires a raycast shortcut on raycast entries", () => {
  const doc = fixture();
  delete doc.contexts[1].entries[0].raycast;
  assert.throws(() => validateShortcuts(doc), /raycast entry needs a raycast shortcut/);
});

test("validateShortcuts requires a parseable accelerator when present", () => {
  const doc = fixture();
  doc.contexts[0].entries[0].accelerator = "Oops+Q";
  assert.throws(() => validateShortcuts(doc), /does not parse/);
});

test("validateShortcuts requires ⌘/ on every app context (M127 overlay uniformity)", () => {
  const doc = fixture();
  doc.contexts[0].entries = doc.contexts[0].entries.filter((e) => e.id !== "cheatSheet");
  assert.throws(() => validateShortcuts(doc), /cheat sheet/);
});

test("the shipped map validates, is conflict-free and alignment-clean", () => {
  const doc = loadShortcuts(MAP_PATH);
  validateShortcuts(doc);
  for (const context of doc.contexts) {
    assert.deepEqual(
      conflictsIn(doc, context.id),
      [],
      `context ${context.id} must be conflict-free (M127 A2)`
    );
  }
  assert.deepEqual(alignmentViolations(doc), []);
  // The four app windows all expose ⌘/ (the M127 overlay rides them all).
  const appIds = doc.contexts.filter((c) => c.surface === "app").map((c) => c.id);
  assert.deepEqual(appIds.sort(), ["cockpit", "palette", "sessionDetail", "settings"]);
});

test("renderSwiftMap emits every context entry and the ⌘/ rows", () => {
  const doc = loadShortcuts(MAP_PATH);
  const swift = renderSwiftMap(doc);
  assert.match(swift, /public enum ShortcutMapData/);
  assert.match(swift, /static let allEntries/);
  for (const context of doc.contexts) {
    assert.match(swift, new RegExp(`context: "${context.id}"`));
  }
  assert.match(swift, /"Cmd\+\/"/);
  // Raycast shortcuts ride the same grammar text the conflict scan and
  // the alignment pins compare (`Alt+Tab` — the palette quick toggle's
  // twin).
  assert.match(swift, /accelerator: "Alt\+Tab"/);
});

test("renderTsMap emits the typed map the raycast views import", () => {
  const doc = loadShortcuts(MAP_PATH);
  const ts = renderTsMap(doc);
  assert.match(ts, /export interface ShortcutMapEntry/);
  assert.match(ts, /export const SHORTCUT_MAP/);
  for (const context of doc.contexts) {
    assert.match(ts, new RegExp(`"${context.id}"`));
  }
});

test("renderDocsTable renders every context and entry for the docs page", () => {
  const doc = loadShortcuts(MAP_PATH);
  const table = renderDocsTable(doc);
  for (const context of doc.contexts) {
    assert.ok(table.includes(context.id), `the table names ${context.id}`);
    for (const entry of context.entries) {
      assert.ok(table.includes(entry.title), `the table lists "${entry.title}"`);
    }
  }
  assert.ok(fs.existsSync(MAP_PATH), "the map file ships");
});
