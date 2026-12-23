import type {
  Envelope,
  ProjectWorkspace,
  RepoMuteResult,
} from "@context-braid/client";
import { BraidClient } from "@context-braid/client";
import type {
  LearningCorrectResult,
  LearningListResult,
  LearningUnpinResult,
  PinCorrectionParams,
  UnpinCorrectionParams,
} from "./pinTab";
import type { SessionSummary } from "./sessionsSearch";

/**
 * The production gateway for the M105 workflow commands
 * (`docs/milestones/M105.md` T1): one-shot protocol v2 connections per
 * call, using only catalogue methods the M9 scope matrix grants the
 * `raycast` role — `dashboard.get` (Read), `repo.mute` (Act), `session.list`
 * (Read), `learning.correct` / `learning.unpin` / `learning.list`
 * (Act/Read). Mirrors `setupGateway.ts` (M103) on purpose: both are thin
 * one-shot transports; the long-lived connection stays in the M102 cockpit.
 */
export interface WorkflowGatewayOptions {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

export interface DashboardProjects {
  projects: ProjectWorkspace[];
}

export interface InboxTab {
  browser: string;
  window_id: number;
  tab_id: number;
  url: string;
  title: string;
  context_snippet: string;
  status: "idle" | "working" | "needs_attention" | "completed";
  updated_at_ms: number;
}

async function withClient<T>(
  options: WorkflowGatewayOptions,
  use: (client: BraidClient) => Promise<T>,
): Promise<T> {
  const client = new BraidClient({
    socketPath: options.socketPath,
    timeoutMs: options.timeoutMs ?? 5000,
  });
  try {
    await client.openSession("raycast", options.clientVersion);
    return await use(client);
  } finally {
    await client.close().catch(() => undefined);
  }
}

function resultOf<T>(envelope: Envelope, method: string): T {
  if (envelope.error !== undefined && envelope.error !== null) {
    throw new Error(`daemon rejected ${method}`);
  }
  return envelope.result as T;
}

/** Builds the M105 command gateway over the shared protocol client. */
export function createWorkflowGateway(options: WorkflowGatewayOptions = {}) {
  return {
    /** The dashboard projects (the inbox + switcher + pin data source). */
    async getDashboard(): Promise<DashboardProjects> {
      return withClient(options, async (client) =>
        resultOf<DashboardProjects>(
          await client.request("dashboard.get"),
          "dashboard.get",
        ),
      );
    },
    /** Snoozes one repository (M105 T1: inbox snooze) via the daemon's mute. */
    async muteRepo(
      repoName: string,
      durationMs: number,
    ): Promise<RepoMuteResult> {
      return withClient(options, async (client) =>
        resultOf<RepoMuteResult>(
          await client.request("repo.mute", {
            repo_name: repoName,
            duration_ms: durationMs,
          }),
          "repo.mute",
        ),
      );
    },
    /** Opens a repository in the editor or terminal (the switcher's jump). */
    async openRepo(
      repoPath: string,
      target: "editor" | "terminal",
    ): Promise<Record<string, unknown>> {
      return withClient(options, async (client) =>
        resultOf<Record<string, unknown>>(
          await client.request("repo.open", { repo_path: repoPath, target }),
          "repo.open",
        ),
      );
    },
    /** Focuses one agent tab (the switcher's jump-to-agent). */
    async focusTab(
      browser: string,
      windowId: number,
      tabId: number,
    ): Promise<Record<string, unknown>> {
      return withClient(options, async (client) =>
        resultOf<Record<string, unknown>>(
          await client.request("tab.focus", {
            browser,
            window_id: windowId,
            tab_id: tabId,
          }),
          "tab.focus",
        ),
      );
    },
    /** The uniform M72 session summaries. */
    async listSessions(): Promise<SessionSummary[]> {
      const result = await withClient(options, async (client) =>
        resultOf<{ sessions?: SessionSummary[] }>(
          await client.request("session.list"),
          "session.list",
        ),
      );
      return Array.isArray(result.sessions) ? result.sessions : [];
    },
    /** M105 A2: pin via the M70 correction seam. */
    async pinConversation(
      params: PinCorrectionParams,
    ): Promise<LearningCorrectResult> {
      return withClient(options, async (client) =>
        resultOf<LearningCorrectResult>(
          await client.request(
            "learning.correct",
            params as unknown as Record<string, unknown>,
          ),
          "learning.correct",
        ),
      );
    },
    /** M105 A2: unpin via the M70 correction seam. */
    async unpinConversation(
      params: UnpinCorrectionParams,
    ): Promise<LearningUnpinResult> {
      return withClient(options, async (client) =>
        resultOf<LearningUnpinResult>(
          await client.request(
            "learning.unpin",
            params as unknown as Record<string, unknown>,
          ),
          "learning.unpin",
        ),
      );
    },
    /** The stored corrections (the pin state the UI reflects). */
    async listCorrections(): Promise<LearningListResult> {
      return withClient(options, async (client) =>
        resultOf<LearningListResult>(
          await client.request("learning.list"),
          "learning.list",
        ),
      );
    },
  };
}
