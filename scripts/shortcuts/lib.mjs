#!/usr/bin/env node
/**
 * M127 — the pure shortcut-map pipeline (`docs/milestones/M127.md` T1/T2).
 *
 * Everything here is deterministic and side-effect free: `loadShortcuts`
 * and `validateShortcuts` read/validate `design/shortcuts.json`,
 * `normalizeRaycastShortcut`/`acceleratorShortcut` produce the canonical
 * comparison form the A2 collision scan needs, `conflictsIn` and
 * `alignmentViolations` are the checks, and `renderSwiftMap`/
 * `renderTsMap`/`renderDocsTable` emit the three generated outputs.
 * `sync.mjs` writes them; `check.mjs` gates conflicts, alignment and
 * validation on top. Tests: `node --test scripts/shortcuts/check.test.mjs`.
 *
 * The map file is the single source T1 demands: one edit regenerates the
 * Swift `BraidUI` catalogue, the Raycast TS constants and the docs table
 * so the app, Raycast and the documentation can never invent divergent
 * shortcut stories.
 */

import fs from "node:fs";

/** The four app windows the ⌘/ overlay rides (M127 T1 uniformity). */
export const APP_CONTEXT_IDS = ["cockpit", "palette", "sessionDetail", "settings"];

/** The modifier spellings the app accelerator grammar accepts (the
 * `braid_model::shortcuts` / `BraidUI.Accelerator` mirror). */
const ACCELERATOR_MODIFIERS = ["ctrl", "alt", "shift", "cmd"];

/** The synonyms collapse into the canonical modifier set (the
 * `Accelerator` grammar spells Option `alt`; Raycast spells it `opt`). */
const MODIFIER_SYNONYMS = { control: "ctrl", opt: "alt", option: "alt" };

/** Canonicalizes one modifier token; `null` for unknown modifiers. */
function canonicalModifier(token) {
  const name = MODIFIER_SYNONYMS[token] ?? token;
  return ACCELERATOR_MODIFIERS.includes(name) ? name : null;
}

/** The grammar's canonical modifier order (Ctrl+Alt+Shift+Cmd — the
 * `BraidUI.Accelerator` description order). */
function canonicalModifierOrder(a, b) {
  return ACCELERATOR_MODIFIERS.indexOf(a) - ACCELERATOR_MODIFIERS.indexOf(b);
}

/** Normalizes one Raycast shortcut object into the canonical
 * `cmd+shift+g` comparison form (grammar-order modifiers, lowercase
 * key). */
export function normalizeRaycastShortcut(shortcut) {
  const modifiers = [...(shortcut.modifiers ?? [])]
    .map((m) => canonicalModifier(m.toLowerCase()))
    .sort(canonicalModifierOrder);
  const key = shortcut.key.toLowerCase();
  return [...modifiers, key].join("+");
}

/** Parses one app accelerator (`Cmd+Shift+5`) into the same canonical
 * form; `null` for anything invalid — the callers report, never guess
 * (INV-15). Modifier-less texts are rejected: a bare key is not an
 * accelerator, mirroring the `BraidUI.Accelerator` grammar. */
export function acceleratorShortcut(text) {
  if (typeof text !== "string") return null;
  const parts = text.split("+");
  if (parts.length < 2) return null;
  const key = parts.pop().trim().toLowerCase();
  if (key.length === 0) return null;
  const seen = [];
  for (const raw of parts) {
    const token = raw.trim().toLowerCase();
    const canonical = token.length === 0 ? null : canonicalModifier(token);
    if (canonical === null || seen.includes(canonical)) return null;
    seen.push(canonical);
  }
  if (seen.length === 0) return null;
  return [...seen.sort(canonicalModifierOrder), key].join("+");
}

/** Reads and parses the map file. Throws a wrapped SyntaxError. */
export function loadShortcuts(mapPath) {
  return JSON.parse(fs.readFileSync(mapPath, "utf8"));
}

