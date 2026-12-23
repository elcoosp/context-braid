import { describe, expect, it } from "vitest";
import {
  extractCleanIntent,
  extractWorkingAction,
  sanitizeMarkdownText,
} from "./titles";
import { makeTab } from "./fixtures";

/**
 * Behavior-parity tests for the title-intent helpers extracted from the
 * cockpit (M101 T1/T2). Every expectation below is copied from the inline
 * pre-M101 implementation so the extraction keeps behaviour identical.
 */
describe("view-model/titles", () => {
  it("flattens markdown noise and collapses whitespace", () => {
    expect(sanitizeMarkdownText("a\n\nb**c**  d")).toBe("a b c d");
    expect(sanitizeMarkdownText("tail`_~<>|marks")).toBe("tail marks");
  });

  it("truncates to the max length with an ellipsis", () => {
    const long = "x".repeat(80);
    const cut = sanitizeMarkdownText(long);
    expect(cut.length).toBe(64);
    expect(cut.endsWith("…")).toBe(true);
  });

  it("strips editor prefixes and vendor suffixes from titles", () => {
    expect(extractCleanIntent("Zed — fix login bug", "repo", false)).toBe(
      "fix login bug",
    );
    expect(extractCleanIntent("Fix parser bug | Z.ai", "repo", false)).toBe(
      "Fix parser bug",
    );
    expect(
      extractCleanIntent("Fix parser bug - Qwen chat", "repo", false),
    ).toBe("Fix parser bug");
    expect(
      extractCleanIntent("Fix parser bug - Google Gemini", "repo", false),
    ).toBe("Fix parser bug");
    expect(
      extractCleanIntent("Fix parser bug - Recherche Google", "repo", false),
    ).toBe("Fix parser bug");
    expect(extractCleanIntent("Fix parser bug - Claude", "repo", false)).toBe(
      "Fix parser bug",
    );
  });

  it("keeps only the first human instruction for Google AI titles", () => {
    expect(extractCleanIntent("Fix the bug | pasted log", "repo", true)).toBe(
      "Fix the bug",
    );
    expect(extractCleanIntent("Fix the bug [error]", "repo", true)).toBe(
      "Fix the bug",
    );
  });

  it("caps Google AI intents at 64 and other intents at 88 characters", () => {
    const long = "y".repeat(80);
    expect(extractCleanIntent(long, "repo", true).length).toBe(64);
    expect(extractCleanIntent(long, "repo", false).length).toBe(80);
    const longer = "z".repeat(100);
    expect(extractCleanIntent(longer, "repo", false).length).toBe(88);
  });

  it("returns the empty string for empty or repo-identical intents", () => {
    expect(extractCleanIntent("", "repo", false)).toBe("");
    expect(extractCleanIntent("repo", "repo", false)).toBe("");
  });

  it("extracts the working action before the em dash while working", () => {
    expect(
      extractWorkingAction(
        makeTab({
          status: "working",
          context_snippet: "Refactor auth — writing tests",
        }),
      ),
    ).toBe("Refactor auth");
    expect(
      extractWorkingAction(
        makeTab({
          status: "idle",
          context_snippet: "Refactor auth — writing tests",
        }),
      ),
    ).toBe("");
    expect(
      extractWorkingAction(
        makeTab({ status: "working", context_snippet: "no separator" }),
      ),
    ).toBe("");
  });
});
