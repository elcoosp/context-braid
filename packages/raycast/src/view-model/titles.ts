import type { TabContextPayload } from "@context-braid/client";
import { PLATFORMS } from "../registry.gen";

/**
 * Title-intent view-models (M101 T1/T2 — extracted from the cockpit, M101
 * T4: behaviour identical). Pure string shaping over the tab payload; the
 * vendor-suffix heuristics keep working on raw document titles until the
 * adapters carry structured titles (M38+).
 */


/**
 * M112 T1/A1 (`docs/milestones/M112.md`): the vendor suffix cleanup is
 * registry-driven — the declared `titleSuffixes` of every platform
 * (`registry/platforms.yaml`, generated into `registry.gen.ts`) build the
 * one suffix pattern; no vendor list lives in code. Each declared suffix
 * (` - Z.ai`) contributes its vendor token, matched after the same
 * separator class the legacy heuristics accepted (space, dash, en/em
 * dash, pipe) with everything after it cut.
 */
function escapeRegExp(token: string): string {
  return token.replace(/[.*+?^${}()|[\]\\]/g, String.fromCharCode(92) + "$&");
}

const VENDOR_TOKENS: string[] = [
  ...new Set(
    PLATFORMS.flatMap((platform) => platform.titleSuffixes).map((suffix) =>
      suffix.replace(/^[\s|–-]+/, "").trim(),
    ),
  ),
].filter(Boolean);

const VENDOR_SUFFIX_RE: RegExp = VENDOR_TOKENS.length
  ? new RegExp(
      `\\s*[-–|]\\s*(?:${VENDOR_TOKENS.map(escapeRegExp).join("|")}).*$`,
      "i",
    )
  : /$^/;

/**
 * The declared title-suffix pattern every raw-title view-model strips
 * (shared with the menu bar). Exported for the M112 A1 test.
 */
export function vendorSuffixPattern(): RegExp {
  return VENDOR_SUFFIX_RE;
}

/** Flattens newlines/markdown emphasis into one clean line, capped at `maxLen` (default 64). */
export function sanitizeMarkdownText(raw: string, maxLen = 64): string {
  if (!raw) return "";
  const cleaned = raw
    .replace(/\r?\n+/g, " ")
    .replace(/[`*_~<>|]/g, " ")
    .replace(/\s{2,}/g, " ")
    .trim();
  return cleaned.length <= maxLen
    ? cleaned
    : `${cleaned.slice(0, maxLen - 1).trimEnd()}…`;
}

/**
 * Extracts the human task intent from a raw tab title: strips the editor
 * prefix and the vendor suffixes, and — for Google AI, which embeds pasted
 * prompts and logs in `document.title` — keeps only the first instruction
 * line. Returns `""` when nothing human remains (empty, or equal to the
 * repository name).
 */
export function extractCleanIntent(
  rawTitle: string,
  repoName: string,
  isGoogleAi: boolean,
): string {
  if (!rawTitle) return "";
  let s = rawTitle
    .replace(
      /^(Zed|Cursor|Visual Studio Code|Code|Windsurf|Neovim)\s*[—–-]\s*/i,
      "",
    )
    .replace(VENDOR_SUFFIX_RE, "")
    .trim();

  if (isGoogleAi) {
    // Google AI embeds the entire pasted prompt + error log in document.title:
    // keep only the first human instruction before pasted logs, brackets, or separators
    s = s.split(/\r?\n|[|×•]|\[\[/)[0].trim();
    s = s.replace(/\s*\[[^\]]+\]\s*$/g, "").trim();
  }

  s = s
    .replace(/\r?\n+/g, " ")
    .replace(/[`*_~<>|]/g, " ")
    .replace(/\s{2,}/g, " ")
    .trim();

  if (!s || s.toLowerCase() === repoName.toLowerCase()) return "";
  const maxLen = isGoogleAi ? 64 : 88;
  return s.length <= maxLen ? s : `${s.slice(0, maxLen - 1).trimEnd()}…`;
}

/**
 * The current step line for a working tab: the text before the ` — `
 * separator of the context snippet, sanitized for the row subtitle.
 */
export function extractWorkingAction(
  tab: Pick<TabContextPayload, "status" | "context_snippet">,
): string {
  if (tab.status !== "working" || !tab.context_snippet) return "";
  const idx = tab.context_snippet.indexOf(" — ");
  if (idx > 0 && idx <= 80) {
    return sanitizeMarkdownText(tab.context_snippet.slice(0, idx), 44);
  }
  return "";
}
