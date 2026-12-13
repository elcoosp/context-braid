# ContextBraid MCP server (M196) and client bridge (M197)

ContextBraid speaks the [Model Context Protocol](https://modelcontextprotocol.io)
in two directions: as a **server** (`braid mcp`), so any MCP client can read
the local cockpit state, and as a **client bridge for rules** (M197), so
rules can call user-approved MCP tools through the `mcp.call` action. Both
surfaces are local-only (INV-08) and read-only by default (M196 A1).

## Starting the MCP server

```sh
braid mcp                                        # stdio, read-only
braid mcp --uds-http ~/.local/share/ContextBraid/run/mcp.http.sock
braid mcp --allow-write                          # enable the write tool
braid mcp --allow-client claude-desktop --rate-limit 60
```

Protocol: JSON-RPC 2.0, version `2024-11-05`; methods `initialize`,
`notifications/initialized`, `ping`, `tools/list`, `tools/call`,
`resources/list`, `resources/read`. Server errors: `-32000` (rate limit),
`-32001` (client not allow-listed); tool failures ride the MCP `isError`
content block — never a crash.

## Tools (M196 T1)

| Tool | Kind | Arguments |
|---|---|---|
| `list_workspaces` | read | — |
| `get_session_status` | read | `session`: repo name or `browser:window:tab` |
| `build_context_pack` | read | `repo`: repository name |
| `list_artifacts` | read | `limit`: maximum entries (default 20) |
| `focus_workspace` | **write** | `repo`: repository to focus |

Resources: `braid://workspaces`, `braid://sessions`.

## Permission model (T2)

- **Write gate** — `--allow-write` is the explicit per-tool enablement.
- **Per-client allowlists** — `--allow-client NAME` (repeatable).
- **Rate limits** — `--rate-limit N` per client per 60 s window.
- **Audit log (A2)** — one JSONL record per request (allowed or denied) at
  `~/.local/share/ContextBraid/run/logs/mcp-audit.jsonl` by default, and
  the same records through the structured logger.

Example client configuration (Claude Desktop `claude_desktop_config.json`):

```json
{ "mcpServers": { "context-braid": {
    "command": "/usr/local/bin/braid", "args": ["mcp", "--rate-limit", "60"] } } }
```

Cursor (`.cursor/mcp.json`): the same shape with `"args": ["mcp", "--allow-write"]`.
Streamable-HTTP clients: `braid mcp --uds-http <path>` and POST to `/mcp`.

Demo: `cargo run -p braid-cli --example mcp_server_demo`.
Bench: `cargo bench -p braid-cli --bench mcp_criterion`.

## MCP client bridge for rules (M197)

The `[mcp]` config section (empty by default — the bridge denies every
call until an operator lists servers):

```toml
[[mcp.servers]]
name = "local-weather"
allowed_tools = ["forecast"]        # A1: only allow-listed tools run
timeout_ms = 10_000                 # mandatory, ≤ 120_000
max_output_bytes = 262_144          # mandatory, ≤ 4 MiB
[mcp.servers.transport]
type = "stdio"
command = "/usr/local/bin/weather-mcp"
```

A rule's `mcp.call` argument is JSON:
`{"server": "local-weather", "tool": "forecast", "arguments": {"city": "Oslo"}}`.
Semantics (M197 A1/A2): only allow-listed tools run; a tool's output is
carried verbatim (bounded) as data — never interpreted as instructions
(T3: prompt-injection payloads are data); every failure class degrades to
a graceful `ActionOutcome::Denied` and the rule engine keeps firing; no
automatic discovery — tools run only through a rule's `mcp.call`; secrets
stay in the Keychain vault (M74).

Demo: `cargo run -p braid-daemon --example mcp_bridge_demo`.
Bench: `cargo bench -p braid-daemon --bench mcp_bridge_criterion`.
