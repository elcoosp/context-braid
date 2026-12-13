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
braid local-api --uds-http ~/.local/share/ContextBraid/run/local-api.sock \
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
| POST | `/v1/focus` | `focus` | Focus a repo's agent tab (write; needs explicit scope). |

Auth (M9): with `--token` set, every non-health request must carry
`Authorization: Bearer <token>`; a request outside the granted scopes is
`403` before the backend is touched. Unknown routes are `404`, wrong
methods `405`, malformed bodies `400`.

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
from local_api import ContextBraidLocalApi
api = ContextBraidLocalApi(socket_path="/run/user/1000/ContextBraid/local-api.sock")
status = api.get_sessions_item("context-braid")
print(status["repo_name"], status["status"])
```

Raw HTTP-over-UDS works identically (the SDKs are thin wrappers):

```sh
curl --unix-socket ~/.local/share/ContextBraid/run/local-api.sock http://braid/v1/workspaces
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
