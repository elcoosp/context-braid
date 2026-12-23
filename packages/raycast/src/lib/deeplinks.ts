/**
 * Quicklink/deeplink helpers (M105 T2, `docs/milestones/M105.md`): pure
 * `raycast://extensions/{owner}/{extension}/{command}?params` URI builders
 * for the M105 commands, so quicklinks and other clients can open them
 * directly.
 */

/** The in-repo Raycast extension identity (owner/slug used by deeplinks). */
export const CONTEXT_BRAID_EXTENSION = {
  owner: "contextbraid",
  name: "context-braid",
} as const;

/** Builds one command deeplink with URL-encoded query params (%20-safe). */
export function commandDeeplink(
  extension: { owner: string; name: string },
  command: string,
  params: Record<string, string> = {},
): string {
  const base = `raycast://extensions/${extension.owner}/${extension.name}/${command}`;
  const entries = Object.entries(params);
  if (entries.length === 0) return base;
  const query = entries
    .map(
      ([key, value]) =>
        `${encodeURIComponent(key)}=${encodeURIComponent(value)}`,
    )
    .join("&");
  return `${base}?${query}`;
}

/** Quicklink: the fuzzy Switch Workspace command. */
export function switchWorkspaceDeeplink(): string {
  return commandDeeplink(CONTEXT_BRAID_EXTENSION, "switch-workspace");
}

/** Quicklink: the Agent Inbox. */
export function agentInboxDeeplink(): string {
  return commandDeeplink(CONTEXT_BRAID_EXTENSION, "agent-inbox");
}

/** Quicklink: Search Sessions, optionally pre-seeded with a query. */
export function searchSessionsDeeplink(query = ""): string {
  return commandDeeplink(
    CONTEXT_BRAID_EXTENSION,
    "search-sessions",
    query.length > 0 ? { query } : {},
  );
}
