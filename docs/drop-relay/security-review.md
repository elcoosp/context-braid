# M138 A3 — Self-hosted Drop Relay security-review checklist

A reference relay is not a hardened product; this checklist records the
review the reference implementation (`crates/braid-drop-relay`) passes and the
items a production deployment must close before it handles real agent
archives. Completed items cite the code; open items are operational (the
deployment's responsibility, not the reference binary's).

## Passed by the reference implementation

- [x] **Signed one-time upload tokens.** `OneTimeUploadToken` mints an
      HMAC-SHA256 signature over `id|expires|read_key`; the relay verifies
      constant-time before storing (`crates/braid-drop-relay/src/token.rs`).
      A token is bound to one read key and one expiry — replay against a
      different drop or after the TTL fails closed.
- [x] **TTL bound.** Token TTL is capped at `MAX_UPLOAD_TOKEN_TTL_MS` (8 h,
      the M136 session cap); stored uploads prune on every request
      (`DropRelay::prune_expired`). Data auto-deletes within TTL (A2).
- [x] **Size caps.** `MAX_BYTES` (default 64 MiB) rejects oversized POSTs
      with `413` before allocation (`handle_upload`).
- [x] **Rate limit / one-time.** One POST per token id (`409` on a second);
      one GET fetch per entry (the fetch deletes the entry); the entry cap
      (`MAX_ENTRIES`, 4096) refuses `503` beyond it (INV-13).
- [x] **Deletion after fetch.** `handle_fetch` returns the bytes and removes
      the entry in the same lock — a second fetch is `404` (INV-06).
- [x] **No plaintext at rest when encryption is enabled.** The relay stores
      opaque bytes and never decrypts (`the_relay_stores_opaque_bytes`).
      When the agent encrypts client-side (`age`), the stored blob is
      ciphertext by construction (A2).
- [x] **Total on untrusted input.** `handle_request` and the HTTP parser
      (`http.rs`) answer a status code for every shape — malformed paths
      `404`, unknown methods `405`, oversized headers `431`, no panics
      (INV-11).
- [x] **No new dependencies / licenses.** The crate adds no crates beyond
      the workspace's existing set (tokio, hmac, sha2, anyhow, serde,
      serde_json); `cargo deny check` stays green (M4).
- [x] **No outbound calls.** The relay is a pure sink; it never calls the
      daemon or any forge.
- [x] **Deterministic, network-free tests.** The pure `handle_request` is
      unit-tested; one loopback HTTP round trip pins the wire
      (`tests/relay_round_trip.rs`).

## Open for a production deployment (operational)

- [ ] **TLS termination.** Run behind a TLS-terminating proxy (Fly/Cloudflare
      edge, Caddy, nginx). The reference binary speaks plain HTTP on the
      socket — `drop.json`'s `endpoint` must be the public `https` URL.
- [ ] **Mutual auth between daemon and relay.** The shared `UPLOAD_SECRET`
      authorizes uploads; the read key authorizes polls. For a multi-user
      relay, front it with mTLS or an authenticating proxy and rotate the
      read key per drop.
- [ ] **`age` client-side encryption wiring.** The relay stores ciphertext
      opaquely; the M137 prompt templates must carry the `age` encryption
      step when a relay drop is configured with an `age` public key (the
      daemon-side wiring is a follow-up; until then a relay drop ships the
      plaintext-or-encrypted choice to the user with an explicit warning).
- [ ] **`UPLOAD_SECRET` rotation.** Rotate both ends together; document the
      rotation in the deployment runbook. The daemon's session tokens
      (M136) are unaffected — they live in the daemon's Keychain.
- [ ] **Access logging.** The reference binary logs only bind/serve errors
      to stderr. A production relay behind a proxy should log request
      counts and sizes (not bodies) for abuse detection.
- [ ] **Persistent storage (optional).** The reference store is in-memory; a
      production relay may swap `DropRelay`'s `HashMap` for a TTL-bound KV
      (the Worker template uses Cloudflare KV with `expirationTtl`). The
      trait-shaped `handle_request` stays unchanged.
