import type { Image } from "@raycast/api";
import type { TabContextPayload } from "@context-braid/client";
import { BRAND_ICONS, editorMeta, platformIcon } from "../brandIcons";
import { platformForUrl } from "../registry.gen";
import { isEditorTab } from "../lib/tabRole";

/**
 * Role detection view-model (M101 T1 — extracted from the cockpit; M35 T3
 * keeps the lookup registry-driven). Pure over the tab payload plus the
 * favorite-editor preference.
 */
export interface RoleInfo {
  name: string;
  icon: Image.ImageLike;
}

/** Editor / platform / generic-web role for a tab. */
export function detectRole(
  tab: Pick<TabContextPayload, "browser" | "url">,
  favoriteEditor: string,
): RoleInfo {
  if (isEditorTab(tab.browser)) {
    const ed = editorMeta(favoriteEditor);
    return { name: ed.label, icon: ed.icon };
  }
  const platform = platformForUrl(tab.url);
  if (platform) {
    return { name: platform.displayName, icon: platformIcon(platform.iconKey) };
  }
  return { name: "Web", icon: BRAND_ICONS.browser };
}
