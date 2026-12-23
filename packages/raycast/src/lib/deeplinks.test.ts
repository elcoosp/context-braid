import { describe, expect, it } from "vitest";
import {
  CONTEXT_BRAID_EXTENSION,
  commandDeeplink,
  switchWorkspaceDeeplink,
  agentInboxDeeplink,
  searchSessionsDeeplink,
} from "./deeplinks";

/**
 * M105 T2 (`docs/milestones/M105.md`): "Add Quicklink/deeplink helpers for
 * common actions." The deeplinks are pure URI builders over Raycast's
 * `raycast://extensions/{owner}/{extension}/{command}` scheme with
 * URL-encoded query params, so other clients (extension, CLI docs) can
 * open the commands directly.
 */
describe("lib/deeplinks", () => {
  it("builds the raycast:// URI with encoded parameters", () => {
    expect(commandDeeplink(CONTEXT_BRAID_EXTENSION, "agent-inbox")).toBe(
      "raycast://extensions/contextbraid/context-braid/agent-inbox",
    );
    expect(
      commandDeeplink(CONTEXT_BRAID_EXTENSION, "search-sessions", {
        query: "fix login",
      }),
    ).toBe(
      "raycast://extensions/contextbraid/context-braid/search-sessions?query=fix%20login",
    );
  });

  it("exposes the three common quicklinks", () => {
    expect(switchWorkspaceDeeplink()).toContain("/switch-workspace");
    expect(agentInboxDeeplink()).toContain("/agent-inbox");
    expect(searchSessionsDeeplink("auth bug")).toContain(
      "/search-sessions?query=auth%20bug",
    );
  });
});
