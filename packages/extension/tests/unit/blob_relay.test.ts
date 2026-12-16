/**
 * M132 T3 (`docs/milestones/M132.md`) — the blob-URL transport, the middle
 * leg of the transport choice:
 *
 * > **T3.** Choose transport per artifact: browser `downloads` API for
 * > URLs, in-page fetch + chunked relay for blob URLs, daemon-side fetch
 * > only for allow-listed hosts with user consent.
 *
 * A `blob:` URL is the agent page's own generated file — the background
 * can never fetch it (extension origin), so the content script fetches
 * in-page and relays chunks; the worker reassembles them through the
 * bounded assembler (INV-13: every buffer is capped), verifies the ZIP
 * magic before anything lands (the same fail-closed gate the remote
 * verifier applies) and hands the bytes to the `downloads` API as a data
 * URL. Every test drives the pure seam — no browser, no sleeps (M24).
 */
import { describe, expect, it } from 'vitest';
import {
  BLOB_RELAY_CHUNK_BYTES,
  BlobAssembler,
  MAX_BLOB_CAPTURE_BYTES,
  bytesToDataUrl,
  looksLikeZip,
  planBlobRelay,
} from '../../src/core/blob_relay';

/** The plan refuses the capture before any byte moves (INV-13). */
describe('M132 T3 — the blob relay is planned within a hard budget', () => {
  it('plans the chunk ladder for a within-budget blob', () => {
    const plan = planBlobRelay(1024);
    expect(plan.accepted).toBe(true);
    expect(plan.chunks).toBe(1);
    expect(BLOB_RELAY_CHUNK_BYTES).toBe(256 * 1024);
    const twoChunks = planBlobRelay(BLOB_RELAY_CHUNK_BYTES + 1);
    expect(twoChunks.accepted).toBe(true);
    expect(twoChunks.chunks).toBe(2);
  });

  it('refuses a blob past the capture budget before any relay starts', () => {
    const plan = planBlobRelay(MAX_BLOB_CAPTURE_BYTES + 1);
    expect(plan.accepted).toBe(false);
    expect(plan.chunks).toBe(0);
    expect(plan.reason).toBeTruthy();
  });
});

/** The assembler is the bounded reassembly seam the worker trusts. */
describe('M132 T3 — the chunk assembler reassembles within bounds', () => {
  function chunked(payload: Uint8Array, size = 4): Uint8Array[] {
    const chunks: Uint8Array[] = [];
    for (let i = 0; i < payload.length; i += size) {
      chunks.push(payload.subarray(i, i + size));
    }
    return chunks;
  }

  it('assembles out-of-order chunks into the original bytes', () => {
    const payload = new Uint8Array(64).map((_, i) => (i * 7) % 251);
    const chunks = chunked(payload);
    const assembler = new BlobAssembler(payload.length, chunks.length, 4);
    // Push in a scrambled order: the assembler only completes on a full
    // contiguous body, never on arrival order.
    // Every chunk arrives exactly once, in a scrambled arrival order.
    const order = Array.from(chunks.keys()).reverse();
    let completed: Uint8Array | undefined;
    let completedAtPush = -1;
    for (const [position, index] of order.entries()) {
      const state = assembler.push(index, chunks[index] as Uint8Array);
      if (state.status === 'complete') {
        completed = state.bytes;
        completedAtPush = position;
      }
    }
    // The body completes exactly on the final arrival, never earlier.
    expect(completedAtPush).toBe(order.length - 1);
    expect(completed).toBeTruthy();
    expect(completed && Array.from(completed)).toEqual(Array.from(payload));
  });

  it('rejects a chunk past the declared total before storing it', () => {
    const assembler = new BlobAssembler(8, 2);
    const state = assembler.push(2, new Uint8Array(4));
    expect(state.status).toBe('rejected');
    if (state.status === 'rejected') {
      expect(state.reason).toBe('chunk_out_of_range');
    }
  });

  it('rejects an oversized chunk and reports the duplicate honestly', () => {
    const assembler = new BlobAssembler(8, 2);
    const oversized = new Uint8Array(BLOB_RELAY_CHUNK_BYTES + 1);
    expect(assembler.push(0, oversized).status).toBe('rejected');
    expect(assembler.push(0, new Uint8Array(4)).status).toBe('accepted');
    expect(assembler.push(0, new Uint8Array(4)).status).toBe('rejected');
  });

  it('never completes a body larger than the declared total', () => {
    const assembler = new BlobAssembler(4, 1);
    const state = assembler.push(0, new Uint8Array(8));
    expect(state.status).toBe('rejected');
  });
});

/** The fail-closed gates before anything reaches the downloads API. */
describe('M132 T3 — the relay verifies the archive before it lands', () => {
  it('recognizes the ZIP magic the verifier demands', () => {
    expect(looksLikeZip(new Uint8Array([0x50, 0x4b, 0x03, 0x04, 1]))).toBe(true);
    expect(looksLikeZip(new Uint8Array([0x50, 0x4b, 0x05, 0x06, 1]))).toBe(true);
    expect(looksLikeZip(new Uint8Array([1, 2, 3, 4]))).toBe(false);
    expect(looksLikeZip(new Uint8Array([0x50, 0x4b]))).toBe(false);
  });

  it('encodes the reassembled bytes as a data URL the downloads API accepts', () => {
    const bytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0xff]);
    const url = bytesToDataUrl(bytes);
    expect(url.startsWith('data:application/octet-stream;base64,')).toBe(true);
    // Round-trip through atob: the worker's downloads call gets the same
    // bytes back.
    const decoded = atob(url.split(',')[1] as string);
    expect(Array.from(decoded, (c) => c.charCodeAt(0))).toEqual(Array.from(bytes));
  });
});
