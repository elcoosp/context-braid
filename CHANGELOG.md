# Changelog

All notable changes to ContextBraid are generated from Conventional Commits
by [git-cliff](https://git-cliff.com) (M31). The daemon, CLI, extension,
Raycast package, and native app share one workspace version
(`[workspace.package].version`), verified by
`cargo run -p xtask -- version-check` before any tag lands.

## [Unreleased]

> Run `git-cliff --unreleased` to preview this section from the commits
> since `v0.95.0-beta.1`.

## [0.95.0-beta.1] - 2026-12-29

> Curated beta entry summarizing the commits since `v0.2.0`. The GitHub
> Release body is generated from Conventional Commits by git-cliff at tag
> time (`docs/releasing.md`); the migration guide and rollback steps live in
> [`docs/releases/v0.95.0-beta.md`](docs/releases/v0.95.0-beta.md).

### Features

- **Protocol v2 and private IPC (M5–M9, M23):** schema-first line-delimited
  JSON with generated TypeScript/Swift bindings, snapshot + delta
  subscriptions, the Agent Status Protocol (ASP), and a private run directory
  (`0700`) with a `0600` socket, peer-UID verification before the first
  protocol byte, scope checks, and size-bounded frames (INV-10).
- **Daemon, store, and CLI (M10–M19):** actor-based daemon with supervision,
  SQLite persistence and migrations, config v2, structured redacted logging,
  `braid doctor` with a redacted support bundle, crash recovery, metrics, and
  the `braid` CLI (status, repos, sessions, focus, open, stats, doctor,
  install, mcp, daemon, agent, drop, and more).
- **Browser extension and adapter SDK (M33–M49):** WXT extension for Chrome,
  Brave, Edge (MV3), Firefox (MV3 + MV2 fallback), and a Safari Web Extension
  container; registry-driven adapters for 15 agent platforms; fixture corpus
  and selector-rot health checks; single-pass DOM extraction.
- **Raycast extension (M89, M102–M107):** 12 commands and 3 AI tools,
  reference-stable live dashboard subscription (no polling), menu bar extra
  with truncated tab titles and a 30-minute mute default, resumable setup
  wizard, and install detection for the app, Homebrew CLI, and v0.2 installs.
- **Native app and macOS surfaces (M90–M99, M120, M127):** SwiftUI/AppKit
  app as a thin client, menu bar, global hotkeys, keyboard model, Siri and
  Shortcuts App Intents, accessibility audit protocol, and 14 locales.
- **Git engine and forge intelligence (M63–M88):** git operations on `gix`,
  worktrees as first-class workspaces, forge clients
  (GitHub/GitLab/Bitbucket/Gitea/Azure DevOps), diff service, repository
  health, content-addressed sparkline charts, and safe git operations with
  confirmations, undo, and a store audit log (INV-12).
- **Artifacts and flow (M131–M160):** content-addressed artifact store (CAS),
  fail-closed archive inspector (zip-slip, symlink escape, device files,
  zip-bomb ratio, executables, hidden paths, embedded archives, encrypted
  entries; INV-11), Drop Inbox 2.0 with four transports and the self-hosted
  Drop Relay, apply into an isolated worktree, the build → lint → test review
  loop, publish/PR behind the protected-branch guard, the content-free
  provenance ledger with one-click undo, context packs, agent hand-off, and
  the keyboard-driven Review Queue.
- **Security and privacy (M161–M163):** threat model refresh, security
  findings register with SLA triage gate and public audit summary (M162),
  code-cited data inventory, privacy manifest, "What's stored" with
  delete-all, and the egress-audit inventory gate (M163; INV-08).
- **Performance and reliability (M164–M165):** reference-machine
  certification ledger and public performance page, budget enforcement
  (INV-16), reliability SLO catalogue folded by `braid stats --slo`,
  `braid doctor --fix` auto-repairs with a repair log, and chaos
  failure-injection scenarios.
- **Automation and ecosystem (M182–M210):** shell prompt-hook reporting,
  session analytics and insights, MCP server and MCP bridge, local
  HTTP-over-UDS API with generated SDKs, event streaming, plugins with a
  signed registry and the Rust/TypeScript/Python SDKs, multi-Mac sync, remote
  hosts, and dev-container/remote workspace support.
- **Internationalization (M122, M213):** 14 complete UI locales
  (`en`, `fr`, `zh-CN`, `zh-TW`, `pt-BR`, `ja`, `de`, `es`, `it`, `nl`, `pl`,
  `ru`, `tr`, `ko`), layout-identical extension locales, and
  `pnpm run check:sync` locale/version parity.

### Bug Fixes

- **Build and release surface:** dropped the duplicated README tail, fixed
  the Raycast quickstart package name, corrected stale alarm/locale/Raycast
  API facts, and added the missing `LICENSE-MIT` / `LICENSE-APACHE` files
  with `MIT OR Apache-2.0` metadata.

### Documentation

- `ROADMAP.md` (219 milestones, `docs/milestones/M*.md`), `AGENTS.md`,
  `PRIVACY.md`, `CONTRIBUTING.md`, `SECURITY.md`, `docs/README.md` index,
  protocol/security/reliability/local-api/plugin specs, and
  `docs/releasing.md`.

## [0.2.0] - 2026-12-04

> Seed entry. `git-cliff --tag v0.2.0 -o CHANGELOG.md` regenerates this section
> from the commit history; the bullets below are the headline capabilities the
> v0.2.0 baseline shipped (audited at commit `a5e9dd3`, ROADMAP §3). Future
> tags are fully generated — do not hand-edit below this line.

### Features

- Local-first macOS Raycast cockpit linking Git repositories, editors and
  browser AI agents over a private Unix socket (INV-08: zero telemetry).
- Registry-driven adapter sensing (Z.ai, Qwen, Gemini, Google AI, DeepSeek,
  Claude, ChatGPT, Perplexity, Mistral, Grok, Microsoft Copilot, and the coding
  agents Codex/Jules/Devin/Copilot).
- Git engine on `gix` with worktrees as first-class workspaces, forge
  abstraction (GitHub/GitLab/Bitbucket/Gitea/Azure DevOps), safe git operations,
  diff service and repository-health signals.
- Artifact content-addressed store (CAS) with bounded archive inspection
  (zip-slip, zip-bomb, secret-scan detection).
- Protocol v2 (line-delimited JSON, schema-first) with snapshot + delta
  subscriptions and the Agent Status Protocol (ASP).

### Documentation

- `ROADMAP.md` (219 milestones, `docs/milestones/M*.md`), `AGENTS.md`,
  `PRIVACY.md`, `CONTRIBUTING.md`, `docs/releasing.md`.
