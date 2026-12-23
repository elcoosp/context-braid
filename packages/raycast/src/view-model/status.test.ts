import { describe, expect, it } from "vitest";
import { Color, Icon } from "@context-braid/testkit/raycast-api";
import { mainCiIcon, statusMeta } from "./status";
import { makeTab } from "./fixtures";

/**
 * Status-badge and CI-icon view-models extracted from the cockpit
 * (M101 T1). INV-15 pins the honest blind state (M37 T2) — the badge must
 * keep distinguishing it from idle.
 */
describe("view-model/status", () => {
  it("labels editor tabs as Active", () => {
    expect(statusMeta(makeTab({ browser: "zed" }))).toEqual({
      label: "Active",
      color: Color.Blue,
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
    ).toEqual({ label: "Can't Read Page", color: Color.Orange });
  });

  it("maps agent statuses to badges", () => {
    expect(statusMeta(makeTab({ status: "needs_attention" }))).toEqual({
      label: "Needs Help",
      color: Color.Red,
    });
    expect(statusMeta(makeTab({ status: "completed" }))).toEqual({
      label: "ZIP Ready",
      color: Color.Green,
    });
    expect(statusMeta(makeTab({ status: "working" }))).toEqual({
      label: "Working",
      color: Color.Blue,
    });
    expect(statusMeta(makeTab({ status: "idle" }))).toEqual({
      label: "Ready",
      color: Color.SecondaryText,
    });
  });

  it("maps CI statuses to colored icons", () => {
    expect(mainCiIcon("success")).toEqual({
      source: Icon.CheckCircle,
      tintColor: Color.Green,
    });
    expect(mainCiIcon("failure")).toEqual({
      source: Icon.XMarkCircle,
      tintColor: Color.Red,
    });
    expect(mainCiIcon("pending")).toEqual({
      source: Icon.Clock,
      tintColor: Color.Yellow,
    });
    expect(mainCiIcon("unknown")).toBeUndefined();
  });
});
