import { describe, expect, it } from "vitest";
import { Color } from "@context-braid/testkit/raycast-api";
import { mainCiIcon, statusMeta } from "./status";
import { SESSION_GLYPHS } from "../designTokens.gen";
import { makeTab } from "./fixtures";

/**
 * Status-badge and CI-icon view-models extracted from the cockpit
 * (M101 T1). INV-15 pins the honest blind state (M37 T2) — the badge must
 * keep distinguishing it from idle. M123 A1/A2: the colors resolve through
 * the generated token table, so these pins compare against
 * `SESSION_GLYPHS` — a drift between Raycast and the native surfaces
 * fails here first.
 */
describe("view-model/status", () => {
  it("labels editor tabs as Active on the working token", () => {
    expect(statusMeta(makeTab({ browser: "zed" }))).toEqual({
      label: "Active",
      color: SESSION_GLYPHS.working.tintColor,
    });
  });

  it("keeps the M37 blind badge honest (INV-15)", () => {
    expect(
      statusMeta(
        makeTab({
          status: "idle",
          adapter_health: {
            adapter_id: "zai",
            state: "blind",
            failed_checks: [],
          },
        }),
      ),
    ).toEqual({
      label: "Can't Read Page",
      color: SESSION_GLYPHS.blind.tintColor,
    });
  });

  it("maps agent statuses to badges", () => {
    expect(statusMeta(makeTab({ status: "needs_attention" }))).toEqual({
      label: "Needs Help",
      color: SESSION_GLYPHS.needs_attention.tintColor,
    });
    expect(statusMeta(makeTab({ status: "completed" }))).toEqual({
      label: "ZIP Ready",
      color: SESSION_GLYPHS.completed.tintColor,
    });
    expect(statusMeta(makeTab({ status: "working" }))).toEqual({
      label: "Working",
      color: SESSION_GLYPHS.working.tintColor,
    });
    expect(statusMeta(makeTab({ status: "idle" }))).toEqual({
      label: "Ready",
      color: Color.SecondaryText,
    });
  });

  it("maps CI statuses to the M123 token glyphs", () => {
    expect(mainCiIcon("success")).toEqual({
      source: SESSION_GLYPHS.completed.icon,
      tintColor: SESSION_GLYPHS.completed.tintColor,
    });
    expect(mainCiIcon("failure")).toEqual({
      source: SESSION_GLYPHS.failing.icon,
      tintColor: SESSION_GLYPHS.failing.tintColor,
    });
    expect(mainCiIcon("pending")).toEqual({
      source: SESSION_GLYPHS.stale.icon,
      tintColor: SESSION_GLYPHS.stale.tintColor,
    });
    expect(mainCiIcon("unknown")).toBeUndefined();
  });
});
