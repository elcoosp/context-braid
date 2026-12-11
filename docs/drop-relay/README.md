# Self-hosted Drop Relay (M138)

A tiny, auditable HTTP relay a person can self-host (or run on their own
Cloudflare/Fly account) so sandboxed agents that can reach arbitrary HTTPS
endpoints but **not** GitHub uploads can still deliver one-time, optionally
end-to-end-encrypted archives. ContextBraid itself stays zero-cloud: the relay
is user-owned, optional, and stores only opaque bytes.

This directory holds the deployment templates, the threat model, the privacy
and cost notes, and the security-review checklist (M138 T3/A3). The reference
implementation is the `braid-drop-relay` crate (`crates/braid-drop-relay/`),
a single deployable binary.

## What the relay does

The relay speaks four verbs over a minimal HTTP/1.1 surface (no `hyper`/`axum`
dependency — the framing is hand-rolled, bounded and total on untrusted input):

| Method | Path                  | Effect                                      |
|--------|-----------------------|---------------------------------------------|
| POST   | `/u/<token>`          | Verify the signed one-time token, store the ciphertext with a TTL |
| GET    | `/u/<read_key>`       | List outstanding uploads for one drop (conditional, `ETag`/`304`) |
| GET    | `/u/<read_key>/<id>`  | Fetch the bytes and **delete** the entry (one-time) |
| DELETE | `/u/<read_key>/<id>`  | Remove the entry (idempotent — a fetch may already have consumed it) |

The daemon (`crates/braid-daemon/src/drop_transport/relay.rs`) polls the relay
through the same `DropTransport` seam as the GitHub, repo, folder and S3
transports, so it slots into the M135 conformance suite unchanged. The daemon
mints the signed one-time upload URL (`mint_relay_upload_url`) the agent prompt
carries; the relay verifies it (HMAC-SHA256 over `id|expires|read_key`,
constant-time) before storing anything.

## Deployment

The binary is configured by environment (see `fly.toml` and `worker.js` for
full templates):

- `BIND` — the bind address (default `127.0.0.1:7780`).
- `UPLOAD_SECRET` — the HMAC secret shared with the daemon (**required**). Set
  the same value in the daemon's `drop.json` `upload_secret` field and on the
  relay. Generate one with, e.g., `openssl rand -hex 32`.
- `MAX_BYTES` — the per-upload size cap (default 64 MiB).
- `TTL_SECS` — the upload TTL in seconds (default 8 h, matching the token cap).

Run locally:

```bash
UPLOAD_SECRET="$(openssl rand -hex 32)" cargo run -p braid-drop-relay
```

Then point the daemon at it via `drop.json`:

```json
{
  "transport": "relay",
  "endpoint": "https://relay.your-domain.test",
  "read_key": "a1b2c3d4-e5f6",
  "upload_secret": "<the same shared secret>"
}
```

See `fly.toml` (Fly.io) and `worker.js` (Cloudflare Worker) for managed
deployments.

## Threat model

- **Goal:** let a sandboxed agent deliver one archive out, without exposing a
  long-lived GitHub PAT and without ContextBraid itself touching any cloud.
- **Assets at rest on the relay:** uploaded bytes (ciphertext when the agent
  encrypts client-side with the user's `age` public key; plaintext when the
  user opts in with an explicit warning) and the `UPLOAD_SECRET`.
- **Attacker on the network:** sees only HTTPS to the relay. The upload token
  is signed and bound to the read key and an expiry, so a captured token
  cannot be replayed against a different drop or after its TTL. The read key
  is a poll credential — rotate it by minting a new drop config if exposed.
- **Attacker who compromises the relay host:** reads the stored bytes (mitigate
  with client-side `age` encryption — the relay never decrypts) and the
  `UPLOAD_SECRET` (rotate both ends; the daemon's session tokens are
  unaffected — they live in the daemon's Keychain, not the relay).
- **Attacker who uploads garbage:** the relay verifies the token (HMAC) before
  storing; an unsigned upload is rejected with `401`. Size caps (`413`) and
  the one-POST-per-token rate limit (`409`) bound the storage cost. The
  download manager's first-bytes gate (INV-06) and the M134 archive inspection
  gate still run on the daemon side before any ingest.
- **Out of scope:** the relay does not authenticate the *daemon* beyond the
  shared secret (a reference relay on a trusted network/managed edge). A
  production deployment behind mTLS or an authenticating proxy is documented
  in `security-review.md`.

## Privacy

- The relay stores **no plaintext metadata** beyond what the upload carries:
  the artifact bytes, the token id, the read key, the display name (from the
  optional `X-Drop-Name` header) and the expiry. No IPs are logged by the
  reference binary (stderr carries only bind/serve errors).
- Storage is in-memory and unpersisted: an upload lives only until it is
  fetched or expires (M138 A2: data auto-deletes within TTL). A restart drops
  everything.
- The relay makes **no outbound calls** — it is a pure sink. The daemon polls
  it; the relay never calls the daemon or any forge.
- Client-side encryption is the user's choice: when enabled, the relay holds
  ciphertext it cannot read; the daemon decrypts locally with the user's
  `age` private key. The M137 prompt templates carry the encryption step when
  a relay drop is configured with an `age` public key (follow-up wiring).

## Cost

- **Fly.io / Cloudflare Workers:** the relay is stateless and in-memory; the
  cost is the bandwidth of the uploaded bytes (once in, once out) plus the
  minimal poll traffic (≤ 3 polls per completed agent turn, the M135 A2
  budget). At typical agent archive sizes (≤ 64 MiB) and cadence, this rounds
  to the platform's free tier for a single user.
- **Self-hosted:** a `$5`/month VPS is vast overprovisioning — the relay holds
  at most `MAX_ENTRIES` (4096) uploads, each ≤ `MAX_BYTES`, and prunes on
  every request.
- **No durable storage cost:** nothing is persisted to disk.

## See also

- `security-review.md` — the A3 security-review checklist.
- `fly.toml` — Fly.io deployment template.
- `worker.js` — Cloudflare Worker template (the same four verbs).
- `crates/braid-drop-relay/` — the reference implementation.
- `docs/milestones/M138.md` — the milestone plan and acceptance criteria.
