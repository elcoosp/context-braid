import type { Envelope } from "@context-braid/client";
import { BraidClient } from "@context-braid/client";

/**
 * The M139 artifact-store wrapper (`docs/milestones/M139.md` T1/T2/T3):
 * the Raycast command's daemon access — the honest catalogue read
 * (`artifact.list`), the bounded preview (`artifact.preview`), the
 * stored-path read (`artifact.path`) and the file actions
 * (`artifact.open` / `artifact.reveal` / `artifact.export`, Act scope).
 * One connection per call, exactly like `lib/inboxDaemon.ts`.
 */

export interface ArtifactRequestOptions {
  socketPath?: string;
  clientVersion?: string;
  timeoutMs?: number;
}

async function withClient<T>(
  options: ArtifactRequestOptions,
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

/** `artifact.list` (Read): the bounded page, newest first. */
export async function artifactList(
  options: ArtifactRequestOptions = {},
): Promise<{ artifacts: import("@context-braid/client").Artifact[] }> {
  return withClient(options, async (client) =>
    resultOf(await client.request("artifact.list", {}), "artifact.list"),
  );
}

/** `artifact.preview` (Read): the bounded tree/text payload (INV-13). */
export async function artifactPreview(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<import("@context-braid/client").ArtifactPreviewResult> {
  return withClient(options, async (client) =>
    resultOf(
      await client.request("artifact.preview", { id }),
      "artifact.preview",
    ),
  );
}

/** `artifact.path` (Read): the stored path, honest `null` when unknown. */
export async function artifactPath(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<{ path?: string | null }> {
  return withClient(options, async (client) =>
    resultOf(await client.request("artifact.path", { id }), "artifact.path"),
  );
}

/** `artifact.open` (Act): the daemon's opener opens the stored file. */
export async function artifactOpen(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<{ path: string }> {
  return withClient(options, async (client) =>
    resultOf(await client.request("artifact.open", { id }), "artifact.open"),
  );
}

/** `artifact.reveal` (Act): the file manager shows the stored file. */
export async function artifactReveal(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<{ path: string }> {
  return withClient(options, async (client) =>
    resultOf(
      await client.request("artifact.reveal", { id }),
      "artifact.reveal",
    ),
  );
}

/** `artifact.export` (Act): the staged copy into the Downloads directory. */
export async function artifactExport(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<{ path: string }> {
  return withClient(options, async (client) =>
    resultOf(
      await client.request("artifact.export", { id }),
      "artifact.export",
    ),
  );
}

/** `artifact.discard` (Act): the idempotent lifecycle move (INV-14). */
export async function artifactDiscard(
  id: string,
  options: ArtifactRequestOptions = {},
): Promise<{ discarded: boolean }> {
  return withClient(options, async (client) =>
    resultOf(
      await client.request("artifact.discard", { id }),
      "artifact.discard",
    ),
  );
}
