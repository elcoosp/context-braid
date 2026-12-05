/**
 * Token-safety guards for the ⌘U drop prompt (M0 H-002).
 *
 * Pinned by `docs/milestones/M0.md` H-002: "show a confirmation dialog that
 * names the risk, copy with `Clipboard.copy(..., {concealed:true})`,
 * auto-clear after 120 s, refuse if the token is not fine-grained and limited
 * to one repo (best effort check via API)".
 */

/** Seconds before the concealed clipboard payload self-clears. */
export const CLIPBOARD_AUTO_CLEAR_SECONDS = 120;

export type TokenScopeVerdict =
  { kind: "ok"; detail: string } | { kind: "refuse"; detail: string };

interface GithubUserHeaders {
  // GitHub echoes classic-token scopes back on authenticated /user calls.
  "x-oauth-scopes"?: string;
}

/**
 * Best-effort refusal of over-scoped classic PATs: GitHub echoes the granted
 * scopes in `X-OAuth-Scopes` on `GET /user`. A classic token with `repo`
 * (or the `*` wildcard) can write to every repository the account can see,
 * which H-002 refuses; fine-grained tokens do not list scopes here and pass.
 */
export function judgeTokenScope(
  scopesHeader: GithubUserHeaders,
): TokenScopeVerdict {
  const raw = (scopesHeader["x-oauth-scopes"] ?? "").trim();
  if (!raw) {
    // Fine-grained PATs (or empty header): accept — the risk check is
    // best-effort by design (H-002 wording).
    return {
      kind: "ok",
      detail: "no classic scope list (fine-grained or unknown)",
    };
  }
  const scopes = raw
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  const overScoped = scopes.some(
    (s) => s === "repo" || s === "*" || s.startsWith("admin:"),
  );
  if (overScoped) {
    return {
      kind: "refuse",
      detail: `classic token carries broad scope(s): ${scopes.join(", ")} — use a fine-grained token limited to the drop repo`,
    };
  }
  return {
    kind: "ok",
    detail: `classic scopes are not repo-wide: ${scopes.join(", ")}`,
  };
}

/** The confirmation-dialog copy shown before the prompt (with token) is copied. */
export function tokenRiskMessage(
  repo: string,
  releaseId: string,
): { title: string; message: string } {
  return {
    title: "Copy prompt containing your GitHub token?",
    message:
      `The prompt embeds a GitHub token scoped for uploads to ${repo} (release ${releaseId}) ` +
      "and will be pasted into a third-party AI chat. The clipboard copy is concealed and auto-clears " +
      `${CLIPBOARD_AUTO_CLEAR_SECONDS}s later. Continue only if you trust the agent session.`,
  };
}
