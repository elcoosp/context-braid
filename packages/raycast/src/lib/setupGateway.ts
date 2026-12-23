import { BraidClient } from "@context-braid/client";
import type { DashboardPayload } from "@context-braid/client";
import type {
  RepoAddResult,
  WizardConfig,
  WizardGateway,
  WizardRepoEntry,
} from "./setupWizard";

/**
 * The production {@linkcode WizardGateway} (M103 T1): one-shot protocol v2
 * connections per daemon call, using only catalogue methods the M9 scope
 * matrix grants the `raycast` role (`repo.list`, `repo.add`, `repo.set_root`,
 * `dashboard.get`, `config.get`, `config.set` — Read/Act/Configure).
 *
 * The wizard runs each step at most a handful of times, so a fresh
 * connection per call keeps the code trivially correct; the M102 cockpit
 * stays the place where a long-lived connection pays for itself.
 */
export interface DaemonGatewayOptions {
  socketPath?: string;
  clientVersion?: string;
  /** Per-request timeout in ms (default 5000, the cockpit's value). */
  timeoutMs?: number;
}

async function withClient<T>(
  options: DaemonGatewayOptions,
  method: string,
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

function extractResult<T>(
  envelope: { result?: unknown; error?: unknown },
  method: string,
): T {
  if (envelope.error !== undefined && envelope.error !== null) {
    throw new Error(`daemon rejected ${method}`);
  }
  return envelope.result as T;
}

/** Builds the wizard's daemon gateway over the shared protocol client. */
export function createDaemonGateway(
  options: DaemonGatewayOptions = {},
): WizardGateway {
  return {
    async listRepos(): Promise<WizardRepoEntry[]> {
      const result = await withClient(options, "repo.list", async (client) =>
        extractResult<{ repos?: unknown[] }>(
          await client.request("repo.list"),
          "repo.list",
        ),
      );
      const repos = Array.isArray(result.repos) ? result.repos : [];
      return repos
        .filter(
          (entry): entry is WizardRepoEntry =>
            typeof (entry as WizardRepoEntry)?.name === "string" &&
            typeof (entry as WizardRepoEntry)?.path === "string",
        )
        .map((entry) => ({
          name: entry.name,
          path: entry.path,
          pinned: entry.pinned === true,
        }));
    },
    async addRepo(path: string): Promise<RepoAddResult> {
      const result = await withClient(options, "repo.add", async (client) =>
        extractResult<RepoAddResult>(
          await client.request("repo.add", { path }),
          "repo.add",
        ),
      );
      return result;
    },
    async setRepoRoot(rootDir: string): Promise<void> {
      await withClient(options, "repo.set_root", async (client) =>
        extractResult<Record<string, unknown>>(
          await client.request("repo.set_root", { root_dir: rootDir }),
          "repo.set_root",
        ),
      );
    },
    async getDashboard(): Promise<{ browsers: string[] }> {
      const result = await withClient(
        options,
        "dashboard.get",
        async (client) =>
          extractResult<DashboardPayload>(
            await client.request("dashboard.get"),
            "dashboard.get",
          ),
      );
      const browsers = new Set<string>();
      for (const project of result.projects ?? []) {
        for (const tab of project.tabs ?? []) {
          if (typeof tab.browser === "string" && tab.browser.length > 0)
            browsers.add(tab.browser);
        }
      }
      return { browsers: [...browsers].sort() };
    },
    async getConfig(): Promise<WizardConfig> {
      const result = await withClient(options, "config.get", async (client) =>
        extractResult<WizardConfig>(
          await client.request("config.get"),
          "config.get",
        ),
      );
      return result;
    },
    async setConfig(patch: {
      auto_download_zip?: boolean;
      notify_when_focused?: boolean;
      favorite_editor?: string;
    }): Promise<string[]> {
      const result = await withClient(options, "config.set", async (client) =>
        extractResult<{ changed?: unknown }>(
          await client.request("config.set", patch),
          "config.set",
        ),
      );
      return Array.isArray(result.changed) ? (result.changed as string[]) : [];
    },
  };
}
