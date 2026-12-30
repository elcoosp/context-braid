/**
 * M200 T1 — the AI tool gateway (`docs/milestones/M200.md`: "Raycast AI
 * tools (read-only status, focus, build pack) with confirmations for
 * actions").
 *
 * The module is the sans-`@raycast/api` transport layer (the M24 T2
 * extraction discipline): the gateway speaks the same one-shot
 * protocol-v2 pattern the M105 `workflowGateway` established, using only
 * catalogue methods the M9 scope matrix grants the `raycast` role
 * (`dashboard.get`, `session.list`, `tab.focus`, `repo.open`,
 * `pack.build`). The focus resolution is the exact `braid://focus` route
 * semantics the M99 app intents take — needs-attention tab first, then
 * the focused tab, then the first bound tab, else the favorite editor.
 * The reply composition lives in the sibling `statusReply.ts`; the
 * assistant privacy filter lives app-side (`AssistantAnswers.swift`).
 */
import { BraidClient } from "@context-braid/client";
import type {
  DashboardPayload,
  Envelope,
  ProjectWorkspace,
} from "@context-braid/client";

import type { SessionSummary } from "./sessionsSearch";

/** Per-call overrides (the suites drive the tools against a fake socket). */
export interface AiToolContext {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

/**
 * The module-level default context: the production value is empty (the
 * client resolves the daemon's default socket), and the suites point the
 * tools at the fake daemon through {@linkcode __setDefaultAiToolContext}
 * — the same process-global discipline the testkit's `@raycast/api` mock
 * uses, so the `confirmation` exports keep the exact one-argument
 * `Tool.Confirmation<Input>` host contract.
 */
let defaultContext: AiToolContext = {};

/** The suites' socket override (the test seam; never called in production). */
export function __setDefaultAiToolContext(context: AiToolContext): void {
  defaultContext = context;
}

function withDefaults(context?: AiToolContext): AiToolContext {
  return { ...defaultContext, ...context };
}

/**
 * Merges the module-level default context under the caller's overrides —
 * the tools call this so the suites' socket override reaches every seam
 * while production calls resolve the daemon's default socket.
 */
export function withDefaultContext(context?: AiToolContext): AiToolContext {
  return withDefaults(context);
}

export interface AiGatewayOptions {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

/** The folded status snapshot the tools compose replies from. */
export interface StatusSnapshot {
  dashboard: DashboardPayload;
  sessions: SessionSummary[];
}

/** Where a focus landed (the `braid://focus` route's two outcomes). */
export interface FocusOutcome {
  target: "agent-tab" | "editor";
  detail: string;
}

/** The `pack.build` result the wire serves (`v2_pack.rs`). */
export interface PackOutcome {
  content: string;
  sha256: string;
  file_count: number;
  excluded_count: number;
}

async function withClient<T>(
  context: AiToolContext,
  use: (client: BraidClient) => Promise<T>,
): Promise<T> {
  const client = new BraidClient({
    socketPath: context.socketPath,
    timeoutMs: context.timeoutMs ?? 5000,
  });
  try {
    await client.openSession("raycast", context.clientVersion);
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

/** Resolves a dashboard project by repository name; honest otherwise. */
function resolveProject(
  dashboard: DashboardPayload,
  repoName: string,
): ProjectWorkspace {
  const project = dashboard.projects.find(
    (candidate) => candidate.repo_name === repoName,
  );
  if (!project) {
    throw new Error(`no tracked repository named ${JSON.stringify(repoName)}`);
  }
  return project;
}

/**
 * The M200 gateway over the one-shot protocol-v2 connection pattern: the
 * same discipline as the M105 workflow commands — one short-lived session
 * per call (an AI tool invocation is as user-initiated as a Shortcuts run).
 */
export function createAiGateway(options: AiGatewayOptions = {}) {
  const merged = withDefaults(options);
  return {
    /** The folded dashboard plus the uniform M72 session catalogue. */
    async getStatus(): Promise<StatusSnapshot> {
      return withClient(merged, async (client) => {
        const dashboard = resultOf<DashboardPayload>(
          await client.request("dashboard.get"),
          "dashboard.get",
        );
        const listed = resultOf<{ sessions?: SessionSummary[] }>(
          await client.request("session.list"),
          "session.list",
        );
        return {
          dashboard,
          sessions: Array.isArray(listed.sessions) ? listed.sessions : [],
        };
      });
    },

    /**
     * Focuses the repository's live agent tab or its editor when no tab is
     * bound — the exact resolution the `braid://focus` route takes (M99).
     */
    async focusWorkspace(repoName: string): Promise<FocusOutcome> {
      return withClient(merged, async (client) => {
        const dashboard = resultOf<DashboardPayload>(
          await client.request("dashboard.get"),
          "dashboard.get",
        );
        const project = resolveProject(dashboard, repoName);
        const attention = project.tabs.find(
          (tab) => tab.status === "needs_attention",
        );
        const focused = project.tabs.find((tab) => tab.is_focused);
        const target = attention ?? focused ?? project.tabs[0];
        if (target) {
          resultOf<Record<string, unknown>>(
            await client.request("tab.focus", {
              browser: target.browser,
              window_id: target.window_id,
              tab_id: target.tab_id,
            }),
            "tab.focus",
          );
          return {
            target: "agent-tab",
            detail: `focused the ${target.browser} agent tab ${target.tab_id} (status ${target.status})`,
          };
        }
        resultOf<Record<string, unknown>>(
          await client.request("repo.open", {
            repo_path: project.repo_path,
            target: "editor",
          }),
          "repo.open",
        );
        return {
          target: "editor",
          detail: "no agent tab bound — opened the repository in the editor",
        };
      });
    },

    /** Builds the bounded context pack through the read-scope `pack.build`. */
    async buildPack(
      repoName: string,
      maxTokens?: number,
    ): Promise<PackOutcome> {
      return withClient(merged, async (client) => {
        const dashboard = resultOf<DashboardPayload>(
          await client.request("dashboard.get"),
          "dashboard.get",
        );
        const project = resolveProject(dashboard, repoName);
        const params: { repo_path: string; max_tokens?: number } = {
          repo_path: project.repo_path,
        };
        if (maxTokens !== undefined) {
          params.max_tokens = maxTokens;
        }
        return resultOf<PackOutcome>(
          await client.request("pack.build", params),
          "pack.build",
        );
      });
    },
  };
}
