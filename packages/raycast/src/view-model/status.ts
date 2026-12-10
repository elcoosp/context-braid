import { Color, Icon, type Image } from "@raycast/api";
import { i18n } from "../i18n";
import type { TabContextPayload } from "@context-braid/client";

/**
 * Status-badge view-models (M101 T1 — extracted from the cockpit). INV-15
 * (honest state): the adapter-health blind state keeps its own badge and is
 * never presented as idle.
 */

/** The colored status badge for a session tab. */
export function statusMeta(
  tab: Pick<TabContextPayload, "browser" | "status" | "adapter_health">,
): { label: string; color: Color } {
  if (tab.browser === "editor" || tab.browser === "zed") {
    return {
      label: i18n._({
        id: "F6pfE9",
        message: "Active",
      }),
      color: Color.Blue,
    };
  }
  // M37 T2: blind is an honest state (INV-15) — the adapter cannot read the
  // page, and it is never presented as idle/ready.
  if (tab.adapter_health?.state === "blind") {
    return {
      label: i18n._({
        id: "m37BlindBadge",
        message: "Can't Read Page",
      }),
      color: Color.Orange,
    };
  }
  switch (tab.status) {
    case "needs_attention":
      return {
        label: i18n._({
          id: "fAuN2i",
          message: "Needs Help",
        }),
        color: Color.Red,
      };
    case "completed":
      return {
        label: i18n._({
          id: "Zqqk3p",
          message: "ZIP Ready",
        }),
        color: Color.Green,
      };
    case "working":
      return {
        label: i18n._({
          id: "b4itZn",
          message: "Working",
        }),
        color: Color.Blue,
      };
    default:
      return {
        label: i18n._({
          id: "ckH3fT",
          message: "Ready",
        }),
        color: Color.SecondaryText,
      };
  }
}

/** The colored CI icon for the project's main branch status. */
export function mainCiIcon(status: string): Image.ImageLike | undefined {
  switch (status) {
    case "success":
      return { source: Icon.CheckCircle, tintColor: Color.Green };
    case "failure":
      return { source: Icon.XMarkCircle, tintColor: Color.Red };
    case "pending":
      return { source: Icon.Clock, tintColor: Color.Yellow };
    default:
      return undefined;
  }
}
