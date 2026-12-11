# The Drop Relay (M138)

The optional, self-hosted Drop Relay is a tiny HTTP endpoint that receives
one-time agent uploads without exposing any GitHub credential. It completes
the Drop Inbox transport family (`docs/milestones/M135.md`) — GitHub
release, GitHub repo, watched folder, S3-compatible bucket — with a route
for sandboxed agents that can reach arbitrary HTTPS endpoints but not
GitHub. ContextBraid itself stays zero-cloud: the relay is **user-owned,
optional and deployed by the user** (INV-08).

Plan source: [`docs/milestones/M138.md`](../milestones/M138.md).

## How it fits

```
agent sandbox ──POST /u/<one-time-token>──▶ relay (your host) ──▶ disk (TTL)
braid daemon ──poll /api/v1/manifest (read key)─▶ relay ──▶ fetch payload ──▶ CAS
              ──DELETE /api/v1/payload/<id>──▶ relay (deletion after fetch)
```

- The daemon mints a **signed one-time upload URL** (`braid drop
  relay-mint`, T2): `POST {base}/u/{token}`, where `token` is
  `base64url(claims).base64url(HMAC-SHA256)`. Claims carry the archive
  name, size cap, expiry and an `encrypted` flag. The token stops
  working after **one** successful upload (replay → `409`) or at expiry
  (`410`).
- The daemon polls `GET /api/v1/manifest` with a `read_key` bearer,
  downloads `GET /api/v1/payload/{id}` through the standard download
  manager pipeline (streaming `.part`, size limits, SHA-256, atomic
  rename — M133) and deletes after ingestion (INV-06).
- The manifest answers `304` on an unchanged `If-None-Match` (the M135
  poll-budget seam).

## Threat model

| Threat | Mitigation |
|---|---|
| Relay leaks the archive | The relay stores bytes verbatim and never decrypts. Encrypt client-side (`age -r <pubkey> -o archive.zip.age`) and mint with `--encrypted`; plaintext mode prints an explicit warning (T1). |
| Stolen upload URL | One-time (nonce registry), TTL-bounded (≤ 60 min), size-capped. Reuse answers `409`; expiry answers `410`. |
| Relay compromise | The relay holds only the HMAC secret and the read key — never GitHub tokens (the M136 rule: vault credentials never reach the relay). Rotate both after any suspected compromise. |
| Flooding / DoS | Per-client token buckets on uploads and reads (T2), a server-wide size cap (`--max-bytes`), bounded nonce/registry maps (INV-13). |
| Path traversal via ids | Ids are minted nonces; the router accepts only `[A-Za-z0-9_-]` ids ≤ 64 bytes (INV-11: path components are data). |
| Chunked-transfer smuggling | Not supported — `POST` requires `Content-Length`; `Transfer-Encoding` is refused. One request per connection. |

Residual risk: the relay sees ciphertext (or plaintext, if the user chose
it) and metadata (name, size, timestamps). It cannot read encrypted
payloads. It is still an internet-facing service — keep it updated and
prefer a private network path.

## Deployment

The reference implementation is the `braid-relay` binary (T1: "Rust,
deployable as a single binary"):

```sh
openssl rand -hex 32 > relay-secret.hex      # shared with the daemon minter
printf 'your-read-key' > read-key.txt
braid-relay --data-dir /var/lib/braid-relay \
  --secret-file relay-secret.hex --read-key-file read-key.txt
```

Templates live in [`deploy/braid-relay/`](../deploy/braid-relay/):

- `systemd/braid-relay.service` — a hardened unit (dedicated user,
  `ProtectSystem=strict`, `PrivateTmp=yes`).
- `Dockerfile` + `fly.toml` — `flyctl deploy` on Fly.io (the cheapest
  shared-CPU volume fits; see cost).
- `terraform/main.tf` — the same VM on any Terraform provider.

Tell the daemon about it in `drop.json`:

```json
{ "transport": "relay", "endpoint": "https://relay.example.test", "read_key": "…" }
```

The read key migrates vault-first on load (item `relay/<endpoint>`) —
rewrite the file from the scrubbed document the doctor points at. Put the
HMAC secret in the vault as `relay/secret` (`braid auth set` or the
platform keychain); the minter refuses to run without it.

## Privacy

- Zero telemetry: the relay logs request metadata only when the operator
  enables `RUST_LOG`; it phones nowhere (INV-08).
- Payloads auto-delete at grant expiry (A2), after ingestion, or on
  `DELETE` — whichever comes first.
- Conversation content never transits the relay; only the archive the
  agent uploads does.

## Cost

A single small VM (Fly.io shared-1x, 256 MB) or a ~$5 VPS serves the
relay; storage is bounded by `--max-bytes` × TTL (uploads are deleted
within an hour). Egress equals the archives agents upload — the relay adds
no analytics, no CDN and no third-party dependency.

## Security review checklist (A3)

- [x] Upload tokens are HMAC-signed, one-time, TTL-bounded and
  size-capped; tampered tokens answer `403` (constant-time compare).
- [x] The read surface requires the read key (`401` missing, `403`
  wrong); comparison is constant-time.
- [x] The relay stores bytes verbatim; encrypted uploads leave no
  plaintext on disk (pinned by
  `braid-relay/tests/relay_server.rs::encrypted_payload_leaves_no_plaintext_on_disk`).
- [x] Payloads auto-delete within TTL and after fetch (pinned by
  `expired_payloads_auto_delete_within_ttl`,
  `deletion_after_fetch_removes_the_payload`).
- [x] Store writes are atomic (`.part` → rename) with `0600` permissions
  (the M133 posture).
- [x] Rate limits bound upload/read bursts per client; every in-memory
  map is capped (INV-13).
- [x] No `unsafe`, no `unwrap`/`expect`/`panic!` in the relay crate
  (workspace lints deny them).
- [x] The round trip works in the transport conformance suite (A1 —
  `drop_transport_conformance.rs`, transport #5) and against the real
  server (`braid-daemon/tests/drop_relay.rs`).
