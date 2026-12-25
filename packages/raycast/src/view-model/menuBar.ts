import { Color, Icon, type Image } from "@raycast/api";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";
import { i18n } from "../i18n";
import { toCodedFailure } from "../lib/actionErrors";
import {
  MENU_BAR_GLYPHS,
  SESSION_GLYPHS,
  sessionGlyph,
} from "../designTokens.gen";
import { platformForUrl } from "../registry.gen";
import { vendorSuffixPattern } from "./titles";

/**
 * Menu-bar view-models (M101 T1 — extracted from the menu-bar command so
 * the command file stays a thin UI shell within the A1 line budget). INV-05:
 * tab titles are truncated (≤ 38 chars) with the full text kept for the
 * tooltip; `MenuBarExtra.Submenu` has no subtitle prop, so compact status
 * badges are encoded into titles.
 */

/** Collapses whitespace and truncates at `max` (default 38) with an ellipsis (INV-05). */
export function truncateTitle(str: string, max = 38): string {
  const clean = str.replace(/\s+/g, " ").trim();
  if (clean.length <= max) return clean;
  return `${clean.slice(0, max - 1).trimEnd()}…`;
}

/**
 * M35 T3: the platform label is a registry lookup (`registry.gen.ts`);
 * the old full-URL substring probes are gone (they mislabeled URLs that
 * merely contained a platform host as a substring, e.g. referers).
 */
export function getTabPlatform(
  tab: Pick<TabContextPayload, "url">,
): string | null {
  return platformForUrl(tab.url || "")?.displayName ?? null;
}

/** The compact submenu tab title: platform prefix (or browser), truncated intent. */
export function formatTabTitle(tab: TabContextPayload): string {
  const browser =
    tab.browser.charAt(0).toUpperCase() + tab.browser.slice(1).toLowerCase();
  // M112 T1/A1: the suffix cleanup is the shared registry-driven pattern.
  const rawTitle = (tab.title || tab.url || "")
    .replace(vendorSuffixPattern(), "")
    .trim();

  const platform = getTabPlatform(tab);
  if (platform) {
    const summary = rawTitle ? ` — ${truncateTitle(rawTitle, 26)}` : "";
    return `${platform}${summary}`;
  }
  return `${browser} • ${truncateTitle(rawTitle || tab.url, 32)}`;
}

/**
 * The status icon for a menu-bar tab row (M123 A2: the glyph and tint come
 * from the generated `designTokens.gen` table — `design/tokens.json` — the
 * same source the native menu bar, the widgets and the app rows render, so
 * the surfaces cannot disagree). The focused and platform fallbacks keep
 * their chrome iconography (Eye/Globe) with the neutral hierarchy tint.
 */
export function getTabStatusIcon(tab: TabContextPayload): {
  source: Icon;
  tintColor: Color;
} {
  const glyph = sessionGlyph(tab.status);
  if (glyph !== SESSION_GLYPHS.unknown) {
    return { source: glyph.icon, tintColor: glyph.tintColor };
  }
  if (tab.is_focused) {
    return { source: Icon.Eye, tintColor: Color.SecondaryText };
  }
  return { source: Icon.Globe, tintColor: Color.SecondaryText };
}

/** The submenu icon summarizing a project's state. */
export function getProjectIcon(proj: ProjectWorkspace): {
  source: Icon;
  tintColor?: Color;
} {
  const hasWorking = proj.tabs.some((tab) => tab.status === "working");
  const hasReady = proj.tabs.some((tab) => tab.status === "completed");

  if (proj.has_alert) {
    return {
      source: SESSION_GLYPHS.needs_attention.icon,
      tintColor: SESSION_GLYPHS.needs_attention.tintColor,
    };
  }
  if (hasWorking) {
    return {
      source: SESSION_GLYPHS.working.icon,
      tintColor: SESSION_GLYPHS.working.tintColor,
    };
  }
  if (hasReady) {
    return {
      source: SESSION_GLYPHS.completed.icon,
      tintColor: SESSION_GLYPHS.completed.tintColor,
    };
  }
  if (proj.dirty_files > 0) {
    // The dirty pencil keeps its chrome shape with the tokens' warning amber
    // (a dirty tree is readable-but-compromised, the stale family).
    return { source: Icon.Pencil, tintColor: SESSION_GLYPHS.stale.tintColor };
  }
  return { source: Icon.Folder, tintColor: Color.SecondaryText };
}

/** The submenu title with a dirty-file count badge. */
export function formatSubmenuTitle(proj: ProjectWorkspace): string {
  return proj.dirty_files > 0
    ? `${proj.repo_name} (${proj.dirty_files})`
    : proj.repo_name;
}