/** Validates the map document; throws listing every violation. */
export function validateShortcuts(doc) {
  const problems = [];
  if (!Array.isArray(doc.contexts) || doc.contexts.length === 0) {
    problems.push("contexts must be a non-empty array");
  }
  for (const context of doc.contexts ?? []) {
    if (typeof context.id !== "string" || context.id.length === 0) {
      problems.push("every context needs an id");
      continue;
    }
    if (!["app", "raycast", "global"].includes(context.surface)) {
      problems.push(`context ${context.id}: unknown surface ${context.surface}`);
    }
    const ids = new Set();
    for (const entry of context.entries ?? []) {
      if (typeof entry.id !== "string" || entry.id.length === 0) {
        problems.push(`context ${context.id}: every entry needs an id`);
        continue;
      }
      if (ids.has(entry.id)) {
        problems.push(`context ${context.id}: duplicate entry id ${entry.id}`);
      }
      ids.add(entry.id);
      if (typeof entry.title !== "string" || entry.title.length === 0) {
        problems.push(`context ${context.id}.${entry.id}: needs a title`);
      }
      if (typeof entry.glyph !== "string" || entry.glyph.length === 0) {
        problems.push(`context ${context.id}.${entry.id}: needs a glyph`);
      }
      if (context.surface === "raycast") {
        if (!entry.raycast || !Array.isArray(entry.raycast.modifiers) || !entry.raycast.key) {
          problems.push(`context ${context.id}.${entry.id}: raycast entry needs a raycast shortcut`);
        }
      }
      if (entry.accelerator != null && acceleratorShortcut(entry.accelerator) === null) {
        problems.push(
          `context ${context.id}.${entry.id}: accelerator "${entry.accelerator}" does not parse`
        );
      }
      if (entry.aligns != null && !/^[a-zA-Z]+.[a-zA-Z]+$/.test(entry.aligns)) {
        problems.push(`context ${context.id}.${entry.id}: aligns must be "<context>.<id>"`);
      }
    }
    if (context.surface === "app") {
      const cheatSheet = (context.entries ?? []).find((e) => e.id === "cheatSheet");
      if (!cheatSheet || acceleratorShortcut(cheatSheet.accelerator) !== "cmd+/") {
        problems.push(
          `context ${context.id}: every app window exposes the ⌘/ cheat sheet (M127 T1)`
        );
      }
    }
  }
  if (problems.length > 0) {
    throw new Error(`invalid shortcut map:\n  - ${problems.join("\n  - ")}`);
  }
}

/** The canonical shortcut an entry compares by: the app accelerator text
 * or the Raycast modifiers+key; `null` for modifier-less keys. */
function entryShortcut(entry) {
  if (entry.accelerator != null) return acceleratorShortcut(entry.accelerator);
  if (entry.raycast != null) return normalizeRaycastShortcut(entry.raycast);
  return null;
}

/** The A2 scan over one context: every pair of entries resolving to the
 * same canonical shortcut. Modifier-less entries (arrows, type-to-scope
 * prefixes, the config-owned global vocabulary) never collide. */
export function conflictsIn(doc, contextId) {
  const context = doc.contexts.find((c) => c.id === contextId);
  if (!context) return [];
  const conflicts = [];
  const entries = context.entries ?? [];
  for (let a = 0; a < entries.length; a += 1) {
    const shortcutA = entryShortcut(entries[a]);
    if (shortcutA === null) continue;
    for (let b = a + 1; b < entries.length; b += 1) {
      if (entryShortcut(entries[b]) === shortcutA) {
        conflicts.push({
          context: contextId,
          a: entries[a].id,
          b: entries[b].id,
          shortcut: shortcutA,
        });
      }
    }
  }
  return conflicts;
}

/** The T1 alignment pins: every `aligns` target must exist and carry the
 * same canonical shortcut. */
export function alignmentViolations(doc) {
  const byId = new Map();
  for (const context of doc.contexts) {
    for (const entry of context.entries) {
      byId.set(`${context.id}.${entry.id}`, entry);
    }
  }
  const violations = [];
  for (const context of doc.contexts) {
    for (const entry of context.entries) {
      if (entry.aligns == null) continue;
      const target = byId.get(entry.aligns);
      if (!target) {
        violations.push({
          from: `${context.id}.${entry.id}`,
          target: entry.aligns,
          reason: "no such target",
        });
        continue;
      }
      const mine = entryShortcut(entry);
      const theirs = entryShortcut(target);
      if (mine === null || theirs === null || mine !== theirs) {
        violations.push({
          from: `${context.id}.${entry.id}`,
          target: entry.aligns,
          reason: `keys disagree (${mine ?? "none"} vs ${theirs ?? "none"})`,
        });
      }
    }
  }
  return violations;
}

/** The generated file header (the design-token renderer's shape). */
function header(file, source) {
  return [
    "// `" + file + "` — GENERATED by `scripts/shortcuts/sync.mjs`. Do not edit.",
    "//",
    "// Source of truth: `design/shortcuts.json` (" + source + ").",
    "// Regenerate with `pnpm run shortcuts:sync`; CI fails when this file",
    "// drifts from the map (`pnpm run shortcuts:check`).",
  ].join("\n");
}

