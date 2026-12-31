# ContextBraid Local API (M198)

A stable, documented REST surface for integrators, served over the private
HTTP-over-UDS transport with the M9 auth and scopes. The **route table is
the single source of truth**: the dispatcher, the `OpenAPI` document and
the generated TypeScript/Python SDKs all render from it, so they cannot
drift apart. Semantic versioning: breaking path/payload changes bump the
major version (A2: breaking changes are blocked by the `api-diff` CI
check against `schema/local-api.v1.json`).

## Running

```sh
braid local-api --uds-http "$HOME/Library/Application Support/ContextBraid/run/local-api.sock" \
                --token $LOCAL_API_TOKEN          # optional bearer auth
                --scope read --scope focus        # scopes (read is default)
```

Regenerate the contract artifacts from the running code:

```sh
braid local-api --print-openapi > schema/local-api.v1.json
braid local-api --print-sdk ts     > schema/generated/local-api.ts
braid local-api --print-sdk python > schema/generated/local_api.py
```

## Endpoints (T1)

| Method | Path | Scope | Description |
|---|---|---|---|
| GET | `/v1/health` | — | Liveness + version (open). |
| GET | `/v1/workspaces` | `read` | Tracked repos with branch + session counts. |
| GET | `/v1/sessions` | `read` | Every tracked agent session + machine state. |
| GET | `/v1/sessions/{session}` | `read` | One session's status (repo name or `browser:window:tab`). |
| POST | `/v1/packs` | `read` | Build a budgeted, secret-scrubbed context pack. |
| GET | `/v1/artifacts?limit=` | `read` | Stored artifacts newest first. |
| GET | `/v1/events` | `events` | Stream the durable event log (NDJSON or SSE; M199). |
| POST | `/v1/focus` | `focus` | Focus a repo's agent tab (write; needs explicit scope). |

Auth (M9): with `--token` set, every non-health request must carry
`Authorization: Bearer <token>`; a request outside the granted scopes is
`403` before the backend is touched. Unknown routes are `404`, wrong
methods `405`, malformed bodies `400`.

## Streaming events (M199)

`GET /v1/events` streams the daemon's durable event log (M177) to
scripts and tools — no polling. The route needs the explicit `events`
scope (T2: scopes limit which events a client may read; start the
server with `--scope events`). Query parameters:

| Parameter | Meaning |
|---|---|
| `cursor=N` | Resume after seq `N` (`-1` = from the oldest retained event). |
| `follow=1` | Keep streaming appends until the client disconnects. |
| `filter=a,b` | Only kinds whose catalogue name contains a token (`turn.completed`, `ci`). |
| `poll-ms=N` | Follow poll interval, 10..=5000 (default 250). |
| `format=` | `ndjson` (default) or `sse`; `Accept: text/event-stream` also selects SSE. |

The default wire format is NDJSON — one JSON object per line:

```
{"seq":42,"version":1,"kind":"turn.completed","subject":"session:s1","at_ms":1760000000000}
```

SSE frames carry the seq as the `id:` resume marker, so an
`EventSource` reconnect replays exactly the missed events (A1):

```
id: 42
data: {"seq":42,"version":1,"kind":"turn.completed","subject":"session:s1","at_ms":1760000000000}
```

A1 — "a client reconnecting with a cursor receives all missed events
within retention": pass the last seen seq as `cursor` (SSE clients send
it back automatically as `Last-Event-ID`). A2 — "slow clients cannot
affect the daemon": each stream runs on its own connection thread under
a bounded cap; a stalled follower only ever delays its own writes.

The CLI speaks the same durable log: `braid events --follow --filter
turn.completed,ci.failed` (`--json` for NDJSON).

**Menu-bar script** (SwiftBar/xbar, `*.1m.sh`):

```sh
#!/bin/bash
# Needs-attention events, one notification line each
SOCK="$HOME/Library/Application Support/ContextBraid/run/local-api.sock"
curl --unix-socket "$SOCK" --no-buffer --max-time 4 \
  "http://braid/v1/events?follow=1&filter=needs_attention" \
  | while IFS= read -r line; do echo "$line"; done
```

**Hammerspoon** (reconnecting EventSource-style consumer): connect a
`hs.socket` to the run-directory socket, send
`GET /v1/events?follow=1&filter=needs_attention HTTP/1.1` + `Host:
braid`, parse every `data: {…}` line, and on EOF reconnect with the
last seen `id:` as `?cursor=` — the daemon replays exactly the missed
events (A1).

**Back-pressure note:** a consumer that stops reading eventually gets
its writes blocked on its own socket — the daemon's publish path is
never blocked (A2), and concurrent streams are capped (INV-13).

## Example integrations (A1)

**Node tool** (uses the generated SDK, `schema/generated/local-api.ts`):

```js
import { ContextBraidLocalApi } from "./schema/generated/local-api.ts";
const api = new ContextBraidLocalApi({ socketPath: process.env.BRAID_SOCKET });
const { workspaces } = await api.listWorkspaces();
for (const workspace of workspaces) console.log(workspace.repo_name, workspace.git_branch);
```

**Python script** (uses the generated SDK, `schema/generated/local_api.py`):

```python
import os

from local_api import ContextBraidLocalApi

api = ContextBraidLocalApi(
    socket_path=os.path.expanduser("~/Library/Application Support/ContextBraid/run/local-api.sock")
)
status = api.get_sessions_item("context-braid")
print(status["repo_name"], status["status"])
```

Raw HTTP-over-UDS works identically (the SDKs are thin wrappers):

```sh
curl --unix-socket "$HOME/Library/Application Support/ContextBraid/run/local-api.sock" http://braid/v1/workspaces
```

## Contract guarantees (T3)

- `cargo test -p braid-cli --test local_api_acceptance` pins A1 (the
  documented request sequence replayed against the server), A2 (the
  rendered `OpenAPI` document equals the committed snapshot) and T3
  (every route exists in the TS SDK, the Python SDK and the document).
- `cargo run -p xtask -- api-diff --check` (CI) blocks any drift between
  the committed snapshot and the regenerated document.
- Publishing npm/PyPI/SwiftPM packages and Swift SDK generation are
  follow-up work tracked in the M198 completion notes.
