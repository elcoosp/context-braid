import { describe, expect, it } from "vitest";
import { Color, Icon } from "@context-braid/testkit/raycast-api";
import {
  formatSubmenuTitle,
  formatTabTitle,
  getProjectIcon,
  getTabPlatform,
  getTabStatusIcon,
  isProjectActive,
  menuBarChrome,
  menuBarVisibility,
  nativeMenuBarNote,
  projectSectionTitle,
  truncateTitle,
} from "./menuBar";
import { SESSION_GLYPHS, MENU_BAR_GLYPHS } from "../designTokens.gen";
import { makeProject, makeTab } from "./fixtures";
import type { AgentStatus } from "@context-braid/client";

/**
 * Behavior-parity tests for the menu-bar view-models (M101 T1 — extracted
 * from the menu-bar command so the command stays within the A1 line
 * budget). INV-05 pins the 38-char truncation and the badge-in-title rule.
 */
describe("view-model/menuBar", () => {
  it("truncates titles at 38 chars and collapses whitespace (INV-05)", () => {
    expect(truncateTitle("a   b")).toBe("a b");
    expect(truncateTitle("t".repeat(50)).length).toBe(38);
    expect(truncateTitle("t".repeat(50)).endsWith("…")).toBe(true);
  });

  it("resolves platform labels through the registry only (M35 T3)", () => {
    expect(getTabPlatform({ url: "https://chat.z.ai/c/1" })).toBe("Z.ai");
    expect(getTabPlatform({ url: "https://example.com" })).toBeNull();
    // A URL that merely contains a host as a substring is not a platform.
    expect(
      getTabPlatform({ url: "https://example.com/?ref=chat.z.ai" }),
    ).toBeNull();
  });

  it("formats tab titles with a platform prefix and truncated summary", () => {
    expect(formatTabTitle(makeTab({ title: "Fix the login redirect" }))).toBe(
      "Z.ai — Fix the login redirect",
    );
    expect(
      formatTabTitle(
        makeTab({ url: "https://example.com", title: "Search - ChatGPT" }),
      ),
    ).toBe("Chrome • Search");
  });

  it("maps tab statuses to the menu-bar icons (M123 A2: the generated token table)", () => {
    expect(getTabStatusIcon(makeTab({ status: "needs_attention" }))).toEqual({
      source: SESSION_GLYPHS.needs_attention.icon,
      tintColor: SESSION_GLYPHS.needs_attention.tintColor,
    });
    // The pre-M123 Bolt/Orange pick is gone: working is the canonical
    // gearshape on the working cyan, the same pair the widgets render.
    expect(getTabStatusIcon(makeTab({ status: "working" }))).toEqual({
      source: SESSION_GLYPHS.working.icon,
      tintColor: SESSION_GLYPHS.working.tintColor,
    });
    // A known status renders its canonical glyph even when focused; the
    // focused-eye fallback stays chrome for unrecognized/platform tabs.
    expect(
      getTabStatusIcon(makeTab({ status: "idle", is_focused: true })),
    ).toEqual({
      source: SESSION_GLYPHS.idle.icon,
      tintColor: SESSION_GLYPHS.idle.tintColor,
    });
    expect(getTabStatusIcon(makeTab({ status: "idle" }))).toEqual({
      source: SESSION_GLYPHS.idle.icon,
      tintColor: SESSION_GLYPHS.idle.tintColor,
    });
    expect(
      getTabStatusIcon(makeTab({ status: "nonsense" as AgentStatus })),
    ).toEqual({
      source: Icon.Globe,
      tintColor: Color.SecondaryText,
    });
  });

  it("summarizes project state in the submenu icon (M123 A2 tokens)", () => {
    expect(getProjectIcon(makeProject({ has_alert: true }))).toEqual({
      source: SESSION_GLYPHS.needs_attention.icon,
      tintColor: SESSION_GLYPHS.needs_attention.tintColor,
    });
    expect(getProjectIcon(makeProject({ dirty_files: 2 }))).toEqual({
      source: Icon.Pencil,
      // The dirty pencil keeps its chrome shape on the tokens' warning amber.
      tintColor: SESSION_GLYPHS.stale.tintColor,
    });
    expect(getProjectIcon(makeProject())).toEqual({
      source: Icon.Folder,
      tintColor: Color.SecondaryText,
    });
  });

  it("classifies active vs idle projects", () => {
    expect(isProjectActive(makeProject({ dirty_files: 1 }))).toBe(true);
    expect(isProjectActive(makeProject({ tabs: [makeTab()] }))).toBe(true); // z.ai tab is a platform
    expect(
      isProjectActive(
        makeProject({ tabs: [makeTab({ url: "https://example.com" })] }),
      ),
    ).toBe(false);
    expect(isProjectActive(makeProject())).toBe(false); // no tabs at all
  });

  it("derives the numeric menu title and glyph from the dashboard (M123 A2 tokens)", () => {
    const alerting = menuBarChrome([makeProject({ has_alert: true })], false);
    expect(alerting.title).toBe("1");
    expect(alerting.icon).toEqual({
      source: SESSION_GLYPHS.needs_attention.icon,
      tintColor: SESSION_GLYPHS.needs_attention.tintColor,
    });

    const offline = menuBarChrome([], true);
    expect(offline.title).toBeUndefined();
    expect(offline.icon).toEqual({
      source: MENU_BAR_GLYPHS.disconnected.icon,
      tintColor: MENU_BAR_GLYPHS.disconnected.tintColor,
    });

    const calm = menuBarChrome([], false);
    expect(calm.icon).toEqual({ source: "command-icon.png" });
  });

  it("formats submenu and section titles", () => {
    expect(formatSubmenuTitle(makeProject({ dirty_files: 3 }))).toBe(
      "context-braid (3)",
    );
    expect(formatSubmenuTitle(makeProject())).toBe("context-braid");
    expect(projectSectionTitle(makeProject({ dirty_files: 2 }))).toBe(
      "main • 2 modified",
    );
    expect(projectSectionTitle(makeProject())).toBe("main • Clean");
  });
});

/**
 * M107 T2 (`docs/milestones/M107.md`), quoted: "Option to hide the Raycast
 * menu bar when the native one is active." The decision is a pure
 * view-model: the user asserts the native ContextBraid.app menu bar is
 * active through the `hideWhenNativeMenuBarActive` preference and the
 * command renders nothing, so the two surfaces never disagree (A2).
 */
describe("menuBarVisibility (M107 T2)", () => {
  it("is visible by default", () => {
    expect(menuBarVisibility({})).toBe("visible");
    expect(menuBarVisibility({ hideWhenNativeMenuBarActive: false })).toBe(
      "visible",
    );
  });

  it("hides when the option is on (native menu bar active)", () => {
    expect(menuBarVisibility({ hideWhenNativeMenuBarActive: true })).toBe(
      "hidden",
    );
  });

  it("renders the native-menu-bar recommendation note", () => {
    expect(nativeMenuBarNote().title.length).toBeGreaterThan(0);
    expect(nativeMenuBarNote().tooltip.length).toBeGreaterThan(0);
  });
});
