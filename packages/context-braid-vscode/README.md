# context-braid-vscode — ContextBraid companion (M58 T2)

Publishes editor focus, workspace folders, the git branch and agent state to the
local ContextBraid daemon over the Agent Status Protocol (ASP), so VS
Code-family workspaces (VS Code, Cursor, Windsurf) and their editor-embedded
agents appear in the cockpit without reading any editor state file
(`docs/milestones/M58.md`, ADR 0011).

- **Workspace → repo mapping** rides `braid agent report --repo <folder>`: the
  daemon's M53 resolver seam binds the session to the repository — `storage.json`
  is never consulted on this path (M58 A1).
- **Agent state** comes from the optional ACP bridge: set
  `contextBraid.acpCommand` (e.g. `claude-code-acp --stdio`) and the shipped
  `braid agent acp-bridge` translates the agent's Agent Client Protocol session
  updates onto ASP (M58 T1). The bridge never auto-approves permission requests.
- **Delivery** is fire-and-forget through the `braid` CLI (`contextBraid.cliPath`),
  the M55 hook convention: the daemon being absent never breaks the editor.

## Build & test

```sh
pnpm install
pnpm --filter @context-braid/vscode-companion build
pnpm --filter @context-braid/vscode-companion test
```