/** Escapes one string for a Swift literal. */
function swiftString(text) {
  return `"${text.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

/** The modifier tokens the Swift comparison grammar spells (the
 * `BraidUI.Accelerator` names, canonical order Ctrl→Alt→Shift→Cmd). */
const SWIFT_MODIFIER_ORDER = [
  ["ctrl", "Ctrl"],
  ["opt", "Alt"],
  ["shift", "Shift"],
  ["cmd", "Cmd"],
];

/** Renders one Raycast shortcut as the accelerator text the Swift side
 * compares (`{modifiers:["opt"],key:"tab"}` → `Alt+Tab`); `null` when
 * there are no modifiers (a bare key is not a global candidate, so the
 * comparison honestly skips it — the `Accelerator` grammar rejects it). */
function raycastAcceleratorText(raycast) {
  if (!raycast) return null;
  const modifiers = (raycast.modifiers ?? [])
    .map((m) => m.toLowerCase())
    .sort(
      (a, b) =>
        SWIFT_MODIFIER_ORDER.findIndex(([t]) => t === a) -
        SWIFT_MODIFIER_ORDER.findIndex(([t]) => t === b)
    );
  if (modifiers.length === 0) return null;
  const names = modifiers.map(
    (m) => (SWIFT_MODIFIER_ORDER.find(([t]) => t === m) ?? [null, m])[1]
  );
  return [...names, raycast.key].join("+");
}

/** Renders the generated Swift catalogue
 * (`packages/swift-client/Sources/BraidUI/ShortcutMapData.gen.swift`).
 * Four-space indentation matches the generated-tokens convention; the
 * file passes `swift format lint --strict` unchanged. */
export function renderSwiftMap(doc) {
  validateShortcuts(doc);
  const out = [];
  out.push(header("ShortcutMapData.gen.swift", doc.meta.source));
  out.push("");
  out.push("import Foundation");
  out.push("");
  out.push("/// One keyboard action of the M127 shortcut map: what it does, the");
  out.push("/// glyph the cheat sheet renders, and (for app entries) the canonical");
  out.push("/// accelerator text the global-hotkey conflict scan compares.");
  out.push("public struct ShortcutMapEntry: Equatable, Sendable {");
  out.push("    /// The owning context id (`design/shortcuts.json`).");
  out.push("    public let context: String");
  out.push("    /// The stable action id.");
  out.push("    public let id: String");
  out.push("    /// What the action does (stable English, M121 gap).");
  out.push("    public let title: String");
  out.push("    /// The glyph the cheat sheet renders.");
  out.push("    public let glyph: String");
  out.push("    /// The canonical accelerator (`Cmd+M`), or `nil` for");
  out.push("    /// modifier-less keys that can never be global-hotkey candidates.");
  out.push("    public let accelerator: String?");
  out.push("    /// The `<context>.<id>` app entry this entry mirrors (T1");
  out.push("    /// alignment), or `nil` for app-only or config-owned actions.");
  out.push("    public let aligns: String?");
  out.push("    /// The honest note (why a key diverges or who owns the binding).");
  out.push("    public let note: String?");
  out.push("");
  out.push("    public init(");
  out.push("        context: String, id: String, title: String, glyph: String,");
  out.push("        accelerator: String?, aligns: String?, note: String?");
  out.push("    ) {");
  out.push("        self.context = context");
  out.push("        self.id = id");
  out.push("        self.title = title");
  out.push("        self.glyph = glyph");
  out.push("        self.accelerator = accelerator");
  out.push("        self.aligns = aligns");
  out.push("        self.note = note");
  out.push("    }");
  out.push("}");
  out.push("");
  out.push("public enum ShortcutMapData {");
  out.push("    /// Every entry of the map, context order (A2: the conflict scan");
  out.push("    /// and the cheat-sheet derivation both walk this list).");
  out.push("    public static let allEntries: [ShortcutMapEntry] = [");
  for (const context of doc.contexts) {
    out.push(`        // ${context.id} — ${context.window}`);
    for (const entry of context.entries) {
      // The Swift comparison text: the app accelerator as written, or
      // the Raycast shortcut rendered into the same grammar text — one
      // comparison form for the conflict scan and the alignment pins.
      const accelerator = entry.accelerator ?? raycastAcceleratorText(entry.raycast);
      const acceleratorSwift = accelerator == null ? "nil" : swiftString(accelerator);
      const aligns = entry.aligns == null ? "nil" : swiftString(entry.aligns);
      const note = entry.note == null ? "nil" : swiftString(entry.note);
      out.push(
        "        ShortcutMapEntry(" +
          `context: ${swiftString(context.id)}, id: ${swiftString(entry.id)}, ` +
          `title: ${swiftString(entry.title)}, glyph: ${swiftString(entry.glyph)}, ` +
          `accelerator: ${acceleratorSwift}, aligns: ${aligns}, note: ${note}),`
      );
    }
  }
  out.push("    ]");
  out.push("");
  out.push("    /// The context ids in map order (`ShortcutContext` mirrors).");
  out.push("    public static let contextIds: [String] = [");
  for (const context of doc.contexts) {
    out.push(`        ${swiftString(context.id)},`);
  }
  out.push("    ]");
  out.push("}");
  out.push("");
  return out.join("\n");
}

