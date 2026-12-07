# ADR 0011 — Editor-embedded agents: companion reporting over ASP, ACP as the agent-side transport

- **Status:** Accepted (M58 T1, December 2026)
- **Deciders:** sensing/OS-track maintainers
- **Context milestone:** [M58](../milestones/M58.md) · **Depends on:** [M54](../milestones/M54.md) (ASP), [M59](../milestones/M59.md) (editor registry), [M53](../milestones/M53.md) (resolver seam)

## Context

M58 asks ContextBraid to track agents that live *inside* editors (Cursor, Windsurf, VS Code extensions, the Zed agent panel) and to "adopt open agent-editor protocols where available". Unlike CLI agents (M53–M57), editor-embedded agents have no process boundary to sweep — the agent runs in the editor's own process, so there is nothing to fingerprint, no cwd to resolve, and no honest signal at all unless something reports it. The candidate signal sources:

1. **A companion editor extension that reports through ASP.** VS Code/Cursor/Windsurf extensions can observe workspace folders, the git branch and the window focus state through stable editor APIs, and can speak newline-delimited JSON over the daemon's private socket (or shell the `braid agent report` CLI, the M55 hook convention). This is real, stable and local-first — but it sees the *editor*, not the embedded agent's internal state.
2. **Editor Accessibility titles.** The existing listing (`list_editor_windows`) can pair each window with its title; agent panels mark titles with glyphs. Always available, but heuristics-only and vendor-dependent — honest as a *fallback*, never as the primary source (INV-15: the cockpit must not guess).
3. **The Agent Client Protocol (ACP).** Zed's open JSON-RPC protocol between editors and coding agents: the editor speaks `initialize` / `session/new` / `session/prompt` over stdio and the agent streams `session/update` notifications (`agent_message_chunk`, `tool_call`, `plan`, …) plus `session/request_permission` requests, ending the turn with a `stopReason`. This is the only open protocol that carries *agent state* — but it speaks on the agent side, so something must sit between the ACP agent and the daemon.
4. **Editor-private surfaces** (Cursor/Copilot internals). No public API; scraping private APIs is opt-in per the M36 posture and is rejected here.

## Decision

- **ASP is the transport for editor companions** (decision 1). `asp.report` gains the M58 fields the companion can honestly observe — `branch` (≤ 200 chars, sticky per session) and `focused` (the editor window's focus state) — and the synthesized cockpit tab carries them (`branch`, `is_focused`). The workspace→repository mapping keeps the M53 resolver seam (`repo` hint wins, else the git root of `cwd`), so **A1 holds without reading any editor state file** (`storage.json` never consulted on this path). The companion ships as `packages/context-braid-vscode` and drives the same wire the CLI reporter uses.
- **ACP is adopted as the agent-side transport via a bridge, not a daemon rewrite** (decision 3). `braid agent acp-bridge` spawns an ACP-speaking agent over stdio, drives one prompt turn, and translates:
  - `session/update` variants (`agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `plan`) → `working`;
  - the prompt response's `stopReason`: `end_turn` → `completed`, `refusal`/`max_tokens`/`max_turn_requests` → `needs_attention`, `cancelled` → `idle` (honest absence, never a fabricated success — INV-15);
  - `session/request_permission` → answered with a **rejection** (the agent's own first `reject` option, else `reject_once`) and surfaced as `needs_attention`. **The bridge never auto-approves** — an unattended bridge that grants permissions would violate INV-11/INV-12;
  - `fs/*` and `terminal/*` requests → JSON-RPC `-32601`; the bridge is a reporter, not a filesystem proxy.
- **Accessibility titles are the documented fallback** (decision 2): `WindowSystem::editor_window_details` (default: titles-empty) plus the pure `editor_agents` heuristics (agent-panel markers + activity/attention glyphs → `working`/`needs_attention`; anything else stays honestly `Idle`). Platforms without title plumbing keep the old shape.
- **Zed ships later**: its extension API did not expose the agent panel state at the evaluation date; the ACP bridge is the Zed story (Zed speaks ACP natively with its agents).

## Consequences

- The M58 wire is additive (`branch`, `focused` with `serde(default)`), so v0.2 reporters and clients keep interoperating; the schema regenerates through `cargo run -p xtask -- codegen` (M6 A1).
- The bridge is one-turn-per-invocation and best-effort on delivery (M55 T4 posture): an absent daemon never breaks the agent.
- The title heuristics' marker tables are named constants in `crates/braid-daemon/src/editor_agents.rs` — the registry (M59) extends them as vendors change titles; a wrong marker can only ever *miss*, a plain title can never fake agent state.
- Companion extensions hold the `cli`-equivalent capability for reporting: they deliver through the local socket like any local tool (INV-10 bounds apply unchanged).

## Rejection notes

- **Daemon-side ACP server**: making the daemon speak ACP directly would couple the daemon to an editor-scoped protocol and duplicate what the companion/CLI layer already does; rejected.
- **Auto-approving permission requests** (responding `allow_once`): rejected — a headless bridge must not grant an agent anything (INV-12).
- **Reading `storage.json` on the companion path**: rejected for M58 A1 — the resolver seam alone must prove the mapping; the M62 storage.json path remains for the no-companion workspace listing.
