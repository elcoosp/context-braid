import net from "node:net";

/**
 * M6 A2: Raycast imports protocol types ONLY from `@context-braid/client`
 * (M6 acceptance criterion: "Raycast and the e2e tests import types only
 * from @context-braid/client"). The wire format, validators and typed
 * transport live there; this module keeps the existing Raycast call sites
 * stable over the v1 shim (M5 §8) while sharing the socket path and the
 * type definitions with the generated client package.
 */
export { defaultSocketPath as resolveSocketPath } from "@context-braid/client";
export type {
  AgentStatus,
  ClientRole,
  ConfigSetParams,
  ConfigSetResult,
  DashboardPayload,
  DashboardSubscribeParams,
  DashboardSubscribeResult,
  Envelope,
  EnvelopeKind,
  FocusCommand,
  MergedPr,
  ProjectWorkspace,
  ProtocolError,
  RepoMuteParams,
  RepoOpenParams,
  RepoSetRootParams,
  SessionCapabilities,
  SessionOpenParams,
  SessionPingResult,
  TabContextPayload,
  TabFocusEvent,
  TabFocusParams,
  TabSyncParams,
  TabSyncResult,
  WindowBounds,
} from "@context-braid/client";

import { defaultSocketPath } from "@context-braid/client";
import type {
  ProjectWorkspace,
  TabContextPayload,
} from "@context-braid/client";

export const SOCKET_PATH = defaultSocketPath();

/** Legacy aliases kept for the existing imports in index.tsx. */
export type TabContext = TabContextPayload;

interface LegacyRequest {
  type: string;
  [key: string]: unknown;
}

function sendOnce<T>(payload: LegacyRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    const client = net.createConnection({ path: SOCKET_PATH });
    let buffer = "";

    client.setTimeout(5000);
    client.on("connect", () => {
      client.write(`${JSON.stringify(payload)}\n`);
    });

    client.on("data", (chunk) => {
      buffer += chunk.toString("utf8");
      const nl = buffer.indexOf("\n");
      if (nl !== -1) {
        const line = buffer.slice(0, nl);
        client.end();
        try {
          resolve(JSON.parse(line) as T);
        } catch (err) {
          reject(err);
        }
      }
    });

    client.on("timeout", () => {
      client.destroy();
      reject(new Error("Daemon socket timeout"));
    });

    client.on("error", (err) => reject(err));
  });
}

export async function queryDaemon<T>(payload: LegacyRequest): Promise<T> {
  let lastErr: unknown;
  for (let attempt = 0; attempt < 4; attempt++) {
    try {
      return await sendOnce<T>(payload);
    } catch (err) {
      lastErr = err;
      await new Promise((r) => setTimeout(r, 150));
    }
  }
  throw lastErr;
}

export type { ProjectWorkspace as ProjectWorkspaceType };
