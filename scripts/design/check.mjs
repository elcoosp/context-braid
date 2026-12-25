#!/usr/bin/env node
/**
 * M123 — the design-system gates (`docs/milestones/M123.md` A1/A2).
 *
 * Runs in CI on every PR (`ci.yml` js job) and locally via
 * `pnpm run design:check`. Five gate groups:
 *
 * 1. **Drift** — the committed generated files match a fresh render of
 *    `design/tokens.json` (A1: "one tokens file generates Swift and TS
 *    constants" — an edit to either generated file without re-syncing
 *    fails here, the same contract as `xtask codegen --check`).
 * 2. **A1 color lint** — no ad-hoc status colors in UI code: the TS
 *    view-model layer may not name hex literals or the Raycast status
 *    palette; the Swift app/UI targets may not construct `Color(red:)`,
 *    literal status `systemName:` glyphs or `.foregroundStyle(.<system>)`
 *    status colors outside the design layer and the chrome allowlist.
 * 3. **A2 parity** — the four status surfaces (native menu bar, Raycast,
 *    notifications/app rows, widgets) resolve through the generated
 *    glyph tables; the pre-M123 per-surface switch statements are gone.
 * 4. **Contrast** — the WCAG bars over the exact token hexes: status
 *    tints ≥ 3:1 (non-text, WCAG 1.4.11) and the text pairs ≥ 4.5:1
 *    (WCAG 1.4.3) in both appearances, mirroring the M120 Swift audit.
 * 5. **Motion** — M124 T1: no ad-hoc `Animation` duration/curve literals
 *    in the app/UI targets; every transition resolves through
 *    `BraidMotion` so Reduce Motion and the token budgets stay in one
 *    place (the motion twin of gate 2).
 */

import fs from "node:fs";
import path from "node:path";
import {
  loadTokens,
  renderSwiftTokens,
  renderTsTokens,
  wcagRatio,
  SEMANTIC_COLORS,
} from "./lib.mjs";

const ROOT = path.resolve(import.meta.dirname, "..", "..");
const failures = [];
const fail = (message) => failures.push(message);

// ---------------------------------------------------------------------------
// 1. Drift between design/tokens.json and the generated files.
// ---------------------------------------------------------------------------
const tokens = loadTokens(path.join(ROOT, "design", "tokens.json"));
for (const [rel, render] of [
  ["packages/swift-client/Sources/BraidDesign/GeneratedTokens.swift", renderSwiftTokens],
  ["packages/raycast/src/designTokens.gen.ts", renderTsTokens],
]) {
  const current = fs.readFileSync(path.join(ROOT, rel), "utf8");
  if (current !== render(tokens)) {
    fail(`${rel} is out of date with design/tokens.json — run \`pnpm run design:sync\``);
  }
}

// ---------------------------------------------------------------------------
// 2. A1 — the ad-hoc color lint.
// ---------------------------------------------------------------------------

/** Walk a directory for source files. */
function walk(dir, predicate) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(p, predicate));
    else if (predicate(p)) out.push(p);
  }
  return out;
}

const rel = (p) => path.relative(ROOT, p).replaceAll(path.sep, "/");

// --- TS: the Raycast view-model layer must be token-driven. ---
const RAYCAST_SRC = path.join(ROOT, "packages", "raycast", "src");
const tsAllowlist = {
  // Chrome components: per-empty-state/error icons are UI chrome, not the
  // session status vocabulary; they adopt the tokens with M124's surface
  // polish pass (the M123 completion notes track this). FailureState
  // joined in M127's micro-debt pass — M125 landed it after the M123
  // allowlist was written and never ran the gate.
  chromeFiles: [
    "components/EmptyState.tsx",
    "components/DetailPane.tsx",
    "components/FailureState.tsx",
  ],
  // Command surfaces whose Icon.* members are action affordances (open
  // settings, mute toggle, setup checklist), not status rendering; the
  // color lint below still applies to them.
  iconChromeFiles: [
    "agent-inbox.tsx",
    "components/ActionsPanel.tsx",
    "index.tsx",
    "setup-wizard.tsx",
    "menu-bar.tsx",
  ],
};

