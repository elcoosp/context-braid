import { describe, expect, it } from "vitest";
import { BROWSERS, EDITORS, PLATFORMS, platformForUrl } from "./registry.gen";
import { editorMeta, platformIcon } from "./brandIcons";

/**
 * M35 (`docs/milestones/M35.md`) — the registry drives the Raycast
 * detectors (`detectRole`, `getTabPlatform`, `editorMeta`, `browserBadge`).
 * A2 pins look-alike host rejection; T3 pins the parity of the previously
 * hand-written detector chains.
 */
describe("M35 — Raycast detector parity with the registry", () => {
  it("classifies the platforms detectRole used to chain by hand", () => {
    expect(platformForUrl("https://chat.z.ai/c/1")?.displayName).toBe("Z.ai");
    expect(platformForUrl("https://claude.ai/chat")?.displayName).toBe(
      "Claude",
    );
    expect(platformForUrl("https://chatgpt.com/c/1")?.displayName).toBe(
      "ChatGPT",
    );
    // The canonical hosts the registry match patterns cover (the apex
    // domains redirect; the extension matches the www/chat subdomains).
    expect(platformForUrl("https://www.perplexity.ai/search")?.displayName).toBe(
      "Perplexity",
    );
    expect(platformForUrl("https://chat.mistral.ai/chat")?.displayName).toBe(
      "Mistral",
    );
    expect(platformForUrl("https://v0.dev/t/1")?.displayName).toBe("v0");
    expect(platformForUrl("https://github.com/copilot/1")?.displayName).toBe(
      "Copilot",
    );
    expect(platformForUrl("https://github.com/")).toBeNull();
    expect(platformForUrl("https://www.google.com/maps")).toBeNull();
  });

  it("rejects look-alike hosts (M35 A2)", () => {
    expect(platformForUrl("https://buzz.ai/c/1")?.id).toBeUndefined();
    expect(
      platformForUrl("https://claude.ai.evil.io/chat")?.id,
    ).toBeUndefined();
    expect(
      platformForUrl("https://openai.com.evil.example/c")?.id,
    ).toBeUndefined();
  });

  it("maps every registry icon key to a resolvable icon", () => {
    for (const platform of PLATFORMS) {
      expect(platformIcon(platform.id)).toBeDefined();
    }
  });

  it("resolves editor favorites through the registry (editorMeta parity)", () => {
    expect(editorMeta("code").label).toBe("VS Code");
    expect(editorMeta("").label).toBe("Zed");
    expect(editorMeta("ZED").label).toBe("Zed");
    expect(editorMeta("emacs").label).toBe("Zed");
    expect(EDITORS.map((editor) => editor.displayName)).toContain("Windsurf");
  });

  it("declares the browser identities (browserBadge parity)", () => {
    expect(BROWSERS.map((browser) => browser.id)).toEqual([
      "chrome",
      "brave",
      "edge",
      "firefox",
    ]);
  });
});
