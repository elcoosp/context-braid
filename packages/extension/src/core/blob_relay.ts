/**
 * M132 T3 (`docs/milestones/M132.md`) — the blob-URL transport, the middle
 * leg of the transport choice:
 *
 * > **T3.** Choose transport per artifact: browser `downloads` API for
 * > URLs, in-page fetch + chunked relay for blob URLs, daemon-side fetch
 * > only for allow-listed hosts with user consent.
 *
 * A `blob:` URL is the agent page's own generated file. The background
 * worker can never fetch it (the extension origin is not the page origin),
 * so the content script fetches in-page and relays the bytes in bounded
 * chunks; this module is the pure seam both halves share:
 *
 * - [`planBlobRelay`] refuses the capture before any byte moves when the
 *   blob is past the hard budget (INV-13: bounded resources);
 * - [`BlobAssembler`] reassembles the chunks in capture order — every
 *   chunk is size-bounded, out-of-range or duplicated chunks are rejected
 *   honestly, and the body only completes when every chunk arrived
 *   (INV-14: exactly-once user-visible effects);
 * - [`looksLikeZip`] is the fail-closed archive gate (the same first-bytes
 *   check the remote verifier applies) — a blob that is not an archive is
 *   an honest failure, never a fabricated capture (INV-15);
 * - [`bytesToDataUrl`] encodes the reassembled body for the `downloads`
 *   API (the worker cannot hold a `blob:` URL of its own).
 *
 * No browser API is touched here — the content script and the worker wire
 * the seams around these functions (M24 discipline: deterministic tests,
 * no sleeps, no globals).
 */

/** The hard capture budget (INV-13): a blob past it is refused outright. */
export const MAX_BLOB_CAPTURE_BYTES = 32 * 1024 * 1024;

/** One relay chunk's size (INV-13): 256 KiB keeps every runtime message
 * far below the 64 MiB message ceiling with headroom for base64. */
export const BLOB_RELAY_CHUNK_BYTES = 256 * 1024;

/** Why a relay plan or chunk was refused (the honest skip vocabulary). */
export type BlobRelayRejection =
  | 'blob_over_budget'
  | 'chunk_out_of_range'
  | 'chunk_oversized'
  | 'chunk_duplicate';

/** The relay plan: the chunk ladder a within-budget capture must walk. */
export interface BlobRelayPlan {
  accepted: boolean;
  /** The reason, present exactly when `accepted` is `false`. */
  reason?: BlobRelayRejection;
  /** The number of chunks the content script will relay. */
  chunks: number;
  /** The blob's total byte size. */
  totalBytes: number;
}

/**
 * Plans one blob relay (M132 T3): a within-budget blob becomes the chunk
 * ladder; anything past [`MAX_BLOB_CAPTURE_BYTES`] is refused before any
 * byte moves (INV-13 — the budget is a plan-time gate, not a mid-stream
 * surprise).
 */
export function planBlobRelay(totalBytes: number): BlobRelayPlan {
  if (!Number.isSafeInteger(totalBytes) || totalBytes < 0 || totalBytes > MAX_BLOB_CAPTURE_BYTES) {
    return { accepted: false, reason: 'blob_over_budget', chunks: 0, totalBytes };
  }
  const chunks = totalBytes === 0 ? 0 : Math.ceil(totalBytes / BLOB_RELAY_CHUNK_BYTES);
  return { accepted: true, chunks, totalBytes };
}

/** The assembler's verdict for one pushed chunk. */
export type BlobAssemblerState =
  | { status: 'accepted'; received: number; expected: number }
  | { status: 'complete'; bytes: Uint8Array }
  | { status: 'rejected'; reason: BlobRelayRejection };

/**
 * The bounded chunk reassembler (M132 T3): chunks may arrive in any order
 * (each runtime message is independent) but the body only completes when
 * every chunk is present and within its declared slot. Every rejection is
 * local — one bad chunk never discards the bytes already accepted. The
 * `chunkSize` seam defaults to the relay constant; tests drive smaller
 * ladders (M24 discipline).
 */
export class BlobAssembler {
  private readonly slots = new Map<number, Uint8Array>();
  private received = 0;

  constructor(
    private readonly totalBytes: number,
    private readonly chunkCount: number,
    private readonly chunkSize: number = BLOB_RELAY_CHUNK_BYTES,
  ) {}

  /** Pushes one relay chunk; the verdict reports the honest state. */
  push(index: number, bytes: Uint8Array): BlobAssemblerState {
    if (!Number.isSafeInteger(index) || index < 0 || index >= this.chunkCount) {
      return { status: 'rejected', reason: 'chunk_out_of_range' };
    }
    const lastChunkBytes = this.totalBytes - (this.chunkCount - 1) * this.chunkSize;
    const slotBudget = index === this.chunkCount - 1 ? lastChunkBytes : this.chunkSize;
    if (bytes.length > slotBudget) {
      return { status: 'rejected', reason: 'chunk_oversized' };
    }
    if (this.slots.has(index)) {
      return { status: 'rejected', reason: 'chunk_duplicate' };
    }
    this.slots.set(index, bytes);
    this.received += 1;
    if (this.received < this.chunkCount) {
      return { status: 'accepted', received: this.received, expected: this.chunkCount };
    }
    const body = new Uint8Array(this.totalBytes);
    let offset = 0;
    for (let i = 0; i < this.chunkCount; i += 1) {
      const chunk = this.slots.get(i);
      if (chunk === undefined) {
        // Unreachable by construction: completion requires every slot.
        return { status: 'rejected', reason: 'chunk_out_of_range' };
      }
      body.set(chunk, offset);
      offset += chunk.length;
    }
    return { status: 'complete', bytes: body };
  }
}

/**
 * The fail-closed archive gate: the reassembled bytes must carry a ZIP
 * local-file header (`PK\x03\x04`) or an empty-archive end record
 * (`PK\x05\x06`) — anything else is not an artifact the pipeline lands.
 */
export function looksLikeZip(bytes: Uint8Array): boolean {
  if (bytes.length < 4) return false;
  const [b0, b1, b2, b3] = bytes;
  const magic = ((b0 ?? 0) << 24) | ((b1 ?? 0) << 16) | ((b2 ?? 0) << 8) | (b3 ?? 0);
  return magic === 0x504b0304 || magic === 0x504b0506;
}

/**
 * Encodes bytes as base64 (the relay chunk wire format) with a strided
 * conversion so no single call exceeds the argument-count limit.
 */
export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const stride = 0x8000;
  for (let i = 0; i < bytes.length; i += stride) {
    binary += String.fromCharCode(...bytes.subarray(i, i + stride));
  }
  return btoa(binary);
}

/** Decodes one base64 relay chunk back into bytes (the worker side). */
export function base64ToBytes(encoded: string): Uint8Array {
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

/**
 * Encodes the reassembled body as the data URL the `downloads` API
 * consumes (the worker has no `URL.createObjectURL` of its own in MV3).
 */
export function bytesToDataUrl(bytes: Uint8Array): string {
  return `data:application/octet-stream;base64,${bytesToBase64(bytes)}`;
}