/** Renders the generated TS module (`packages/raycast/src/shortcutMap.gen.ts`). */
export function renderTsMap(doc) {
  validateShortcuts(doc);
  const out = [];
  out.push(header("shortcutMap.gen.ts", doc.meta.source));
  out.push("");
  out.push('import { Keyboard } from "@raycast/api";');
  out.push("");
  out.push("/** One keyboard action of the M127 shortcut map. */");
  out.push("export interface ShortcutMapEntry {");
  out.push("  /** The owning context id. */");
  out.push("  context: string;");
  out.push("  /** The stable action id. */");
  out.push("  id: string;");
  out.push("  /** What the action does (stable English, M121 gap). */");
  out.push("  title: string;");
  out.push("  /** The glyph the cheat sheet renders. */");
  out.push("  glyph: string;");
  out.push("  /** The canonical app accelerator (`Cmd+M`) when the entry binds");
  out.push("   * one — app entries as written, Raycast twins rendered into the");
  out.push("   * same grammar text (the alignment comparisons use this). */");
  out.push("  accelerator?: string;");
  out.push("  /** The Raycast `shortcut` value (`undefined` on app/global entries). */");
  out.push("  raycast?: { modifiers: Keyboard.KeyModifier[]; key: Keyboard.KeyEquivalent };");
  out.push("  /** The `<context>.<id>` entry this shortcut mirrors (T1 alignment). */");
  out.push("  aligns?: string;");
  out.push("  /** The honest note (why a key diverges or who owns the binding). */");
  out.push("  note?: string;");
  out.push("}");
  out.push("");
  out.push("/** Every entry of the map, context order (`design/shortcuts.json`). */");
  out.push("export const SHORTCUT_MAP: readonly ShortcutMapEntry[] = [");
  for (const context of doc.contexts) {
    out.push(`  // ${context.id} — ${context.window}`);
    for (const entry of context.entries) {
      const accelerator = entry.accelerator ?? raycastAcceleratorText(entry.raycast);
      const acceleratorTs = accelerator == null ? "undefined" : JSON.stringify(accelerator);
      const raycast = entry.raycast
        ? `{ modifiers: [${entry.raycast.modifiers.map((m) => JSON.stringify(m)).join(", ")}], key: ${JSON.stringify(entry.raycast.key)} }`
        : "undefined";
      const aligns = entry.aligns == null ? "undefined" : JSON.stringify(entry.aligns);
      const note = entry.note == null ? "undefined" : JSON.stringify(entry.note);
      out.push(
        "  { " +
          `context: ${JSON.stringify(context.id)}, id: ${JSON.stringify(entry.id)}, ` +
          `title: ${JSON.stringify(entry.title)}, glyph: ${JSON.stringify(entry.glyph)}, ` +
          `accelerator: ${acceleratorTs}, raycast: ${raycast}, aligns: ${aligns}, note: ${note} },`
      );
    }
  }
  out.push("] as const satisfies readonly ShortcutMapEntry[];");
  out.push("");
  out.push("/** The context ids in map order. */");
  out.push("export const SHORTCUT_CONTEXT_IDS = [");
  for (const context of doc.contexts) {
    out.push(`  ${JSON.stringify(context.id)},`);
  }
  out.push("] as const;");
  out.push("");
  return out.join("\n");
}

/** Renders the docs table section the `docs/keyboard.md` page embeds
 * (between the `shortcuts-map` markers the sync script rewrites). */
export function renderDocsTable(doc) {
  validateShortcuts(doc);
  const out = [];
  out.push("<!-- shortcuts-map:begin (generated by scripts/shortcuts/sync.mjs — edit design/shortcuts.json) -->");
  for (const context of doc.contexts) {
    out.push("");
    out.push(`### ${context.window}`);
    out.push("");
    out.push("| Key | Action | id |");
    out.push("|---|---|---|");
    for (const entry of context.entries) {
      out.push(`| \`${entry.glyph}\` | ${entry.title} | \`${context.id}.${entry.id}\` |`);
    }
    const notes = (context.entries ?? []).filter((e) => e.note);
    for (const entry of notes) {
      out.push("");
      out.push(`> \`${context.id}.${entry.id}\` — ${entry.note}`);
    }
  }
  out.push("");
  out.push("<!-- shortcuts-map:end -->");
  return out.join("\n");
}
