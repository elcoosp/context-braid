import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

/**
 * The M70 correction action (`braid_model::corrections::CorrectionAction`,
 * serde `tag = "kind"`, snake_case) as the wire carries it. The client
 * package ships the zod validator only, so the command surfaces define the
 * matching local types (M6 A2: the wire shape lives in one place per
 * package — here for the M105 pin commands).
 */
export type CorrectionAction =
  | { kind: "pin"; repo: string }
  | { kind: "never"; repo: string }
  | { kind: "ignore" };

/** `learning.correct` result (M70 T1/T2). */
export interface LearningCorrectResult {
  applied: boolean;
  learned_aliases: number;
}

/** `learning.unpin` result (M70 T1). */
export interface LearningUnpinResult {
  removed: boolean;
}

/** One stored correction (`learning.list`, M70 T2/T3). */
export interface MatchCorrection {
  action: CorrectionAction;
  key: { platform: string; conversation_id: string };
  updated_ms: number;
}

/** `learning.list` result (M70 T2/T3). */
export interface LearningListResult {
  corrections: MatchCorrection[];
  aliases: Array<{
    alias: string;
    repo: string;
    weight: number;
    updated_ms: number;
  }>;
}

/**
 * Pin Tab engine (M105 T1, `docs/milestones/M105.md`): pin an agent tab to
 * a repository through the M70 correction seam —
 * `learning.correct {platform, conversation_id, action}` with
 * `action = {kind: "pin", repo}` (`braid_model::corrections::CorrectionAction`).
 *
 * > **A2.** Pin Tab corrections persist (M70).
 *
 * The conversation key uses the M39 identity: the reporter's conversation
 * id when known, otherwise the tab URL (the documented fallback in
 * `v2_learning.rs`). The candidate list is the local matching explanation
 * (M69-style): which tab fields matched the repo name and how strongly.
 */

/** `learning.correct` params (M70 T1) with the pin action. */
export interface PinCorrectionParams {
  platform: string;
  conversation_id: string;
  action: Extract<CorrectionAction, { kind: "pin" }>;
}

/** `learning.unpin` params (M70 T1). */
export interface UnpinCorrectionParams {
  platform: string;
  conversation_id: string;
}

/** Builds the pin correction for one tab (the URL fallback identity). */
export function buildPinCorrection(
  platform: string,
  conversationId: string,
  repo: string,
): PinCorrectionParams {
  return {
    platform,
    conversation_id: conversationId,
    action: { kind: "pin", repo },
  };
}

/** Builds the unpin correction for one conversation key. */
export function buildUnpinCorrection(
  platform: string,
  conversationId: string,
): UnpinCorrectionParams {
  return { platform, conversation_id: conversationId };
}

/** One candidate with its matching explanation (M69-style, local and honest). */
export interface PinCandidate {
  repoName: string;
  repoPath: string;
  score: number;
  /** Which tab fields matched, for the explanation UI (T1). */
  matchedOn: string[];
}

function lower(value: string): string {
  return value.toLowerCase();
}

/**
 * Scores one repository against the tab's identity fields. Deterministic:
 * repo-name equality in the URL/title/snippet, with the snippet (the
 * user's own task text) weighted highest.
 */
function scoreCandidate(
  repo: ProjectWorkspace,
  tab: TabContextPayload,
): PinCandidate {
  const name = lower(repo.repo_name);
  if (name.length === 0)
    return {
      repoName: repo.repo_name,
      repoPath: repo.repo_path,
      score: 0,
      matchedOn: [],
    };
  const url = lower(tab.url);
  const title = lower(tab.title);
  const snippet = lower(tab.context_snippet);
  const matchedOn: string[] = [];
  let score = 0;
  if (url.includes(name)) {
    score += 60;
    matchedOn.push("url");
  }
  if (title.includes(name)) {
    score += 40;
    matchedOn.push("title");
  }
  if (snippet.includes(name)) {
    score += 80;
    matchedOn.push("snippet");
  }
  return {
    repoName: repo.repo_name,
    repoPath: repo.repo_path,
    score,
    matchedOn,
  };
}

/** The candidate repositories for pinning one tab, best-first. */
export function pinCandidates(
  tab: TabContextPayload,
  repos: ProjectWorkspace[],
): PinCandidate[] {
  return repos
    .map((repo) => scoreCandidate(repo, tab))
    .sort((a, b) => b.score - a.score || a.repoName.localeCompare(b.repoName));
}
