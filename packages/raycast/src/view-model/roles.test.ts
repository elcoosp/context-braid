import { describe, expect, it } from "vitest";
import { Icon } from "@context-braid/testkit/raycast-api";
import { detectRole } from "./roles";
import { makeTab } from "./fixtures";

/**
 * Registry-driven role detection (M35 T3) as a pure view-model function
 * (M101 T1). The registry parity itself is pinned by `registry.test.ts`;
 * these cases cover the three cockpit branches (editor / platform / web).
 */
describe("view-model/roles", () => {
  it("resolves editor tabs through the favorite-editor registry entry", () => {
    const role = detectRole(makeTab({ browser: "editor" }), "code");
    expect(role.name).toBe("VS Code");
    expect(role.icon).toBe("brand-vscode.png");
  });

  it("resolves platform tabs through the registry", () => {
    const role = detectRole(makeTab({ url: "https://chat.z.ai/c/1" }), "zed");
    expect(role.name).toBe("Z.ai");
    expect(role.icon).toBe("brand-zai.png");
  });

  it("falls back to the generic web role for unknown URLs", () => {
    const role = detectRole(makeTab({ url: "https://example.com/x" }), "zed");
    expect(role.name).toBe("Web");
    expect(role.icon).toBe(Icon.Globe);
  });
});
