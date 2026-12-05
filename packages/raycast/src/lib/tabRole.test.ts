import { describe, expect, it } from "vitest";
import { isEditorTab } from "./tabRole";

describe("tabRole (M0 H-053)", () => {
  it("treats every daemon editor id as an editor tab", () => {
    for (const id of [
      "zed",
      "cursor",
      "vscode",
      "windsurf",
      "neovim",
      "editor",
    ]) {
      expect(isEditorTab(id), `${id} must be an editor`).toBe(true);
    }
  });

  it("is case- and whitespace-tolerant", () => {
    expect(isEditorTab("Cursor")).toBe(true);
    expect(isEditorTab(" VSCode ")).toBe(true);
  });

  it("keeps browser tabs non-editor", () => {
    expect(isEditorTab("chrome")).toBe(false);
    expect(isEditorTab("brave")).toBe(false);
    expect(isEditorTab("edge")).toBe(false);
    expect(isEditorTab("firefox")).toBe(false);
    expect(isEditorTab("")).toBe(false);
  });
});
