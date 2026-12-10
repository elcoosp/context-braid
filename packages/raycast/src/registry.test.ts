import { describe, expect, it } from "vitest";
import { BROWSERS, EDITORS, PLATFORMS, platformForUrl } from "./registry.gen";
import { browserBadge, editorMeta, platformIcon } from "./brandIcons";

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
    // M64 added the terminal editors to the registry (Neovim, Helix, Vim,
    // Emacs): "emacs" now resolves to its own entry instead of the Zed
    // fallback, and only truly unknown ids fall back to the default editor.
    expect(editorMeta("emacs").label).toBe("Emacs");
    expect(editorMeta("not-an-editor").label).toBe("Zed");
    expect(EDITORS.map((editor) => editor.displayName)).toContain("Windsurf");
    expect(EDITORS.map((editor) => editor.displayName)).toContain("Emacs");
  });

  it("declares the browser identities (browserBadge parity)", () => {
    // The registry has grown past the original four identities (M59 wave,
    // beta/dev/canary channel variants): the parity contract is that every
    // registry browser resolves a badge carrying its registry display name
    // instead of any hand-maintained list here.
    expect(BROWSERS.length).toBeGreaterThan(4);
    for (const browser of BROWSERS) {
      expect(browserBadge(browser.id).label).toBe(browser.displayName);
    }
    expect(
      BROWSERS.map((browser) => browser.id).some((id) => id === "chrome"),
    ).toBe(true);
  });
});
