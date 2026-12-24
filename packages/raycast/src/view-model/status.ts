import { Color, type Icon, type Image } from "@raycast/api";
import { i18n } from "../i18n";
import type { TabContextPayload } from "@context-braid/client";
import { SESSION_GLYPHS, sessionGlyph } from "../designTokens.gen";

/**
 * Status-badge view-models (M101 T1 — extracted from the cockpit). INV-15
 * (honest state): the adapter-health blind state keeps its own badge and is
 * never presented as idle.
 *
 * M123 A1/A2 (`docs/milestones/M123.md`): the tints resolve through the
 * generated `designTokens.gen` table — `design/tokens.json` is the single
 * source the native app, the widgets and Raycast share — so a badge color
 * can no longer drift per surface. The labels stay the localized Lingui
 * strings (the M121 pipeline owns words); only the color seam moved.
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
      // An editor companion session is live activity — the working token.
      color: SESSION_GLYPHS.working.tintColor,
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
      color: SESSION_GLYPHS.blind.tintColor,
    };
  }
  switch (tab.status) {
    case "needs_attention":
      return {
        label: i18n._({
          id: "fAuN2i",
          message: "Needs Help",
        }),
        color: sessionGlyph("needs_attention").tintColor,
      };
    case "completed":
      return {
        label: i18n._({
          id: "Zqqk3p",
          message: "ZIP Ready",
        }),
        color: SESSION_GLYPHS.completed.tintColor,
      };
    case "working":
      return {
        label: i18n._({
          id: "b4itZn",
          message: "Working",
        }),
        color: SESSION_GLYPHS.working.tintColor,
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

/**
 * The colored CI icon for the project's main branch status (M123 A2: the
 * canonical CI vocabulary — success renders the completed glyph, failure
 * the failing octagon on the attention coral, pending the stale clock on
 * the warning amber — the same shapes the native app's CI card renders).
 */
export function mainCiIcon(status: string): Image.ImageLike | undefined {
  switch (status) {
    case "success":
      return glyphImage(SESSION_GLYPHS.completed);
    case "failure":
      return glyphImage(SESSION_GLYPHS.failing);
    case "pending":
      return glyphImage(SESSION_GLYPHS.stale);
    default:
      return undefined;
  }
}

/** A generated glyph as a Raycast image (icon + semantic tint). */
function glyphImage(glyph: { icon: Icon; tintColor: Color }): Image.ImageLike {
  return { source: glyph.icon, tintColor: glyph.tintColor };
}
