# AI integrations — Raycast AI tools, Siri/Shortcuts and the MCP server

ContextBraid exposes its local agent-status surfaces to the AI hosts you
already use. Every surface is **local-first** (INV-08): the only "network"
involved is your own machine's Unix socket to the daemon, and every
state-changing action is confirmed before it acts (INV-12). This page
documents the three surfaces, what they may read, and how they relate.

## 1. Raycast AI tools (M200 T1)

The Raycast extension declares three **AI tools** in its manifest
(`packages/raycast/package.json` `tools` array); Raycast AI calls them as
functions. The implementations live in `packages/raycast/src/tools/`,
one file per tool, each a default-exported async function whose reply is
markdown the AI reads:

| Tool | File | Daemon seam (scope matrix) | Confirmation |
|---|---|---|---|
| `agent-status` | `src/tools/agent-status.ts` | `dashboard.get`, `session.list` (Read) | none — read-only |
| `focus-repo` | `src/tools/focus-repo.ts` | `dashboard.get` + `tab.focus` / `repo.open` (Read/Act) | `Tool.Confirmation` — always |
| `build-context-pack` | `src/tools/build-context-pack.ts` | `dashboard.get` + `pack.build` (Read) | `Tool.Confirmation` — always |

The tool gateway (`src/lib/aiTools.ts`) speaks the same one-shot
protocol-v2 pattern the M105 workflow commands use, under the `raycast`
role — the M9 scope matrix is the permission boundary, so the tools can
never reach more than the cockpit itself can. The reply composition
(`src/lib/statusReply.ts`) is **metadata-only by construction**:
repository names, branches, agent counts, dirty-file counts and the
honest INV-15 states (`live`/`stale`/`unknown`/`blind`). No tab title,
URL or conversation snippet ever enters a reply, and attention keeps the
M99 semantics — an alert behind a mute window is *not* attention.

**Confirmations (A2: "State-changing tools always confirm").** Focus
drives your windows; the context-pack build shares repository content
with the AI host — both declare the real `Tool.Confirmation` export,
which Raycast runs *before* the tool with the same input. The
confirmation names the repository and the resolved target (or the pack's
bounded budget) and stays metadata-only itself. Cancelling the dialog
means the tool never runs.

### Run it without Raycast

```bash
pnpm --filter context-braid-raycast run example:ai-tools   # the three tools over a fake daemon
pnpm --filter context-braid-raycast run bench:ai-tools     # reply composition vs the 25 ms view-model bar
pnpm --filter context-braid-raycast run test:unit          # the suites pin A1/A2 (src/tools/*.test.ts)
```

The example mounts the M200 fixture corpus on the testkit's fake
protocol-v2 daemon (a real UDS server) and walks the exact calls the AI
host makes: the status question, the narrowed "what is X doing?"
question, and both confirmed acts.

## 2. Siri, Shortcuts and Spotlight (M200 T2)

The native app's App Intents (M99) are tuned for the intelligence
surfaces in M200:

- **`RepoStatusIntent`** — the parameterized per-repository question
  ("what is it doing in this repo?"). The answer derives from
  `AssistantAnswers.repoAnswer` (`packages/swift-client/Sources/BraidUI/AssistantAnswers.swift`),
  the same fixture rules the Raycast tools answer fleet questions with,
  rendered as metadata-only counts (branch, live/working/attention,
  dirty files, mute state).
- **Parameterized Siri phrases** — "Status of ⟨repo⟩ in ContextBraid"
  and "What is ⟨repo⟩ doing in ContextBraid" ride
  `AppShortcutsProvider` with the phrase interpolation M99 deferred to
  this row; the localizations live in `AppShortcuts.xcstrings`.
- **`suggestedEntities()`** on both entity queries — the Shortcuts
  argument picker suggests from the fresh `repo.list` catalogue and the
  folded dashboard, never a cached guess.
- **Privacy filters** — `AssistantPrivacyFilter` (same file) closes the
  M99 gap: the AppIntents entity surface served conversation titles
  unconditionally, while the M100 Spotlight engine honored the
  daemon-owned `privacy.spotlight_indexing` gate. The queries now run
  every session title through the filter — gate off (the default, and
  an absent value from an older daemon) serves the honest
  `session <id>` placeholder instead of the title. Dialog answers stay
  metadata-only in both gate states.

## 3. The MCP server (M196) and how the surfaces relate

For AI hosts *outside* Raycast (Claude Code, other MCP clients), the
`braid mcp` server (M196) exposes the same underlying daemon seams as
five MCP tools (`list_workspaces`, `get_session_status`,
`build_context_pack`, `list_artifacts`, `focus_workspace`) with its own
write gate (`--allow-write`), per-client allowlists and audit log. See
[`mcp.md`](mcp.md). The M200 Raycast AI tools are the *in-Raycast*
path: Raycast AI calls the extension's tools, which ride the protocol
scope matrix directly. Both surfaces read the same daemon; neither adds
a network destination (INV-08), and both keep replies metadata-only
except the explicitly confirmed pack export.

## Invariants this surface set pins

- **INV-08** — zero egress: the tools talk to the local daemon socket
  only; the pack export reaches the AI host the user explicitly asked.
- **INV-11** — untrusted content is data: no tab title, URL or snippet
  enters a reply, a confirmation or a dialog.
- **INV-12** — reversible by default: state-changing tools confirm
  before they act; the read-only status tool declares no confirmation.
- **INV-15** — honest state: `stale`/`unknown`/`blind` are named as
  such, muted alerts are not attention.
