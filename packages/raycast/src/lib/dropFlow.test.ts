import { describe, expect, it } from "vitest";
import { parseDropConfig } from "./dropFlow";

/**
 * The drop.json reader is pure (M101 T2): placeholders when unconfigured,
 * sanitized repo, string release id, and the configured flag that gates the
 * ⌘U flow.
 */
describe("lib/dropFlow parseDropConfig", () => {
  it("returns placeholders for a missing file", () => {
    expect(parseDropConfig(null)).toEqual({
      repo: "<OWNER/REPO>",
      releaseId: "<RELEASE_ID>",
      token: "<GITHUB_TOKEN>",
      configured: false,
    });
  });

  it("parses a fully configured drop.json", () => {
    const cfg = parseDropConfig(
      JSON.stringify({
        repo: "elcoosp/context-braid",
        release_id: 7,
        token: "gh_t",
      }),
    );
    expect(cfg).toEqual({
      repo: "elcoosp/context-braid",
      releaseId: "7",
      token: "gh_t",
      configured: true,
    });
  });

  it("treats unparsable or partial config as unconfigured", () => {
    expect(parseDropConfig("{not json").configured).toBe(false);
    expect(
      parseDropConfig(JSON.stringify({ repo: "only-repo" })).configured,
    ).toBe(false);
  });
});
