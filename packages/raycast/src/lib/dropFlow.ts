import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { Alert, Clipboard, confirmAlert, showToast, Toast } from "@raycast/api";
import { i18n } from "../i18n";
import {
  CLIPBOARD_AUTO_CLEAR_SECONDS,
  judgeTokenScope,
  tokenRiskMessage,
} from "./dropSafety";
import { buildAgentZipDropPrompt, sanitizeDropRepo } from "./dropPrompt";

/**
 * The ⌘U drop-prompt flow (M0 H-001/H-002, M101 T2 — extracted into a
 * tested module): the prompt text itself is built by the pure
 * `lib/dropPrompt` module; the token-bearing copy is confirmed first,
 * copied concealed and auto-cleared after `${CLIPBOARD_AUTO_CLEAR_SECONDS}s`
 * (H-002), and classic tokens with repo-wide scopes are refused
 * (best-effort check via the GitHub API).
 */

/** The parsed drop.json configuration (placeholders when unconfigured). */
export interface DropConfig {
  repo: string;
  releaseId: string;
  token: string;
  configured: boolean;
}

/** Pure reader over the drop.json payload — injected so tests are I/O-free. */
export function parseDropConfig(raw: string | null): DropConfig {
  const fallback: DropConfig = {
    repo: "<OWNER/REPO>",
    releaseId: "<RELEASE_ID>",
    token: "<GITHUB_TOKEN>",
    configured: false,
  };
  if (raw === null) return fallback;
  try {
    const parsed = JSON.parse(raw) as {
      repo?: string;
      release_id?: number | string;
      token?: string;
    };
    const repo = sanitizeDropRepo(parsed.repo) || fallback.repo;
    const releaseId =
      parsed.release_id != null
        ? String(parsed.release_id)
        : fallback.releaseId;
    const token = parsed.token?.trim() || fallback.token;
    return {
      repo,
      releaseId,
      token,
      configured: Boolean(parsed.repo && parsed.release_id && parsed.token),
    };
  } catch {
    // Unparsable drop.json behaves like an unconfigured one.
    return fallback;
  }
}

function dropConfigPath(): string {
  return path.join(
    os.homedir(),
    "Library",
    "Application Support",
    "ContextBraid",
    "drop.json",
  );
}

/**
 * Best-effort scope check via the GitHub API (H-002): fine-grained tokens
 * pass; classic tokens echoing repo/admin scopes are refused.
 */
export async function checkTokenScope(
  token: string,
): Promise<{ kind: "ok" | "refuse"; detail: string }> {
  if (token === "<GITHUB_TOKEN>") {
    return { kind: "ok", detail: "placeholder token (dry run)" };
  }
  try {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 4000);
    const res = await fetch("https://api.github.com/user", {
      headers: { Authorization: `Bearer ${token}` },
      signal: controller.signal,
    });
    clearTimeout(timer);
    if (!res.ok) {
      return {
        kind: "refuse",
        detail: `token rejected by GitHub (HTTP ${res.status})`,
      };
    }
    return judgeTokenScope({
      "x-oauth-scopes": res.headers.get("x-oauth-scopes") ?? "",
    });
  } catch {
    // Network unavailable: best-effort check cannot run — proceed like the
    // rest of H-002's mitigation (concealed copy + auto-clear still apply).
    return { kind: "ok", detail: "scope check unavailable (offline)" };
  }
}

/** The full ⌘U flow for one repository: confirm, concealed copy, auto-clear. */
export async function confirmThenCopyDropPrompt(
  repoName: string,
): Promise<void> {
  let raw: string | null = null;
  try {
    raw = fs.readFileSync(dropConfigPath(), "utf8");
  } catch {
    raw = null;
  }
  const cfg = parseDropConfig(raw);

  if (!cfg.configured) {
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({
        id: "dropZipNotConfigured",
        message: "Drop Inbox is not configured",
      }),
      message: i18n._({
        id: "dropZipNotConfiguredBody",
        message:
          "Create Application Support/ContextBraid/drop.json first (repo, release_id, token).",
      }),
    });
    return;
  }

  // H-002: best-effort refusal of classic tokens with repo-wide scopes.
  const scopeVerdict = await checkTokenScope(cfg.token);
  if (scopeVerdict.kind === "refuse") {
    await showToast({
      style: Toast.Style.Failure,
      title: i18n._({ id: "dropZipTokenRefused", message: "Token refused" }),
      message: scopeVerdict.detail,
    });
    return;
  }

  const risk = tokenRiskMessage(cfg.repo, cfg.releaseId);
  const confirmed = await confirmAlert({
    title: risk.title,
    message: risk.message,
    primaryAction: {
      title: "Copy prompt",
      style: Alert.ActionStyle.Destructive,
    },
  });
  if (!confirmed) return;

  const prompt = buildAgentZipDropPrompt({
    repoName,
    config: { repo: cfg.repo, release_id: cfg.releaseId, token: cfg.token },
  });
  await Clipboard.copy(prompt, { concealed: true });
  const toast = await showToast({
    style: Toast.Style.Success,
    title: i18n._({
      id: "dropZipPromptCopied",
      message: "Copied ZIP Drop Prompt ({0})",
      values: { 0: repoName },
    }),
    message: i18n._({
      id: "dropZipPromptConcealed",
      message: "Concealed copy — clears in {0}s",
      values: { 0: CLIPBOARD_AUTO_CLEAR_SECONDS },
    }),
  });
  // H-002: auto-clear the clipboard after 120 s.
  setTimeout(() => {
    Clipboard.copy("", { concealed: true }).catch(() => {});
    void toast?.hide?.();
  }, CLIPBOARD_AUTO_CLEAR_SECONDS * 1000);
}
