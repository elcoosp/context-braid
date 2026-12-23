import type { ProjectWorkspace } from "@context-braid/client";

/**
 * Fuzzy Switch Workspace engine (M105 T1, `docs/milestones/M105.md`):
 * ranks the dashboard's workspaces against a query across the repo name,
 * branch and open tab titles. Pure and deterministic (M24): exact name
 * beats prefix beats subsequence beats title token; ties break by repo
 * name; an empty query returns workspaces most-recent-commit first.
 */

/** One ranked workspace with its explanation. */
export interface SwitcherMatch {
  project: ProjectWorkspace;
  score: number;
  /** Which fields matched (`name` | `branch` | `title`). */
  matchedOn: string[];
}

const SCORE_EXACT_NAME = 120;
const SCORE_NAME_PREFIX = 80;
const SCORE_BRANCH = 55;
const SCORE_TITLE = 45;

/** Longest-common-subsequence test (case-insensitive, order-preserving). */
function isSubsequence(needle: string, haystack: string): boolean {
  let index = 0;
  for (const char of haystack) {
    if (char === needle[index]) index += 1;
    if (index === needle.length) return true;
  }
  return index === needle.length;
}

function rankField(
  query: string,
  value: string,
  baseScore: number,
  exactScore: number,
): number {
  if (query.length === 0) return 0;
  if (value === query) return exactScore;
  if (value.startsWith(query)) return baseScore;
  if (value.includes(query)) return Math.max(10, Math.floor(baseScore * 0.75));
  if (isSubsequence(query, value))
    return Math.max(5, Math.floor(baseScore * 0.4));
  return 0;
}

function tokens(value: string): string[] {
  return value
    .toLowerCase()
    .split(/[\s_\-/.:]+/)
    .filter((token) => token.length > 0);
}

/** Ranks the workspaces for one query; `limit` (default 10) results. */
export function rankWorkspaces(
  query: string,
  projects: ProjectWorkspace[],
  options: { limit?: number } = {},
): SwitcherMatch[] {
  const limit = options.limit ?? 10;
  const normalized = query.trim().toLowerCase();

  if (normalized.length === 0) {
    return [...projects]
      .sort(
        (a, b) =>
          b.last_commit_ts - a.last_commit_ts ||
          a.repo_name.localeCompare(b.repo_name),
      )
      .slice(0, limit)
      .map((project) => ({ project, score: 0, matchedOn: [] }));
  }

  const queryTokens = tokens(normalized);
  const matches: SwitcherMatch[] = [];
  for (const project of projects) {
    const name = project.repo_name.toLowerCase();
    const branch = project.git_branch.toLowerCase();
    const titleTokens = new Set(
      (project.tabs ?? []).flatMap((tab) => tokens(tab.title)),
    );
    const matchedOn: string[] = [];
    let score = rankField(
      normalized,
      name,
      SCORE_NAME_PREFIX,
      SCORE_EXACT_NAME,
    );
    if (score > 0) matchedOn.push("name");
    if (score < SCORE_EXACT_NAME) {
      const branchScore = rankField(
        normalized,
        branch,
        SCORE_BRANCH,
        SCORE_BRANCH,
      );
      if (branchScore > 0) {
        score = Math.max(score, branchScore);
        matchedOn.push("branch");
      }
    }
    if (score === 0 && queryTokens.some((token) => titleTokens.has(token))) {
      score = SCORE_TITLE;
      matchedOn.push("title");
    }
    if (score > 0) matches.push({ project, score, matchedOn });
  }
  return matches
    .sort(
      (a, b) =>
        b.score - a.score ||
        a.project.repo_name.localeCompare(b.project.repo_name),
    )
    .slice(0, limit);
}