/** A project is "active" when it alerts, is dirty, or hosts a known platform tab. */
export function isProjectActive(proj: ProjectWorkspace): boolean {
  return (
    proj.has_alert ||
    proj.dirty_files > 0 ||
    proj.tabs.some((tab) => getTabPlatform(tab) !== null)
  );
}

/** The menu-bar glyph + numeric title derived from the dashboard state. */
export function menuBarChrome(
  projects: ProjectWorkspace[],
  isOffline: boolean,
): {
  title: string | undefined;
  icon: Image.ImageLike;
  /** Projects with an active alert (drives the jump-to-alert section). */
  alertCount: number;
} {
  const alertCount = projects.filter((p) => p.has_alert).length;
  const workingCount = projects.filter((p) =>
    p.tabs.some((tab) => tab.status === "working"),
  ).length;
  const completedCount = projects.filter((p) =>
    p.tabs.some((tab) => tab.status === "completed"),
  ).length;

  const title =
    alertCount > 0
      ? `${alertCount}`
      : workingCount > 0
        ? `${workingCount}`
        : completedCount > 0
          ? `${completedCount}`
          : undefined;

  // M123 A2: the summarizing icon states ride the generated menu-bar
  // table (the native menu bar renders the same shapes and tints).
  const icon: Image.ImageLike = isOffline
    ? {
        source: MENU_BAR_GLYPHS.disconnected.icon,
        tintColor: MENU_BAR_GLYPHS.disconnected.tintColor,
      }
    : alertCount > 0
      ? {
          source: MENU_BAR_GLYPHS.needsAttention.icon,
          tintColor: MENU_BAR_GLYPHS.needsAttention.tintColor,
        }
      : workingCount > 0
        ? {
            source: MENU_BAR_GLYPHS.working.icon,
            tintColor: MENU_BAR_GLYPHS.working.tintColor,
          }
        : completedCount > 0
          ? {
              source: MENU_BAR_GLYPHS.completed.icon,
              tintColor: MENU_BAR_GLYPHS.completed.tintColor,
            }
          : { source: "command-icon.png" };

  return { title, icon, alertCount };
}

/** The section title inside a project submenu. */
export function projectSectionTitle(proj: ProjectWorkspace): string {
  return proj.dirty_files > 0
    ? `${proj.git_branch} • ${proj.dirty_files} modified`
    : `${proj.git_branch} • ${i18n._("Clean")}`;
}

/**
 * M107 T1 (`docs/milestones/M107.md`): "a clear note recommending the native
 * menu bar." Rendered as a non-actionable menu-bar item with the full note
 * in the tooltip.
 */
export function nativeMenuBarNote(): { title: string; tooltip: string } {
  return {
    title: i18n._("Native menu bar recommended"),
    tooltip: i18n._(
      "The native ContextBraid.app menu bar is the primary surface — keep this Raycast item as a fallback or hide it in preferences.",
    ),
  };
}

/**
 * M107 T2 (`docs/milestones/M107.md`): "Option to hide the Raycast menu bar
 * when the native one is active." The user asserts the native ContextBraid.app
 * menu bar is active through the `hideWhenNativeMenuBarActive` preference;
 * the command renders nothing while it is on, so the surfaces never
 * disagree (A2) and the Raycast item stops duplicating the native one.
 */
export interface MenuBarVisibilityPrefs {
  hideWhenNativeMenuBarActive?: boolean;
}

export type MenuBarVisibility = "visible" | "hidden";

export function menuBarVisibility(
  prefs: MenuBarVisibilityPrefs,
): MenuBarVisibility {
  return prefs.hideWhenNativeMenuBarActive ? "hidden" : "visible";
}

/**
 * M125 T1/A2 (`docs/milestones/M125.md`): the live-but-zero-repos popover
 * explains itself — no blank stretch between the header and Preferences.
 * The title states the absence; the tooltip carries the M102 repos-add
 * remedy.
 */
export function zeroReposNote(): { title: string; tooltip: string } {
  return {
    title: i18n._({
      id: "m125MenuBarNoRepos",
      message: "No repositories yet",
    }),
    tooltip: i18n._({
      id: "m125MenuBarNoReposTip",
      message:
        "Add one with `braid repos add /path/to/repo` — it appears here.",
    }),
  };
}

/**
 * M125 T1/A2 (`docs/milestones/M125.md`): every menu-bar action failure
 * surfaces as a coded, actionable HUD line (the M102 A2 contract) instead
 * of being swallowed — the popover has no toast stack, so the HUD carries
 * `E-code · title` and the catalogue remedy.
 */
export function menuBarActionFailure(err: unknown): {
  title: string;
  message: string;
} {
  const failure = toCodedFailure(err);
  return {
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  };
}
