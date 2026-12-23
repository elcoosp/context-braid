import { describe, expect, it } from "vitest";
import type { ProjectWorkspace } from "@context-braid/client";
import { rankWorkspaces } from "./workspaceSwitcher";
import { NOW_MS, makeProject, makeTab } from "../view-model/fixtures";

/**
 * M105 (`docs/milestones/M105.md`) — the fuzzy Switch Workspace command
 * (T1). The matcher is pure and deterministic: exact name beats prefix
 * beats subsequence beats title-token, ties break by repo name, and an
 * empty query returns the workspaces most-recent-commit first.
 */
describe("lib/workspaceSwitcher", () => {
  function project(
    name: string,
    overrides: Partial<ProjectWorkspace> = {},
  ): ProjectWorkspace {
    return makeProject({ repo_name: name, ...overrides });
  }

  it("returns an empty ranking for an empty query ordered by recency", () => {
    const old = project("old-repo", { last_commit_ts: 1_000 });
    const recent = project("recent-repo", { last_commit_ts: 2_000 });
    const matches = rankWorkspaces("", [old, recent], { limit: 10 });
    expect(matches.map((m) => m.project.repo_name)).toEqual([
      "recent-repo",
      "old-repo",
    ]);
    expect(matches[0]?.score).toBe(0);
  });

  it("ranks an exact name match first; non-matching workspaces are excluded", () => {
    const matches = rankWorkspaces(
      "braid",
      [project("unrelated"), project("braid")],
      { limit: 10 },
    );
    expect(matches).toHaveLength(1);
    expect(matches[0]?.project.repo_name).toBe("braid");
    expect(matches[0]?.score).toBeGreaterThanOrEqual(100);
    expect(matches[0]?.matchedOn).toEqual(["name"]);
  });

  it("prefix beats subsequence", () => {
    const matches = rankWorkspaces(
      "br",
      [project("bar-braids"), project("braided")],
      { limit: 10 },
    );
    expect(matches[0]?.project.repo_name).toBe("braided");
    expect(matches[0]?.score).toBeGreaterThan(matches[1]?.score ?? 0);
  });

  it("matches the branch and open tab titles as fallback fields", () => {
    const withBranch = project("infra", {
      git_branch: "feature/auth-redirect",
    });
    const matches = rankWorkspaces("auth", [withBranch], { limit: 10 });
    expect(matches[0]?.matchedOn).toContain("branch");

    const withTitle = project("docs", {
      tabs: [makeTab({ title: "Fix the login redirect" })],
    });
    const titleMatches = rankWorkspaces("redirect", [withTitle], { limit: 10 });
    expect(titleMatches[0]?.matchedOn).toContain("title");
  });

  it("caps results at the limit with a deterministic tie-break by name", () => {
    const projects = ["alpha", "alphabet", "alphabrain", "zebra"].map((n) =>
      project(n),
    );
    const matches = rankWorkspaces("alpha", projects, { limit: 2 });
    expect(matches).toHaveLength(2);
    expect(matches[0]?.project.repo_name).toBe("alpha");
    expect(matches[1]?.project.repo_name).toBe("alphabet");
    void NOW_MS;
  });
});
