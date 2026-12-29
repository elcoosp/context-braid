<div align="center">
  <img src="https://cdn.jsdelivr.net/gh/elcoosp/context-braid@main/docs/logo.png" alt="ContextBraid Logo" width="300"/>
  <p>
    <strong>Mission control for your AI coding agents on the Mac.</strong><br/>
    ContextBraid maps every browser and terminal agent to its Git repository, shows you which one needs you, and jumps to the exact tab or editor in one keystroke. Drop an agent's archive into a reviewed, reversible change — local-first, zero telemetry, all over a private Unix domain socket.
  </p>
  <p>
    <a href="https://github.com/elcoosp/context-braid/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/elcoosp/context-braid/ci.yml?style=flat-square&label=ci" alt="CI status"/></a>
    <a href="https://github.com/elcoosp/context-braid/releases"><img src="https://img.shields.io/badge/version-0.95.0--beta.1-blue?style=flat-square" alt="Version 0.95.0-beta.1"/></a>
    <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square" alt="License: MIT OR Apache-2.0"/></a>
    <a href="#status"><img src="https://img.shields.io/badge/platform-macOS-6b7280?style=flat-square" alt="Platform macOS"/></a>
    <a href="PRIVACY.md"><img src="https://img.shields.io/badge/telemetry-none%20(local%20socket)-brightgreen?style=flat-square" alt="Zero telemetry"/></a>
  </p>
  <p>
    <a href="#quickstart">Quickstart</a> •
    <a href="#features">Features</a> •
    <a href="#how-it-works">Architecture</a> •
    <a href="#usage">Usage</a> •
    <a href="docs/README.md">Docs</a>
  </p>
</div>

