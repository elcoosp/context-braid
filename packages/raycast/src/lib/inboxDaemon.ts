import type { Envelope } from "@context-braid/client";
import { BraidClient } from "@context-braid/client";

/**
 * The M116 daemon-backed attention inbox (`docs/milestones/M116.md` T2):
 * the queue the daemon persists — `AttentionItem{session, reason, since,
 * state}` — served over the `inbox.list` read and the `inbox.ack` /
 * `inbox.snooze` triage actions, with the badge counts the command and
 * the menu bar render. Ack and snooze are durable daemon state now (the
 * resolved row survives restarts, A1), replacing the M105 client-only
 * LocalStorage ack.
 */

export interface InboxCounts {
  new: number;
  seen: number;
  snoozed: number;
}

export type AttentionState = "new" | "seen" | "snoozed" | "resolved";

export interface AttentionItem {
  id: string;
  session: string | null;
  reason: string;
  repo: string;
  browser: string;
  window_id: number;
  tab_id: number;
  title: string;
  since_ms: number;
  state: AttentionState;
  snooze_until_ms: number;
  updated_ms: number;
}

export interface InboxListResult {
  items: AttentionItem[];
  counts: InboxCounts;
}

export interface InboxRequestOptions {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

async function withClient<T>(
  options: InboxRequestOptions,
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

/** `inbox.list` (Read): the active queue in the shared order + counts. */
export async function inboxList(
  options: InboxRequestOptions = {},
): Promise<InboxListResult> {
  return withClient(options, async (client) =>
    resultOf<InboxListResult>(
      await client.request("inbox.list", {}),
      "inbox.list",
    ),
  );
}

/** `inbox.ack` (Act): the E action — resolve one item durably. */
export async function inboxAck(
  id: string,
  options: InboxRequestOptions = {},
): Promise<{ resolved: boolean }> {
  return withClient(options, async (client) =>
    resultOf<{ resolved: boolean }>(
      await client.request("inbox.ack", { id }),
      "inbox.ack",
    ),
  );
}

/** `inbox.snooze` (Act): the S action — park one item until the preset. */
export async function inboxSnooze(
  id: string,
  preset: "ten_minutes" | "one_hour" | "tomorrow",
  options: InboxRequestOptions = {},
): Promise<{ snoozed_until_ms: number }> {
  return withClient(options, async (client) =>
    resultOf<{ snoozed_until_ms: number }>(
      await client.request("inbox.snooze", { id, preset }),
      "inbox.snooze",
    ),
  );
}
