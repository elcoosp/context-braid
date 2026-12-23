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
  projectSectionTitle,
  truncateTitle,
} from "./menuBar";
import { makeProject, makeTab } from "./fixtures";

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

  it("maps tab statuses to the menu-bar icons", () => {
    expect(getTabStatusIcon(makeTab({ status: "needs_attention" }))).toEqual({
      source: Icon.ExclamationMark,
      tintColor: Color.Red,
    });
    expect(getTabStatusIcon(makeTab({ status: "working" }))).toEqual({
      source: Icon.Bolt,
      tintColor: Color.Orange,
    });
    expect(
      getTabStatusIcon(makeTab({ status: "idle", is_focused: true })),
    ).toEqual({
      source: Icon.Eye,
      tintColor: Color.Blue,
    });
    expect(getTabStatusIcon(makeTab({ status: "idle" }))).toEqual({
      source: Icon.Globe,
      tintColor: Color.SecondaryText,
    });
  });

  it("summarizes project state in the submenu icon", () => {
    expect(getProjectIcon(makeProject({ has_alert: true }))).toEqual({
      source: Icon.ExclamationMark,
      tintColor: Color.Red,
    });
    expect(getProjectIcon(makeProject({ dirty_files: 2 }))).toEqual({
      source: Icon.Pencil,
      tintColor: Color.Yellow,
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

  it("derives the numeric menu title and glyph from the dashboard", () => {
    const alerting = menuBarChrome([makeProject({ has_alert: true })], false);
    expect(alerting.title).toBe("1");
    expect(alerting.icon).toEqual({
      source: Icon.ExclamationMark,
      tintColor: Color.Red,
    });

    const offline = menuBarChrome([], true);
    expect(offline.title).toBeUndefined();
    expect(offline.icon).toEqual({
      source: Icon.Warning,
      tintColor: Color.Orange,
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
