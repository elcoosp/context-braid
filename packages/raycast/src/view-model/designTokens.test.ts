import { describe, expect, it } from "vitest";
import { Color, Icon } from "@raycast/api";
import {
  SESSION_GLYPHS,
  MENU_BAR_GLYPHS,
  CANONICAL_SESSION_STATUSES,
  CANONICAL_MENU_BAR_STATES,
} from "../designTokens.gen";
import { getTabStatusIcon, getProjectIcon, menuBarChrome } from "./menuBar";
import { statusMeta } from "./status";
import { makeProject, makeTab } from "./fixtures";
import type { AgentStatus } from "@context-braid/client";

/**
 * M123 (`docs/milestones/M123.md`) acceptance pins, quoted verbatim:
 *
 *   > **A1.** One tokens file generates Swift and TS constants; no ad-hoc
 *   > colors in UI code (lint).
 *   > **A2.** Status glyphs identical across menu bar, Raycast,
 *   > notifications and widgets.
 *
 * The view-models must not carry their own status → icon/color switch:
 * every mapping resolves through `designTokens.gen.ts` (generated from
 * `design/tokens.json` by `scripts/design/sync.mjs`), the same source that
 * emits the Swift `BraidDesign` glyph tables the native menu bar, the
 * widgets and the accessibility presentation consume. These tests fail on
 * the pre-M123 tree, where `menuBar.ts` pinned `Icon.ExclamationMark` +
 * `Color.Red` while the native menu bar rendered `exclamationmark.circle`
 * + coral and the widgets rendered `.orange` — the drift A2 exists to kill.
 */

describe("M123 A2 — Raycast status glyphs resolve through the generated token table", () => {
  it("every canonical session status is present in the generated table", () => {
    expect([...CANONICAL_SESSION_STATUSES].sort()).toEqual(
      [
        "needs_attention",
        "working",
        "completed",
        "idle",
        "live",
        "stale",
        "unknown",
        "blind",
        "archived",
        "failing",
        "muted",
        "degraded",
      ].sort(),
    );
  });

  it("every canonical menu-bar state is present in the generated table", () => {
    expect([...CANONICAL_MENU_BAR_STATES].sort()).toEqual(
      [
        "idle",
        "working",
        "needsAttention",
        "completed",
        "paused",
        "disconnected",
      ].sort(),
    );
  });

  it("getTabStatusIcon matches the generated glyph for each wire status", () => {
    // The tab wire (`AgentStatus`) carries the four core statuses; the
    // extended vocabulary (live/stale/blind/…) rides the session, CI and
    // adapter surfaces pinned below.
    for (const status of [
      "needs_attention",
      "working",
      "completed",
      "idle",
    ] as const) {
      expect(getTabStatusIcon(makeTab({ status }))).toEqual({
        source: SESSION_GLYPHS[status].icon,
        tintColor: SESSION_GLYPHS[status].tintColor,
      });
    }
    // INV-15: an out-of-vocabulary status is honest chrome, never a fake idle.
    expect(
      getTabStatusIcon(makeTab({ status: "mystery" as AgentStatus })),
    ).toEqual({
      source: Icon.Globe,
      tintColor: Color.SecondaryText,
    });
  });

  it("the canonical glyph wins over the focused chrome eye; unknown+focused keeps the eye", () => {
    expect(
      getTabStatusIcon(makeTab({ status: "idle", is_focused: true })),
    ).toEqual({
      source: SESSION_GLYPHS.idle.icon,
      tintColor: SESSION_GLYPHS.idle.tintColor,
    });
    expect(
      getTabStatusIcon(
        makeTab({ status: "mystery" as AgentStatus, is_focused: true }),
      ),
    ).toEqual({
      source: Icon.Eye,
      tintColor: Color.SecondaryText,
    });
  });

  it("statusMeta colors match the generated table (no ad-hoc Color picks)", () => {
    expect(statusMeta(makeTab({ status: "needs_attention" })).color).toBe(
      SESSION_GLYPHS.needs_attention.tintColor,
    );
    expect(statusMeta(makeTab({ status: "working" })).color).toBe(
      SESSION_GLYPHS.working.tintColor,
    );
    expect(statusMeta(makeTab({ status: "completed" })).color).toBe(
      SESSION_GLYPHS.completed.tintColor,
    );
    // M37 T2 (INV-15): blind keeps its honest badge and now its honest color.
    const blind = makeTab({
      status: "working",
      adapter_health: {
        adapter_id: "zai",
        state: "blind",
        failed_checks: [],
      },
    });
    expect(statusMeta(blind).color).toBe(SESSION_GLYPHS.blind.tintColor);
    expect(statusMeta(blind).label).toBe("Can't Read Page");
  });

  it("getProjectIcon derives from the generated table (alert/working/ready)", () => {
    expect(getProjectIcon(makeProject({ has_alert: true }))).toEqual({
      source: SESSION_GLYPHS.needs_attention.icon,
      tintColor: SESSION_GLYPHS.needs_attention.tintColor,
    });
    expect(
      getProjectIcon(makeProject({ tabs: [makeTab({ status: "working" })] })),
    ).toEqual({
      source: SESSION_GLYPHS.working.icon,
      tintColor: SESSION_GLYPHS.working.tintColor,
    });
    expect(
      getProjectIcon(makeProject({ tabs: [makeTab({ status: "completed" })] })),
    ).toEqual({
      source: SESSION_GLYPHS.completed.icon,
      tintColor: SESSION_GLYPHS.completed.tintColor,
    });
  });

  it("menuBarChrome states map onto the generated menu-bar table", () => {
    const offline = menuBarChrome([], true);
    expect(offline.icon).toEqual({
      source: MENU_BAR_GLYPHS.disconnected.icon,
      tintColor: MENU_BAR_GLYPHS.disconnected.tintColor,
    });
    const alerting = menuBarChrome([makeProject({ has_alert: true })], false);
    expect(alerting.icon).toEqual({
      source: MENU_BAR_GLYPHS.needsAttention.icon,
      tintColor: MENU_BAR_GLYPHS.needsAttention.tintColor,
    });
    const busy = menuBarChrome(
      [makeProject({ tabs: [makeTab({ status: "working" })] })],
      false,
    );
    expect(busy.icon).toEqual({
      source: MENU_BAR_GLYPHS.working.icon,
      tintColor: MENU_BAR_GLYPHS.working.tintColor,
    });
  });

  it("the generated table carries the M120 word with every glyph", () => {
    expect(SESSION_GLYPHS.needs_attention.word).toBe("needs attention");
    expect(SESSION_GLYPHS.working.word).toBe("working");
    expect(SESSION_GLYPHS.failing.word).toBe("CI failed");
  });
});
