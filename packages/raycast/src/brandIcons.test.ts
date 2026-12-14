import { describe, expect, it } from "vitest";
import { Icon } from "@context-braid/testkit/raycast-api";
import { BRAND_ICONS, browserBadge, editorMeta } from "./brandIcons";

describe("brandIcons (M24 T2: @raycast/api via the testkit mock)", () => {
  it("maps every favourite editor to a label and icon", () => {
    expect(editorMeta("cursor")).toEqual({
      label: "Cursor",
      icon: "brand-cursor.png",
    });
    expect(editorMeta("code")).toEqual({
      label: "VS Code",
      icon: "brand-vscode.png",
    });
    expect(editorMeta("neovim")).toEqual({
      label: "Neovim",
      icon: "brand-neovim.png",
    });
  });

  it("gives Windsurf and the Edge family their own brand glyphs (M104 T2)", () => {
    // M104: "several states (Edge, Windsurf) lack icons" — the generic
    // Globe/Code fallbacks become consistent status glyphs.
    expect(editorMeta("windsurf")).toEqual({
      label: "Windsurf",
      icon: "brand-windsurf.png",
    });
    expect(browserBadge("edge", "zed")).toEqual({
      label: "Edge",
      icon: "brand-edge.png",
    });
    expect(browserBadge("edge-beta", "zed").icon).toBe("brand-edge.png");
    expect(browserBadge("edge-canary", "zed").icon).toBe("brand-edge.png");
    expect(BRAND_ICONS.edge).toBe("brand-edge.png");
    expect(BRAND_ICONS.windsurf).toBe("brand-windsurf.png");
  });

  it("resolves the M64 terminal editors and falls back to Zed for unknown ids", () => {
    expect(editorMeta("")).toEqual({ label: "Zed", icon: "brand-zed.png" });
    // M64 added the terminal editors to the registry: emacs is a first-class
    // editor entry now (builtin:Code icon), not a Zed fallback.
    expect(editorMeta("emacs")).toEqual({ label: "Emacs", icon: Icon.Code });
    expect(editorMeta("ZED")).toEqual({ label: "Zed", icon: "brand-zed.png" });
    expect(editorMeta("not-an-editor")).toEqual({
      label: "Zed",
      icon: "brand-zed.png",
    });
  });

  it("keeps the browser and alert tokens in the brand table", () => {
    expect(BRAND_ICONS.browser).toBe(Icon.Globe);
    expect(BRAND_ICONS.alert).toBe("badge-alert.png");
    expect(BRAND_ICONS.completed).toBe("badge-completed.png");
  });
});