![ContextBraid Project Cockpit in Raycast](https://cdn.jsdelivr.net/gh/elcoosp/context-braid@main/packages/raycast/metadata/01-project-cockpit.png)

## Quickstart

Requires **macOS** (Apple Silicon or Intel), **Raycast**, **Node.js 24** with **pnpm 12.18.0**, Rust stable, and Chrome, Brave, Edge, or Firefox.

> [!IMPORTANT]
> The Homebrew cask is not published yet (`brew install --cask context-braid` does not resolve). Build from source below and run the local installer; the cask is tracked in M167.

### 1. Install the Raycast extension and native engine

```bash
git clone https://github.com/elcoosp/context-braid.git
cd context-braid
pnpm install
pnpm --filter context-braid-raycast dev
```

In a second terminal, build the `braid` binary and install the app bundle, native-messaging manifests, and agent:

```bash
cargo build --release --package braid-cli
./target/release/braid install
```

Open **Project Cockpit** in Raycast and run **Set up ContextBraid** (`setup-wizard`): it detects the installed app or CLI (`/Applications/ContextBraid.app`, `/opt/homebrew/bin/braid`, `/usr/local/bin/braid`, or a v0.2 install under `~/Library/Application Support/ContextBraid/bin/braid`) and walks through repo roots, browsers, platforms, permissions, and a test alert. If nothing is installed, it falls back to the signature- and checksum-verified download pinned to the extension's release (M106).

### 2. Load the browser extension

```bash
pnpm --filter @context-braid/extension build
pnpm --filter @context-braid/extension build:firefox        # firefox-mv2 (fallback)
pnpm --filter @context-braid/extension build:firefox-mv3    # firefox-mv3
```

Load `packages/extension/.output/chrome-mv3` in `chrome://extensions` or `brave://extensions` (or `packages/extension/.output/firefox-mv3` in `about:debugging`; the MV2 fallback lives at `packages/extension/.output/firefox-mv2`), copy the 32-character Extension ID, and run **Connect Browser Extension ID** in Raycast.

### 3. Optional: configure the Agent ZIP Drop Inbox (`⌘U`)

To let sandboxed browser AI agents push `.zip` deliverables straight to `~/Downloads`:

1. Create a private GitHub repository (for example `<owner>/context-braid-drops`) with a draft or published release, and generate a fine-grained Personal Access Token with **Contents: Read and write** on that repository.
2. Save your configuration at `~/Library/Application Support/ContextBraid/drop.json`:

```json
{
  "repo": "<owner>/context-braid-drops",
  "release_id": 123456789,
  "token": "github_pat_..."
}
```

3. Select any repository in **Project Cockpit** and press **`⌘U`** (**Copy Agent ZIP Drop Prompt**) to copy a ready-to-paste `curl` upload snippet (excluding `.git`). When the agent finishes its turn, the daemon downloads the `.zip` into `~/Downloads`, inspects it, deletes the temporary release asset, and sends a macOS notification.

The `transport` key selects a GitHub release, GitHub repo branch, local/iCloud Drive folder, or S3-compatible bucket; a self-hosted Drop Relay is also available (`docs/drop-relay.md`).

## Features

- **Unified project cockpit**: Raycast lists local Git status (branch, dirty count, HEAD SHA, commit sparkline, merged PR receipts) alongside open editor windows (Zed, Cursor, VS Code, Windsurf, Neovim) and AI tabs in one keyboard-driven view — 12 commands and 3 AI tools ship in `packages/raycast`.
- **Multi-agent browser tracking**: the WXT extension detects `working`, `completed`, `needs_attention`, and `captcha` states across 15 agent platforms (Z.ai, Qwen, Gemini, Google AI, DeepSeek, Codex, Jules, Devin, Copilot, Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot) in Chrome, Brave, Edge, and Firefox.
- **Background ZIP auto-download**: a 30-second `browser.alarms` probe plus `webRequest` events save newly generated `.zip` artifacts to `~/Downloads` even when tabs are hidden or windows are minimized; the payload is verified as a real ZIP first (M0 H-014).
- **Agent ZIP Drop Inbox**: copies a pre-configured upload prompt for a sandboxed agent and pulls the archive back through a fail-closed inspector — zip-slip, symlink escape, device files, zip-bomb ratio, executables, hidden paths, embedded archives, and encrypted entries are flagged or blocked before anything lands (INV-11).
- **Apply, review, publish**: artifacts apply into an isolated worktree on a generated branch, run the repo's detected build → lint → test commands under the scrubbed-env tier with per-step deadlines, and land in a keyboard-driven Review Queue with an append-only provenance ledger and one-click undo (INV-12).
- **Context packs, MCP, local API, events**: `braid pack` builds budgeted, secret-scrubbed context packs; `braid mcp` exposes workspaces/sessions to MCP clients; a local HTTP-over-UDS API (`docs/local-api.md`) and event stream (`docs/protocol/v2.md`) serve other tools.
- **Mac-native surfaces**: a SwiftUI/AppKit app with a menu bar extra (truncated tab titles, 30-minute alert muting default), global hotkeys, and a Safari Web Extension container.
- **Zero-cloud local IPC**: every component talks over `~/Library/Application Support/ContextBraid/run/braid.sock`. The run directory is `0700`, the socket `0600`, every connection is peer-UID checked before the first protocol byte, and the native-messaging shim forwards an allow-list with 8 MiB / 1 MiB frame caps (INV-08, INV-10).
- **Signed updates and diagnostics**: EdDSA-signed update manifests verified fail-closed before any action, redacted logs and support bundles, and a diagnostic ring buffer (`cb_autodownload_logs`) kept local.
- **14-language localization**: complete catalogs for `en`, `fr`, `zh-CN`, `zh-TW`, `pt-BR`, `ja`, `de`, `es`, `it`, `nl`, `pl`, `ru`, `tr`, and `ko`.

<!-- BEGIN GENERATED:agent-platforms (cargo run -p xtask -- registry) -->
Supported agent platforms (M35 registry): extension-tracked — Z.ai, Qwen, Gemini, Google AI, DeepSeek, Codex, Jules, Devin, Copilot, Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot. Raycast also tracks Z.ai, Qwen, Gemini, Google AI, DeepSeek, Codex, Jules, Devin, Copilot, Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot, v0.
<!-- END GENERATED:agent-platforms -->

## How it works

The browser extension observes supported AI agent tabs and forwards state updates through Native Messaging (`braid-host`) to the persistent Rust daemon (`braid daemon`), which merges them with local Git and window metadata for the Raycast cockpit, the native app, and the CLI.

```mermaid
flowchart LR
  Ext["Browser Extension (Chrome / Brave / Edge / Firefox)"] -->|Native Messaging| Host["braid-host"]
  Host -->|Unix Domain Socket| Daemon["braid daemon (Rust / macOS)"]
  Git["Local Git Repos & Editors"] --> Daemon
  Daemon -->|JSON over braid.sock| Surfaces["Raycast Cockpit • Native App • braid CLI • MCP"]
```

| Component | Role |
| :--- | :--- |
| `crates/braid-daemon` | session state, actors, protocol v2 server, doctor, plugins, Drop Inbox |
| `crates/braid-git` | git engine on `gix`, worktrees, forge clients, diff, safe ops, sparklines |
| `crates/braid-store` | SQLite store, content-addressed artifact store, archive inspector, context packs |
| `crates/braid-cli` | the `braid` binary: subcommands, local HTTP-over-UDS API, MCP server |
| `crates/braid-host` | browser native-messaging shim |
| `crates/braid-platform` | capability traits plus macOS AppKit/AX/Keychain/notifications FFI |
| `packages/extension` | WXT browser extension (Chrome/Edge/Brave MV3, Firefox MV3 + MV2, Safari) |
| `packages/raycast` | Raycast extension: 12 commands, 3 AI tools, Lingui i18n |
| `apps/ContextBraid`, `safari-app` | SwiftUI app and Safari Web Extension container |
| `packages/client`, `adapters`, `testkit`, `swift-client` | generated protocol client, adapter schema, test harness, Swift client |

## Usage

### `braid` CLI

| Command | What it does |
| :--- | :--- |
| `braid status [--json]` | Show the alert-sorted cockpit snapshot |
| `braid repos [--json]` | List discovered repositories with branch and dirt state |
| `braid sessions [--json]` | List the tracked agent sessions with status |
| `braid focus <repo>` | Focus an agent tab by repo name or `browser:window:tab` |
| `braid open <repo>` | Open a repository in the favorite editor or terminal |
| `braid agent report` | Report agent state over the Agent Status Protocol (ASP) |
| `braid pack` | Build a budgeted, secret-scrubbed context pack |
| `braid doctor` | Installation checks, fixes (`--fix`), and the redacted support bundle |
| `braid stats [--slo]` | Metrics and the reliability SLO table |
| `braid mcp` | Run the MCP server for MCP clients |
| `braid install` / `braid uninstall` | Install or remove binaries, manifests, and the agent |
| `braid daemon` | Run the daemon (also the default when no subcommand is given) |

See `docs/man/` for generated man pages and `braid <command> --help` for every flag.

### Raycast commands

| Command | Mode | Description |
| :--- | :--- | :--- |
| **Project Cockpit** (`index`) | View | View and jump to your braided repos and AI agents |
| **Workspace Status Menu** (`menu-bar`) | Menu Bar | Live menu bar indicator for active repositories and agents |
| **Set up ContextBraid** (`setup-wizard`) | View | Guided setup: engine, repo roots, browsers, permissions, test alert, doctor |
| **Cycle Active Project Windows** (`cycle-project`) | No-view | Rotate between Zed and AI tabs for the active repository |
| **Jump to Next Agent Alert** (`jump-alert`) | No-view | Focus the next AI tab waiting on a captcha or finished archive |
| **Agent Inbox** (`agent-inbox`) | View | The attention queue with acknowledge and snooze |
| **Review Queue** (`review-queue`) | View | Keyboard-driven triage of finished agent work: apply, test, or discard |
| **Switch Workspace** (`switch-workspace`) | View | Fuzzy search workspaces by repo, branch, or agent task |
| **Search Sessions** (`search-sessions`) | View | Search every agent session by title, agent, or repo |
| **Pin Tab to Repo** (`pin-tab`) | View | Pin an agent tab to a repository — corrections persist via the matcher |
| **Artifacts** (`artifacts`) | View | Browse, preview, and act on the artifact store |
| **Show Daemon Logs** (`show-logs`) | No-view | Reveal the private log directory in Finder |

Inside **Project Cockpit**, press **`⌘U`** to copy the Agent ZIP Drop Prompt, or **`⌘M`** to snooze repository alerts for 30 minutes.

Raycast AI tools: `agent-status` (read-only session summary), `focus-repo` (confirmed state change), and `build-context-pack` (confirmed bounded export).

> [!TIP]
> Inspect background ZIP auto-download diagnostics from the extension's service-worker console: `chrome.storage.local.get('cb_autodownload_logs', (d) => console.table(d.cb_autodownload_logs))`.

## Status

> [!NOTE]
> Active beta on macOS (`v0.95.0-beta.1`). Tested with Node.js 24, pnpm 12.18.0, Rust stable (edition 2024), Raycast API `^2.13.1`, Chrome/Brave/Edge MV3, and Firefox MV3 with an MV2 fallback. The Rust workspace, daemon, and CLI are mid-stabilization; see [`ROADMAP.md`](ROADMAP.md) for milestone status.

## Learn more

- [Docs index](docs/README.md) — protocol v2, ASP, ADRs, specs, and operations
- [Security threat model](docs/security/threat-model.md) and [vulnerability reporting](SECURITY.md)
- [Privacy policy](PRIVACY.md) and [data inventory](docs/privacy/data-inventory.md)
- [Reliability SLOs](docs/reliability.md), [performance page](docs/performance.md), and [release train](docs/releasing.md)
- [Local API](docs/local-api.md), [MCP](docs/mcp.md), and [plugins](docs/plugins/)
- [Architecture invariants and contributor guide](AGENTS.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
