#!/usr/bin/env node
/**
 * M123 — the pure design-token pipeline (`docs/milestones/M123.md` T1/T2).
 *
 * Everything here is deterministic and side-effect free: `loadTokens` and
 * `validateTokens` read/validate `design/tokens.json`, `renderSwiftTokens`
 * and `renderTsTokens` emit the two generated constants files, and the
 * WCAG helpers back the scripted contrast bars. `sync.mjs` writes the
 * rendered outputs; `check.mjs` gates drift, ad-hoc colors and glyph
 * parity on top. Tests: `node --test scripts/design/check.test.mjs`.
 *
 * The tokens file is the single source A1 demands: one edit regenerates
 * the Swift `BraidDesign` constants and the Raycast TS constants so the
 * native surfaces and Raycast can never invent divergent status glyphs.
 */

import fs from "node:fs";
import path from "node:path";

/** The canonical session-status vocabulary: the M120 accessibility words
 * (shape + word ride together) extended with M37's `degraded` adapter
 * state. Order is the generated files' declaration order. */
export const SESSION_STATUS_ORDER = [
  "needs_attention",
  "working",
  "completed",
  "idle",
  "live",
  "stale",
  "degraded",
  "unknown",
  "blind",
  "archived",
  "failing",
  "muted",
];

/** The accessibility word per canonical session status (M120 T2). */
export const SESSION_WORDS = {
  needs_attention: "needs attention",
  working: "working",
  completed: "completed",
  idle: "idle",
  live: "live",
  stale: "stale",
  degraded: "degraded",
  unknown: "unknown",
  blind: "blind",
  archived: "archived",
  failing: "CI failed",
  muted: "muted",
};

/** The app-level menu-bar states (`MenuBarIconState`, M92). */
export const MENU_BAR_ORDER = [
  "idle",
  "working",
  "needsAttention",
  "completed",
  "paused",
  "disconnected",
];

/** The semantic color tokens every glyph tint references. */
export const SEMANTIC_COLORS = ["attention", "working", "ready", "warning", "neutral"];

/** The motion easing curves `BraidMotion` knows how to render as a
 * SwiftUI `Animation` (M124 T1). Validation rejects anything else so the
 * hand-written Swift mapping stays total. */
export const MOTION_CURVES = ["easeIn", "easeOut", "easeInOut", "linear"];

/** The per-appearance color variant keys the schema carries. */
const COLOR_VARIANTS = ["dark", "light", "highContrastDark", "highContrastLight"];

/** The raycast palette members a status tint may resolve to. Pinned here
 * so validation does not depend on parsing the installed package types;
 * the generated TS file references `Icon.<member>`/`Color.<member>` for
 * real, so a member that stops existing fails the CI typecheck. */
export const RAYCAST_ICON_MEMBERS = [
  "Archive",
  "BellDisabled",
  "Bolt",
  "BoltDisabled",
  "CheckCircle",
  "Circle",
  "Clock",
  "ExclamationMark",
  "EyeSlash",
  "Gear",
  "Moon",
  "Pause",
  "QuestionMark",
  "Warning",
];
export const RAYCAST_COLOR_MEMBERS = [
  "Red",
  "Orange",
  "Yellow",
  "Green",
  "Blue",
  "SecondaryText",
];

/** The raycast color each semantic token resolves to (the platform palette
 * is fixed, so the mapping is part of the schema, not per status). */
const SEMANTIC_TO_RAYCAST = {
  attention: "Red",
  working: "Blue",
  ready: "Green",
  warning: "Orange",
  neutral: "SecondaryText",
};

/** Read and parse the tokens file. Throws a wrapped SyntaxError. */
export function loadTokens(tokensPath) {
  return JSON.parse(fs.readFileSync(tokensPath, "utf8"));
}