for (const file of walk(RAYCAST_SRC, (p) => /\.(ts|tsx)$/.test(p))) {
  const r = rel(file);
  if (r.endsWith(".gen.ts") || r.endsWith(".test.ts") || r.endsWith(".test.tsx")) continue;
  const src = fs.readFileSync(file, "utf8");
  const chrome = tsAllowlist.chromeFiles.some((c) => r.endsWith(c));
  const iconChrome = tsAllowlist.iconChromeFiles.some((c) => r.endsWith(c));

  // Hex literals are never allowed in UI code.
  const hexMatches = src.match(/#[0-9A-Fa-f]{6}\b/g) ?? [];
  if (hexMatches.length) fail(`${r}: ${hexMatches.length} hard-coded hex color(s) — use designTokens.gen`);
  if (chrome) continue;

  // The Raycast status palette (text-hierarchy colors stay allowed).
  for (const line of src.split("\n")) {
    const m = line.match(/Color\.(Red|Orange|Yellow|Green|Blue)\b/);
    if (m) fail(`${r}: ad-hoc status color Color.${m[1]} — use designTokens.gen`);
    if (iconChrome) continue;
    const g = line.match(
      /Icon\.(ExclamationMark|Bolt|BoltDisabled|CheckCircle|Circle|Clock|Gear|Moon|Pause|QuestionMark|EyeSlash|Archive|BellDisabled|Warning)\b/,
    );
    if (g) fail(`${r}: ad-hoc status icon Icon.${g[1]} — use designTokens.gen`);
  }
}

// --- Swift: app + UI targets consume the design layer. ---
const SWIFT_SCOPES = [
  "apps/ContextBraid/ContextBraid",
  "apps/ContextBraid/Widgets",
  "packages/swift-client/Sources/BraidUI",
  "packages/swift-client/Sources/BraidWidgets",
  "packages/swift-client/Sources/BraidIntents",
];
const swiftAllowlist = {
  // Chrome surfaces: onboarding/permissions/shortcuts/status icons are not
  // the session status vocabulary (tracked for adoption in M124+).
  chromeFiles: [
    "apps/ContextBraid/ContextBraid/OnboardingView.swift",
    "apps/ContextBraid/ContextBraid/PermissionsView.swift",
    "apps/ContextBraid/ContextBraid/ShortcutsView.swift",
    "apps/ContextBraid/ContextBraid/PaletteView.swift",
  ],
  // Non-status glyph literals allowed in otherwise token-driven files:
  // the widget row's open-in-browser and mute ACTION buttons (affordances,
  // not state rendering).
  literalSymbols: ["arrow.up.right.square", "bell.slash"],
  // The hierarchy modifiers are text styles, not status colors.
  hierarchyModifiers: ["secondary", "primary"],
};

for (const scope of SWIFT_SCOPES) {
  const dir = path.join(ROOT, scope);
  if (!fs.existsSync(dir)) continue;
  for (const file of walk(dir, (p) => p.endsWith(".swift"))) {
    const r = rel(file);
    if (r.endsWith("/BraidDesign/") || r.includes("BraidDesign/")) continue;
    const src = fs.readFileSync(file, "utf8");
    const chrome = swiftAllowlist.chromeFiles.includes(r);

    const colorLiteral = (src.match(/Color\(red:/g) ?? []).length;
    if (colorLiteral) fail(`${r}: ${colorLiteral} Color(red:) literal(s) — BraidDesign owns the palette`);

    for (const line of src.split("\n")) {
      const symbol = line.match(/systemName: "([a-z0-9.]+)"/);
      if (symbol && !swiftAllowlist.literalSymbols.includes(symbol[1]) && !chrome) {
        fail(`${r}: literal status glyph "${symbol[1]}" — use BraidDesign.sessionGlyph/menuBarGlyph`);
      }
      const style = line.match(/\.foregroundStyle\((Color\.)?\.(orange|blue|green|red|yellow|purple|pink|gray)\)/);
      if (style && !chrome) {
        fail(`${r}: ad-hoc status tint .${style[2]} — use the BraidDesign tokens`);
      }
    }
  }
}

// ---------------------------------------------------------------------------
// 3. A2 — every surface resolves through the generated tables.
// ---------------------------------------------------------------------------

/** `file must contain needle` — a positive parity pin. */
function mustContain(relPath, needle, why) {
  const src = fs.readFileSync(path.join(ROOT, relPath), "utf8");
  if (!src.includes(needle)) fail(`${relPath}: ${why} (missing "${needle}")`);
}

/** `file must not contain needle` — the drift this train removed. */
function mustNotContain(relPath, needle, why) {
  const src = fs.readFileSync(path.join(ROOT, relPath), "utf8");
  if (src.includes(needle)) fail(`${relPath}: ${why} (found "${needle}")`);
}

mustContain("packages/raycast/src/view-model/menuBar.ts", 'from "../designTokens.gen"', "A2: the Raycast menu bar renders the generated glyph table");
mustContain("packages/raycast/src/view-model/status.ts", 'from "../designTokens.gen"', "A2: the Raycast status badges use the generated tints");
mustContain("packages/swift-client/Sources/BraidUI/MenuBarState.swift", "menuBarGlyph(forKey:", "A2: the native menu bar renders the generated glyph table");
mustContain("packages/swift-client/Sources/BraidUI/AccessibilityPresentation.swift", "sessionGlyph(for:", "A2: the accessibility presentation (rows, chips, notifications wording) reads the generated table");
mustNotContain("packages/swift-client/Sources/BraidUI/AccessibilityPresentation.swift", 'case "needs_attention"', "A2: the word map is generated, not re-typed as a switch");
mustNotContain("apps/ContextBraid/Widgets/BraidWidgetViews.swift", "BraidGlyphs", "A2: the widgets render the shared generated table (the local vocabulary is gone)");
mustNotContain("apps/ContextBraid/ContextBraid/SessionDetailView.swift", "Color.red", "A2: the session-detail status tints come from the tokens");

// ---------------------------------------------------------------------------
// 4. Contrast — WCAG over the exact token hexes (the Node twin of the
// M120 `AccessibilityPresentationTests` audit inventory).
// ---------------------------------------------------------------------------
const appearances = tokens.color.appearances;
for (const appearance of ["dark", "light"]) {
  const set = appearances[appearance];
  for (const text of ["primaryText", "secondaryText"]) {
    for (const bg of ["background", "surface"]) {
      const ratio = wcagRatio(set[text], set[bg]);
      if (ratio < 4.5) {
        fail(`${appearance} ${text} on ${bg} renders at ${ratio.toFixed(2)}:1 — below the 4.5:1 WCAG AA text bar`);
      }
    }
  }
  for (const name of SEMANTIC_COLORS) {
    const hex = tokens.color.semantic[name][appearance];
    for (const bg of ["background", "surface"]) {
      const ratio = wcagRatio(hex, set[bg]);
      if (ratio < 3) {
        fail(`${appearance} ${name} on ${bg} renders at ${ratio.toFixed(2)}:1 — below the 3:1 WCAG non-text bar`);
      }
    }
  }
}

// ---------------------------------------------------------------------------
// 5. Motion — M124 T1/A1: every animation decision rides `BraidMotion`
// (the motion twin of the A1 color lint): no ad-hoc `Animation` factory
// literals in the app/UI targets, and the A1 latency budgets stay pinned
// to the plan row in the tokens file (validated in lib.mjs, asserted on
// the Swift side by `MotionTokensTests`).
// ---------------------------------------------------------------------------
const ANIMATION_LITERAL =
  /\.(easeIn|easeOut|easeInOut|linear)\(duration:|Animation\.(easeIn|easeOut|easeInOut|linear|spring)|withAnimation\s*\(/;
for (const scope of SWIFT_SCOPES) {
  const dir = path.join(ROOT, scope);
  if (!fs.existsSync(dir)) continue;
  for (const file of walk(dir, (p) => p.endsWith(".swift"))) {
    const r = rel(file);
    if (r.includes("BraidDesign/")) continue;
    const src = fs.readFileSync(file, "utf8");
    for (const [i, line] of src.split("\n").entries()) {
      if (ANIMATION_LITERAL.test(line)) {
        fail(
          `${r}:${i + 1}: ad-hoc animation literal — resolve durations/curves through BraidMotion (M124 T1)`,
        );
      }
    }
  }
}

// ---------------------------------------------------------------------------
if (failures.length) {
  console.error(`design:check failed (${failures.length}):`);
  for (const f of failures) console.error(`  - ${f}`);
  process.exit(1);
}
console.log(
  "design:check ok — generated outputs fresh, A1 lint clean, A2 parity pinned, WCAG bars clear, motion tokenized",
);
