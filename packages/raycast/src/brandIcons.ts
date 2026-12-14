import { Icon, Image } from "@raycast/api";
import { BROWSERS, EDITORS } from "./registry.gen";

export const BRAND_ICONS: Record<string, Image.ImageLike> = {
  zed: "brand-zed.png",
  cursor: "brand-cursor.png",
  vscode: "brand-vscode.png",
  neovim: "brand-neovim.png",
  zai: "brand-zai.png",
  qwen: "brand-qwen.png",
  gemini: "brand-gemini.png",
  deepseek: "brand-deepseek.png",
  edge: "brand-edge.png",
  windsurf: "brand-windsurf.png",
  browser: Icon.Globe,
  alert: "badge-alert.png",
  completed: "badge-completed.png",
};

/**
 * Resolves a registry icon key (`brand:zai`, `builtin:Stars`) to a Raycast
 * `Image.ImageLike` (M35 T2: the icon map is registry-driven).
 */
export function platformIcon(iconKey: string): Image.ImageLike {
  if (iconKey.startsWith("brand:")) {
    return BRAND_ICONS[iconKey.slice("brand:".length)] ?? Icon.Globe;
  }
  if (iconKey.startsWith("builtin:")) {
    // Registry keys are validated upstream (M33 T2); the cast narrows the
    // string to the Icon enum's keys without widening the map to `any`.
    return Icon[
      iconKey.slice("builtin:".length) as keyof typeof Icon
    ] as Image.ImageLike;
  }
  return Icon.Globe;
}

/** M35 T3: editor favorites resolve through the registry aliases. */
export function editorMeta(favorite: string): {
  label: string;
  icon: Image.ImageLike;
} {
  const key = (favorite || "").toLowerCase();
  const entry =
    EDITORS.find((editor) => editor.aliases.includes(key)) ??
    EDITORS.find((editor) => editor.isDefault) ??
    EDITORS[0];
  return {
    label: entry.displayName,
    icon: platformIcon(entry.iconKey),
  };
}

/** M35 T3: browser badges resolve through the registry identities. */
export function browserBadge(
  browserName: string,
  favoriteEditor = "zed",
): { icon: Image.ImageLike; label: string } {
  const browser = BROWSERS.find(
    (entry) => entry.id === browserName.toLowerCase(),
  );
  if (browser) {
    return { label: browser.displayName, icon: platformIcon(browser.iconKey) };
  }
  if (
    browserName.toLowerCase() === "editor" ||
    browserName.toLowerCase() === "zed"
  ) {
    return editorMeta(favoriteEditor);
  }
  return { label: browserName, icon: Icon.Globe };
}