/** Validate the token document; throws listing every violation. */
export function validateTokens(tokens) {
  const problems = [];
  const add = (m) => problems.push(m);

  if (tokens.meta?.schema !== 1) add("meta.schema must be 1");
  for (const appearance of ["dark", "light"]) {
    const set = tokens.color?.appearances?.[appearance];
    if (!set) add(`color.appearances.${appearance} missing`);
    else
      for (const key of ["background", "surface", "primaryText", "secondaryText"])
        if (!isHex(set[key])) add(`appearances.${appearance}.${key} must be a hex color`);
  }
  for (const [name, variants] of Object.entries(tokens.color?.semantic ?? {})) {
    if (!SEMANTIC_COLORS.includes(name)) add(`unknown semantic color ${name}`);
    for (const variant of COLOR_VARIANTS)
      if (!isHex(variants[variant])) add(`semantic ${name}.${variant} must be a hex color`);
  }
  if (typeof tokens.spacing?.cardSpacing !== "number") add("spacing.cardSpacing must be a number");
  if (typeof tokens.spacing?.cornerRadius !== "number") add("spacing.cornerRadius must be a number");

  // M124 T1: the motion vocabulary. The A1 budgets are pinned verbatim
  // from the plan row (`docs/milestones/M124.md`), so a "helpful" budget
  // relaxation in the tokens file fails validation here.
  if (!tokens.motion) add("motion section missing");
  else {
    if (tokens.motion.reduceMotion?.policy !== "none")
      add(`motion.reduceMotion.policy must be "none" (the M120 contract)`);
    const durationKeys = Object.keys(tokens.motion.durations ?? {});
    if (durationKeys.length === 0) add("motion.durations missing");
    for (const [name, spec] of Object.entries(tokens.motion.durations ?? {})) {
      if (!Number.isInteger(spec.ms) || spec.ms < 50 || spec.ms > 2000)
        add(`motion.durations.${name}.ms must be an integer within 50…2000`);
      if (!MOTION_CURVES.includes(spec.curve))
        add(`motion.durations.${name}: unknown curve ${spec.curve} (use ${MOTION_CURVES.join(", ")})`);
      if (typeof spec.usedFor !== "string" || spec.usedFor.length <= 8)
        add(`motion.durations.${name}.usedFor must name the consumer`);
    }
    const dismiss = tokens.motion.toastDismissAfterMs;
    if (!Number.isInteger(dismiss) || dismiss < 2000 || dismiss > 10_000)
      add("motion.toastDismissAfterMs must be an integer within 2000…10000");
    const budgets = tokens.motion.latencyBudgets ?? {};
    if (budgets.listNavigationP95Ms !== 50 || budgets.actionP95Ms !== 100)
      add("motion.latencyBudgets must pin listNavigationP95Ms = 50 and actionP95Ms = 100 (M124 A1)");
    if (typeof budgets.source !== "string" || !budgets.source.includes("M124 A1"))
      add("motion.latencyBudgets.source must cite M124 A1");
  }

  const sessionKeys = Object.keys(tokens.status?.session ?? {});
  const expectedSession = SESSION_STATUS_ORDER.join(",");
  if (sessionKeys.join(",") !== expectedSession)
    add(`status.session keys must be exactly ${expectedSession}`);
  for (const [status, glyph] of Object.entries(tokens.status?.session ?? {})) {
    if (!RAYCAST_ICON_MEMBERS.includes(glyph.raycastIcon))
      add(`status.session.${status}: unknown raycast icon ${glyph.raycastIcon}`);
    if (!SEMANTIC_COLORS.includes(glyph.color))
      add(`status.session.${status}: unknown color token ${glyph.color}`);
    if (glyph.word !== SESSION_WORDS[status])
      add(`status.session.${status}: word must be "${SESSION_WORDS[status]}"`);
    if (!/^[a-z0-9.]+$/.test(glyph.sfSymbol))
      add(`status.session.${status}: sfSymbol must be an SF Symbol name`);
  }
  const menuKeys = Object.keys(tokens.status?.menuBar ?? {});
  if (menuKeys.join(",") !== MENU_BAR_ORDER.join(","))
    add(`status.menuBar keys must be exactly ${MENU_BAR_ORDER.join(",")}`);
  for (const [state, glyph] of Object.entries(tokens.status?.menuBar ?? {})) {
    if (!RAYCAST_ICON_MEMBERS.includes(glyph.raycastIcon))
      add(`status.menuBar.${state}: unknown raycast icon ${glyph.raycastIcon}`);
    if (!SEMANTIC_COLORS.includes(glyph.color))
      add(`status.menuBar.${state}: unknown color token ${glyph.color}`);
    if (!/^[a-z0-9.]+$/.test(glyph.sfSymbol))
      add(`status.menuBar.${state}: sfSymbol must be an SF Symbol name`);
  }

  if (problems.length) throw new Error(`design/tokens.json invalid:\n- ${problems.join("\n- ")}`);
  return tokens;
}

/** The canonical status/state lists, exactly as validated. */
export const canonicalStatuses = () => [...SESSION_STATUS_ORDER];
export const canonicalMenuBarStates = () => [...MENU_BAR_ORDER];

