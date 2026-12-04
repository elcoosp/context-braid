/**
 * Shared editor-tab role test (M0 H-053).
 *
 * Pinned by `docs/milestones/M0.md` H-053: "Role/status/filter code treats
 * only `browser === "editor" || "zed"` as an editor, but the daemon names the
 * synthetic editor tab with the editor id (`cursor`, `vscode`, `windsurf`,
 * `neovim`) → non-Zed editors render as 'Web' tabs with wrong
 * status/filters/actions." The daemon side ships the same id list in
 * `braid_platform::editor::EDITOR_BROWSER_IDS`.
 */

export const EDITOR_BROWSER_IDS: readonly string[] = [
  'zed',
  'cursor',
  'vscode',
  'windsurf',
  'neovim',
  'editor',
];

/** True when the tab is an editor window (specific editor or the synthetic `editor` tab). */
export function isEditorTab(browser: string): boolean {
  const b = browser.trim().toLowerCase();
  return EDITOR_BROWSER_IDS.includes(b);
}
