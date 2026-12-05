import { describe, expect, it } from "vitest";
import {
  buildAgentZipDropPrompt,
  buildUploadCommand,
  buildUploadUrl,
  sanitizeRepoSlug,
} from "./dropPrompt";

describe("dropPrompt (M0 H-001)", () => {
  it("builds the upload URL with a template literal matching the pinned regex", () => {
    const url = buildUploadUrl("elcoosp/drop-inbox", 123);
    // The regex from docs/milestones/M0.md H-001.
    expect(url).toMatch(
      /^https:\/\/uploads\.github\.com\/repos\/[^/]+\/[^/]+\/releases\/\d+\/assets\?name=/,
    );
    expect(url).toBe(
      "https://uploads.github.com/repos/elcoosp/drop-inbox/releases/123/assets?name=$ZIP_NAME",
    );
  });

  it("interpolates repo and release id into the curl command (no JS array source)", () => {
    const cmd = buildUploadCommand("elcoosp/drop-inbox", 123, "ghp_x");
    expect(cmd).not.toContain(".join(");
    expect(cmd).not.toContain('["https"');
    expect(cmd).toContain(
      "https://uploads.github.com/repos/elcoosp/drop-inbox/releases/123/assets?name=$ZIP_NAME",
    );
    expect(cmd).toContain("Bearer ghp_x");
    expect(cmd).toContain('--data-binary "@/tmp/$ZIP_NAME"');
  });

  it("the full prompt embeds the interpolated curl line", () => {
    const prompt = buildAgentZipDropPrompt({
      repoName: "my app",
      config: { repo: "/elcoosp/drop-inbox", release_id: 42, token: "t" },
    });
    expect(prompt).toContain(
      "repos/elcoosp/drop-inbox/releases/42/assets?name=$ZIP_NAME",
    );
    expect(prompt).toContain("my-app--$(date +%Y%m%d-%H%M%S).zip");
  });

  it("falls back to placeholders when drop.json is not configured yet", () => {
    const prompt = buildAgentZipDropPrompt({ repoName: "demo", config: {} });
    expect(prompt).toContain("<OWNER/REPO>");
    expect(prompt).toContain("<RELEASE_ID>");
    expect(prompt).toContain("<GITHUB_TOKEN>");
  });

  it("sanitizes repo slugs for shell-safe file names", () => {
    expect(sanitizeRepoSlug("my app!")).toBe("my-app-");
    expect(sanitizeRepoSlug("")).toBe("project");
  });
});
