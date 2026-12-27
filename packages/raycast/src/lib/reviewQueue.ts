import type {
  Envelope,
  QueueDecideParams,
  QueueDecideResult,
  QueueListResult,
  QueueViewResult,
} from "@context-braid/client";
import { BraidClient } from "@context-braid/client";

/**
 * The M159 review-queue transport (`docs/milestones/M159.md`, slice 2 of
 * the Raycast command): the daemon's derived triage queue — the
 * `queue.list` read (the T1 order with the badge counts), the `queue.view`
 * T2 review payload (summary, safety, tests, diff stats) and the
 * `queue.decide` batch actions (A/D/T). One connection per call, exactly
 * like `lib/artifactStore.ts` and `lib/inboxDaemon.ts`; the confirm flags
 * ride the request only after the command's INV-12 confirm gate.
 */

export interface QueueRequestOptions {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

async function withClient<T>(
  options: QueueRequestOptions,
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

/** `queue.list` (Read): the derived triage queue in the shared order. */
export async function queueList(
  options: QueueRequestOptions = {},
): Promise<QueueListResult> {
  return withClient(options, async (client) =>
    resultOf(await client.request("queue.list", {}), "queue.list"),
  );
}

/** `queue.view` (Read): the T2 payload for one queued artifact. */
export async function queueView(
  id: string,
  options: QueueRequestOptions = {},
): Promise<QueueViewResult> {
  return withClient(options, async (client) =>
    resultOf(await client.request("queue.view", { id }), "queue.view"),
  );
}

/** `queue.decide` (Act): the batch A/D/T dispatch with the INV-12 flags. */
export async function queueDecide(
  params: QueueDecideParams,
  options: QueueRequestOptions = {},
): Promise<QueueDecideResult> {
  return withClient(options, async (client) =>
    resultOf(
      await client.request(
        "queue.decide",
        params as unknown as Record<string, unknown>,
      ),
      "queue.decide",
    ),
  );
}
