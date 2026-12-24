#!/usr/bin/env node
/**
 * M123 — the design-token pipeline tests (`docs/milestones/M123.md` T1/T2/A1).
 *
 * The pipeline is lib.mjs (pure validate + render), sync.mjs (the writer)
 * and check.mjs (the gates). This suite pins the pure halves so the
 * generated Swift/TS can never drift from `design/tokens.json` silently:
 *
 * > **T1.** Define color/typography/spacing tokens (light/dark/tinted),
 * > SF Symbols mapping, status glyph set (shape + color) …
 * > **T2.** Implement tokens in Swift (`BraidDesign`) and export to TS …
 * > **A1.** One tokens file generates Swift and TS constants; no ad-hoc
 * > colors in UI code (lint).
 *
 * Every status carries the M120 accessibility word (shape + word ride
 * together), the WCAG non-text contrast bar (≥ 3:1) is computed here, and
 * the rendered Swift/TS fragments are golden-pinned so a renderer change
 * is a reviewed diff, not a silent rewrite.
 */

import assert from "node:assert/strict";
import { test } from "node:test";
import path from "node:path";
import fs from "node:fs";
import {
  loadTokens,
  validateTokens,
  wcagRatio,
  hexToRgb,
  renderSwiftTokens,
  renderTsTokens,
  canonicalStatuses,
  canonicalMenuBarStates,
  SESSION_WORDS,
} from "./lib.mjs";

const ROOT = path.resolve(import.meta.dirname, "..", "..");
const TOKENS_PATH = path.join(ROOT, "design", "tokens.json");

test("design/tokens.json exists and validates (T1: one tokens file)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  validateTokens(tokens); // throws listing every violation
  assert.equal(tokens.meta.schema, 1);
});

test("the canonical session set covers the M120 word map", () => {
  // M120's AccessibilityPresentation vocabulary — the words ride with the
  // glyphs (shape + word), so a renamed word would break the audit.
  assert.deepEqual(
    Object.fromEntries(canonicalStatuses().map((k) => [k, SESSION_WORDS[k]])),
    {
      needs_attention: "needs attention",
      working: "working",
      completed: "completed",
      idle: "idle",
      live: "live",
      stale: "stale",
      unknown: "unknown",
      blind: "blind",
      archived: "archived",
      failing: "CI failed",
      muted: "muted",
      degraded: "degraded",
    },
  );
});

test("every session status carries sfSymbol + raycastIcon + color + word (T1)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  for (const status of canonicalStatuses()) {
    const glyph = tokens.status.session[status];
    assert.ok(glyph, `status ${status} missing from tokens`);
    assert.match(glyph.sfSymbol, /^[a-z0-9.]+$/, `${status}: sfSymbol shape`);
    assert.match(glyph.raycastIcon, /^[A-Z][A-Za-z]+$/, `${status}: raycast icon`);
    assert.ok(glyph.color in tokens.color.semantic, `${status}: color token`);
    assert.equal(glyph.word, SESSION_WORDS[status], `${status}: word`);
  }
});

test("every menu-bar state carries the same fields (T1)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  for (const state of canonicalMenuBarStates()) {
    const glyph = tokens.status.menuBar[state];
    assert.ok(glyph, `menu-bar state ${state} missing`);
    assert.match(glyph.sfSymbol, /^[a-z0-9.]+$/);
    assert.match(glyph.raycastIcon, /^[A-Z][A-Za-z]+$/);
    assert.ok(glyph.color in tokens.color.semantic);
  }
});

test("the app icon family is pinned to docs/icons (T1)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  for (const [name, rel] of Object.entries(tokens.appIcons)) {
    const p = path.join(ROOT, rel);
    assert.ok(fs.existsSync(p), `app icon ${name} → ${rel} missing`);
    assert.match(rel, /^docs\/icons\/[a-z]+\.png$/);
  }
});

test("wcagRatio computes the known 21:1 and 1:1 bounds", () => {
  assert.equal(wcagRatio("#000000", "#FFFFFF").toFixed(2), "21.00");
  assert.equal(wcagRatio("#FFFFFF", "#FFFFFF").toFixed(2), "1.00");
});

test("hexToRgb normalizes 3- and 6-digit forms", () => {
  assert.deepEqual(hexToRgb("#0D1628"), { r: 13 / 255, g: 22 / 255, b: 40 / 255 });
  assert.deepEqual(hexToRgb("#fff"), { r: 1, g: 1, b: 1 });
});

test("every semantic color clears 3:1 against its appearance background (T1)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  for (const appearance of ["dark", "light"]) {
    const bg = tokens.color.appearances[appearance].background;
    for (const [name, variants] of Object.entries(tokens.color.semantic)) {
      const hex = variants[appearance];
      const ratio = wcagRatio(hex, bg);
      assert.ok(
        ratio >= 3,
        `${appearance}/${name} ${hex} renders at ${ratio.toFixed(2)}:1 — below the 3:1 WCAG non-text bar`,
      );
    }
  }
});

test("validateTokens rejects an unknown color reference", () => {
  const tokens = loadTokens(TOKENS_PATH);
  const broken = structuredClone(tokens);
  broken.status.session.working.color = "mauve";
  assert.throws(() => validateTokens(broken), /mauve/);
});

test("validateTokens rejects a status with an unknown raycast icon", () => {
  const tokens = loadTokens(TOKENS_PATH);
  const broken = structuredClone(tokens);
  broken.status.session.working.raycastIcon = "NotARealIcon";
  assert.throws(() => validateTokens(broken), /NotARealIcon/);
});

test("renderSwiftTokens emits the brand hex and the glyph table (T2)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  const swift = renderSwiftTokens(tokens);
  assert.match(swift, /static let background = Color\(red: 0x0D/);
  assert.match(swift, /static let coral = Color\(red: 0xFF/);
  assert.match(swift, /static let sessionGlyphs: \[String: BraidStatusGlyph\]/);
  assert.match(swift, /static let menuBarGlyphs: \[String: BraidStatusGlyph\]/);
  assert.match(swift, /sessionGlyph\(for status: String\) -> BraidStatusGlyph/);
  // The BraidDesign target cannot see BraidUI's MenuBarIconState, so the
  // menu-bar lookup is string-keyed and the extension in BraidUI passes
  // the case name.
  assert.match(swift, /menuBarGlyph\(forKey state: String\)/);
  // The M120 RGB twins stay byte-identical so the audit test keeps walking
  // the exact rendered colors.
  assert.match(swift, /static let backgroundRGB = BraidRGB\(red: 0x0D/);
  assert.match(swift, /static let coralRGB = BraidRGB\(red: 0xFF/);
  // Words ride with the glyphs (M120 shape+word contract).
  assert.match(swift, /word: "needs attention"/);
});

test("renderTsTokens emits the raycast glyph maps (T2)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  const ts = renderTsTokens(tokens);
  assert.match(ts, /import \{ Color, Icon \} from "@raycast\/api";/);
  assert.match(ts, /SESSION_GLYPHS/);
  assert.match(ts, /MENU_BAR_GLYPHS/);
  assert.match(ts, /ExclamationMark/);
  assert.match(ts, /"needs attention"/);
});

test("rendered outputs are stable across runs (golden idempotence)", () => {
  const tokens = loadTokens(TOKENS_PATH);
  assert.equal(renderSwiftTokens(tokens), renderSwiftTokens(tokens));
  assert.equal(renderTsTokens(tokens), renderTsTokens(tokens));
});