/** 3-digit or 6-digit hex → {r,g,b} in 0…1. */
export function hexToRgb(hex) {
  let n = hex.replace(/^#/, "");
  if (n.length === 3) n = [...n].map((c) => c + c).join("");
  if (!/^[0-9A-Fa-f]{6}$/.test(n)) throw new Error(`not a hex color: ${hex}`);
  return {
    r: parseInt(n.slice(0, 2), 16) / 255,
    g: parseInt(n.slice(2, 4), 16) / 255,
    b: parseInt(n.slice(4, 6), 16) / 255,
  };
}

const isHex = (v) => typeof v === "string" && /^#[0-9A-Fa-f]{6}$/.test(v);

/** The WCAG 2.x relative luminance. */
export function relativeLuminance(hex) {
  const lin = (c) => (c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
  const { r, g, b } = hexToRgb(hex);
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

/** The WCAG 2.x contrast ratio (1…21) between two hex colors. */
export function wcagRatio(a, b) {
  const l1 = relativeLuminance(a);
  const l2 = relativeLuminance(b);
  const [hi, lo] = l1 >= l2 ? [l1, l2] : [l2, l1];
  return (hi + 0.05) / (lo + 0.05);
}

function swiftColor(hex) {
  const n = hex.replace(/^#/, "").toUpperCase();
  return `Color(red: 0x${n.slice(0, 2)} / 255.0, green: 0x${n.slice(2, 4)} / 255.0, blue: 0x${n.slice(4, 6)} / 255.0)`;
}

function swiftRgb(hex) {
  const n = hex.replace(/^#/, "").toUpperCase();
  return `BraidRGB(red: 0x${n.slice(0, 2)} / 255.0, green: 0x${n.slice(2, 4)} / 255.0, blue: 0x${n.slice(4, 6)} / 255.0)`;
}

/** The doc comment both generated files carry. */
function header(route, source) {
  return [
    "//",
    `// ${route} — GENERATED from \`design/tokens.json\` by \`scripts/design/sync.mjs\`.`,
    "// DO NOT EDIT: run `pnpm run design:sync` after editing the tokens file.",
    "//",
    `// M123 T2 (\`docs/milestones/M123.md\`): one tokens file generates the`,
    "// Swift and TS constants (A1), so the native surfaces and Raycast render",
    `// identical status glyphs (A2). Source of truth: ${source}.`,
    "//",
  ].join("\n");
}

/** Render the Swift `GeneratedTokens.swift` source. */
export function renderSwiftTokens(tokens) {
  validateTokens(tokens);
  const dark = tokens.color.appearances.dark;
  const semantic = tokens.color.semantic;
  const out = [];
  out.push(header("GeneratedTokens.swift", "M123 T2"));
  out.push("");
  out.push("import SwiftUI");
  out.push("");
  out.push("/// One status presentation: the SF Symbol shape, the semantic tint and");
  out.push("/// the accessibility word (M120 shape+word), generated from the tokens.");
  out.push("public struct BraidStatusGlyph: Equatable {");
  out.push("    public let symbol: String");
  out.push("    public let color: Color");
  out.push("    /// `nil` on the app-level menu-bar states (they carry no word).");
  out.push("    public let word: String?");
  out.push("");
  out.push("    public init(symbol: String, color: Color, word: String?) {");
  out.push("        self.symbol = symbol");
  out.push("        self.color = color");
  out.push("        self.word = word");
  out.push("    }");
  out.push("}");
  out.push("");
  out.push("public extension BraidDesign {");
  out.push("    // MARK: Palette (dark is the shipped appearance; the light and");
  out.push("    // increase-contrast variants ride the same audit math in");
  out.push("    // `ContrastTokens.swift` / `AccessibilityPresentationTests`).");
  for (const [name, hex] of Object.entries({
    background: dark.background,
    surface: dark.surface,
    primaryText: dark.primaryText,
    secondaryText: dark.secondaryText,
  })) {
    out.push(`    /// ${name} (\`${hex}\`, appearance dark).`);
    out.push(`    static let ${name} = ${swiftColor(hex)}`);
  }
  for (const name of SEMANTIC_COLORS) {
    out.push(`    /// ${semantic[name].note}`);
    out.push(`    static let ${name} = ${swiftColor(semantic[name].dark)}`);
    out.push(`    /// The Increase Contrast variant of ${name} (\`${semantic[name].highContrastDark}\`).`);
    out.push(`    static let highContrast${name[0].toUpperCase()}${name.slice(1)} = ${swiftColor(semantic[name].highContrastDark)}`);
  }
  // The brand names every existing view already consumes (M90's scaffold
  // vocabulary), pinned to the same semantic tokens.
  out.push("    /// The coral accent — the attention token (alerts, needs-attention).");
  out.push(`    static let coral = ${swiftColor(semantic.attention.dark)}`);
  out.push("    /// The cyan accent — the working token (live sessions, links).");
  out.push(`    static let cyan = ${swiftColor(semantic.working.dark)}`);
  out.push("");
  out.push("    // MARK: Spacing & typography data (`spacing` keeps the M90 name the");
  out.push("    // views already consume; the tokens file spells it `cardSpacing`).");
  out.push("    /// Vertical rhythm between dashboard cards.");
  out.push(`    static let spacing = CGFloat(${tokens.spacing.cardSpacing})`);
  out.push("    /// Card corner radius.");
  out.push(`    static let cornerRadius = CGFloat(${tokens.spacing.cornerRadius})`);
  out.push("    /// The debug-surface font size the hand-written `debugFont` uses.");
  out.push(`    static let debugFontSize = CGFloat(${tokens.typography.debug.defaultSize})`);
  out.push("");
  out.push("    // MARK: Motion (M124 T1, `docs/milestones/M124.md`): the durations,");
  out.push("    // curves and budgets `BraidMotion` renders. Under Reduce Motion the");
  out.push("    // hand-written core returns no animation at all (the M120 contract");
  out.push("    // — `motion.reduceMotion.policy == \"none\"`).");
  for (const [name, spec] of Object.entries(tokens.motion.durations)) {
    out.push(`    /// ${spec.usedFor} (${spec.ms} ms, ${spec.curve}).`);
    out.push(`    static let ${name}Ms = ${spec.ms}`);
    out.push(`    static let ${name}Curve = "${spec.curve}"`);
  }
  out.push("    /// Non-blocking toasts auto-dismiss after this many milliseconds.");
  out.push(`    static let toastDismissAfterMs = ${tokens.motion.toastDismissAfterMs}`);
  out.push(`    /// ${tokens.motion.latencyBudgets.source} — the list-navigation p95 budget.`);
  out.push(`    static let listNavigationBudgetMs = ${tokens.motion.latencyBudgets.listNavigationP95Ms}`);
  out.push("    /// The action p95 budget (input → paint, M124 A1).");
  out.push(`    static let actionBudgetMs = ${tokens.motion.latencyBudgets.actionP95Ms}`);
  out.push("    /// The cheat-sheet open p95 budget (M127 A1).");
  out.push(`    static let cheatSheetBudgetMs = ${tokens.motion.latencyBudgets.cheatSheetOpenP95Ms ?? 100}`);
  out.push("");
  out.push("    // MARK: The M120 scripted-audit RGB twins (arithmetic over exactly");
  out.push("    // what renders; `AccessibilityPresentationTests` walks these).");
  for (const [name, hex] of Object.entries({
    backgroundRGB: dark.background,
    surfaceRGB: dark.surface,
    primaryTextRGB: dark.primaryText,
    secondaryTextRGB: dark.secondaryText,
    coralRGB: semantic.attention.dark,
    cyanRGB: semantic.working.dark,
    highContrastCoralRGB: semantic.attention.highContrastDark,
    highContrastCyanRGB: semantic.working.highContrastDark,
    readyRGB: semantic.ready.dark,
    warningRGB: semantic.warning.dark,
    neutralRGB: semantic.neutral.dark,
  })) {
    out.push(`    /// ${name.replace(/RGB$/, "")} (\`${hex}\`).`);
    out.push(`    static let ${name} = ${swiftRgb(hex)}`);
  }
  out.push("");
  out.push("    // MARK: Status glyph tables (A2: one shape + color + word per");
  out.push("    // status, shared by every surface).");
  out.push("    /// The session-status vocabulary, keyed by the wire strings.");
  out.push("    static let sessionGlyphs: [String: BraidStatusGlyph] = [");
  for (const status of canonicalStatuses()) {
    const g = tokens.status.session[status];
    out.push(
      `        "${status}": BraidStatusGlyph(symbol: "${g.sfSymbol}", color: Self.${g.color}, word: "${g.word}"),`,
    );
  }
  out.push("    ]");
  out.push("");
  out.push("    /// The app-level menu-bar states, keyed by the `MenuBarIconState`");
  out.push("    /// case names (the enum lives in BraidUI, so the lookup is a string).");
  out.push("    static let menuBarGlyphs: [String: BraidStatusGlyph] = [");
  for (const state of canonicalMenuBarStates()) {
    const g = tokens.status.menuBar[state];
    out.push(`        "${state}": BraidStatusGlyph(symbol: "${g.sfSymbol}", color: Self.${g.color}, word: nil),`);
  }
  out.push("    ]");
  out.push("");
  out.push("    /// The glyph for one session status; an unrecognized status");
  out.push("    /// degrades to the honest unknown indicator (INV-15).");
  out.push("    static func sessionGlyph(for status: String) -> BraidStatusGlyph {");
  out.push("        sessionGlyphs[status] ?? Self.unknownGlyph");
  out.push("    }");
  out.push("");
  out.push("    /// The glyph for one menu-bar state, by case name; an unrecognized");
  out.push("    /// state falls back to idle (the honest no-activity shape).");
  out.push("    static func menuBarGlyph(forKey state: String) -> BraidStatusGlyph {");
  out.push("        menuBarGlyphs[state] ?? Self.idleMenuBarGlyph");
  out.push("    }");
  out.push("");
  out.push("    /// The honest unknown presentation (INV-15: never an empty label).");
  out.push(`    static let unknownGlyph = BraidStatusGlyph(symbol: "${tokens.status.session.unknown.sfSymbol}", color: Self.neutral, word: "${tokens.status.session.unknown.word}")`);
  out.push("    /// The idle menu-bar fallback glyph.");
  out.push(`    static let idleMenuBarGlyph = BraidStatusGlyph(symbol: "${tokens.status.menuBar.idle.sfSymbol}", color: Self.neutral, word: nil)`);
  out.push("}");
  out.push("");
  return out.join("\n");
}

/** Render the Raycast `designTokens.gen.ts` source. */
export function renderTsTokens(tokens) {
  validateTokens(tokens);
  const semantic = tokens.color.semantic;
  const out = [];
  out.push(header("designTokens.gen.ts", "M123 T2"));
  out.push("");
  out.push("import { Color, Icon } from \"@raycast/api\";");
  out.push("");
  out.push("/** The canonical session-status vocabulary (the wire strings). */");
  out.push(`export const CANONICAL_SESSION_STATUSES = [`);
  for (const status of canonicalStatuses()) out.push(`  "${status}",`);
  out.push("] as const;");
  out.push("");
  out.push("export type SessionStatus = (typeof CANONICAL_SESSION_STATUSES)[number];");
  out.push("");
  out.push("/** The app-level menu-bar states (`MenuBarIconState` case names). */");
  out.push(`export const CANONICAL_MENU_BAR_STATES = [`);
  for (const state of canonicalMenuBarStates()) out.push(`  "${state}",`);
  out.push("] as const;");
  out.push("");
  out.push("export type MenuBarState = (typeof CANONICAL_MENU_BAR_STATES)[number];");
  out.push("");
  out.push("/** One status presentation: the Raycast icon, the semantic tint and");
  out.push(" * the accessibility word (`word` is `null` on menu-bar states, which");
  out.push(" * carry no word). The same table exists in Swift");
  out.push(" * (`BraidDesign.sessionGlyphs`) — A2 keeps both surfaces on it. */");
  out.push("export interface StatusGlyph {");
  out.push("  icon: Icon;");
  out.push("  tintColor: Color;");
  out.push("  word: string | null;");
  out.push("}");
  out.push("");
  out.push("export const SESSION_GLYPHS: Record<SessionStatus, StatusGlyph> = {");
  for (const status of canonicalStatuses()) {
    const g = tokens.status.session[status];
    out.push(
      `  ${status}: { icon: Icon.${g.raycastIcon}, tintColor: Color.${SEMANTIC_TO_RAYCAST[g.color]}, word: "${g.word}" },`,
    );
  }
  out.push("};");
  out.push("");
  out.push("export const MENU_BAR_GLYPHS: Record<MenuBarState, StatusGlyph> = {");
  for (const state of canonicalMenuBarStates()) {
    const g = tokens.status.menuBar[state];
    out.push(
      `  ${state}: { icon: Icon.${g.raycastIcon}, tintColor: Color.${SEMANTIC_TO_RAYCAST[g.color]}, word: null },`,
    );
  }
  out.push("};");
  out.push("");
  out.push("/** The glyph for one session status; an unrecognized status degrades");
  out.push(" * to the honest unknown indicator (INV-15). */");
  out.push("export function sessionGlyph(status: string): StatusGlyph {");
  out.push("  return SESSION_GLYPHS[status as SessionStatus] ?? SESSION_GLYPHS.unknown;");
  out.push("}");
  out.push("");
  return out.join("\n");
}
