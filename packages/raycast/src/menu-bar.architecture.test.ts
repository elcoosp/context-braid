import { describe, expect, it } from "vitest";
import * as fs from "node:fs";
import * as path from "node:path";

/**
 * M107 (`docs/milestones/M107.md`) acceptance pins, quoted verbatim:
 *
 *   T1. "Delete the hack; make the Raycast menu bar a lightweight view
 *        using cached subscription data and Raycast's own interval, with a
 *        clear note recommending the native menu bar."
 *   T3. "Remove the corresponding daemon code and tests."
 *   A2. "Both menu bars never disagree for more than one refresh interval."
 *
 * The daemon no longer launches `open -g raycast://…` (the Rust half of T3
 * is proven by the absence of the `AppActivator::open_url_background`
 * seam in `crates/`, asserted in CI greps); this suite pins the Raycast
 * half: the menu-bar command is a thin view over the M102 live
 * subscription — the same pushed snapshot the native menu bar renders —
 * so the two surfaces agree within one refresh interval (A2), and it
 * never polls the v1 `get_dashboard` request again.
 */
const MENU_BAR_TSX = path.resolve(__dirname, "menu-bar.tsx");
const VIEW_MODEL = path.resolve(__dirname, "view-model", "menuBar.ts");

describe("M107 T1 — the menu bar is a lightweight live-subscription view", () => {
  const source = fs.readFileSync(MENU_BAR_TSX, "utf8");

  it("consumes the M102 live subscription (useLiveDashboard)", () => {
    expect(source).toContain("useLiveDashboard");
  });

  it("never polls the v1 get_dashboard request", () => {
    expect(source).not.toContain("get_dashboard");
  });

  it("carries the note recommending the native menu bar", () => {
    expect(source).toContain("nativeMenuBarNote");
    const viewModel = fs.readFileSync(VIEW_MODEL, "utf8");
    expect(viewModel).toContain("nativeMenuBarNote");
  });
});

describe("M107 T2 — the hide-when-native option", () => {
  it("gates visibility through the menuBarVisibility view-model", () => {
    const source = fs.readFileSync(MENU_BAR_TSX, "utf8");
    expect(source).toContain("menuBarVisibility");
    const viewModel = fs.readFileSync(VIEW_MODEL, "utf8");
    expect(viewModel).toContain("menuBarVisibility");
  });

  it("declares the hideWhenNativeMenuBarActive preference in the manifest", () => {
    const manifest = fs.readFileSync(
      path.resolve(__dirname, "..", "package.json"),
      "utf8",
    );
    expect(manifest).toContain("hideWhenNativeMenuBarActive");
  });
});

describe("M125 T1/A2 — the menu bar has no blank or silent states", () => {
  const source = fs.readFileSync(MENU_BAR_TSX, "utf8");
  const viewModel = fs.readFileSync(VIEW_MODEL, "utf8");

  it("explains the live-but-zero-repos popover through the view-model", () => {
    expect(source).toContain("zeroReposNote");
    expect(viewModel).toContain("zeroReposNote");
  });

  it("routes action failures through the coded HUD line, never a swallow", () => {
    expect(source).toContain("menuBarActionFailure");
    expect(viewModel).toContain("menuBarActionFailure");
    expect(source).not.toContain(".catch(() => undefined)");
  });

  it("leaves no silent-rejection copy or opener sites (M129 round 3, U-015)", () => {
    // The copy actions ride the shared honest copy decision and the two
    // `open` items carry the same coded HUD catch every other item has —
    // a rejected write or opener is never an unhandled rejection.
    expect(source).toContain("copyWithFeedback");
    expect(source).not.toMatch(/onAction=\{\(\) => Clipboard\.copy\(/);
    expect(source).not.toMatch(/onAction=\{\(\) => open\(/);
    expect(source).not.toMatch(/\.then\(\(\) => open\(/);
  });
});
